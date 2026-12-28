//! Keep the previous search arena live when a service is unavailable.
//! rclone lists metadata only. SQLite updates changed rows in one transaction.
use super::{cache, scan, Index, Root, Source};
use crate::{
    cloud::Cloud,
    error::{blocking, AppError, ResultOf},
    vfs::{rclone::RcloneProvider, VfsUri},
};
use std::{
    path::Path,
    sync::Arc,
    time::{Duration, Instant},
};
use tauri::{ipc::Channel, AppHandle, Manager};
use tokio_util::sync::CancellationToken;
use truongfiles_search::Record;
const REFRESH: Duration = Duration::from_secs(30 * 60);

pub(super) fn collect(
    provider: &RcloneProvider,
    uri: &VfsUri,
    ignore: &[String],
    cancel: &CancellationToken,
    mut progress: impl FnMut(usize),
) -> ResultOf<Vec<Record>> {
    let VfsUri::Cloud { path: base, .. } = uri else {
        return Err(crate::vfs::rclone::invalid());
    };
    let filters = scan::rules(ignore)?;
    let mut rows = Vec::new();
    let info = provider.list(uri, true, cancel, |page| {
        for item in page {
            let VfsUri::Cloud { path, .. } = item.uri else {
                continue;
            };
            if Path::new(&path)
                .ancestors()
                .take_while(|p| *p != Path::new(base))
                .any(|part| filters.is_match(part))
            {
                continue;
            }
            rows.push(Record::new(
                path,
                (!item.is_dir).then_some(item.size.unwrap_or(0)),
                item.modified_ms,
            ));
        }
        progress(rows.len());
        Ok(())
    })?;
    if info.skipped > info.ambiguous {
        return Err(AppError::Unsupported(
            "Some filenames are unsupported. The previous index is unchanged.".into(),
        ));
    }
    scan::check(cancel)?;
    Ok(rows)
}
pub(super) fn start(
    index: Index,
    root: Arc<Root>,
    app: AppHandle,
    channel: Option<Channel<Source>>,
) {
    let provider = RcloneProvider(app.state::<Cloud>().inner().clone());
    tauri::async_runtime::spawn(async move {
        let mut first = true;
        loop {
            if !first {
                tokio::select! {
                    _=root.cancel.cancelled()=>return,
                    _=tokio::time::sleep(REFRESH)=>{}
                }
            }
            first = false;
            if root.cancel.is_cancelled() {
                return;
            }
            {
                let mut info = root.info.lock();
                info.scanning = true;
                info.error = None;
            }
            root.notify(&app, channel.as_ref());
            let task = root.clone();
            let handle = app.clone();
            let output = channel.clone();
            let cache = index.cache.clone();
            let files = provider.clone();
            let result = blocking(move || {
                let info = task.info.lock().clone();
                let mut tick = Instant::now();
                let rows = collect(&files, &info.uri, &info.ignore, &task.cancel, |n| {
                    if tick.elapsed() >= Duration::from_millis(200) {
                        task.info.lock().count = n;
                        task.notify(&handle, output.as_ref());
                        tick = Instant::now();
                    }
                })?;
                let stamp = cache::publish(&cache, &info, &rows, None, &task.cancel)?;
                task.replace_rows(rows.into());
                task.info.lock().last_scan = Some(stamp);
                Ok(())
            })
            .await;
            if root.cancel.is_cancelled() {
                return;
            }
            root.finish(result, &app, channel.as_ref());
        }
    });
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::db::open_index;
    use serde_json::json;
    #[test]
    #[ignore = "requires staged rclone"]
    fn cloud_refresh_prunes_missing_rows_and_preserves_unchanged_ids() {
        let dir = tempfile::tempdir().unwrap();
        let service = Cloud::fixture(dir.path());
        let rc = service.connect(true).unwrap();
        rc.call(
            "config/create",
            json!({"name":"Indexed","type":"memory","parameters":{},"opt":{"nonInteractive":true}}),
        )
        .unwrap();
        let remote = |path: &str| VfsUri::Cloud {
            remote: "Indexed".into(),
            path: path.to_string(),
        };
        let files = RcloneProvider(service);
        for path in [
            "bucket/item.txt",
            "bucket/ignore/secret.txt",
            "bucket/later.txt",
        ] {
            files
                .write_bytes(&remote(path), b"contents", false)
                .unwrap();
        }
        let cancel = CancellationToken::new();
        let info = Source::new(
            cache::save(
                dir.path(),
                &remote("bucket"),
                "Fixture",
                &["ignore".into()],
                false,
            )
            .unwrap(),
            remote("bucket"),
            "Fixture".into(),
            vec!["ignore".into()],
            false,
        );
        let store = cache::Store::new(dir.path().to_owned());
        let refresh = || {
            let rows = collect(&files, &info.uri, &info.ignore, &cancel, |_| {}).unwrap();
            cache::publish(&store, &info, &rows, None, &cancel).unwrap();
            cache::entries(dir.path(), info.id, &cancel).unwrap()
        };
        assert_eq!(refresh().len(), 2);
        let id = || {
            open_index(dir.path())
                .unwrap()
                .query_row("SELECT id FROM entries WHERE name='item.txt'", [], |r| {
                    r.get::<_, i64>(0)
                })
                .unwrap()
        };
        let stable = id();
        files
            .remove(
                &remote("bucket/later.txt"),
                crate::vfs::DeleteMode::PermanentConfirmed,
                &mut crate::jobs::Job::for_test(),
            )
            .unwrap();
        assert_eq!(refresh().len(), 1);
        assert_eq!(id(), stable);
        files.0.shutdown();
        assert!(collect(&files, &info.uri, &info.ignore, &cancel, |_| {}).is_err());
        assert_eq!(
            cache::entries(dir.path(), info.id, &cancel).unwrap().len(),
            1
        );
    }
}
