//! Application-wide state and window-scoped commands.

use std::path::PathBuf;
use std::sync::atomic::{AtomicBool, AtomicUsize, Ordering};
use std::sync::Arc;

use tauri::{AppHandle, Manager, State, WebviewWindow};

use crate::updater::{self, UpdateLockGuard, UpdaterAppState};
use crate::{
    error::AppError,
    jobs::Queue,
    platform::Places,
    sessions::{self, Sessions},
};

/// Covers short writes and session startup that do not go through the transfer queue.
pub(crate) struct Activity(Arc<AtomicUsize>);
impl Drop for Activity {
    fn drop(&mut self) {
        self.0.fetch_sub(1, Ordering::SeqCst);
    }
}

pub struct AppState {
    pub(crate) terminals: crate::terminal::Terminals,
    pub(crate) connections: crate::cloud::accounts::Connections,
    actions: Arc<AtomicUsize>,
    pub(crate) editors: crate::editor::Editors,
    pub(crate) data_dir: PathBuf,
    update_flag: Arc<AtomicBool>,
    quiesce_flag: Arc<AtomicBool>,
    shutting_down: AtomicBool,
    pub(crate) jobs: Arc<Queue>,
}

impl AppState {
    pub fn new(data_dir: PathBuf) -> Self {
        let quiesce_flag = Arc::new(AtomicBool::new(false));
        Self {
            data_dir,
            terminals: Default::default(),
            connections: Default::default(),
            actions: Default::default(),
            editors: crate::editor::Editors::default(),
            update_flag: Arc::new(AtomicBool::new(false)),
            jobs: Queue::new(3, quiesce_flag.clone()),
            quiesce_flag,
            shutting_down: AtomicBool::new(false),
        }
    }

    /// True while the app is downloading or installing its own update.
    pub fn self_updating(&self) -> bool {
        self.update_flag.load(Ordering::SeqCst)
    }

    pub(crate) fn begin_action(&self) -> Result<Activity, AppError> {
        self.actions.fetch_add(1, Ordering::SeqCst);
        let guard = Activity(self.actions.clone());
        if self.quiesce_flag.load(Ordering::SeqCst) || self.shutting_down.load(Ordering::SeqCst) {
            return Err(AppError::Busy(
                "TruongFiles is closing or installing an update.".into(),
            ));
        }
        Ok(guard)
    }

    pub fn busy_reason(&self) -> Option<String> {
        if self.editors.busy() {
            return Some("The editor has unsaved changes".into());
        }
        if self.connections.active(None) {
            return Some("Cloud account setup is in progress".into());
        }
        if self.terminals.active(None) {
            return Some("A terminal session is open".into());
        }
        if self.actions.load(Ordering::SeqCst) > 0 {
            return Some("A workspace operation is in progress".into());
        }
        match self.jobs.count() {
            0 => None,
            1 => Some("A background job is running".into()),
            count => Some(format!("{count} background jobs are running")),
        }
    }

    pub fn shutdown(&self) {
        self.begin_shutdown();
        self.cancel_all_and_wait(std::time::Duration::from_secs(3));
    }
}

impl UpdaterAppState for AppState {
    fn try_lock_update(&self) -> Option<UpdateLockGuard> {
        UpdateLockGuard::try_acquire(&self.update_flag)
    }
    fn pending_work(&self) -> Option<String> {
        self.busy_reason()
    }
    fn enter_update_quiesce(&self) -> UpdateLockGuard {
        UpdateLockGuard::set_scoped(&self.quiesce_flag)
    }
    fn begin_shutdown(&self) {
        self.shutting_down.store(true, Ordering::SeqCst);
        self.quiesce_flag.store(true, Ordering::Release);
    }
    fn cancel_all_and_wait(&self, timeout: std::time::Duration) {
        if !self.jobs.cancel_all_and_wait(timeout) {
            tracing::warn!("Timed out waiting for background work to stop");
        }
    }
    fn data_dir(&self) -> &std::path::Path {
        &self.data_dir
    }
}

/// Settings' Install button. The automatic updater calls `install_update` with `auto` true.
#[tauri::command]
pub async fn install_native_update(app: AppHandle) -> Result<(), String> {
    install_update(app, false).await
}

pub async fn install_update(app: AppHandle, auto: bool) -> Result<(), String> {
    let busy = app
        .try_state::<AppState>()
        .and_then(|state| state.busy_reason());
    if let Some(reason) = busy {
        return Err(if auto {
            format!("{}{reason}", crate::auto_update::BUSY_ERROR_PREFIX)
        } else {
            format!("{reason}. Finish your work and close any terminal tabs before installing.")
        });
    }
    updater::install_update::<AppState>(app, auto).await
}

/// The mini view's Open button.
#[tauri::command]
pub fn show_main_window(app: AppHandle) {
    crate::main_window::show(&app);
}

#[derive(serde::Serialize)]
pub struct Bootstrap {
    layout: String,
    places: Places,
    updates: bool,
}

fn window_slot(window: &WebviewWindow) -> Result<usize, AppError> {
    sessions::slot(window.label()).ok_or_else(|| AppError::Window("Unknown workspace".into()))
}

pub fn updates_configured(app: &AppHandle) -> bool {
    if cfg!(debug_assertions) {
        return false;
    }
    app.config()
        .plugins
        .0
        .get("updater")
        .and_then(|config| config.get("pubkey"))
        .and_then(|key| key.as_str())
        .is_some_and(|key| !key.trim().is_empty())
}

#[tauri::command]
pub fn workspace_bootstrap(
    window: WebviewWindow,
    sessions: State<'_, Sessions>,
    places: State<'_, Places>,
) -> Result<Bootstrap, AppError> {
    Ok(Bootstrap {
        layout: sessions.read(window_slot(&window)?)?,
        places: places.inner().clone(),
        updates: updates_configured(window.app_handle()),
    })
}

/// The native window supplies its own slot. A page cannot overwrite a sibling.
#[tauri::command]
pub fn save_workspace(
    window: WebviewWindow,
    sessions: State<'_, Sessions>,
    layout: String,
) -> Result<(), AppError> {
    sessions.update(window_slot(&window)?, layout)
}

#[tauri::command]
pub async fn new_window(app: AppHandle) -> Result<(), AppError> {
    // WebView2 creation cannot be nested in a synchronous IPC handler.
    tauri::async_runtime::spawn_blocking(move || crate::main_window::new_workspace(&app))
        .await
        .map_err(|e| AppError::Worker(e.to_string()))?
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn update_waits_for_work_started_during_download_and_prevents_new_writes_during_install() {
        let state = AppState::new(std::path::PathBuf::new());
        assert!(state.busy_reason().is_none());
        let _download = state.try_lock_update().unwrap();
        let first = state.begin_action().unwrap();
        let second = state.begin_action().unwrap();
        {
            let _install = state.enter_update_quiesce();
            assert!(state.pending_work().is_some());
            assert!(state.begin_action().is_err());
            drop(first);
            assert!(state.pending_work().is_some());
            drop(second);
            assert!(state.pending_work().is_none());
        }
        assert!(state.begin_action().is_ok());
        state.editors.set("main", true);
        assert!(state.pending_work().is_some());
        state.editors.set("main", false);
        assert!(state.pending_work().is_none());
        state.begin_shutdown();
        assert!(state.begin_action().is_err());
    }
}
