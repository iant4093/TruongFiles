//! A live preview retains one file handle (or virtual source), never a path
//! supplied by the WebView's media URL. Scratch files die with the last reader.
use super::{cancelled, unsupported};
use crate::{
    error::{AppError, ResultOf},
    vfs::{
        ops,
        rclone::{RcloneProvider, Remote},
        VfsUri,
    },
};
use parking_lot::Mutex;
use std::{
    fs::File,
    io::{Read, Seek, SeekFrom},
    path::Path,
};
use tokio_util::sync::CancellationToken;

pub(super) const BLOCK: u64 = 2 * 1024 * 1024;
pub(super) const IMAGE_LIMIT: u64 = 64 * 1024 * 1024;
pub(super) enum Source {
    Local {
        file: Mutex<File>,
        _scratch: Option<tempfile::TempDir>,
    },
    Remote(RcloneProvider, Remote),
    Memory(Vec<u8>),
}
pub(super) struct Input {
    source: Source,
    pub size: u64,
    pub cancel: CancellationToken,
}
impl Input {
    pub fn local(
        path: &Path,
        scratch: Option<tempfile::TempDir>,
        cancel: CancellationToken,
    ) -> ResultOf<Self> {
        let meta = ops::regular(path)?;
        if !meta.is_file() {
            return Err(unsupported());
        }
        let file = File::open(path)?;
        let opened = file.metadata()?;
        if ops::Stamp::from(&opened) != ops::Stamp::from(&meta) {
            return Err(AppError::Conflict(
                "File changed. Try previewing it again.".into(),
            ));
        }
        Ok(Self {
            source: Source::Local {
                file: Mutex::new(file),
                _scratch: scratch,
            },
            size: meta.len(),
            cancel,
        })
    }
    pub fn remote(
        provider: RcloneProvider,
        uri: &VfsUri,
        cancel: CancellationToken,
    ) -> ResultOf<Self> {
        let data = provider
            .inspect(uri)?
            .ok_or_else(|| AppError::NotFound("Cloud item unavailable.".into()))?;
        if data.is_dir || data.is_symlink {
            return Err(unsupported());
        }
        let size = data.size.ok_or_else(|| {
            AppError::Unsupported(
                "This provider did not report a size. Download a copy for preview.".into(),
            )
        })?;
        Ok(Self {
            source: Source::Remote(provider, Remote::parse(uri)?),
            size,
            cancel,
        })
    }
    pub fn memory(bytes: Vec<u8>, cancel: CancellationToken) -> Self {
        Self {
            size: bytes.len() as u64,
            source: Source::Memory(bytes),
            cancel,
        }
    }
    pub fn read(&self, start: u64, count: u64) -> ResultOf<Vec<u8>> {
        self.check(start, count)?;
        let mut bytes = vec![0; count as usize];
        self.fill(start, &mut bytes)?;
        Ok(bytes)
    }
    fn check(&self, start: u64, count: u64) -> ResultOf<()> {
        if self.cancel.is_cancelled() {
            return Err(cancelled());
        }
        if count > IMAGE_LIMIT || start > self.size || count > self.size - start {
            return Err(unsupported());
        }
        Ok(())
    }
    pub(super) fn fill(&self, start: u64, bytes: &mut [u8]) -> ResultOf<()> {
        let count = bytes.len() as u64;
        self.check(start, count)?;
        match &self.source {
            Source::Memory(data) => {
                bytes.copy_from_slice(&data[start as usize..(start + count) as usize])
            }
            Source::Local { file, .. } => {
                let mut file = file.lock();
                file.seek(SeekFrom::Start(start))?;
                file.read_exact(bytes)?;
            }
            Source::Remote(provider, path) => {
                let rc = provider.stream_client(path)?;
                let mut offset = 0;
                while offset < bytes.len() {
                    if self.cancel.is_cancelled() {
                        return Err(cancelled());
                    }
                    let needed = (count - offset as u64).min(BLOCK);
                    let part = rc.read_chunk(path, start + offset as u64, needed)?;
                    if part.is_empty() || part.len() as u64 > needed {
                        return Err(AppError::Io(
                            "Cloud file changed while reading. Refresh and try again.".into(),
                        ));
                    }
                    bytes[offset..offset + part.len()].copy_from_slice(&part);
                    offset += part.len();
                }
            }
        }
        if self.cancel.is_cancelled() {
            return Err(cancelled());
        }
        Ok(())
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::{
        cloud::Cloud,
        preview::{render, Kind, Previews},
        tools::Tools,
        vfs::local,
    };
    use std::io::Write;

    #[test]
    fn archive_readers_release_scratch_after_cancellation_and_last_reader() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("album.zip");
        let mut zip = zip::ZipWriter::new(File::create(&path).unwrap());
        for name in ["archive/photos/video.mp4", "archive/photos/unselected.mp4"] {
            zip.start_file(name, zip::write::SimpleFileOptions::default())
                .unwrap();
            zip.write_all(b"synthetic file bytes").unwrap();
        }
        drop(zip.finish().unwrap());
        let service = Previews::default();
        let key = ("preview-one".into(), 1);
        let (id, cancel) = service.start(&key).unwrap();
        let uri = VfsUri::Archive {
            outer: Box::new(local::uri(&path).unwrap()),
            inner_path: "archive/photos/video.mp4".into(),
        };
        let data = render::open(
            &Tools::fixtures(),
            &Cloud::fixture(dir.path()),
            uri,
            None,
            cancel,
        )
        .unwrap();
        let payload = service.publish(&key, id.clone(), data).unwrap();
        assert_eq!(payload.kind, Kind::Video);
        assert!(service.lookup("second-window", &id).is_err());
        let reader = service.lookup(&key.0, &id).unwrap();
        assert_eq!(reader.input.read(10, 4).unwrap(), b"file");
        let Source::Local {
            _scratch: Some(folder),
            ..
        } = &reader.input.source
        else {
            panic!("expected extracted preview");
        };
        let extracted = folder.path().to_path_buf();
        assert!(extracted.is_dir());
        assert!(!walkdir::WalkDir::new(&extracted)
            .into_iter()
            .any(|e| e.unwrap().file_name() == "unselected.mp4"));
        service.finish(&key, None);
        assert!(service.lookup(&key.0, &id).is_err());
        assert!(matches!(
            reader.input.read(1, 1),
            Err(AppError::Cancelled(_))
        ));
        assert!(extracted.exists());
        drop(reader);
        assert!(!extracted.exists());
        assert!(path.exists());
    }

    #[test]
    #[ignore = "requires staged rclone"]
    fn cloud_preview_uses_the_requested_byte_range_and_stops_on_close() {
        use serde_json::json;
        let home = tempfile::tempdir().unwrap();
        let cloud = Cloud::fixture(home.path());
        let rc = cloud.connect(true).unwrap();
        rc.call(
            "config/create",
            json!({"name":"Viewer","type":"memory","parameters":{},"opt":{"nonInteractive":true}}),
        )
        .unwrap();
        let uri = VfsUri::Cloud {
            remote: "Viewer".into(),
            path: "preview/bytes.mp4".into(),
        };
        let contents: Vec<_> = (0..BLOCK + 127).map(|n| (n % 251) as u8).collect();
        RcloneProvider(cloud.clone())
            .write_bytes(&uri, &contents, false)
            .unwrap();
        let service = Previews::default();
        let key = ("preview-one".into(), 2);
        let (id, cancel) = service.start(&key).unwrap();
        let data = render::open(&Tools::fixtures(), &cloud, uri, None, cancel).unwrap();
        let payload = service.publish(&key, id.clone(), data).unwrap();
        assert_eq!(payload.length, BLOCK + 127);
        let reader = service.lookup(&key.0, &id).unwrap();
        assert!(matches!(&reader.input.source, Source::Remote(..)));
        assert_eq!(
            reader.input.read(BLOCK + 117, 10).unwrap(),
            &contents[contents.len() - 10..]
        );
        assert!(reader.input.read(BLOCK + 127, 1).is_err());
        assert!(reader.input.read(11, BLOCK + 7).unwrap() == contents[11..BLOCK as usize + 18]);
        service.finish(&key, None);
        assert!(matches!(
            reader.input.read(1, 1),
            Err(AppError::Cancelled(_))
        ));
        cloud.shutdown();
    }
}
