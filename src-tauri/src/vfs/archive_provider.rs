use super::{
    archive, ByteStream, Capabilities, ConflictPolicy, DeleteMode, FileEntry, FileProvider, VfsUri,
};
use crate::{
    error::{blocking, AppError, ResultOf},
    jobs::{archive_ops, Job},
    tools::Tools,
};
use async_trait::async_trait;
use std::{
    path::PathBuf,
    pin::Pin,
    task::{Context, Poll},
};
use tokio::{
    io::{AsyncRead, ReadBuf},
    sync::mpsc,
};
use tokio_util::sync::CancellationToken;

#[derive(Clone)]
pub struct ArchiveProvider {
    pub tools: Tools,
    pub password: Option<String>,
}
pub struct ScratchFile {
    pub path: PathBuf,
    pub directory: tempfile::TempDir,
}
struct Reader {
    file: tokio::fs::File,
    _directory: tempfile::TempDir,
}
impl AsyncRead for Reader {
    fn poll_read(
        mut self: Pin<&mut Self>,
        cx: &mut Context<'_>,
        buf: &mut ReadBuf<'_>,
    ) -> Poll<std::io::Result<()>> {
        Pin::new(&mut self.file).poll_read(cx, buf)
    }
}
impl ScratchFile {
    pub async fn stream(self) -> ResultOf<ByteStream> {
        Ok(Box::new(Reader {
            file: tokio::fs::File::open(&self.path).await?,
            _directory: self.directory,
        }))
    }
}
fn read_only() -> AppError {
    AppError::Unsupported("Archives open read-only. Extract the item to edit it.".into())
}

impl ArchiveProvider {
    pub fn inspect(&self, uri: &VfsUri, cancel: &CancellationToken) -> ResultOf<FileEntry> {
        let VfsUri::Archive { outer, inner_path } = uri else {
            return Err(archive::bad_entry());
        };
        let path = archive::outer_path(uri)?;
        if inner_path.is_empty() {
            let mut entry = super::local::stat(&path)?;
            entry.uri = uri.clone();
            entry.is_dir = true;
            entry.readonly = true;
            entry.size = None;
            return Ok(entry);
        }
        let parent = VfsUri::Archive {
            outer: outer.clone(),
            inner_path: inner_path.rsplit_once('/').map_or("", |p| p.0).to_owned(),
        };
        let mut found = None;
        archive::listing(
            &self.tools,
            &parent,
            self.password.as_deref(),
            cancel,
            |batch| {
                if found.is_none() {
                    found = batch.into_iter().find(|entry| entry.uri == *uri);
                }
                Ok(())
            },
        )?;
        found.ok_or_else(|| AppError::NotFound("The entry is no longer in the archive.".into()))
    }

    pub fn materialize(
        &self,
        uri: &VfsUri,
        limit: u64,
        cancel: CancellationToken,
    ) -> ResultOf<ScratchFile> {
        let VfsUri::Archive { inner_path, .. } = uri else {
            return Err(archive::bad_entry());
        };
        if inner_path.is_empty() {
            return Err(archive::bad_entry());
        }
        let directory = tempfile::Builder::new()
            .prefix("truongfiles-read-")
            .tempdir()?;
        let mut paths = archive_ops::unpack_inner(
            archive_ops::Unpack {
                tools: &self.tools,
                archive: &archive::outer_path(uri)?,
                password: self.password.as_deref(),
                selected: std::slice::from_ref(inner_path),
                dest: directory.path(),
                folder: None,
                conflict: ConflictPolicy::Skip,
            },
            &mut Job::detached(cancel),
            Some(limit),
        )?;
        let path = paths.pop().ok_or_else(archive::bad_entry)?;
        Ok(ScratchFile { path, directory })
    }
}

#[async_trait]
impl FileProvider for ArchiveProvider {
    fn capabilities(&self, _: &VfsUri) -> Capabilities {
        Capabilities::default()
    }
    async fn list_dir(
        &self,
        uri: &VfsUri,
        batches: mpsc::Sender<Vec<FileEntry>>,
        cancel: CancellationToken,
    ) -> ResultOf<()> {
        let (provider, uri) = (self.clone(), uri.clone());
        blocking(move || {
            archive::listing(
                &provider.tools,
                &uri,
                provider.password.as_deref(),
                &cancel,
                |batch| {
                    batches
                        .blocking_send(batch)
                        .map_err(|_| AppError::Cancelled("Listing closed.".into()))
                },
            )
            .map(|_| ())
        })
        .await
    }
    async fn stat(&self, uri: &VfsUri) -> ResultOf<FileEntry> {
        let (provider, uri) = (self.clone(), uri.clone());
        blocking(move || provider.inspect(&uri, &CancellationToken::new())).await
    }
    async fn read(&self, uri: &VfsUri) -> ResultOf<ByteStream> {
        let (provider, uri) = (self.clone(), uri.clone());
        blocking(move || {
            provider.materialize(&uri, 64 * 1024 * 1024 * 1024, CancellationToken::new())
        })
        .await?
        .stream()
        .await
    }
    async fn mkdir(&self, _: &VfsUri) -> ResultOf<()> {
        Err(read_only())
    }
    async fn delete(&self, _: &VfsUri, _: DeleteMode) -> ResultOf<()> {
        Err(read_only())
    }
    async fn rename(&self, _: &VfsUri, _: &VfsUri, _: ConflictPolicy) -> ResultOf<()> {
        Err(read_only())
    }
    async fn write(
        &self,
        _: &VfsUri,
        _: ByteStream,
        _: ConflictPolicy,
        _: CancellationToken,
    ) -> ResultOf<()> {
        Err(read_only())
    }
}
#[cfg(test)]
mod tests {
    use super::*;
    use std::io::Write;
    use tokio::io::AsyncReadExt;
    #[tokio::test]
    async fn single_item_size_limit_and_readonly_stream() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("file.zip");
        let mut zip = zip::ZipWriter::new(std::fs::File::create(&path).unwrap());
        zip.start_file("nested/file.txt", zip::write::SimpleFileOptions::default())
            .unwrap();
        zip.write_all(b"hello").unwrap();
        drop(zip.finish().unwrap());
        let provider = ArchiveProvider {
            tools: Tools::fixtures(),
            password: None,
        };
        let uri = VfsUri::Archive {
            outer: Box::new(super::super::local::uri(&path).unwrap()),
            inner_path: "nested/file.txt".into(),
        };
        assert_eq!(provider.stat(&uri).await.unwrap().size, Some(5));
        assert!(provider
            .materialize(&uri, 4, CancellationToken::new())
            .is_err());
        assert!(provider.mkdir(&uri).await.is_err());
        let mut stream = provider.read(&uri).await.unwrap();
        let mut text = String::new();
        stream.read_to_string(&mut text).await.unwrap();
        assert_eq!(text, "hello");
    }
}
