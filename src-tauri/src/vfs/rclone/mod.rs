//! A typed remote path is kept separate from the provider and from local paths.
//! Only configuration created by the account wizard may be addressed here.
mod names;
mod transfer;
use super::{
    local::{self, Listing},
    ByteStream, Capabilities, ConflictPolicy, DeleteMode, FileEntry, FileProvider, VfsUri,
};
use crate::{
    cloud::{accounts::validate_name, daemon::RcClient, Cloud},
    error::{blocking, AppError, ResultOf},
    jobs::Job,
};
use async_trait::async_trait;
use base64::{engine::general_purpose::STANDARD, Engine as _};
use serde::Deserialize;
use serde_json::{json, Value};
use std::{sync::Arc, time::Duration};
use time::{format_description::well_known::Rfc3339, OffsetDateTime};
use tokio::sync::mpsc;
use tokio_util::sync::CancellationToken;

#[derive(Clone)]
pub(crate) struct RcloneProvider(pub(crate) Cloud);
#[derive(Clone, Debug, PartialEq, Eq, Hash)]
pub(crate) struct Remote {
    pub remote: String,
    pub path: String,
}
pub(crate) fn invalid() -> AppError {
    AppError::InvalidLocation("Choose a valid cloud file or folder.".into())
}
fn conflict() -> AppError {
    AppError::Conflict("This name is already in use. Choose another name.".into())
}
fn missing() -> AppError {
    AppError::NotFound("The cloud item wasn’t found. Refresh its folder.".into())
}
fn cancelled() -> AppError {
    AppError::Cancelled("Cancelled.".into())
}
impl Remote {
    pub(crate) fn parse(uri: &VfsUri) -> ResultOf<Self> {
        uri.validate()?;
        let VfsUri::Cloud { remote, path } = uri else {
            return Err(invalid());
        };
        validate_name(remote)?;
        if path.chars().any(char::is_control) {
            return Err(invalid());
        }
        Ok(Self {
            remote: remote.clone(),
            path: path.clone(),
        })
    }
    pub(crate) fn child(&self, name: &str) -> ResultOf<Self> {
        if name.is_empty() || name.contains('/') {
            return Err(invalid());
        }
        let path = if self.path.is_empty() {
            name.into()
        } else {
            format!("{}/{name}", self.path)
        };
        Self::parse(&VfsUri::Cloud {
            remote: self.remote.clone(),
            path,
        })
    }
    pub(crate) fn leaf(&self) -> ResultOf<&str> {
        self.path
            .rsplit('/')
            .next()
            .filter(|s| !s.is_empty())
            .ok_or_else(invalid)
    }
    pub(crate) fn sibling(&self, name: &str) -> ResultOf<Self> {
        self.leaf()?;
        let parent = Self {
            remote: self.remote.clone(),
            path: self.path.rsplit_once('/').map_or("", |(p, _)| p).into(),
        };
        parent.child(name)
    }
    pub(crate) fn uri(&self) -> VfsUri {
        VfsUri::Cloud {
            remote: self.remote.clone(),
            path: self.path.clone(),
        }
    }
    pub(crate) fn fs(&self) -> String {
        format!("{}:", self.remote)
    }
    fn full(&self) -> String {
        format!("{}:{}", self.remote, self.path)
    }
    fn args(&self) -> Value {
        json!({"fs":self.fs(),"remote":self.path})
    }
}

#[derive(Deserialize)]
#[serde(rename_all = "PascalCase")]
struct Item {
    path: String,
    name: String,
    is_dir: bool,
    size: i64,
    mod_time: Option<String>,
    mime_type: Option<String>,
}
fn modified_ms(value: Option<&str>) -> Option<i64> {
    value
        .and_then(|s| OffsetDateTime::parse(s, &Rfc3339).ok())
        .filter(|dt| dt.year() > 1)
        .map(|dt| (dt.unix_timestamp_nanos() / 1_000_000) as i64)
}
impl Item {
    fn entry(self, root: &Remote) -> ResultOf<FileEntry> {
        let target = Remote::parse(&VfsUri::Cloud {
            remote: root.remote.clone(),
            path: self.path,
        })?;
        if target.leaf()? != self.name {
            return Err(invalid());
        }
        let modified_ms = modified_ms(self.mod_time.as_deref());
        Ok(FileEntry {
            uri: target.uri(),
            hidden: self.name.starts_with('.'),
            is_archive: !self.is_dir && local::is_archive(&self.name),
            name: self.name,
            is_dir: self.is_dir,
            is_symlink: false,
            size: if self.is_dir {
                None
            } else {
                u64::try_from(self.size).ok()
            },
            modified_ms,
            mime_hint: self.mime_type,
            readonly: false,
            online_only: false,
            encrypted: false,
        })
    }
}

impl RcClient {
    /// Only this wrapper uses RC asynchronous job IDs. Each progress group is
    /// unique across windows and does not include unrelated account traffic.
    pub(crate) fn task(
        &self,
        method: &'static str,
        mut args: Value,
        job: &mut Job,
        offset: u64,
    ) -> ResultOf<Value> {
        job.checkpoint()?;
        let group = format!("files-{}", uuid::Uuid::new_v4().simple());
        args["_async"] = true.into();
        args["_group"] = group.clone().into();
        let started = self.call(method, args)?;
        let id = started["jobid"].as_u64().ok_or_else(invalid)?;
        let result = (|| loop {
            job.checkpoint()?;
            let mut status =
                self.request("job/status", json!({"jobid":id}), Duration::from_secs(10))?;
            if status["finished"] == true {
                if status["success"] != true {
                    return Err(crate::cloud::daemon::provider_error(
                        status["error"].as_str().unwrap_or_default(),
                    ));
                }
                job.checkpoint()?;
                return Ok(status["output"].take());
            }
            if let Ok(stats) =
                self.request("core/stats", json!({"group":group}), Duration::from_secs(5))
            {
                let done = stats["bytes"].as_u64().unwrap_or(0);
                let total = stats["totalBytes"]
                    .as_u64()
                    .filter(|b| *b > 0)
                    .map(|n| offset.saturating_add(n));
                let sample = stats["speed"].as_f64().filter(|s| *s > 0.0).map(|speed| {
                    (
                        speed as u64,
                        stats["eta"]
                            .as_f64()
                            .filter(|s| *s >= 0.0)
                            .map(|n| n.ceil() as u64),
                    )
                });
                job.report_measured(offset.saturating_add(done), total, sample);
            }
            for _ in 0..5 {
                job.checkpoint()?;
                std::thread::sleep(Duration::from_millis(50));
            }
        })();
        if result.is_err() {
            let _ = self.request("job/stop", json!({"jobid":id}), Duration::from_secs(3));
        }
        let _ = self.request(
            "core/stats-delete",
            json!({"group":group}),
            Duration::from_secs(3),
        );
        result
    }
    fn lookup(&self, target: &Remote) -> ResultOf<Option<FileEntry>> {
        if target.path.is_empty() {
            self.require_account(&target.remote)?;
            return Ok(Some(FileEntry {
                uri: target.uri(),
                name: target.remote.clone(),
                is_dir: true,
                is_archive: false,
                is_symlink: false,
                size: None,
                modified_ms: None,
                mime_hint: None,
                hidden: false,
                readonly: false,
                online_only: false,
                encrypted: false,
            }));
        }
        let mut result = self.call("operations/stat", target.args())?;
        if result["item"].is_null() {
            return Ok(None);
        }
        let mut item =
            serde_json::from_value::<Item>(result["item"].take()).map_err(|_| invalid())?;
        if item.path != target.path && item.name == target.leaf()? {
            item.path = target.path.clone();
        }
        // Bucket-backed ListP returns a synthetic directory stamped with
        // the current time on every stat. It is not a file change marker.
        // Moves still require rclone to compare the full tree by content.
        if item.is_dir
            && matches!(
                self.require_account(&target.remote)?.kind.as_str(),
                "s3" | "memory"
            )
        {
            item.mod_time = None;
        }
        Ok(Some(item.entry(target)?))
    }
    fn directory(&self, target: &Remote) -> ResultOf<()> {
        if self.lookup(target)?.is_some() {
            return Err(conflict());
        }
        self.call("operations/mkdir", target.args())?;
        Ok(())
    }
    pub(crate) fn read_chunk(&self, target: &Remote, offset: u64, count: u64) -> ResultOf<Vec<u8>> {
        target.leaf()?;
        if count == 0 {
            return Ok(Vec::new());
        }
        let mut args = target.args();
        args["offset"] = offset.into();
        args["count"] = count.min(2 * 1024 * 1024).into();
        args["base64"] = true.into();
        let reply = self.call("operations/getfile", args)?;
        STANDARD
            .decode(reply["result"].as_str().ok_or_else(invalid)?)
            .map_err(|_| invalid())
    }
}

impl RcloneProvider {
    fn client(&self, target: &Remote) -> ResultOf<Arc<RcClient>> {
        let rc = self.0.client()?;
        names::PathCheck::default().check(&rc, target)?;
        Ok(rc)
    }
    // Only continue a stream that already passed inspect/stat. Re-listing all
    // ancestor folders on every byte range would stall remote media playback.
    pub(crate) fn stream_client(&self, remote: &Remote) -> ResultOf<Arc<RcClient>> {
        let rc = self.0.client()?;
        rc.require_account(&remote.remote)?;
        Ok(rc)
    }
    pub(crate) fn inspect(&self, uri: &VfsUri) -> ResultOf<Option<FileEntry>> {
        let target = Remote::parse(uri)?;
        self.client(&target)?.lookup(&target)
    }
    pub(crate) fn list(
        &self,
        uri: &VfsUri,
        recurse: bool,
        cancel: &CancellationToken,
        send: impl FnMut(Vec<FileEntry>) -> ResultOf<()>,
    ) -> ResultOf<Listing> {
        let root = Remote::parse(uri)?;
        let rc = self.client(&root)?;
        let mut params = root.args();
        params["opt"] = json!({"recurse":recurse});
        let mut job = Job::detached(cancel.clone());
        let mut reply = rc.task("operations/list", params, &mut job, 0)?;
        names::emit(
            &root,
            recurse,
            reply["list"].as_array_mut().ok_or_else(invalid)?,
            &mut job,
            send,
        )
    }
    pub(crate) fn read_bounded(
        &self,
        uri: &VfsUri,
        limit: u64,
        cancel: &CancellationToken,
    ) -> ResultOf<Vec<u8>> {
        let target = Remote::parse(uri)?;
        let rc = self.client(&target)?;
        let file = rc.lookup(&target)?.ok_or_else(missing)?;
        let large = || AppError::LargeFile("Cloud file exceeds the size limit.".into());
        if file.is_dir {
            return Err(invalid());
        }
        if file.size.is_some_and(|size| size > limit) {
            return Err(large());
        }
        let mut bytes = Vec::new();
        loop {
            if cancel.is_cancelled() {
                return Err(cancelled());
            }
            let start = bytes.len() as u64;
            if Some(start) == file.size {
                break;
            }
            let count = (limit - start + 1).min(2 * 1024 * 1024);
            let block = rc.read_chunk(&target, start, count)?;
            if start + block.len() as u64 > limit {
                return Err(large());
            }
            bytes.extend_from_slice(&block);
            if block.len() < count as usize {
                break;
            }
        }
        if file.size.is_some_and(|n| n != bytes.len() as u64) {
            return Err(AppError::Conflict(
                "Cloud file changed while reading.".into(),
            ));
        }
        Ok(bytes)
    }
    pub(crate) fn new_folder(&self, uri: &VfsUri) -> ResultOf<()> {
        let target = Remote::parse(uri)?;
        target.leaf()?;
        self.client(&target)?.directory(&target)
    }
    pub(crate) fn share(&self, uri: &VfsUri, unlink: bool) -> ResultOf<String> {
        let target = Remote::parse(uri)?;
        target.leaf()?;
        let mut args = target.args();
        args["unlink"] = unlink.into();
        let reply = self.client(&target)?.call("operations/publiclink", args)?;
        if unlink {
            return Ok(String::new());
        }
        let link = reply["url"].as_str().ok_or_else(invalid)?;
        if !url::Url::parse(link).is_ok_and(|u| {
            u.scheme() == "https"
                && u.host().is_some()
                && u.username().is_empty()
                && u.password().is_none()
        }) {
            return Err(AppError::Unsupported(
                "The service didn’t return a secure sharing link.".into(),
            ));
        }
        Ok(link.to_string())
    }
}
#[tauri::command]
pub async fn cloud_share(
    state: tauri::State<'_, crate::commands::AppState>,
    cloud: tauri::State<'_, Cloud>,
    uri: VfsUri,
    unlink: bool,
) -> ResultOf<String> {
    let _activity = state.begin_action()?;
    let provider = RcloneProvider(cloud.inner().clone());
    blocking(move || provider.share(&uri, unlink)).await
}

#[async_trait]
impl FileProvider for RcloneProvider {
    fn capabilities(&self, _: &VfsUri) -> Capabilities {
        Capabilities {
            write: true,
            rename: true,
            trash: true,
            permanent_delete: true,
            share_link: true,
        }
    }
    async fn list_dir(
        &self,
        uri: &VfsUri,
        batches: mpsc::Sender<Vec<FileEntry>>,
        cancel: CancellationToken,
    ) -> ResultOf<()> {
        let this = self.clone();
        let uri = uri.clone();
        blocking(move || {
            this.list(&uri, false, &cancel, |batch| {
                batches.blocking_send(batch).map_err(|_| cancelled())
            })
            .map(|_| ())
        })
        .await
    }
    async fn stat(&self, uri: &VfsUri) -> ResultOf<FileEntry> {
        let this = self.clone();
        let uri = uri.clone();
        blocking(move || this.inspect(&uri)?.ok_or_else(missing)).await
    }
    async fn mkdir(&self, uri: &VfsUri) -> ResultOf<()> {
        let this = self.clone();
        let uri = uri.clone();
        blocking(move || this.new_folder(&uri)).await
    }
    async fn rename(&self, from: &VfsUri, to: &VfsUri, conflict: ConflictPolicy) -> ResultOf<()> {
        let this = self.clone();
        let from = from.clone();
        let to = to.clone();
        blocking(move || {
            this.rename_item(
                &from,
                &to,
                conflict,
                &mut Job::detached(CancellationToken::new()),
            )
        })
        .await
    }
    async fn delete(&self, uri: &VfsUri, mode: DeleteMode) -> ResultOf<()> {
        let this = self.clone();
        let uri = uri.clone();
        blocking(move || this.remove(&uri, mode, &mut Job::detached(CancellationToken::new())))
            .await
    }
    async fn read(&self, uri: &VfsUri) -> ResultOf<ByteStream> {
        let target = Remote::parse(uri)?;
        let file = self.stat(uri).await?;
        if file.is_dir {
            return Err(invalid());
        }
        let this = self.clone();
        let stream = futures_util::stream::try_unfold((target, 0u64), move |(path, offset)| {
            let this = this.clone();
            async move {
                if Some(offset) == file.size {
                    return Ok(None);
                }
                let (path, block) = blocking(move || {
                    let data =
                        this.stream_client(&path)?
                            .read_chunk(&path, offset, 2 * 1024 * 1024)?;
                    Ok((path, data))
                })
                .await
                .map_err(std::io::Error::other)?;
                if block.is_empty() {
                    if file.size.is_some_and(|s| s > offset) {
                        return Err(std::io::Error::other("Short read from cloud"));
                    }
                    return Ok(None);
                }
                let next = offset + block.len() as u64;
                Ok::<_, std::io::Error>(Some((bytes::Bytes::from(block), (path, next))))
            }
        });
        Ok(Box::new(tokio_util::io::StreamReader::new(Box::pin(
            stream,
        ))))
    }
    async fn write(
        &self,
        uri: &VfsUri,
        mut contents: ByteStream,
        policy: ConflictPolicy,
        cancel: CancellationToken,
    ) -> ResultOf<()> {
        let this = self.clone();
        let uri = uri.clone();
        let dir = blocking(|| Ok(tempfile::tempdir()?)).await?;
        let file = dir.path().join("upload");
        let mut dest = tokio::fs::File::create_new(&file).await?;
        tokio::select! {
            result=tokio::io::copy(&mut contents,&mut dest)=>{result?;}
            _=cancel.cancelled()=>return Err(cancelled()),
        }
        dest.sync_all().await?;
        drop(dest);
        blocking(move || {
            let _dir = dir;
            this.upload_file(&file, &uri, policy, &mut Job::detached(cancel))
        })
        .await
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::vfs::ops::Mode;
    use std::fs;
    fn uri(account: &str, path: &str) -> VfsUri {
        VfsUri::Cloud {
            remote: account.into(),
            path: path.into(),
        }
    }
    fn fixture(dir: &std::path::Path) -> RcloneProvider {
        let cloud = Cloud::fixture(dir);
        let rc = cloud.connect(true).unwrap();
        // Memory remotes share one in-process object store. Use distinct
        // buckets to make cross-account copies observable and independent.
        for (name, bucket) in [("First", "one"), ("Second", "two")] {
            rc.call(
                "config/create",
                json!({"name":name,"type":"memory","parameters":{},"opt":{"nonInteractive":true}}),
            )
            .unwrap();
            rc.call(
                "operations/mkdir",
                json!({"fs":format!("{name}:"),"remote":bucket}),
            )
            .unwrap();
        }
        RcloneProvider(cloud)
    }
    #[test]
    fn remote_paths_reject_unconfigured_and_ambiguous_targets() {
        for path in [
            uri("a,b=2", "file"),
            uri(":local", "file"),
            uri("Files", ".."),
            uri("Files", "foo//bar"),
            uri("Files", "a\nb"),
        ] {
            assert!(Remote::parse(&path).is_err())
        }
        let root = Remote::parse(&uri("My Drive", "")).unwrap();
        assert!(root.leaf().is_err());
        assert!(root.child("../file").is_err());
        assert_eq!(
            root.child("folder").unwrap().child("item").unwrap().full(),
            "My Drive:folder/item"
        );
    }
    #[test]
    #[ignore = "requires staged rclone"]
    fn a_late_change_stops_a_cloud_replacement_batch_before_the_first_write() {
        use crate::vfs::ops::{local_version, TransferPolicy};
        let root = tempfile::tempdir().unwrap();
        let files = fixture(root.path());
        let remote = uri("First", "batch");
        let incoming = root.path().join("input");
        fs::create_dir(&incoming).unwrap();
        let paths = [incoming.join("a.txt"), incoming.join("b.txt")];
        let local_files = paths.each_ref().map(|file| local::uri(file).unwrap());
        let online = [uri("First", "batch/a.txt"), uri("First", "batch/b.txt")];
        for i in 0..2 {
            files.write_bytes(&online[i], b"on server", false).unwrap();
            fs::write(&paths[i], b"source").unwrap();
        }
        let remote_review = || {
            let mut probe = files.conflict_probe(CancellationToken::new()).unwrap();
            let mut approved = vec![];
            for target in &online {
                probe
                    .destination(&Remote::parse(target).unwrap(), &mut approved)
                    .unwrap();
            }
            TransferPolicy::new(ConflictPolicy::Overwrite, approved)
        };
        let upload = |policy: TransferPolicy| {
            files.transfer(
                &local_files,
                &remote,
                Mode::Copy,
                policy,
                &mut Job::for_test(),
            )
        };
        let download = |policy: TransferPolicy| {
            files.transfer(
                &online,
                &local::uri(&incoming).unwrap(),
                Mode::Copy,
                policy,
                &mut Job::for_test(),
            )
        };
        let local_review = || {
            TransferPolicy::new(
                ConflictPolicy::Overwrite,
                paths
                    .iter()
                    .map(|path| local_version(path, &fs::metadata(path).unwrap()))
                    .collect(),
            )
        };
        let saved = remote_review();
        files
            .write_bytes(&online[1], b"changed while waiting", true)
            .unwrap();
        assert!(matches!(upload(saved), Err(AppError::Conflict(_))));
        let read = |item: &VfsUri| {
            files
                .read_bounded(item, 64, &CancellationToken::new())
                .unwrap()
        };
        assert_eq!(read(&online[0]), b"on server");
        assert_eq!(read(&online[1]), b"changed while waiting");
        let local = local_review();
        fs::write(&paths[1], b"local edit").unwrap();
        assert!(matches!(download(local), Err(AppError::Conflict(_))));
        assert_eq!(fs::read(&paths[0]).unwrap(), b"source");
        assert_eq!(fs::read(&paths[1]).unwrap(), b"local edit");
        upload(remote_review()).unwrap();
        assert_eq!(read(&online[1]), b"local edit");
        fs::write(&paths[0], b"replace me").unwrap();
        download(local_review()).unwrap();
        assert_eq!(fs::read(&paths[0]).unwrap(), b"source");
        assert_eq!(fs::read_dir(&incoming).unwrap().count(), 2);
        files.0.shutdown();
    }

    #[test]
    #[ignore = "requires staged rclone"]
    fn cloud_overwrite_rechecks_the_destination_after_the_dialog() {
        use crate::vfs::ops::TransferPolicy;
        let root = tempfile::tempdir().unwrap();
        let files = fixture(root.path());
        let folder = uri("First", "one");
        let item = uri("First", "one/document.txt");
        let input = root.path().join("document.txt");
        fs::write(&input, b"new data").unwrap();
        let mut job = Job::for_test();
        let upload = |versions, job: &mut Job| {
            files.transfer(
                &[local::uri(&input).unwrap()],
                &folder,
                Mode::Copy,
                TransferPolicy::new(ConflictPolicy::Overwrite, versions),
                job,
            )
        };
        let review = || {
            let mut checked = files.conflict_probe(CancellationToken::new()).unwrap();
            let mut versions = vec![];
            assert!(checked
                .destination(&Remote::parse(&item).unwrap(), &mut versions)
                .unwrap()
                .is_some());
            assert_eq!(versions.len(), 1);
            versions
        };
        files.write_bytes(&item, b"original", false).unwrap();
        let approved = review();
        assert!(matches!(
            upload(vec![], &mut job),
            Err(AppError::Conflict(_))
        ));
        files.write_bytes(&item, b"concurrent edit", true).unwrap();
        assert!(matches!(
            upload(approved, &mut job),
            Err(AppError::Conflict(_))
        ));
        assert_eq!(files.inspect(&item).unwrap().unwrap().size, Some(15));
        upload(review(), &mut job).unwrap();
        assert_eq!(
            files.checksum(&item, &mut job).unwrap(),
            crate::vfs::ops::checksum(&input, |_| Ok(())).unwrap()
        );
        files.0.shutdown();
    }

    #[test]
    #[ignore = "requires staged rclone"]
    fn cloud_file_transfer_listing_rename_conflict_trash_and_delete() {
        let root = tempfile::tempdir().unwrap();
        let files = fixture(root.path());
        let a = uri("First", "one");
        let b = uri("Second", "two");
        let input = root.path().join("test.txt");
        fs::write(&input, b"sample file").unwrap();
        let mut job = Job::for_test();
        let file = local::uri(&input).unwrap();
        let upload = || {
            files
                .transfer(
                    std::slice::from_ref(&file),
                    &a,
                    Mode::Copy,
                    ConflictPolicy::Skip,
                    &mut Job::for_test(),
                )
                .unwrap()
        };
        assert!(upload().starts_with("1 completed"));
        let one = uri("First", "one/test.txt");
        let mut items = Vec::new();
        let stats = files
            .list(&a, false, &job.cancel, |page| {
                items.extend(page);
                Ok(())
            })
            .unwrap();
        assert_eq!(stats.count, 1);
        assert_eq!(items[0].uri, one);
        assert_eq!(items[0].size, Some(11));
        assert!(!items[0].is_dir);
        assert_eq!(
            files.checksum(&one, &mut job).unwrap(),
            crate::vfs::ops::checksum(&input, |_| Ok(())).unwrap()
        );
        assert!(upload().starts_with("0 completed"));
        let redundant = files
            .transfer(
                std::slice::from_ref(&one),
                &a,
                Mode::Move,
                ConflictPolicy::AutoRename,
                &mut job,
            )
            .unwrap();
        assert!(redundant.starts_with("0 completed"));
        assert!(files.inspect(&one).unwrap().is_some());
        files
            .transfer(
                std::slice::from_ref(&file),
                &a,
                Mode::Copy,
                ConflictPolicy::AutoRename,
                &mut job,
            )
            .unwrap();
        let copy = uri("First", "one/test (2).txt");
        assert!(files.inspect(&copy).unwrap().is_some());
        files
            .transfer(
                std::slice::from_ref(&one),
                &b,
                Mode::Copy,
                ConflictPolicy::Skip,
                &mut job,
            )
            .unwrap();
        let other = uri("Second", "two/test.txt");
        let renamed = uri("Second", "two/different.txt");
        // A paste from two accounts with the same leaf must not replace or
        // move either input before rejecting the job.
        let multiple = [one.clone(), other.clone()];
        let output = root.path().join("out");
        fs::create_dir(&output).unwrap();
        fs::write(output.join("test.txt"), b"destination").unwrap();
        assert!(matches!(
            files.transfer(
                &multiple,
                &local::uri(&output).unwrap(),
                Mode::Move,
                ConflictPolicy::Overwrite,
                &mut job
            ),
            Err(AppError::Conflict(_))
        ));
        assert_eq!(fs::read(output.join("test.txt")).unwrap(), b"destination");
        assert!(files.inspect(&one).unwrap().is_some());
        assert!(files.inspect(&other).unwrap().is_some());
        files
            .rename_item(&other, &renamed, ConflictPolicy::Skip, &mut job)
            .unwrap();
        assert!(files.inspect(&other).unwrap().is_none());
        let download = tempfile::tempdir().unwrap();
        files
            .transfer(
                std::slice::from_ref(&renamed),
                &local::uri(download.path()).unwrap(),
                Mode::Copy,
                ConflictPolicy::Skip,
                &mut job,
            )
            .unwrap();
        assert_eq!(
            fs::read(download.path().join("different.txt")).unwrap(),
            b"sample file"
        );
        let live = files.inspect(&renamed).unwrap().unwrap();
        let mut prior = live.clone();
        prior.size = Some(23_500);
        let stale = crate::vfs::review::RemovalCheck::for_entry(&prior);
        for mode in [DeleteMode::Trash, DeleteMode::PermanentConfirmed] {
            assert!(matches!(
                files.remove_checked(&renamed, mode, &mut job, Some(&stale)),
                Err(AppError::Conflict(_))
            ));
            assert_eq!(files.inspect(&renamed).unwrap().unwrap().size, live.size);
        }
        let expected = crate::vfs::review::RemovalCheck::for_entry(&live);
        files
            .remove_checked(
                &renamed,
                DeleteMode::PermanentConfirmed,
                &mut job,
                Some(&expected),
            )
            .unwrap();
        assert!(files.inspect(&renamed).unwrap().is_none());
        assert!(files
            .remove(&b, DeleteMode::PermanentConfirmed, &mut job)
            .is_err());
        files.remove(&copy, DeleteMode::Trash, &mut job).unwrap();
        assert!(files.inspect(&copy).unwrap().is_none());
        let mut trash_items = Vec::new();
        files
            .list(
                &uri("First", "one/.TruongFiles-Trash"),
                true,
                &job.cancel,
                |items| {
                    trash_items.extend(items);
                    Ok(())
                },
            )
            .unwrap();
        assert!(trash_items.iter().any(|i| i.name == "test (2).txt"));
        assert!(files.inspect(&one).unwrap().is_some());
        job.cancel.cancel();
        assert!(matches!(
            files.transfer(&[one], &b, Mode::Copy, ConflictPolicy::Skip, &mut job),
            Err(AppError::Cancelled(_))
        ));
        files.0.shutdown();
    }
    #[test]
    #[ignore = "requires staged rclone"]
    fn cloud_directory_download_and_cross_remote_move() {
        let root = tempfile::tempdir().unwrap();
        let files = fixture(root.path());
        let src = uri("First", "one/folder");
        let nested = uri("First", "one/folder/nested/first.txt");
        files.write_bytes(&nested, b"directory", false).unwrap();
        let mut job = Job::for_test();
        let child = uri("First", "one/folder/nested");
        let directory = files.inspect(&src).unwrap().unwrap();
        assert!(directory.is_dir);
        assert_eq!(directory.modified_ms, None);
        assert!(files
            .transfer(
                std::slice::from_ref(&src),
                &child,
                Mode::Copy,
                ConflictPolicy::Skip,
                &mut job
            )
            .is_err());
        files
            .transfer(
                &[src],
                &uri("Second", "two"),
                Mode::Move,
                ConflictPolicy::Skip,
                &mut job,
            )
            .unwrap();
        assert!(files.inspect(&nested).unwrap().is_none());
        let mut trash_files = Vec::new();
        files
            .list(
                &uri("First", "one/.TruongFiles-Trash"),
                true,
                &job.cancel,
                |rows| {
                    trash_files.extend(rows);
                    Ok(())
                },
            )
            .unwrap();
        let backup = trash_files
            .into_iter()
            .find(|row| row.name == "first.txt")
            .expect("recoverable copy after verified move");
        assert_eq!(
            files.read_bounded(&backup.uri, 64, &job.cancel).unwrap(),
            b"directory"
        );
        let dest = tempfile::tempdir().unwrap();
        files
            .transfer(
                &[uri("Second", "two/folder")],
                &local::uri(dest.path()).unwrap(),
                Mode::Copy,
                ConflictPolicy::Skip,
                &mut job,
            )
            .unwrap();
        assert_eq!(
            fs::read(dest.path().join("folder/nested/first.txt")).unwrap(),
            b"directory"
        );
        files.0.shutdown();
    }
    #[tokio::test]
    #[ignore = "requires staged rclone"]
    async fn cloud_provider_streams_through_a_bounded_reader() {
        use tokio::io::AsyncReadExt;
        let root = tempfile::tempdir().unwrap();
        let files = blocking(move || Ok((fixture(root.path()), root)))
            .await
            .unwrap();
        let uri = uri("First", "one/large.dat");
        let data = vec![3u8; 2 * 1024 * 1024 + 27];
        files
            .0
            .write(
                &uri,
                Box::new(std::io::Cursor::new(data.clone())),
                ConflictPolicy::Skip,
                CancellationToken::new(),
            )
            .await
            .unwrap();
        let mut reader = files.0.read(&uri).await.unwrap();
        let mut output = Vec::new();
        reader.read_to_end(&mut output).await.unwrap();
        assert_eq!(output.len(), data.len());
        assert!(output == data);
        blocking(move || {
            files.0 .0.shutdown();
            Ok(())
        })
        .await
        .unwrap();
    }
}
