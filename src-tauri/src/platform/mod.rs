//! Resolve OS shortcuts only. We never enumerate drives, open a user folder or
//! query a remote here. Keep native API work behind the target-specific modules.
use crate::vfs::VfsUri;
pub(crate) mod locations;
#[cfg(windows)]
pub(crate) mod process;
#[cfg(windows)]
pub(crate) mod usn_win;
use serde::Serialize;
use tauri::{AppHandle, Manager};

#[cfg(target_os = "macos")]
mod macos;
#[cfg(target_os = "windows")]
mod windows;
#[cfg(target_os = "macos")]
pub(crate) use macos::*;
#[cfg(target_os = "windows")]
pub(crate) use windows::*;

#[derive(Clone, Serialize)]
pub struct Shortcut {
    id: &'static str,
    uri: VfsUri,
}

#[derive(Clone, Serialize)]
pub struct Places {
    computer: &'static str,
    shortcuts: Vec<Shortcut>,
    profile: Option<VfsUri>,
    temporary: Option<VfsUri>,
}

pub fn places(app: &AppHandle) -> Places {
    let paths = app.path();
    #[cfg(target_os = "windows")]
    let computer = windows::COMPUTER;
    #[cfg(target_os = "macos")]
    let computer = macos::COMPUTER;
    #[cfg(not(any(target_os = "macos", target_os = "windows")))]
    let computer = "Computer";
    let local = |path: std::path::PathBuf| {
        let path = path.into_os_string().into_string().ok()?;
        let uri = VfsUri::Local { path };
        uri.validate().ok()?;
        Some(uri)
    };
    let shortcuts = [
        ("desktop", paths.desktop_dir()),
        ("downloads", paths.download_dir()),
        ("documents", paths.document_dir()),
        ("pictures", paths.picture_dir()),
        ("music", paths.audio_dir()),
        ("videos", paths.video_dir()),
    ]
    .into_iter()
    .filter_map(|(id, path)| {
        Some(Shortcut {
            id,
            uri: local(path.ok()?)?,
        })
    })
    .collect();
    Places {
        computer,
        shortcuts,
        profile: paths.home_dir().ok().and_then(local),
        temporary: local(std::env::temp_dir()),
    }
}
