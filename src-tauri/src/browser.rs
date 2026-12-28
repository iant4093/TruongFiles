mod page;
use crate::{
    error::{blocking, AppError, ResultOf},
    vfs::{
        local::{self, Listing},
        FileEntry, VfsUri,
    },
};
use notify::{EventKind, RecommendedWatcher, RecursiveMode, Watcher};
use page::DirectoryPage;
use parking_lot::Mutex;
use serde::Serialize;
use std::{collections::HashMap, path::Path, sync::Arc, time::Duration};
use tauri::{ipc::Channel, Emitter, Manager, WebviewWindow};
use tokio_util::sync::CancellationToken;

type Key = (String, String);
struct Live {
    request: u64,
    cancel: CancellationToken,
    watcher: Option<RecommendedWatcher>,
}

impl Drop for Live {
    fn drop(&mut self) {
        self.cancel.cancel();
        // A native watcher may wait on an OS thread on shutdown.
        if let Some(watcher) = self.watcher.take() {
            tauri::async_runtime::spawn_blocking(move || drop(watcher));
        }
    }
}

#[derive(Default, Clone)]
pub struct Listings(Arc<Mutex<HashMap<Key, Live>>>);
impl Listings {
    pub fn close_window(&self, window: &str) {
        self.0.lock().retain(|(label, _), _| label != window);
    }
    fn begin(&self, key: Key, request: u64) -> ResultOf<CancellationToken> {
        let mut all = self.0.lock();
        if all.get(&key).is_some_and(|live| live.request >= request) {
            return Err(AppError::Cancelled("Superseded folder request.".into()));
        }
        let cancel = CancellationToken::new();
        all.insert(
            key,
            Live {
                request,
                cancel: cancel.clone(),
                watcher: None,
            },
        );
        Ok(cancel)
    }
    // One preparatory name check per window. Separate from the left and
    // right listing lifetimes so navigation cannot cancel an accepted paste.
    pub(crate) fn begin_paste(&self, window: &str, request: u64) -> ResultOf<CancellationToken> {
        self.begin((window.to_owned(), "paste".into()), request)
    }

    pub(crate) fn cancel_paste(&self, window: &str, request: u64) {
        self.remove(&(window.to_owned(), "paste".into()), request);
    }

    fn remove(&self, key: &Key, request: u64) {
        let mut all = self.0.lock();
        if !matches!(key.1.as_str(), "left" | "right" | "paste") {
            return;
        }
        // Keep one watermark per pane. An asynchronous listing may arrive
        // after navigation already sent its synchronous unsubscribe.
        if all.get(key).is_none_or(|live| live.request <= request) {
            let cancel = CancellationToken::new();
            cancel.cancel();
            all.insert(
                key.clone(),
                Live {
                    request,
                    cancel,
                    watcher: None,
                },
            );
        }
    }
}

fn watch(
    path: &Path,
    window: &WebviewWindow,
    request: u64,
    cancel: CancellationToken,
) -> Option<RecommendedWatcher> {
    if path.to_string_lossy().starts_with(r"\\") {
        return None;
    }
    let (tx, mut rx) = tokio::sync::mpsc::channel(1);
    let mut watcher = notify::recommended_watcher(move |event: notify::Result<notify::Event>| {
        if !matches!(
            event,
            Ok(notify::Event {
                kind: EventKind::Access(_),
                ..
            })
        ) {
            let _ = tx.try_send(());
        }
    })
    .ok()?;
    watcher.watch(path, RecursiveMode::NonRecursive).ok()?;
    let w = window.clone();
    tauri::async_runtime::spawn(async move {
        while rx.recv().await.is_some() {
            tokio::time::sleep(Duration::from_millis(150)).await;
            let _ = rx.try_recv();
            if cancel.is_cancelled() || w.emit_to(w.label(), "vfs:dir_changed", request).is_err() {
                break;
            }
        }
    });
    Some(watcher)
}

#[tauri::command]
pub async fn vfs_list_dir(
    window: WebviewWindow,
    side: String,
    uri: VfsUri,
    request: u64,
    on_batch: Channel<DirectoryPage>,
    password: Option<String>,
) -> ResultOf<Listing> {
    if !matches!(side.as_str(), "left" | "right") {
        return Err(AppError::InvalidSession("Unknown pane.".into()));
    }
    let key = (window.label().to_owned(), side);
    let all = window.state::<Listings>().inner().clone();
    let cancel = all.begin(key.clone(), request)?;
    let listings = all.clone();
    let target = key.clone();
    let result = blocking(move || {
        if matches!(uri, VfsUri::Cloud { .. }) {
            let provider = crate::vfs::rclone::RcloneProvider(
                window.state::<crate::cloud::Cloud>().inner().clone(),
            );
            return provider.list(&uri, false, &cancel, |batch| {
                on_batch.send(batch.into())?;
                Ok(())
            });
        }
        if matches!(uri, VfsUri::Archive { .. }) {
            return crate::vfs::archive::listing(
                &window.state::<crate::tools::Tools>(),
                &uri,
                password.as_deref(),
                &cancel,
                |batch| {
                    on_batch.send(batch.into())?;
                    Ok(())
                },
            );
        }
        let path = local::native(&uri)?;
        let watcher = watch(&path, &window, request, cancel.clone());
        let watching = watcher.is_some();
        if let Some(live) = listings
            .0
            .lock()
            .get_mut(&target)
            .filter(|l| l.request == request && !l.cancel.is_cancelled())
        {
            live.watcher = watcher;
        }
        let mut info = local::list(&path, &cancel, |batch| {
            on_batch.send(batch.into())?;
            Ok(())
        })?;
        info.watching = watching;
        Ok(info)
    })
    .await;
    if result.is_err() {
        all.remove(&key, request);
    }
    result
}

#[tauri::command]
pub fn vfs_unwatch(window: WebviewWindow, side: String, request: u64) {
    window
        .state::<Listings>()
        .remove(&(window.label().into(), side), request);
}

#[tauri::command]
pub async fn vfs_stat(
    uri: VfsUri,
    tools: tauri::State<'_, crate::tools::Tools>,
    cloud: tauri::State<'_, crate::cloud::Cloud>,
    password: Option<String>,
) -> ResultOf<FileEntry> {
    if matches!(uri, VfsUri::Cloud { .. }) {
        use crate::vfs::FileProvider;
        return crate::vfs::rclone::RcloneProvider(cloud.inner().clone())
            .stat(&uri)
            .await;
    }
    if matches!(uri, VfsUri::Archive { .. }) {
        use crate::vfs::FileProvider;
        return crate::vfs::ArchiveProvider {
            tools: tools.inner().clone(),
            password,
        }
        .stat(&uri)
        .await;
    }
    blocking(move || local::stat(&local::native(&uri)?)).await
}

#[derive(Serialize, Debug)]
pub struct Volume {
    pub uri: VfsUri,
    pub name: String,
    pub total: u64,
    pub free: u64,
    pub removable: bool,
}

#[tauri::command]
pub async fn system_volumes() -> ResultOf<Vec<Volume>> {
    blocking(|| {
        let disks = sysinfo::Disks::new_with_refreshed_list();
        let mut drives = vec![];
        for drive in disks.list() {
            let path = drive.mount_point();
            #[cfg(target_os = "macos")]
            if path != Path::new("/") && !path.starts_with("/Volumes") {
                continue;
            }
            if let Ok(uri) = local::uri(path) {
                let label = drive.name().to_string_lossy();
                let name = if label.is_empty() {
                    path.display().to_string()
                } else if cfg!(windows) {
                    format!(
                        "{} ({})",
                        label,
                        path.to_string_lossy().trim_end_matches('\\')
                    )
                } else {
                    label.into_owned()
                };
                drives.push(Volume {
                    uri,
                    name,
                    free: drive.available_space(),
                    total: drive.total_space(),
                    removable: drive.is_removable(),
                });
            }
        }
        drives.sort_by_key(|d| local::native(&d.uri).ok());
        Ok(drives)
    })
    .await
}

fn confirm_required(path: &Path) -> bool {
    let ext = path
        .extension()
        .unwrap_or_default()
        .to_string_lossy()
        .to_ascii_lowercase();
    matches!(
        ext.as_str(),
        "exe"
            | "bat"
            | "cmd"
            | "com"
            | "msi"
            | "msp"
            | "msix"
            | "appx"
            | "hta"
            | "pif"
            | "scr"
            | "reg"
            | "lnk"
            | "url"
            | "website"
            | "scf"
            | "vbs"
            | "vbe"
            | "js"
            | "jse"
            | "wsf"
            | "wsh"
            | "ps1"
            | "psm1"
            | "jar"
            | "py"
            | "command"
            | "sh"
            | "app"
            | "pkg"
            | "dmg"
            | "workflow"
            | "desktop"
            | "webloc"
            | "cpl"
            | "msc"
    )
}

#[tauri::command]
pub async fn system_open(uri: VfsUri, confirmed: bool) -> ResultOf<()> {
    blocking(move || {
        let path = local::native(&uri)?;
        let file = local::stat(&path)?;
        if (confirm_required(&path) || file.is_symlink) && !confirmed {
            return Err(AppError::PermissionDenied(
                "Opening this file may run a program. Only continue if you trust its source."
                    .into(),
            ));
        }
        open::that_detached(path)?;
        Ok(())
    })
    .await
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn late_unsubscribe_does_not_cancel_a_new_pane() {
        let all = Listings::default();
        let cancel = CancellationToken::new();
        let key = ("main".into(), "left".into());
        all.0.lock().insert(
            key.clone(),
            Live {
                request: 5,
                cancel: cancel.clone(),
                watcher: None,
            },
        );
        all.remove(&key, 4);
        assert!(!cancel.is_cancelled());
        all.close_window("main");
        assert!(cancel.is_cancelled());
    }
    #[test]
    fn late_start_cannot_replace_an_active_or_closed_pane() {
        let all = Listings::default();
        let key = ("main".to_owned(), "left".to_owned());
        all.remove(&key, 7);
        assert!(all.begin(key.clone(), 7).is_err());
        let token = all.begin(key.clone(), 9).unwrap();
        assert!(all.begin(key.clone(), 8).is_err());
        assert!(!token.is_cancelled());
        all.remove(&key, 9);
        assert!(token.is_cancelled());
    }

    #[test]
    fn paste_cancellation_survives_early_cancel_and_ignores_late_cancellation() {
        let all = Listings::default();
        all.cancel_paste("main", 8);
        assert!(all.begin_paste("main", 8).is_err());
        let current = all.begin_paste("main", 9).unwrap();
        let other = all.begin_paste("second", 9).unwrap();
        let pane = all.begin(("main".into(), "left".into()), 9).unwrap();
        all.cancel_paste("main", 8);
        assert!(!current.is_cancelled());
        all.cancel_paste("main", 9);
        assert!(current.is_cancelled());
        assert!(!pane.is_cancelled());
        assert!(!other.is_cancelled());
        all.close_window("second");
        assert!(other.is_cancelled());
    }

    #[test]
    fn program_launch_is_deliberate() {
        assert!(confirm_required(Path::new("File.JPG.EXE")));
        assert!(confirm_required(Path::new("File.lnk")));
        assert!(!confirm_required(Path::new("Photo.jpg")));
    }
}
