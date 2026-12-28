//! TruongFiles desktop entry point. Window-local navigation, process-wide services.

// Shared from TruongTemplate (desktop-shell/, updater/tauri/). Each app uses only some of
// their helpers, so unused ones are allowed.
#[allow(dead_code)]
mod about;
#[allow(dead_code)]
mod auto_update;
#[cfg(test)]
mod command_check;
#[allow(dead_code)]
mod data_home;
pub use data_home::Home;
#[allow(dead_code)]
mod error_log;
#[allow(dead_code)]
mod main_window;
#[allow(dead_code)]
mod quit;
#[allow(dead_code)]
mod settings_file;
#[allow(dead_code)]
mod tray;
#[allow(dead_code)]
mod tray_popover;
#[allow(dead_code)]
mod updater;

mod browser;
mod cloud;
mod commands;

mod preview;

mod editor;
mod terminal;

mod index;

mod integrations;
mod library;
mod operations;
mod tools;

mod db;
pub mod error;
pub mod jobs;
mod platform;
mod sessions;
mod snapshot;
pub mod vfs;

use std::sync::Arc;
use tauri::Manager;

const APP_NAME: &str = "TruongFiles";

fn setup_app(app: &mut tauri::App) -> Result<(), Box<dyn std::error::Error>> {
    // The one data folder (data_home.rs). A new app has no older layout to move.
    #[cfg(debug_assertions)]
    let home = std::env::var_os("TRUONGFILES_DATA_DIR")
        .map(data_home::Home::at)
        .unwrap_or_else(|| data_home::Home::for_app(APP_NAME));
    #[cfg(not(debug_assertions))]
    let home = data_home::Home::for_app(APP_NAME);
    let _ = data_home::migrate(&home, &[]);
    home.ensure_dirs()?;
    data_home::prune_backups(&home);

    // Errors and crashes go to logs/errors.log; everything else only to the terminal.
    let log = error_log::ErrorLog::open(home.logs());
    {
        use tracing_subscriber::layer::SubscriberExt;
        use tracing_subscriber::util::SubscriberInitExt;
        use tracing_subscriber::Layer;
        let _ = tracing_subscriber::registry()
            .with(
                tracing_subscriber::fmt::layer().with_filter(
                    tracing_subscriber::EnvFilter::try_from_default_env()
                        .unwrap_or_else(|_| "truongfiles_desktop_lib=info".into()),
                ),
            )
            .with(error_log::layer(Arc::clone(&log)))
            .try_init();
    }
    error_log::install_panic_hook(Arc::clone(&log));

    app.manage(settings_file::Settings::load(home.settings_file()).background()?);
    app.manage(Arc::clone(&log));
    app.manage(data_home::DataFolder(home.root.clone()));
    let state = commands::AppState::new(home.root.clone());
    app.manage(state.terminals.clone());
    app.manage(state.connections.clone());
    app.manage(state);
    app.manage(browser::Listings::default());
    app.manage(preview::Previews::default());
    app.manage(jobs::inspect::Reviews::default());
    let tools = tools::Tools::new(app.path().resource_dir()?);
    app.manage(cloud::Cloud::new(tools.clone(), &home.data()));
    app.manage(tools);
    app.manage(integrations::Clipboard::default());

    let relaunch = updater::take_post_update_marker(&home.root);

    let auto_updater = auto_update::AutoUpdater::load(&home.root);
    app.manage(Arc::clone(&auto_updater));
    if commands::updates_configured(app.handle()) {
        auto_update::start(
            app.handle(),
            auto_updater,
            auto_update::busy_check(|app| async move {
                app.try_state::<commands::AppState>()
                    .and_then(|state| state.busy_reason())
            }),
            auto_update::installer(|app| commands::install_update(app, true)),
        );
    }

    // Quit asks first while the app is busy or installing its own update.
    app.manage(Arc::new(
        quit::QuitGuard::new(|app| app.exit(0))
            .busy_when(|app| async move {
                app.try_state::<commands::AppState>()
                    .and_then(|state| state.busy_reason())
            })
            .busy_when(|app| async move {
                app.try_state::<commands::AppState>()
                    .is_some_and(|state| state.self_updating())
                    .then(|| format!("{APP_NAME} is installing its update"))
            }),
    ));
    #[cfg(target_os = "macos")]
    quit::install_mac_menu(app.handle())?;

    // Database work, known-folder resolution and WebView2 creation can block.
    // The native event loop must be free to service window creation requests.
    let handle = app.handle().clone();
    tauri::async_runtime::spawn_blocking(move || {
        if let Err(e) = start_workspaces(&handle, &home, relaunch) {
            use tauri_plugin_dialog::{DialogExt, MessageDialogKind};
            tracing::error!("Startup failed: {e}");
            handle
                .dialog()
                .message(format!("Could not open TruongFiles. {e}"))
                .title(APP_NAME)
                .kind(MessageDialogKind::Error)
                .blocking_show();
            handle.exit(1);
        }
    });
    Ok(())
}

fn start_workspaces(
    app: &tauri::AppHandle,
    home: &data_home::Home,
    relaunch: Option<updater::Relaunch>,
) -> Result<(), error::AppError> {
    let sessions = sessions::Sessions::start(db::Database::open(&home.data())?)?;
    app.manage(sessions);
    app.manage(platform::places(app));
    // A broken, rebuildable cache should never prevent opening saved workspaces.
    let search = index::Index::new(home.cache());
    app.manage(search.clone());
    app.manage(index::storage::Scans::default());
    if let Err(e) = search.restore(app) {
        tracing::error!("Search cache unavailable: {e}");
    }
    main_window::restore(app, relaunch)?;
    tray::setup(app, &[], |_app, _id| {})?;
    Ok(())
}

#[cfg_attr(mobile, tauri::mobile_entry_point)]
pub fn run() {
    let builder = main_window::with_standard_plugins(tauri::Builder::default(), |app, _args| {
        main_window::show(app)
    });
    let app = builder
        .register_asynchronous_uri_scheme_protocol("tfmedia", preview::respond)
        .setup(setup_app)
        .invoke_handler(tauri::generate_handler![
            settings_file::get_theme,
            settings_file::set_theme,
            settings_file::settings_all,
            settings_file::settings_set,
            error_log::log_error,
            error_log::recent_errors,
            quit::request_quit,
            about::about_info,
            about::open_data_folder,
            about::open_release_notes,
            about::take_version_change,
            updater::check_update_feed,
            commands::install_native_update,
            auto_update::get_auto_update,
            auto_update::set_auto_update,
            auto_update::set_auto_update_busy,
            commands::show_main_window,
            commands::workspace_bootstrap,
            commands::save_workspace,
            commands::new_window,
            jobs::inspect::review_folders,
            jobs::inspect::review_cancel,
            jobs::inspect::job_sync,
            jobs::rename::batch_rename_preview,
            jobs::rename::job_batch_rename,
            preview::preview_extract,
            preview::preview_thumbnail,
            preview::preview_chunk,
            preview::preview_cancel,
            jobs::convert::convert_conflicts,
            jobs::convert::job_convert,
            index::storage::cloud_quota,
            index::storage::storage_cancel,
            index::storage::storage_analyze,
            index::storage::storage_measure,
            vfs::rclone::cloud_share,
            cloud::accounts::cloud_accounts,
            cloud::accounts::cloud_setup,
            cloud::accounts::cloud_authorize,
            cloud::accounts::cloud_cancel,
            cloud::accounts::cloud_disconnect,
            terminal::pty_spawn,
            terminal::pty_write,
            terminal::pty_resize,
            terminal::pty_kill,
            terminal::pty_ack,
            terminal::pty_cwd,
            editor::editor_read,
            editor::editor_write,
            editor::editor_save_as,
            editor::editor_dirty,
            jobs::archive_ops::archive_conflicts,
            jobs::archive_ops::job_archive,
            index::select_path,
            index::index_status,
            index::index_trigger,
            index::index_remove,
            index::index_cancel,
            index::search_query,
            index::search_cancel,
            platform::locations::system_locations,
            library::library_load,
            library::library_edit,
            library::folder_children,
            library::system_drag,
            integrations::system_clipboard_write,
            integrations::system_clipboard_read,
            integrations::system_clipboard_finish,
            integrations::clipboard_cut,
            integrations::system_open_with,
            integrations::system_native_menu,
            integrations::transfer_conflicts,
            integrations::transfer_cancel_check,
            operations::job_transfer,
            operations::job_delete,
            operations::vfs_mutate,
            operations::vfs_undo_info,
            operations::vfs_undo,
            operations::vfs_checksum,
            jobs::task::job_list,
            jobs::task::job_cancel,
            jobs::task::job_pause,
            jobs::task::job_clear,
            browser::vfs_list_dir,
            browser::vfs_unwatch,
            browser::vfs_stat,
            browser::system_volumes,
            browser::system_open,
        ])
        .build(tauri::generate_context!())
        .expect("error while building TruongFiles");

    app.run(|app_handle, event| {
        main_window::on_run_event(app_handle, &event);
        if let tauri::RunEvent::Exit = event {
            if let Some(terms) = app_handle.try_state::<terminal::Terminals>() {
                terms.shutdown();
            }
            if let Some(index) = app_handle.try_state::<index::Index>() {
                index.stop();
            }
            if let Some(state) = app_handle.try_state::<commands::AppState>() {
                state.shutdown();
            }
            if let Some(cloud) = app_handle.try_state::<cloud::Cloud>() {
                let service = cloud.inner().clone();
                let _ = std::thread::spawn(move || service.shutdown()).join();
            }
            if let Some(settings) = app_handle.try_state::<settings_file::Settings>() {
                settings.finish();
            }
            if let Some(sessions) = app_handle.try_state::<sessions::Sessions>() {
                sessions.finish();
            }
        }
    });
}

#[cfg(test)]
mod tests {
    #[test]
    fn every_command_is_registered_listed_and_allowed() {
        crate::command_check::check(
            include_str!("lib.rs"),
            include_str!("../build.rs"),
            &[
                include_str!("../capabilities/main.json"),
                include_str!("../capabilities/tray.json"),
            ],
        );
    }
}
