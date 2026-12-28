use crate::{
    error::{blocking, AppError, ResultOf},
    platform,
    vfs::{
        local,
        ops::{self, Mode},
        review::{Conflicts, ItemInfo},
        VfsUri,
    },
};
use parking_lot::Mutex;
use serde::{Deserialize, Serialize};
use tauri::{Emitter, Manager, WebviewWindow};

#[derive(Serialize, Deserialize, Clone)]
pub struct Clip {
    sources: Vec<VfsUri>,
    mode: Mode,
    // Non-sensitive prompt hint only. Secrets stay out of both clipboards.
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    encrypted: bool,
    #[serde(flatten, skip_deserializing)]
    id: ClipId,
}

// Multiple app-only copies can share one OS clipboard sequence. The revision identifies
// exactly which cut an asynchronous move is allowed to finish.
#[derive(Serialize, Clone, Default)]
pub struct ClipId {
    sequence: u64,
    #[serde(skip_serializing_if = "Option::is_none")]
    revision: Option<String>,
}
impl Clip {
    fn native(&self) -> bool {
        self.sources
            .iter()
            .all(|s| matches!(s, VfsUri::Local { .. } | VfsUri::Wsl { .. }))
    }
}
fn matches_cut(current: Option<&Clip>, sequence: u64, revision: Option<&str>) -> bool {
    match current {
        Some(clip) => {
            clip.mode == Mode::Move
                && clip.id.sequence == sequence
                && clip.id.revision.as_deref() == revision
        }
        None => revision.is_none(),
    }
}
#[derive(Default)]
pub struct Clipboard(Mutex<Option<Clip>>);

#[tauri::command]
pub async fn system_clipboard_write(window: WebviewWindow, mut data: Clip) -> ResultOf<ClipId> {
    if data.sources.is_empty() || data.sources.len() > 100_000 {
        return Err(AppError::InvalidLocation(
            "Select up to 100,000 items.".into(),
        ));
    }
    let owner = platform::owner(&window)?;
    blocking(move || {
        for source in &data.sources {
            source.validate()?;
        }
        let clip = window.state::<Clipboard>();
        let mut state = clip.0.lock();
        let sequence = if data.native() {
            let sources = data
                .sources
                .iter()
                .map(local::native)
                .collect::<ResultOf<Vec<_>>>()?;
            platform::write_clipboard(owner, &sources, data.mode)?
        } else {
            // Non-file URLs are private to this app and expire on the next OS copy.
            platform::sequence()?
        };
        let id = ClipId {
            sequence,
            revision: Some(uuid::Uuid::new_v4().to_string()),
        };
        data.id = id.clone();
        *state = Some(data);
        drop(state);
        let _ = window.emit("clipboard:changed", ());
        Ok(id)
    })
    .await
}

#[tauri::command]
pub async fn system_clipboard_read(window: WebviewWindow) -> ResultOf<Option<Clip>> {
    let owner = platform::owner(&window)?;
    blocking(move || {
        let clip = window.state::<Clipboard>();
        let mut state = clip.0.lock();
        let sequence = platform::sequence()?;
        if let Some(own) = state.as_ref().filter(|d| d.id.sequence == sequence) {
            return Ok(Some(own.clone()));
        }
        *state = None;
        let Some((paths, mode, sequence)) = platform::read_clipboard(owner)? else {
            return Ok(None);
        };
        let sources = paths
            .iter()
            .map(|p| local::uri(p))
            .collect::<ResultOf<_>>()?;
        Ok(Some(Clip {
            sources,
            mode,
            encrypted: false,
            id: ClipId {
                sequence,
                revision: None,
            },
        }))
    })
    .await
}

#[tauri::command]
pub async fn system_clipboard_finish(
    window: WebviewWindow,
    sequence: u64,
    revision: Option<String>,
) -> ResultOf<bool> {
    let owner = platform::owner(&window)?;
    blocking(move || {
        let clip = window.state::<Clipboard>();
        let mut state = clip.0.lock();
        if !matches_cut(state.as_ref(), sequence, revision.as_deref()) {
            return Ok(false);
        }
        let still_owned = platform::sequence()? == sequence;
        if still_owned && state.as_ref().is_none_or(Clip::native) {
            platform::clear_move(owner, sequence)?;
        }
        *state = None;
        drop(state);
        let _ = window.emit("clipboard:changed", ());
        Ok(still_owned)
    })
    .await
}

#[tauri::command]
pub async fn clipboard_cut(window: WebviewWindow) -> ResultOf<Option<Clip>> {
    blocking(move || {
        let clip = window.state::<Clipboard>();
        let state = clip.0.lock();
        if let Some(own) = state.as_ref().filter(|d| d.mode == Mode::Move) {
            if own.id.sequence == platform::sequence()? {
                return Ok(Some(own.clone()));
            }
        }
        Ok(None)
    })
    .await
}

#[tauri::command]
pub fn transfer_cancel_check(window: WebviewWindow, request: u64) {
    window
        .state::<crate::browser::Listings>()
        .cancel_paste(window.label(), request);
}

#[tauri::command]
pub async fn transfer_conflicts(
    window: WebviewWindow,
    request: u64,
    sources: Vec<VfsUri>,
    dest: VfsUri,
    cloud: tauri::State<'_, crate::cloud::Cloud>,
) -> ResultOf<Conflicts> {
    let provider = crate::vfs::rclone::RcloneProvider(cloud.inner().clone());
    let cancel = window
        .state::<crate::browser::Listings>()
        .begin_paste(window.label(), request)?;
    blocking(move || {
        let check = || {
            if cancel.is_cancelled() {
                Err(AppError::Cancelled("Paste cancelled.".into()))
            } else {
                Ok(())
            }
        };
        check()?;
        let remote = matches!(dest, VfsUri::Cloud { .. })
            || sources.iter().any(|s| matches!(s, VfsUri::Cloud { .. }));
        let mut probe = if remote {
            Some(provider.conflict_probe(cancel.clone())?)
        } else {
            None
        };
        let folder = if matches!(dest, VfsUri::Cloud { .. }) {
            None
        } else {
            Some(local::native(&dest)?)
        };
        let mut counts = Conflicts::default();
        for source in sources {
            use crate::vfs::rclone::{invalid, Remote};
            check()?;
            // Local-to-local pastes only stat the incoming item on an
            // actual collision. Avoid double reads over mounted shares.
            if !remote && !matches!(source, VfsUri::Archive { .. }) {
                let from = local::native(&source)?;
                let name = ops::leaf(&from)?;
                let target = folder.as_ref().ok_or_else(invalid)?.join(name);
                let existing = counts.local_target(&target)?;
                let incoming = if existing.is_some() {
                    Some(ItemInfo::local(&std::fs::symlink_metadata(&from)?))
                } else {
                    None
                };
                counts.note(name, incoming, existing, from == target);
                continue;
            }
            let (name, incoming) = match &source {
                VfsUri::Cloud { .. } => {
                    let remote = Remote::parse(&source)?;
                    let info = probe
                        .as_mut()
                        .ok_or_else(invalid)?
                        .source(&remote)?
                        .ok_or_else(invalid)?;
                    (remote.leaf()?.to_owned(), info)
                }
                VfsUri::Archive { inner_path, .. } => {
                    source.validate()?;
                    (
                        inner_path
                            .rsplit('/')
                            .next()
                            .ok_or_else(crate::vfs::archive::bad_entry)?
                            .to_owned(),
                        ItemInfo::ARCHIVE,
                    )
                }
                _ => {
                    let path = local::native(&source)?;
                    (
                        ops::leaf(&path)?.to_owned(),
                        ItemInfo::local(&ops::regular(&path)?),
                    )
                }
            };
            let (old, same) = if let Some(parent) = &folder {
                local::safe_name(&name)?;
                (counts.local_target(&parent.join(&name))?, false)
            } else {
                let target = Remote::parse(&dest)?.child(&name)?;
                let existing = probe
                    .as_mut()
                    .ok_or_else(invalid)?
                    .destination(&target, &mut counts.reviewed)?;
                (existing, target.uri() == source)
            };
            counts.note(&name, Some(incoming), old, same);
        }
        Ok(counts)
    })
    .await
}

#[tauri::command]
pub async fn system_open_with(window: WebviewWindow, uri: VfsUri) -> ResultOf<()> {
    let owner = platform::owner(&window)?;
    blocking(move || platform::open_with(owner, &local::native(&uri)?)).await
}

#[tauri::command]
pub async fn system_native_menu(window: WebviewWindow, uri: VfsUri) -> ResultOf<()> {
    let owner = platform::owner(&window)?;
    blocking(move || platform::native_menu(owner, &local::native(&uri)?)).await
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn an_older_cut_cannot_clear_a_new_copy_or_move_with_the_same_os_counter() {
        let mut clip: Clip = serde_json::from_value(serde_json::json!({
            "mode": "move", "sources": [], "sequence": 123, "revision": "ignored"
        }))
        .unwrap();
        assert!(clip.id.revision.is_none());
        clip.id = ClipId {
            sequence: 75,
            revision: Some("second".into()),
        };
        let wire = serde_json::to_value(&clip).unwrap();
        assert_eq!(wire["sequence"], 75);
        assert_eq!(wire["revision"], "second");
        assert!(!matches_cut(Some(&clip), 75, Some("first")));
        assert!(!matches_cut(Some(&clip), 75, None));
        assert!(!matches_cut(Some(&clip), 76, Some("second")));
        assert!(matches_cut(Some(&clip), 75, Some("second")));
        clip.mode = Mode::Copy;
        assert!(!matches_cut(Some(&clip), 75, Some("second")));
        assert!(!matches_cut(None, 75, Some("second")));
        assert!(matches_cut(None, 75, None));
    }
}
