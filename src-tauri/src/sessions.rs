//! Compact, per-window snapshots. A bounded mailbox coalesces rapid updates,
//! keeping SQLite off both the UI thread and the IPC command path.
use crate::db::{Database, Layouts};
use crate::error::AppError;
use crate::snapshot::Writer;
use parking_lot::Mutex;
use std::sync::Arc;

const MAX_WINDOWS: usize = 16;
const MAX_LAYOUT_BYTES: usize = 256 * 1024;
const DEFAULT_LAYOUT: &str = "{}";

pub fn label(slot: usize) -> String {
    if slot == 0 {
        "main".into()
    } else {
        format!("workspace-{slot}")
    }
}

pub fn slot(label: &str) -> Option<usize> {
    match label {
        "main" => Some(0),
        _ => label
            .strip_prefix("workspace-")?
            .parse::<usize>()
            .ok()
            .filter(|n| (1..MAX_WINDOWS).contains(n)),
    }
}

pub struct Sessions {
    layouts: Arc<Mutex<Layouts>>,
    writer: Writer,
}

impl Sessions {
    /// Open on a worker before creating the first window. A failed migration
    /// must never replace existing data with an empty session.
    pub fn start(mut db: Database) -> Result<Self, AppError> {
        let mut initial = db.load_layouts()?;
        initial.retain(|slot, data| *slot < MAX_WINDOWS && data.len() <= MAX_LAYOUT_BYTES);
        if initial.is_empty() {
            initial.insert(0, DEFAULT_LAYOUT.into());
        }
        let layouts = Arc::new(Mutex::new(initial));
        let shared = layouts.clone();
        let writer = Writer::start("workspace-writer", true, move || {
            let snapshot = shared.lock().clone();
            db.save_layouts(&snapshot).map_err(|e| e.to_string())
        })
        .map_err(|e| AppError::Worker(e.to_string()))?;
        Ok(Self { layouts, writer })
    }

    pub fn slots(&self) -> Vec<usize> {
        self.layouts.lock().keys().copied().collect()
    }

    pub fn reserve(&self) -> Result<usize, AppError> {
        let mut active = self.layouts.lock();
        let index = (0..MAX_WINDOWS)
            .find(|i| !active.contains_key(i))
            .ok_or_else(|| {
                AppError::Busy(format!(
                    "Close a window before opening more than {MAX_WINDOWS}."
                ))
            })?;
        active.insert(index, DEFAULT_LAYOUT.into());
        drop(active);
        self.schedule()?;
        Ok(index)
    }

    pub fn read(&self, index: usize) -> Result<String, AppError> {
        self.layouts.lock().get(&index).cloned().ok_or_else(closed)
    }

    pub fn update(&self, index: usize, json: String) -> Result<(), AppError> {
        if json.len() > MAX_LAYOUT_BYTES {
            return Err(AppError::InvalidSession(
                "This window has too many tabs to restore.".into(),
            ));
        }
        if !serde_json::from_str::<serde_json::Value>(&json).is_ok_and(|v| v.is_object()) {
            return Err(AppError::InvalidSession("Invalid window layout.".into()));
        }
        {
            let mut active = self.layouts.lock();
            *active.get_mut(&index).ok_or_else(closed)? = json;
        }
        self.schedule()
    }

    /// Forget an individually closed window. The last window is always retained
    /// for the next launch, as are all windows when quitting the entire app.
    pub fn close_if_multiple(&self, index: usize) -> bool {
        let mut active = self.layouts.lock();
        if active.len() <= 1 || active.remove(&index).is_none() {
            return false;
        }
        drop(active);
        if let Err(e) = self.schedule() {
            tracing::error!("{e}");
        }
        true
    }

    fn schedule(&self) -> Result<(), AppError> {
        self.writer.schedule().map_err(AppError::Database)
    }

    pub fn finish(&self) {
        self.writer.finish();
    }
}

fn closed() -> AppError {
    AppError::InvalidSession("This window is no longer open.".into())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn session_lifecycle_and_close_order_survive_a_restart() {
        let dir = tempfile::tempdir().unwrap();
        let start = || Sessions::start(Database::open(dir.path()).unwrap()).unwrap();
        let s = start();
        let other = s.reserve().unwrap();
        assert_eq!(s.slots(), vec![0, 1]);
        for i in 0..100 {
            s.update(other, format!(r#"{{"n":{i}}}"#)).unwrap();
        }
        s.finish();
        let s = start();
        assert_eq!(s.read(0).unwrap(), DEFAULT_LAYOUT);
        assert_eq!(s.read(1).unwrap(), r#"{"n":99}"#);
        assert!(s.close_if_multiple(0));
        assert!(s.update(0, "{}".into()).is_err());
        assert!(!s.close_if_multiple(1));
        s.finish();
        let s = start();
        assert_eq!(s.slots(), vec![1]);
        assert_eq!(s.reserve().unwrap(), 0);
        s.finish();
    }

    #[test]
    fn rejects_bad_labels_and_enforces_bounds() {
        assert_eq!(slot("tray-popover"), None);
        assert_eq!(slot("workspace-0"), None);
        assert_eq!(slot("workspace-99999"), None);
        let dir = tempfile::tempdir().unwrap();
        let s = Sessions::start(Database::open(dir.path()).unwrap()).unwrap();
        for i in 1..MAX_WINDOWS {
            assert_eq!(s.reserve().unwrap(), i);
            assert_eq!(slot(&label(i)), Some(i));
        }
        assert!(s.reserve().is_err());
        assert!(s.update(0, "bad".into()).is_err());
        assert!(s.update(1, "x".repeat(MAX_LAYOUT_BYTES + 1)).is_err());
        s.finish();
    }
}
