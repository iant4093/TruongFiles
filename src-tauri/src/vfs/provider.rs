use super::{
    local::{self, native},
    ops, ByteStream, Capabilities, ConflictPolicy, DeleteMode, FileEntry, FileProvider, VfsUri,
};
use crate::error::{blocking, AppError, ResultOf};
use async_trait::async_trait;
use tokio::sync::mpsc;
use tokio_util::sync::CancellationToken;

pub struct LocalProvider;
#[async_trait]
impl FileProvider for LocalProvider {
    fn capabilities(&self, uri: &VfsUri) -> Capabilities {
        Capabilities {
            write: true,
            rename: true,
            permanent_delete: true,
            trash: matches!(uri,VfsUri::Local{path} if !path.starts_with(r"\\")),
            share_link: false,
        }
    }
    async fn list_dir(
        &self,
        uri: &VfsUri,
        batches: mpsc::Sender<Vec<FileEntry>>,
        cancel: CancellationToken,
    ) -> ResultOf<()> {
        let path = native(uri)?;
        blocking(move || {
            local::list(&path, &cancel, |rows| {
                batches
                    .blocking_send(rows)
                    .map_err(|_| AppError::Cancelled("Listing closed.".into()))
            })?;
            Ok(())
        })
        .await
    }
    async fn stat(&self, uri: &VfsUri) -> ResultOf<FileEntry> {
        let path = native(uri)?;
        blocking(move || local::stat(&path)).await
    }
    async fn mkdir(&self, uri: &VfsUri) -> ResultOf<()> {
        let path = native(uri)?;
        ops::leaf(&path)?;
        tokio::fs::create_dir(path).await?;
        Ok(())
    }
    async fn rename(&self, from: &VfsUri, to: &VfsUri, conflict: ConflictPolicy) -> ResultOf<()> {
        let from = native(from)?;
        let to = native(to)?;
        blocking(move || ops::rename(&from, &to, conflict).map(|_| ())).await
    }
    async fn delete(&self, uri: &VfsUri, mode: DeleteMode) -> ResultOf<()> {
        let path = native(uri)?;
        blocking(move || ops::delete(&path, mode)).await
    }
    async fn read(&self, uri: &VfsUri) -> ResultOf<ByteStream> {
        let path = native(uri)?;
        Ok(Box::new(tokio::fs::File::open(path).await?))
    }
    async fn write(
        &self,
        uri: &VfsUri,
        mut contents: ByteStream,
        conflict: ConflictPolicy,
        cancel: CancellationToken,
    ) -> ResultOf<()> {
        use tokio::io::AsyncWriteExt;
        let desired = native(uri)?;
        let Some((path, stage, file, prior)) = blocking(move || {
            let Some(path) = ops::destination(&desired, conflict, false)? else {
                return Ok(None);
            };
            let prior = if matches!(conflict, ConflictPolicy::Overwrite) {
                ops::existing(&path)?.as_ref().map(ops::Stamp::from)
            } else {
                None
            };
            let stage = ops::staging(&path)?;
            let output = stage.reopen()?;
            Ok(Some((path, stage, output, prior)))
        })
        .await?
        else {
            return Ok(());
        };
        let mut output = tokio::fs::File::from_std(file);
        tokio::select! {
            _=cancel.cancelled()=>return Err(AppError::Cancelled("Write cancelled.".into())),
            result=tokio::io::copy(&mut contents,&mut output)=>{result?;}
        };
        output.flush().await?;
        drop(output);
        blocking(move || {
            if cancel.is_cancelled() {
                return Err(AppError::Cancelled("Write cancelled.".into()));
            }
            ops::commit(stage, &path, prior.as_ref())
        })
        .await
    }
}
