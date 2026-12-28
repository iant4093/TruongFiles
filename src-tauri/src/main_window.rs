//! TruongTemplate window chrome and plugins, extended for independent workspaces.
use std::sync::{
    atomic::{AtomicBool, AtomicUsize, Ordering},
    Arc,
};
use tauri_plugin_dialog::{DialogExt, MessageDialogButtons, MessageDialogKind};

use tauri::{AppHandle, Emitter, Manager, RunEvent, Runtime, WebviewWindow, Wry};
use tauri_plugin_window_state::{AppHandleExt, StateFlags};

use crate::updater::Relaunch;
use crate::{
    commands::AppState,
    error::AppError,
    sessions::{self, Sessions},
    settings_file::Settings,
};

static FOCUSED: AtomicUsize = AtomicUsize::new(0);

/// The argument the login item starts the app with: it starts hidden in the tray.
pub const AUTOSTART_ARG: &str = "--autostart";

/// What the window-state plugin remembers. Full screen is left out on purpose: reopening into a
/// full-screen Space surprises people.
pub const WINDOW_STATE: StateFlags = StateFlags::SIZE
    .union(StateFlags::POSITION)
    .union(StateFlags::MAXIMIZED);

/// Adds the plugins every app uses. `on_second_launch` runs when the app is started again while
/// it runs (Dock, Start menu, a file opened with it); it gets the new copy's arguments.
pub fn with_standard_plugins<F>(
    builder: tauri::Builder<Wry>,
    on_second_launch: F,
) -> tauri::Builder<Wry>
where
    F: Fn(&AppHandle, Vec<String>) + Send + Sync + 'static,
{
    builder
        .plugin(tauri_plugin_single_instance::init(
            move |app, args, _cwd| {
                if args.iter().any(|a| a == AUTOSTART_ARG) {
                    return;
                }
                on_second_launch(app, args);
            },
        ))
        .plugin(tauri_plugin_shell::init())
        .plugin(tauri_plugin_dialog::init())
        .plugin(tauri_plugin_autostart::init(
            tauri_plugin_autostart::MacosLauncher::LaunchAgent,
            Some(vec![AUTOSTART_ARG]),
        ))
        .plugin(tauri_plugin_updater::Builder::new().build())
        .plugin(
            tauri_plugin_window_state::Builder::default()
                .with_state_flags(WINDOW_STATE)
                .with_filter(|label| sessions::slot(label).is_some())
                .build(),
        )
}

pub fn workspaces<R: Runtime>(app: &AppHandle<R>) -> impl Iterator<Item = WebviewWindow<R>> {
    app.webview_windows()
        .into_values()
        .filter(|w| sessions::slot(w.label()).is_some())
}

/// The original window may already be closed. Never focus the tray popover.
pub fn show<R: Runtime>(app: &AppHandle<R>) {
    #[cfg(target_os = "macos")]
    {
        let _ = app.show();
    }
    let label = sessions::label(FOCUSED.load(Ordering::Relaxed));
    let all = workspaces(app).collect::<Vec<_>>();
    if !all.iter().any(|w| w.is_visible().unwrap_or(false)) {
        for w in &all {
            let _ = w.show();
        }
    }
    if let Some(window) = all
        .iter()
        .find(|w| w.label() == label)
        .or_else(|| all.first())
    {
        let _ = window.unminimize();
        let _ = window.show();
        let _ = window.set_focus();
    }
}

fn close_warning(terminal: bool, connecting: bool) -> Option<&'static str> {
    match (terminal, connecting) {
        (true, true) => {
            Some("Closing this window stops its terminal commands and cancels cloud account setup.")
        }
        (true, false) => {
            Some("Closing this window ends its terminal sessions and any commands running in them.")
        }
        (false, true) => Some("Closing this window cancels cloud account setup."),
        (false, false) => None,
    }
}
#[derive(Default)]
struct ClosePrompt {
    asking: AtomicBool,
    approved: AtomicBool,
}

fn build(app: &AppHandle, slot: usize) -> tauri::Result<WebviewWindow> {
    let builder = tauri::WebviewWindowBuilder::new(
        app,
        sessions::label(slot),
        tauri::WebviewUrl::App("index.html".into()),
    )
    .title(crate::APP_NAME)
    .visible(false)
    .inner_size(1180.0, 760.0)
    .min_inner_size(820.0, 540.0)
    .decorations(!cfg!(target_os = "windows"))
    .transparent(cfg!(target_os = "windows"))
    .shadow(true)
    .center()
    .theme(Some(tauri::Theme::Dark));
    #[cfg(target_os = "macos")]
    let builder = builder
        .background_color(tauri::window::Color(0x20, 0x20, 0x20, 0xFF))
        .title_bar_style(tauri::TitleBarStyle::Overlay)
        .hidden_title(true)
        .traffic_light_position(tauri::LogicalPosition::new(20.0, 22.0));

    let window = builder.build()?;
    let win = window.clone();
    let prompt = Arc::new(ClosePrompt::default());
    window.on_window_event(move |event| {
        if let tauri::WindowEvent::Destroyed = event {
            win.state::<AppState>().editors.set(win.label(), false);
            win.state::<crate::preview::Previews>().stop(win.label());
            win.state::<crate::index::Index>()
                .pending
                .close(win.label(), None);
            win.state::<crate::jobs::inspect::Reviews>()
                .stop(win.label(), None);
            win.state::<crate::index::storage::Scans>()
                .stop(win.label(), None);
            let flow = win
                .state::<crate::cloud::accounts::Connections>()
                .inner()
                .clone();
            let cloud = win.state::<crate::cloud::Cloud>().inner().clone();
            let owner = win.label().to_owned();
            tauri::async_runtime::spawn_blocking(move || flow.close(&cloud, &owner, None));
            win.state::<crate::terminal::Terminals>()
                .close_window(win.label());
            win.state::<crate::browser::Listings>()
                .close_window(win.label());
        }
        if let tauri::WindowEvent::Focused(true) = event {
            FOCUSED.store(slot, Ordering::Relaxed);
        }
        if let tauri::WindowEvent::CloseRequested { api, .. } = event {
            let app = win.app_handle();
            let approved = prompt.approved.swap(false, Ordering::AcqRel);
            let state = app.state::<AppState>();
            if state.editors.has(win.label()) {
                api.prevent_close();
                let _ = win.emit_to(win.label(), "editor:request-close", ());
                return;
            }
            let sessions = app.state::<Sessions>();
            // A secondary window closes without the whole-app quit guard. Ask
            // before dropping work that belongs to this window alone.
            if !approved && sessions.slots().len() > 1 {
                if let Some(message) = close_warning(
                    state.terminals.active(Some(win.label())),
                    state.connections.active(Some(win.label())),
                ) {
                    api.prevent_close();
                    if prompt.asking.swap(true, Ordering::AcqRel) {
                        return;
                    }
                    let prompt = prompt.clone();
                    let closing = win.clone();
                    win.dialog()
                        .message(message)
                        .title("Close this window?")
                        .parent(&win)
                        .kind(MessageDialogKind::Warning)
                        .buttons(MessageDialogButtons::OkCancelCustom(
                            "Close window".into(),
                            "Keep open".into(),
                        ))
                        .show(move |close| {
                            prompt.approved.store(close, Ordering::Release);
                            prompt.asking.store(false, Ordering::Release);
                            if close && closing.close().is_err() {
                                prompt.approved.store(false, Ordering::Release);
                            }
                        });
                    return;
                }
            }
            if sessions.close_if_multiple(slot) {
                return;
            }
            api.prevent_close();
            let busy = state.busy_reason().is_some() || state.self_updating();
            let choice = app.state::<Settings>().get_str("closeBehavior");
            if keep_running(choice.as_deref(), busy, cfg!(target_os = "macos")) {
                hide_to_tray(&win);
            } else {
                crate::quit::ask_to_quit(app);
            }
        }
    });
    Ok(window)
}

fn keep_running(choice: Option<&str>, busy: bool, mac: bool) -> bool {
    match choice {
        Some("tray") => true,
        Some("quit") => false,
        _ => busy || mac,
    }
}

pub fn new_workspace(app: &AppHandle) -> Result<(), AppError> {
    let sessions = app.state::<Sessions>();
    let slot = sessions.reserve()?;
    let previous = workspaces(app).find(|w| w.is_focused().unwrap_or(false));
    let window = build(app, slot).inspect_err(|_| {
        sessions.close_if_multiple(slot);
    })?;
    if let Some(previous) = previous {
        cascade(&previous, &window);
    }
    window.show()?;
    window.set_focus()?;
    Ok(())
}

fn cascade(previous: &WebviewWindow, new: &WebviewWindow) {
    if new.is_maximized().unwrap_or(false) {
        return;
    }
    let (Ok(mut origin), Ok(Some(monitor)), Ok(size)) = (
        previous.outer_position(),
        previous.current_monitor(),
        new.outer_size(),
    ) else {
        return;
    };
    let area = monitor.work_area();
    let offset = (26.0 * monitor.scale_factor()) as i32;
    let left = area.position.x;
    let top = area.position.y;
    let max_x = left + area.size.width.saturating_sub(size.width) as i32;
    let max_y = top + area.size.height.saturating_sub(size.height) as i32;
    origin.x = if origin.x + offset > max_x {
        left
    } else {
        (origin.x + offset).max(left)
    };
    origin.y = if origin.y + offset > max_y {
        top
    } else {
        (origin.y + offset).max(top)
    };
    let _ = new.set_position(origin);
}

/// Sent to the window when it hides to the tray. On Windows a hidden window still reports its
/// page as visible, so listen for this to pause video or other work that only matters on screen.
pub const MAIN_WINDOW_HIDDEN: &str = "main-window-hidden";

/// What the close button does: save the size, leave full screen on Mac, hide.
pub fn hide_to_tray(window: &WebviewWindow) {
    let _ = window.emit_to(window.label(), MAIN_WINDOW_HIDDEN, ());
    let fullscreen = window.is_fullscreen().unwrap_or(false);
    if !fullscreen {
        let _ = window.app_handle().save_window_state(WINDOW_STATE);
    }
    #[cfg(target_os = "macos")]
    if fullscreen {
        let _ = window.set_fullscreen(false);
        // Wait for the full-screen Space to close before hiding the window.
        let later = window.clone();
        std::thread::spawn(move || {
            std::thread::sleep(std::time::Duration::from_millis(650));
            let _ = later.hide();
        });
        return;
    }
    let _ = window.hide();
}

/// Whether this start should stay in the tray: started at login, or reopened hidden by an
/// automatic update. An update the user started always opens the window.
pub fn starts_hidden(relaunch: Option<Relaunch>) -> bool {
    match relaunch {
        Some(Relaunch::Hidden) => true,
        Some(_) => false,
        None => std::env::args().any(|arg| arg == AUTOSTART_ARG),
    }
}

pub fn restore(app: &AppHandle, relaunch: Option<Relaunch>) -> Result<(), AppError> {
    for slot in app.state::<Sessions>().slots() {
        let window = build(app, slot)?;
        if !starts_hidden(relaunch) {
            window.show()?;
            if relaunch != Some(Relaunch::Background) {
                window.set_focus()?;
            }
        }
    }
    Ok(())
}

/// Standard run-loop handling: on Mac a Dock click with no window open shows the main window.
pub fn on_run_event(app: &AppHandle, event: &RunEvent) {
    #[cfg(target_os = "macos")]
    if let RunEvent::Reopen {
        has_visible_windows,
        ..
    } = event
    {
        if !has_visible_windows {
            show(app);
        }
    }
    #[cfg(not(target_os = "macos"))]
    let _ = (app, event);
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_single_window_warns_only_about_its_own_sessions() {
        assert!(close_warning(false, false).is_none());
        assert!(close_warning(true, false).unwrap().contains("terminal"));
        assert!(close_warning(false, true).unwrap().contains("cloud"));
        let both = close_warning(true, true).unwrap();
        assert!(both.contains("terminal") && both.contains("cloud"));
    }
    #[test]
    fn automatic_close_is_platform_aware_and_respects_active_work() {
        assert!(!keep_running(None, false, false));
        assert!(keep_running(None, true, false));
        assert!(keep_running(None, false, true));
        assert!(keep_running(Some("tray"), false, false));
        assert!(!keep_running(Some("quit"), true, true));
    }

    #[test]
    fn update_relaunch_decides_over_login_start() {
        assert!(starts_hidden(Some(Relaunch::Hidden)));
        assert!(!starts_hidden(Some(Relaunch::Open)));
        assert!(!starts_hidden(Some(Relaunch::Background)));
    }
}
