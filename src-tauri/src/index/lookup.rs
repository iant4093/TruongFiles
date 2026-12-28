//! An unindexed folder belongs to one search dialog. Keystrokes replace
//! ranking work while sharing the same in-flight scan. No rows go to disk.
use super::{cloud_sync, scan};
use crate::{
    error::{blocking, AppError, ResultOf},
    tools::Tools,
    vfs::{archive, local, rclone::RcloneProvider, VfsUri},
};
use parking_lot::Mutex;
use std::{collections::HashMap, sync::Arc};
use tokio::sync::OnceCell;
use tokio_util::sync::CancellationToken;
use truongfiles_search::{Arena, Record};

#[derive(Clone)]
pub(super) struct Lookup {
    id: u64,
    request: u64,
    scope: Option<VfsUri>,
    stop: CancellationToken,
    rows: Arc<OnceCell<Arc<Arena>>>,
    pub cancel: CancellationToken,
}

#[derive(Default)]
struct State {
    active: HashMap<String, Lookup>,
    // Keep only the most recent closed ID per open window. A cancellation can
    // reach the native event loop before an earlier asynchronous query starts.
    closed: HashMap<String, u64>,
}
#[derive(Default)]
pub(crate) struct Searches(Mutex<State>);

impl Searches {
    pub(super) fn begin(
        &self,
        window: &str,
        id: u64,
        request: u64,
        scope: Option<VfsUri>,
    ) -> ResultOf<Lookup> {
        let mut state = self.0.lock();
        if id != 0 && state.closed.get(window).is_some_and(|last| id <= *last) {
            return Err(AppError::Cancelled("Search closed.".into()));
        }
        if let Some(old) = state.active.get_mut(window) {
            if id != 0 && (old.id > id || old.id == id && old.request > request) {
                return Err(AppError::Cancelled("Search superseded.".into()));
            }
            if old.id == id && id != 0 && old.scope == scope {
                old.cancel.cancel();
                old.request = request;
                old.cancel = old.stop.child_token();
                return Ok(old.clone());
            }
        }
        let stop = CancellationToken::new();
        let lookup = Lookup {
            id,
            request,
            scope,
            cancel: stop.child_token(),
            stop,
            rows: Default::default(),
        };
        let previous = state.active.insert(window.to_owned(), lookup.clone());
        drop(state);
        if let Some(old) = previous {
            old.retire();
        }
        Ok(lookup)
    }

    pub fn close(&self, window: &str, id: Option<u64>) {
        let mut state = self.0.lock();
        if let Some(n) = id {
            let last = state.closed.entry(window.to_owned()).or_default();
            *last = (*last).max(n);
            if state.active.get(window).is_some_and(|item| item.id > n) {
                return;
            }
        } else {
            state.closed.remove(window);
        }
        let old = state.active.remove(window);
        drop(state);
        if let Some(old) = old {
            old.retire();
        }
    }
    pub fn disconnect(&self, account: &str) {
        let affected = self
            .0
            .lock()
            .active
            .iter()
            .filter_map(|(window, item)| {
                matches!(&item.scope,Some(VfsUri::Cloud{remote,..}) if remote==account)
                    .then_some((window.clone(), item.id))
            })
            .collect::<Vec<_>>();
        for (window, id) in affected {
            self.close(&window, Some(id));
        }
    }
    pub fn stop(&self) {
        let old = std::mem::take(&mut *self.0.lock());
        for (_, entry) in old.active {
            entry.retire();
        }
    }
}

impl Lookup {
    fn retire(self) {
        self.stop.cancel();
        // Dropping a large list of paths can take longer than one frame.
        if self.rows.get().is_some_and(|rows| rows.len() > 8192) {
            tauri::async_runtime::spawn_blocking(move || drop(self));
        }
    }
    pub async fn files(
        &self,
        uri: VfsUri,
        provider: RcloneProvider,
        tools: Tools,
        password: Option<String>,
        progress: Option<tauri::ipc::Channel<usize>>,
    ) -> ResultOf<Arc<Arena>> {
        let stop = self.stop.clone();
        scan::check(&self.cancel)?;
        let result = self
            .rows
            .get_or_try_init(|| async move {
                scan::check(&stop)?;
                let mut last = std::time::Instant::now();
                let report = move |count| {
                    if let Some(channel) = &progress {
                        if last.elapsed() >= std::time::Duration::from_millis(200) {
                            let _ = channel.send(count);
                            last = std::time::Instant::now();
                        }
                    }
                };
                #[cfg(windows)]
                if matches!(&uri, VfsUri::Wsl { .. }) {
                    let rows = super::wsl::collect(&uri, &stop, report).await?;
                    return blocking(move || pack(rows, &stop)).await;
                }
                blocking(move || {
                    let rows = match &uri {
                        VfsUri::Cloud { .. } => {
                            cloud_sync::collect(&provider, &uri, &[], &stop, report)?
                        }
                        VfsUri::Local { .. } => scan::collect(
                            &local::native(&uri)?,
                            Arc::new(scan::rules(&[])?),
                            &stop,
                            report,
                        )?,
                        VfsUri::Archive { .. } => {
                            archive::search_rows(&tools, &uri, password.as_deref(), &stop)?
                        }
                        VfsUri::Wsl { .. } => {
                            return Err(AppError::Unsupported(
                                "WSL search requires Windows.".into(),
                            ))
                        }
                    };
                    pack(rows, &stop)
                })
                .await
            })
            .await?;
        scan::check(&self.cancel)?;
        Ok(result.clone())
    }
}

fn pack(rows: Vec<Record>, stop: &CancellationToken) -> ResultOf<Arc<Arena>> {
    scan::check(stop)?;
    let arena = Arc::new(Arena::from(rows));
    scan::check(stop)?;
    Ok(arena)
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::cloud::Cloud;

    #[tokio::test]
    async fn folder_search_reuses_metadata_and_refresh_and_close_invalidate_it() {
        let dir = tempfile::tempdir().unwrap();
        let folder = local::uri(dir.path()).unwrap();
        std::fs::write(dir.path().join("a.txt"), "a").unwrap();
        let searches = Searches::default();
        let load = |lookup: Lookup| {
            let scope = folder.clone();
            let provider = RcloneProvider(Cloud::fixture(dir.path()));
            async move {
                lookup
                    .files(scope, provider, Tools::fixtures(), None, None)
                    .await
                    .unwrap()
            }
        };
        let start = |id| searches.begin("main", id, 0, Some(folder.clone())).unwrap();
        let first = start(1);
        let a = load(first.clone()).await;
        assert_eq!(a.len(), 1);
        std::fs::write(dir.path().join("b.txt"), "b").unwrap();
        let next = start(1);
        assert!(first.cancel.is_cancelled() && !first.stop.is_cancelled());
        assert!(Arc::ptr_eq(&a, &load(next.clone()).await));
        let refresh = start(2);
        assert!(next.stop.is_cancelled());
        assert_eq!(load(refresh.clone()).await.len(), 2);
        searches.close("main", Some(1));
        assert!(!refresh.cancel.is_cancelled());
        assert!(searches.begin("main", 1, 0, Some(folder.clone())).is_err());
        searches.close("main", Some(2));
        assert!(refresh.stop.is_cancelled() && refresh.cancel.is_cancelled());
        assert!(searches.0.lock().active.is_empty());
        assert!(searches.begin("main", 2, 9, Some(folder)).is_err());
    }
    #[test]
    fn delayed_queries_never_revive_a_closed_scan_or_cancel_a_newer_ranking() {
        let searches = Searches::default();
        searches.close("main", Some(7));
        assert!(searches.begin("main", 7, 1, None).is_err());
        let latest = searches.begin("main", 8, 3, None).unwrap();
        assert!(searches.begin("main", 8, 2, None).is_err());
        assert!(!latest.cancel.is_cancelled());
        searches.close("main", Some(7));
        assert!(!latest.cancel.is_cancelled());
        searches.close("main", None);
        assert!(latest.cancel.is_cancelled());
        assert!(searches.0.lock().closed.is_empty());
        assert!(searches.begin("main", 1, 1, None).is_ok());
    }
    #[test]
    fn different_windows_and_accounts_have_independent_scans() {
        let searches = Searches::default();
        let start = |id, name: &str| {
            searches
                .begin(
                    id,
                    1,
                    0,
                    Some(VfsUri::Cloud {
                        remote: name.into(),
                        path: String::new(),
                    }),
                )
                .unwrap()
        };
        let one = start("main", "Drive");
        let two = start("workspace-1", "Dropbox");
        searches.disconnect("Drive");
        assert!(one.cancel.is_cancelled() && !two.cancel.is_cancelled());
        searches.stop();
        assert!(two.stop.is_cancelled());
    }
}
