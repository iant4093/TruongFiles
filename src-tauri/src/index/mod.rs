//! User-selected roots. An old snapshot stays searchable until the replacement
//! transaction commits. No watcher or scan is started for an unselected folder.
mod cache;
mod cloud_sync;
mod lookup;
mod query;
mod scan;
pub(crate) mod storage;
mod watch;
#[cfg(windows)]
mod wsl;
pub use query::*;

use crate::{
    db::open_index,
    error::{blocking, AppError, ResultOf},
    vfs::{local, VfsUri},
};
use parking_lot::{Mutex, RwLock};
use serde::{Deserialize, Serialize};
use std::{
    collections::BTreeMap,
    path::PathBuf,
    sync::{
        atomic::{AtomicU64, Ordering},
        Arc,
    },
    time::{Duration, Instant},
};
use tauri::{ipc::Channel, AppHandle, Emitter, Manager, State};
use tokio_util::sync::CancellationToken;
use truongfiles_search::Arena;

// SQLite can reuse a removed root's row ID. Pair it with one scan
// generation and order progress from both the channel and the event bus.
static NEXT_GENERATION: AtomicU64 = AtomicU64::new(1);

#[derive(Clone, Copy, Deserialize, Serialize, Debug, PartialEq, Eq)]
struct Identity {
    id: i64,
    generation: u64,
}

#[derive(Clone, Serialize, Debug)]
pub struct Source {
    pub id: i64,
    generation: u64,
    revision: u64,
    pub uri: VfsUri,
    pub label: String,
    pub ignore: Vec<String>,
    pub content: bool,
    pub count: usize,
    pub scanning: bool,
    pub watching: bool,
    pub last_scan: Option<i64>,
    pub error: Option<String>,
}
impl Source {
    fn identity(&self) -> Identity {
        Identity {
            id: self.id,
            generation: self.generation,
        }
    }

    fn next_status(&mut self) -> Self {
        self.revision += 1;
        self.clone()
    }

    fn new(id: i64, uri: VfsUri, label: String, ignore: Vec<String>, content: bool) -> Self {
        Self {
            id,
            generation: NEXT_GENERATION.fetch_add(1, Ordering::Relaxed),
            revision: 0,
            uri,
            label,
            ignore,
            content,
            count: 0,
            scanning: false,
            watching: false,
            last_scan: None,
            error: None,
        }
    }
}
struct Root {
    info: Mutex<Source>,
    rows: RwLock<Arena>,
    cancel: CancellationToken,
}
impl Root {
    fn new(info: Source) -> Arc<Self> {
        Arc::new(Self {
            info: Mutex::new(info),
            rows: RwLock::new(Arena::default()),
            cancel: CancellationToken::new(),
        })
    }
    fn replace_rows(&self, next: Arena) {
        // Build the new arena before locking, then release the previous allocation
        // after unlocking so searches can start on the new contents right away.
        let previous = std::mem::replace(&mut *self.rows.write(), next);
        drop(previous);
    }
    fn status(&self) -> Source {
        let mut status = self.info.lock().clone();
        if self.cancel.is_cancelled() {
            status.scanning = false;
            status.watching = false;
            if let Some(rows) = self.rows.try_read() {
                status.count = rows.len();
            }
            status.error = Some("Paused until refresh or restart.".into());
        }
        status
    }
    fn pause(&self, generation: u64) -> Option<Source> {
        let mut info = self.info.lock();
        if info.generation != generation {
            return None;
        }
        self.cancel.cancel();
        info.revision += 1;
        drop(info);
        Some(self.status())
    }
    fn notify(&self, app: &AppHandle, channel: Option<&Channel<Source>>) {
        let status = {
            let mut info = self.info.lock();
            if self.cancel.is_cancelled() {
                return;
            }
            info.next_status()
        };
        if let Some(channel) = channel {
            let _ = channel.send(status.clone());
        }
        let _ = app.emit("index:status", status);
    }
    fn finish(&self, result: ResultOf<()>, app: &AppHandle, channel: Option<&Channel<Source>>) {
        let count = self.rows.read().len();
        let mut info = self.info.lock();
        info.scanning = false;
        info.count = count;
        info.error = result.err().map(|e| e.to_string());
        drop(info);
        self.notify(app, channel);
    }
}
#[derive(Clone)]
pub struct Index {
    cache: Arc<cache::Store>,
    roots: Arc<Mutex<BTreeMap<i64, Arc<Root>>>>,
    pub(crate) pending: Arc<lookup::Searches>,
    gate: Arc<tokio::sync::Semaphore>,
}
impl Index {
    pub fn new(cache: PathBuf) -> Self {
        Self {
            cache: Arc::new(cache::Store::new(cache)),
            roots: Default::default(),
            pending: Default::default(),
            gate: Arc::new(tokio::sync::Semaphore::new(1)),
        }
    }
    pub fn restore(&self, app: &AppHandle) -> ResultOf<()> {
        let mut saved = Vec::new();
        for mut info in cache::load(&self.cache.path)? {
            info.scanning = true;
            let id = info.id;
            let root = Root::new(info);
            self.roots.lock().insert(id, root.clone());
            saved.push(root);
        }
        if !saved.is_empty() {
            let index = self.clone();
            let handle = app.clone();
            tauri::async_runtime::spawn_blocking(move || {
                index.load_snapshots(saved, |root, result| {
                    let refresh = matches!(
                        root.info.lock().uri,
                        VfsUri::Local { .. } | VfsUri::Cloud { .. }
                    );
                    if result.is_ok() && refresh {
                        index.start(root, handle.clone(), None);
                    } else {
                        root.finish(result, &handle, None);
                    }
                });
            });
        }
        Ok(())
    }

    // Read saved names serially on one worker, independently of the
    // full-scan semaphore. A slow first disk must not hide later indexes.
    fn load_snapshots(
        &self,
        saved: Vec<Arc<Root>>,
        mut ready: impl FnMut(Arc<Root>, ResultOf<()>),
    ) {
        for root in saved {
            if root.cancel.is_cancelled() {
                continue;
            }
            let id = root.info.lock().id;
            let result = cache::entries(&self.cache.path, id, &root.cancel).and_then(|old| {
                let count = old.len();
                let rows = Arena::from(old);
                scan::check(&root.cancel)?;
                root.replace_rows(rows);
                root.info.lock().count = count;
                Ok(())
            });
            if !root.cancel.is_cancelled() {
                ready(root, result);
            }
        }
    }
    pub(crate) fn disconnect(&self, app: &AppHandle, name: &str) -> ResultOf<()> {
        self.pending.disconnect(name);
        let _edit = self.cache.edits.lock();
        let removed: Vec<_> = self
            .roots
            .lock()
            .values()
            .filter_map(|root| {
                let info = root.info.lock();
                matches!(&info.uri, VfsUri::Cloud{remote,..} if remote==name)
                    .then(|| info.identity())
            })
            .collect();
        self.remove_roots(&removed)?;
        for identity in removed {
            let _ = app.emit("index:removed", identity);
        }
        Ok(())
    }
    // Caller holds cache.edits. Finish the database change before
    // stopping live scans, so an unsuccessful removal can be retried.
    fn remove_roots(&self, identities: &[Identity]) -> ResultOf<()> {
        if identities.is_empty() {
            return Ok(());
        }
        {
            let roots = self.roots.lock();
            for identity in identities {
                if roots
                    .get(&identity.id)
                    .is_none_or(|root| root.info.lock().identity() != *identity)
                {
                    return Err(changed());
                }
            }
        }
        let mut db = open_index(&self.cache.path)?;
        let tx = db.transaction()?;
        for identity in identities {
            tx.execute("DELETE FROM roots WHERE id=?1", [identity.id])?;
        }
        tx.commit()?;
        for identity in identities {
            let removed = self.roots.lock().remove(&identity.id);
            if let Some(root) = removed {
                root.cancel.cancel();
            }
        }
        Ok(())
    }

    pub fn stop(&self) {
        for (_, root) in self.roots.lock().iter() {
            root.cancel.cancel();
        }
        self.pending.stop();
    }
    fn start(&self, root: Arc<Root>, app: AppHandle, channel: Option<Channel<Source>>) {
        if matches!(root.info.lock().uri, VfsUri::Cloud { .. }) {
            cloud_sync::start(self.clone(), root, app, channel);
            return;
        }
        root.info.lock().scanning = true;
        root.notify(&app, channel.as_ref());
        let index = self.clone();
        tauri::async_runtime::spawn(async move {
            let Ok(_permit) = index.gate.acquire().await else {
                return;
            };
            if root.cancel.is_cancelled() {
                return;
            }
            let task = root.clone();
            let handle = app.clone();
            let cache = index.cache.clone();
            let output = channel.clone();
            let result = blocking(move || {
                let info = task.info.lock().clone();
                let path = local::native(&info.uri)?;
                let filters = Arc::new(scan::rules(&info.ignore)?);
                let watcher = watch::begin(&path);
                #[cfg(windows)]
                if task.rows.read().is_empty() {
                    if let Some(fast) =
                        crate::platform::usn_win::warm_names(&path, &filters, &task.cancel)
                    {
                        task.info.lock().count = fast.len();
                        task.replace_rows(fast.into());
                        task.notify(&handle, output.as_ref());
                    }
                }
                let mut tick = Instant::now();
                let rows = scan::collect(&path, filters.clone(), &task.cancel, |count| {
                    if tick.elapsed() >= Duration::from_millis(200) {
                        task.info.lock().count = count;
                        task.notify(&handle, output.as_ref());
                        tick = Instant::now();
                    }
                })?;
                let stamp = cache::publish(&cache, &info, &rows, None, &task.cancel)?;
                task.replace_rows(if watcher.is_some() {
                    Arena::tracked(rows)
                } else {
                    rows.into()
                });
                task.info.lock().last_scan = Some(stamp);
                if let Some(watcher) = watcher {
                    task.info.lock().watching = true;
                    watch::listen(watcher, handle.clone(), task.clone(), cache, path, filters);
                }
                Ok(())
            })
            .await;
            root.finish(result, &app, channel.as_ref());
        });
    }
}
fn changed() -> AppError {
    AppError::Conflict(
        "This search folder changed in another window. Check its settings and try again.".into(),
    )
}

#[derive(Deserialize)]
pub struct Options {
    previous: Option<Identity>,
    uri: VfsUri,
    ignore: Vec<String>,
    content: bool,
}
#[tauri::command]
pub async fn index_trigger(
    app: AppHandle,
    options: Options,
    on_progress: Channel<Source>,
) -> ResultOf<i64> {
    let index = app.state::<Index>().inner().clone();
    let Options {
        previous,
        uri,
        ignore,
        content,
    } = options;
    blocking(move || {
        let uri = match uri {
            VfsUri::Local { path } => VfsUri::Local {
                path: scan::native_key(&path),
            },
            other => other,
        };
        let label = if let VfsUri::Cloud {
            ref remote,
            ref path,
        } = uri
        {
            if content {
                return Err(AppError::Unsupported(
                    "Cloud search stores filenames and metadata only.".into(),
                ));
            }
            crate::vfs::rclone::Remote::parse(&uri)?;
            let provider = crate::vfs::rclone::RcloneProvider(
                app.state::<crate::cloud::Cloud>().inner().clone(),
            );
            if !provider.inspect(&uri)?.is_some_and(|file| file.is_dir) {
                return Err(AppError::InvalidLocation(
                    "Choose a connected cloud folder.".into(),
                ));
            }
            format!("cloud://{remote}/{path}")
        } else {
            let path = local::native(&uri)?;
            if !matches!(uri, VfsUri::Local { .. }) || path.to_string_lossy().starts_with(r"\\") {
                return Err(AppError::Unsupported(
                    "Use folder search for WSL and network shares.".into(),
                ));
            }
            let metadata = std::fs::symlink_metadata(&path)?;
            if !metadata.is_dir() || local::link(&metadata) || local::offline(&metadata) {
                return Err(AppError::InvalidLocation(
                    "Choose a local folder that is available offline.".into(),
                ));
            }
            path.to_string_lossy().into_owned()
        };
        scan::rules(&ignore)?;
        let _edit = index.cache.edits.lock();
        if let Some(expected) = previous {
            let roots = index.roots.lock();
            let current = roots.get(&expected.id).ok_or_else(changed)?.info.lock();
            if current.identity() != expected || current.uri != uri {
                return Err(changed());
            }
        }
        let id = cache::save(&index.cache.path, &uri, &label, &ignore, content)?;
        let root = Root::new(Source::new(id, uri, label, ignore, content));
        let previous = index.roots.lock().insert(id, root.clone());
        if let Some(old) = previous {
            old.cancel.cancel();
            let prior = old.info.lock().clone();
            if prior.ignore == root.info.lock().ignore {
                let rows = std::mem::take(&mut *old.rows.write());
                let count = rows.len();
                *root.rows.write() = rows;
                let mut info = root.info.lock();
                info.count = count;
                info.last_scan = prior.last_scan;
            }
        }
        index.start(root, app, Some(on_progress));
        Ok(id)
    })
    .await
}
#[tauri::command]
pub async fn index_remove(app: AppHandle, id: i64, generation: u64) -> ResultOf<()> {
    let index = app.state::<Index>().inner().clone();
    blocking(move || {
        let _edit = index.cache.edits.lock();
        let identity = Identity { id, generation };
        index.remove_roots(&[identity])?;
        let _ = app.emit("index:removed", identity);
        Ok(())
    })
    .await
}
#[tauri::command]
pub fn index_status(index: State<'_, Index>) -> Vec<Source> {
    index
        .roots
        .lock()
        .values()
        .map(|root| root.status())
        .collect()
}
#[tauri::command]
pub fn index_cancel(
    index: State<'_, Index>,
    app: AppHandle,
    id: i64,
    generation: u64,
) -> ResultOf<()> {
    let root = index.roots.lock().get(&id).cloned().ok_or_else(changed)?;
    let paused = root.pause(generation).ok_or_else(changed)?;
    let _ = app.emit("index:status", paused);
    Ok(())
}

#[tauri::command]
pub async fn select_path(app: AppHandle, folder: bool) -> ResultOf<Option<VfsUri>> {
    use tauri_plugin_dialog::DialogExt;
    blocking(move || {
        let dialog = app.dialog().file();
        let chosen = if folder {
            dialog.blocking_pick_folder()
        } else {
            dialog.blocking_pick_file()
        };
        chosen
            .map(|item| {
                item.into_path()
                    .map_err(|e| AppError::InvalidLocation(e.to_string()))
                    .and_then(|path| local::uri(&path))
            })
            .transpose()
    })
    .await
}

#[cfg(test)]
mod tests {
    use super::*;
    use truongfiles_search::Record;

    #[test]
    fn stale_controls_cannot_pause_or_remove_a_replacement_index() {
        let dir = tempfile::tempdir().unwrap();
        let index = Index::new(dir.path().to_owned());
        let uri = local::uri(dir.path()).unwrap();
        let id = cache::save(dir.path(), &uri, "test", &[], false).unwrap();
        let old = Source::new(id, uri.clone(), "old".into(), vec![], false).identity();
        let current = Root::new(Source::new(id, uri, "new".into(), vec![], false));
        index.roots.lock().insert(id, current.clone());
        let status = current.info.lock().next_status();
        assert_eq!(status.revision, 1);
        assert!(current.pause(old.generation).is_none());
        assert!(index.remove_roots(&[old]).is_err());
        assert!(!current.cancel.is_cancelled());
        assert_eq!(cache::load(dir.path()).unwrap().len(), 1);
        let paused = current.pause(status.generation).unwrap();
        assert!(paused.revision > status.revision);
        current.info.lock().scanning = true;
        assert!(!current.status().scanning);
        index.remove_roots(&[status.identity()]).unwrap();
        assert!(cache::load(dir.path()).unwrap().is_empty());
        assert!(index.roots.lock().is_empty());
    }
    #[test]
    fn cached_roots_load_while_the_scanner_is_busy_and_skip_cancelled_folders() {
        let cache_dir = tempfile::tempdir().unwrap();
        let index = Index::new(cache_dir.path().to_owned());
        let mut roots = Vec::new();
        for n in 0..4 {
            let dir = cache_dir.path().join(format!("folder-{n}"));
            std::fs::create_dir(&dir).unwrap();
            let uri = local::uri(&dir).unwrap();
            let id = cache::save(cache_dir.path(), &uri, "test", &[], false).unwrap();
            let info = Source::new(id, uri, "test".into(), vec![], false);
            let row = Record::new(
                dir.join(format!("asset-{n}.jpg")).to_str().unwrap().into(),
                Some(n),
                None,
            );
            cache::publish(&index.cache, &info, &[row], None, &CancellationToken::new()).unwrap();
            roots.push(Root::new(info));
        }
        let _busy = index.gate.try_acquire().unwrap();
        let paused = roots[2].clone();
        let mut names = Vec::new();
        index.load_snapshots(roots, |root, result| {
            result.unwrap();
            assert_eq!(root.info.lock().count, 1);
            names.push(root.rows.read()[0].name().to_owned());
            paused.cancel.cancel();
        });
        assert_eq!(names, ["asset-0.jpg", "asset-1.jpg", "asset-3.jpg"]);
        assert!(paused.rows.read().is_empty());
        assert!(cache::entries(cache_dir.path(), paused.info.lock().id, &paused.cancel).is_err());
    }
}
