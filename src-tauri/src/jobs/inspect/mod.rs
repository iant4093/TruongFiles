//! Read-only reviews precede every folder operation. The client submits row
//! numbers against a window-owned plan, never a new list of paths to delete.
mod apply;
mod scan;
use crate::{
    commands::AppState,
    error::{blocking, AppError, ResultOf},
    jobs::Progress,
    vfs::{local, ops, VfsUri},
};
use parking_lot::Mutex;
use serde::{Deserialize, Serialize};
use std::{
    collections::{HashMap, HashSet},
    path::{Path, PathBuf},
    sync::Arc,
};
use tauri::{ipc::Channel, Manager, WebviewWindow};
use tokio_util::sync::CancellationToken;

const MAX_RESULTS: usize = 50_000;
const MAX_ENTRIES: usize = 500_000;
fn too_many() -> AppError {
    AppError::LargeFile("Too many items for one review. Select a smaller folder.".into())
}
fn changed() -> AppError {
    AppError::Conflict(
        "The folders have changed since this review. Scan again before continuing.".into(),
    )
}
fn cancelled() -> AppError {
    AppError::Cancelled("Scan cancelled.".into())
}
fn invalid() -> AppError {
    AppError::InvalidLocation("Choose a valid selection from the current review.".into())
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Options {
    source: VfsUri,
    destination: Option<VfsUri>,
    include_hidden: bool,
    verify: bool,
}
#[derive(Clone, Copy, PartialEq, Eq, Serialize, Debug)]
#[serde(rename_all = "snake_case")]
enum Status {
    Missing,
    Extra,
    Different,
    Blocked,
    Duplicate,
}
#[derive(Clone)]
struct Entry {
    path: PathBuf,
    stamp: ops::Stamp,
    digest: Option<String>,
    size: u64,
    modified: Option<i64>,
    dir: bool,
}
struct Item {
    status: Status,
    relative: String,
    left: Option<Entry>,
    right: Option<Entry>,
    group: Option<u32>,
}
// Keep the original directory open for the lifetime of the review. A new
// directory mounted at the same path must never inherit pending changes.
struct Root {
    path: PathBuf,
    identity: same_file::Handle,
}

impl Root {
    fn open(path: PathBuf) -> ResultOf<Self> {
        let identity = same_file::Handle::from_path(&path)?;
        Ok(Self { path, identity })
    }
    fn current(&self) -> ResultOf<&Path> {
        if !ops::regular(&self.path)?.is_dir()
            || self.identity != same_file::Handle::from_path(&self.path)?
        {
            return Err(changed());
        }
        Ok(&self.path)
    }
}

struct Plan {
    source: Root,
    destination: Option<Root>,
    items: Vec<Item>,
    skipped: u64,
    same: u64,
}
#[derive(Serialize)]
struct Side {
    uri: VfsUri,
    size: u64,
    modified: Option<i64>,
    dir: bool,
}
#[derive(Serialize)]
struct Row {
    status: Status,
    relative: String,
    left: Option<Side>,
    right: Option<Side>,
    group: Option<u32>,
}
#[derive(Serialize)]
pub struct Report {
    token: String,
    rows: Vec<Row>,
    skipped: u64,
    same: u64,
}
impl Plan {
    fn report(&self, token: String) -> ResultOf<Report> {
        let wire = |entry: &Entry| -> ResultOf<Side> {
            Ok(Side {
                uri: local::uri(&entry.path)?,
                size: entry.size,
                modified: entry.modified,
                dir: entry.dir,
            })
        };
        let rows = self
            .items
            .iter()
            .map(|item| {
                Ok(Row {
                    status: item.status,
                    relative: item.relative.clone(),
                    group: item.group,
                    left: item.left.as_ref().map(wire).transpose()?,
                    right: item.right.as_ref().map(wire).transpose()?,
                })
            })
            .collect::<ResultOf<_>>()?;
        Ok(Report {
            token,
            rows,
            skipped: self.skipped,
            same: self.same,
        })
    }
    fn validate(&self, selected: &[usize], confirm: bool, duplicates: bool) -> ResultOf<()> {
        if duplicates != self.destination.is_none()
            || selected.is_empty()
            || selected.len() > self.items.len()
        {
            return Err(invalid());
        }
        let mut unique = HashSet::new();
        for id in selected {
            let item = self.items.get(*id).ok_or_else(invalid)?;
            if !unique.insert(*id)
                || !match item.status {
                    Status::Missing => !duplicates,
                    Status::Different => !duplicates && confirm,
                    Status::Duplicate => duplicates && confirm,
                    _ => false,
                }
            {
                return Err(invalid());
            }
        }
        if duplicates {
            let retained: HashSet<_> = self
                .items
                .iter()
                .enumerate()
                .filter_map(|(i, item)| {
                    if unique.contains(&i) {
                        None
                    } else {
                        item.group
                    }
                })
                .collect();
            if selected
                .iter()
                .any(|&i| self.items[i].group.is_none_or(|g| !retained.contains(&g)))
            {
                return Err(AppError::Conflict(
                    "Keep at least one copy of each file.".into(),
                ));
            }
        }
        Ok(())
    }
}

struct Active {
    request: u64,
    cancel: CancellationToken,
    token: String,
    plan: Option<Arc<Plan>>,
}
#[derive(Clone, Default)]
pub(crate) struct Reviews(Arc<Mutex<HashMap<String, Active>>>);
impl Reviews {
    pub(crate) fn stop(&self, label: &str, request: Option<u64>) {
        let old = {
            let mut map = self.0.lock();
            if map
                .get(label)
                .is_none_or(|a| request.is_some_and(|id| a.request != id))
            {
                return;
            }
            map.remove(label)
        };
        if let Some(active) = old {
            active.cancel.cancel();
            if active.plan.is_some() {
                tauri::async_runtime::spawn_blocking(move || drop(active));
            }
        }
    }
    fn begin(&self, label: &str, request: u64) -> ResultOf<(CancellationToken, String)> {
        let mut map = self.0.lock();
        if map.get(label).is_some_and(|a| a.request >= request) {
            return Err(cancelled());
        }
        let token = uuid::Uuid::new_v4().to_string();
        let cancel = CancellationToken::new();
        if let Some(old) = map.insert(
            label.into(),
            Active {
                request,
                cancel: cancel.clone(),
                token: token.clone(),
                plan: None,
            },
        ) {
            old.cancel.cancel();
        }
        Ok((cancel, token))
    }
    fn plan(&self, label: &str, token: &str) -> ResultOf<Arc<Plan>> {
        self.0
            .lock()
            .get(label)
            .filter(|s| s.token == token)
            .and_then(|s| s.plan.clone())
            .ok_or_else(invalid)
    }
}
#[tauri::command]
pub async fn review_folders(
    window: WebviewWindow,
    request: u64,
    options: Options,
    on_progress: Channel<scan::Progress>,
) -> ResultOf<Report> {
    let reviews = window.state::<Reviews>().inner().clone();
    let label = window.label().to_owned();
    let (cancel, token) = reviews.begin(&label, request)?;
    let result = blocking(move || {
        let plan = Arc::new(scan::review(options, &cancel, Some(&on_progress))?);
        let report = plan.report(token.clone())?;
        let mut map = reviews.0.lock();
        let active = map
            .get_mut(&label)
            .filter(|a| a.token == token)
            .ok_or_else(cancelled)?;
        active.plan = Some(plan);
        Ok(report)
    })
    .await;
    if result.is_err() {
        window
            .state::<Reviews>()
            .stop(window.label(), Some(request));
    }
    result
}
#[tauri::command]
pub fn review_cancel(window: WebviewWindow, request: u64) {
    window
        .state::<Reviews>()
        .stop(window.label(), Some(request))
}

#[derive(Deserialize)]
#[serde(tag = "action", rename_all = "snake_case", deny_unknown_fields)]
pub enum Selection {
    Copy {
        token: String,
        selected: Vec<usize>,
        overwrite: bool,
    },
    TrashDuplicates {
        token: String,
        selected: Vec<usize>,
        confirmed: bool,
    },
}
#[tauri::command]
pub async fn job_sync(
    window: WebviewWindow,
    selection: Selection,
    on_progress: Channel<Progress>,
) -> ResultOf<u64> {
    let (token, mut selected, confirm, duplicates) = match selection {
        Selection::Copy {
            token,
            selected,
            overwrite,
        } => (token, selected, overwrite, false),
        Selection::TrashDuplicates {
            token,
            selected,
            confirmed,
        } => (token, selected, confirmed, true),
    };
    let plan = window.state::<Reviews>().plan(window.label(), &token)?;
    plan.validate(&selected, confirm, duplicates)?;
    selected.sort_unstable();
    let label = if duplicates {
        super::Description::new(
            super::description::count_label("Trash duplicates", selected.len()),
            None,
        )
        .with_source(Some(local::uri(&plan.source.path)?))
    } else {
        let folder = plan
            .destination
            .as_ref()
            .map(|root| local::uri(&root.path))
            .transpose()?;
        super::Description::new(
            super::description::count_label("Sync folders", selected.len()),
            folder,
        )
    };
    let state = window.state::<AppState>();
    state.jobs.start(
        window.app_handle().clone(),
        label,
        true,
        on_progress,
        move |mut job| {
            blocking(move || {
                if duplicates {
                    apply::duplicates(&plan, &selected, &mut job, |path| {
                        ops::delete(path, crate::vfs::DeleteMode::Trash)
                    })
                } else {
                    apply::synchronize(&plan, &selected, &mut job)
                }
            })
        },
    )
}
#[cfg(test)]
mod tests;
