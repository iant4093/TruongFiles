//! Lossless text editing with a revision check immediately before each replacement.
mod text;
use std::{
    collections::HashSet,
    fs::File,
    io::{Read, Write},
    path::Path,
};
use text::decode;
pub(crate) use text::preview_text;

use parking_lot::Mutex;
use serde::{Deserialize, Serialize};
use sha2::{Digest, Sha256};
use tauri::{AppHandle, State, WebviewWindow};
use tauri_plugin_dialog::DialogExt;

use crate::{
    commands::AppState,
    error::{blocking, AppError, ResultOf},
    vfs::{local, ops, VfsUri},
};

pub const PROMPT: u64 = 20 * 1024 * 1024;
pub const LIMIT: u64 = 64 * 1024 * 1024;
const CHANGED:&str="The file changed outside this editor. Reopen it to see the new version, or save your edits as a separate file.";
// Two windows saving the same revision must not both pass the revision check.
static WRITE_LOCK: Mutex<()> = Mutex::new(());

#[derive(Default)]
pub struct Editors(Mutex<HashSet<String>>);
impl Editors {
    pub fn has(&self, label: &str) -> bool {
        self.0.lock().contains(label)
    }
    pub fn busy(&self) -> bool {
        !self.0.lock().is_empty()
    }
    pub fn set(&self, label: &str, dirty: bool) {
        let mut unsaved = self.0.lock();
        if dirty {
            unsaved.insert(label.into());
        } else {
            unsaved.remove(label);
        }
    }
}
#[tauri::command]
pub fn editor_dirty(window: WebviewWindow, state: State<'_, AppState>, dirty: bool) {
    state.editors.set(window.label(), dirty);
}

#[derive(Serialize, Deserialize, Debug, Copy, Clone, PartialEq, Eq)]
#[serde(rename_all = "snake_case")]
enum Encoding {
    Utf8,
    Utf8Bom,
    Utf16Le,
    Utf16Be,
}
#[derive(Serialize, Deserialize, Debug, Copy, Clone, PartialEq, Eq)]
#[serde(rename_all = "lowercase")]
enum Eol {
    Lf,
    Crlf,
    Cr,
}

#[derive(Serialize, Debug)]
pub struct Document {
    pub(crate) content: String,
    encoding: Encoding,
    eol: Eol,
    mixed: bool,
    size: u64,
    version: String,
}
#[derive(Deserialize)]
pub struct Save {
    pub uri: VfsUri,
    content: String,
    encoding: Encoding,
    eol: Eol,
    pub version: Option<String>,
}
#[derive(Serialize, Debug)]
pub struct Saved {
    pub size: u64,
    pub version: String,
}
fn binary() -> AppError {
    AppError::Unsupported("This file contains binary data or uses an unsupported encoding. Open UTF-8 or UTF-16 text.".into())
}
pub fn check_size(size: u64, allow_large: bool) -> ResultOf<()> {
    if size > LIMIT {
        return Err(AppError::Unsupported(
            "The scratch editor supports files up to 64 MiB.".into(),
        ));
    }
    if size > PROMPT && !allow_large {
        return Err(AppError::LargeFile(
            "This file exceeds 20 MiB. Editing a large file can use a lot of memory.".into(),
        ));
    }
    Ok(())
}

pub fn read(path: &Path, allow_large: bool) -> ResultOf<Document> {
    let meta = ops::regular(path)?;
    if !meta.is_file() {
        return Err(binary());
    }
    check_size(meta.len(), allow_large)?;
    let mut bytes = Vec::with_capacity(meta.len() as usize);
    File::open(path)?.take(LIMIT + 1).read_to_end(&mut bytes)?;
    check_size(bytes.len() as u64, allow_large)?;
    if ops::stamp(path)? != ops::Stamp::from(&meta) || bytes.len() as u64 != meta.len() {
        return Err(AppError::Conflict(
            "The file changed while opening. Try again.".into(),
        ));
    }
    decode(bytes)
}
pub fn write(path: &Path, request: &Save) -> ResultOf<Saved> {
    local::safe_name(ops::leaf(path)?)?;
    let bytes = request.encode()?;
    let mut temp = ops::staging(path)?;
    temp.write_all(&bytes)?;
    let _lock = WRITE_LOCK.lock();
    let prior = if let Some(expected) = &request.version {
        if ops::existing(path)?.is_none() {
            return Err(AppError::Conflict(CHANGED.into()));
        }
        let meta = ops::regular(path)?;
        if meta.permissions().readonly() {
            return Err(AppError::PermissionDenied(
                "This file is read-only. Save a copy instead.".into(),
            ));
        }
        if !meta.is_file() || meta.len() > LIMIT || *expected != ops::checksum(path, |_| Ok(()))? {
            return Err(AppError::Conflict(CHANGED.into()));
        }
        temp.as_file().set_permissions(meta.permissions())?;
        Some(ops::Stamp::from(&meta))
    } else {
        None
    };
    ops::commit(temp, path, prior.as_ref())?;
    Ok(Saved {
        version: format!("{:x}", Sha256::digest(&bytes)),
        size: bytes.len() as u64,
    })
}

type CloudFiles = crate::vfs::rclone::RcloneProvider;
static CLOUD_WRITE_LOCK: Mutex<()> = Mutex::new(());
fn read_cloud(provider: &CloudFiles, uri: &VfsUri, allow_large: bool) -> ResultOf<Document> {
    let file = provider
        .inspect(uri)?
        .ok_or_else(|| AppError::NotFound("The remote file was removed.".into()))?;
    if file.is_dir {
        return Err(binary());
    }
    check_size(file.size.unwrap_or(0), allow_large)?;
    let limit = if allow_large { LIMIT } else { PROMPT };
    let bytes = provider.read_bounded(uri, limit, &tokio_util::sync::CancellationToken::new())?;
    decode(bytes)
}
fn write_cloud(provider: &CloudFiles, request: &Save) -> ResultOf<Saved> {
    let bytes = request.encode()?;
    let _lock = CLOUD_WRITE_LOCK.lock();
    if let Some(version) = &request.version {
        let Some(old) = provider.inspect(&request.uri)? else {
            return Err(AppError::Conflict(CHANGED.into()));
        };
        if old.is_dir || old.size.is_some_and(|s| s > LIMIT) {
            return Err(AppError::Conflict(CHANGED.into()));
        }
        let current = provider.read_bounded(
            &request.uri,
            LIMIT,
            &tokio_util::sync::CancellationToken::new(),
        )?;
        if *version != format!("{:x}", Sha256::digest(current)) {
            return Err(AppError::Conflict(CHANGED.into()));
        }
    }
    provider.write_bytes(&request.uri, &bytes, request.version.is_some())?;
    Ok(Saved {
        size: bytes.len() as u64,
        version: format!("{:x}", Sha256::digest(&bytes)),
    })
}

#[tauri::command]
pub async fn editor_read(
    uri: VfsUri,
    allow_large: bool,
    password: Option<String>,
    tools: State<'_, crate::tools::Tools>,
    cloud: State<'_, crate::cloud::Cloud>,
) -> ResultOf<Document> {
    let tools = tools.inner().clone();
    let provider = crate::vfs::rclone::RcloneProvider(cloud.inner().clone());
    blocking(move || {
        if matches!(uri, VfsUri::Cloud { .. }) {
            return read_cloud(&provider, &uri, allow_large);
        }
        if matches!(uri, VfsUri::Archive { .. }) {
            let provider = crate::vfs::ArchiveProvider { tools, password };
            let cancel = tokio_util::sync::CancellationToken::new();
            let meta = provider.inspect(&uri, &cancel)?;
            check_size(meta.size.unwrap_or(0), allow_large)?;
            let file = provider.materialize(&uri, LIMIT, cancel)?;
            return read(&file.path, allow_large);
        }
        read(&local::native(&uri)?, allow_large)
    })
    .await
}
#[tauri::command]
pub async fn editor_write(
    request: Save,
    cloud: State<'_, crate::cloud::Cloud>,
    state: State<'_, AppState>,
) -> ResultOf<Saved> {
    let _activity = state.begin_action()?;
    if matches!(request.uri, VfsUri::Cloud { .. }) {
        let provider = crate::vfs::rclone::RcloneProvider(cloud.inner().clone());
        return blocking(move || write_cloud(&provider, &request)).await;
    }
    blocking(move || write(&local::native(&request.uri)?, &request)).await
}
#[derive(Serialize)]
pub struct Destination {
    uri: VfsUri,
    version: Option<String>,
}
#[tauri::command]
pub async fn editor_save_as(app: AppHandle, name: String) -> ResultOf<Option<Destination>> {
    blocking(move || {
        let dialog = app
            .dialog()
            .file()
            .set_file_name(if local::safe_name(&name).is_ok() {
                &name
            } else {
                "Untitled.txt"
            });
        let Some(item) = dialog.blocking_save_file() else {
            return Ok(None);
        };
        let path = item
            .into_path()
            .map_err(|e| AppError::InvalidLocation(e.to_string()))?;
        let uri = local::uri(&path)?;
        let version = if let Some(meta) = ops::existing(&path)? {
            check_size(meta.len(), true)?;
            Some(ops::checksum(&path, |_| Ok(()))?)
        } else {
            None
        };
        Ok(Some(Destination { uri, version }))
    })
    .await
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    #[ignore = "requires staged rclone"]
    fn cloud_editor_roundtrip_and_change_detection() {
        use crate::{cloud::Cloud, vfs::rclone::RcloneProvider};
        let dir = tempfile::tempdir().unwrap();
        let service = Cloud::fixture(dir.path());
        let client = service.connect(true).unwrap();
        client.call("config/create",serde_json::json!({"name":"Editor","type":"memory","parameters":{},"opt":{"nonInteractive":true}})).unwrap();
        let files = RcloneProvider(service.clone());
        let uri = VfsUri::Cloud {
            remote: "Editor".into(),
            path: "bucket/example.txt".into(),
        };
        files.write_bytes(&uri, b"original", false).unwrap();
        let doc = read_cloud(&files, &uri, false).unwrap();
        assert_eq!(doc.content, "original");
        let request = Save {
            uri: uri.clone(),
            content: "revised!\n".into(),
            encoding: Encoding::Utf8Bom,
            eol: Eol::Crlf,
            version: Some(doc.version),
        };
        let saved = write_cloud(&files, &request).unwrap();
        let updated = read_cloud(&files, &uri, false).unwrap();
        assert_eq!(updated.content, "revised!\n");
        assert_eq!(updated.version, saved.version);
        assert_eq!(updated.eol, Eol::Crlf);
        assert_eq!(updated.encoding, Encoding::Utf8Bom);
        assert!(matches!(
            write_cloud(&files, &request),
            Err(AppError::Conflict(_))
        ));
        service.shutdown();
    }

    #[test]
    fn text_roundtrips_bom_and_line_endings() {
        for encoding in [
            Encoding::Utf8,
            Encoding::Utf8Bom,
            Encoding::Utf16Le,
            Encoding::Utf16Be,
        ] {
            for eol in [Eol::Lf, Eol::Crlf, Eol::Cr] {
                let request = Save {
                    uri: VfsUri::Local {
                        path: "/tmp/a".into(),
                    },
                    content: "đèn 🪷\nsecond line\n".into(),
                    encoding,
                    eol,
                    version: None,
                };
                let doc = decode(request.encode().unwrap().into_owned()).unwrap();
                assert_eq!(doc.content, request.content);
                assert_eq!(doc.encoding, encoding);
                assert_eq!(doc.eol, eol);
                assert!(!doc.mixed);
            }
        }
        assert!(decode(b"a\r\nb\nc".to_vec()).unwrap().mixed);
    }
    #[test]
    fn rejects_binary_truncated_utf16_and_unconfirmed_large_files() {
        for bytes in [
            vec![0xff, 0xfe, 0xdb],
            vec![0xfe, 0xff, 0xd8, 0x00],
            vec![0],
            vec![0xff],
        ] {
            assert!(decode(bytes).is_err());
        }
        assert!(matches!(
            check_size(PROMPT + 1, false),
            Err(AppError::LargeFile(_))
        ));
        check_size(PROMPT + 1, true).unwrap();
        assert!(check_size(LIMIT + 1, true).is_err());
    }
    #[test]
    fn atomic_save_preserves_external_edits_and_does_not_leave_staging_files() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("notes.txt");
        let mut req = Save {
            uri: local::uri(&path).unwrap(),
            content: "hello\nworld".into(),
            encoding: Encoding::Utf8,
            eol: Eol::Crlf,
            version: None,
        };
        let first = write(&path, &req).unwrap();
        assert!(write(&path, &req).is_err());
        assert_eq!(std::fs::read(&path).unwrap(), b"hello\r\nworld");
        let doc = read(&path, false).unwrap();
        assert_eq!(doc.version, first.version);
        req.version = Some(doc.version);
        req.content.push('!');
        let saved = write(&path, &req).unwrap();
        assert_ne!(first.version, saved.version);
        assert_eq!(read(&path, false).unwrap().content, req.content);
        req.version = Some(saved.version);
        std::fs::write(&path, "new external!").unwrap();
        assert!(matches!(write(&path, &req), Err(AppError::Conflict(_))));
        assert_eq!(std::fs::read_to_string(&path).unwrap(), "new external!");
        assert_eq!(dir.path().read_dir().unwrap().count(), 1);
    }
    #[test]
    fn dirty_windows_are_independent() {
        let editors = Editors::default();
        editors.set("left", true);
        editors.set("right", true);
        editors.set("right", false);
        assert!(editors.busy() && editors.has("left") && !editors.has("right"));
        editors.set("left", false);
        assert!(!editors.busy());
    }
}
