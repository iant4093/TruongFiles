use super::{FileEntry, VfsUri};
use crate::error::{AppError, ResultOf};
use std::{
    fs::{self, Metadata},
    path::{Component, Path, PathBuf},
    time::UNIX_EPOCH,
};
use tokio_util::sync::CancellationToken;

pub fn native(uri: &VfsUri) -> ResultOf<PathBuf> {
    uri.validate()?;
    let path = match uri {
        VfsUri::Local { path } => PathBuf::from(path),
        #[cfg(target_os = "windows")]
        VfsUri::Wsl { distro, linux_path } => {
            if linux_path.contains('\\')
                || linux_path
                    .split('/')
                    .any(|s| matches!(s, "." | "..") || s.contains(':'))
            {
                return Err(AppError::InvalidLocation("Invalid WSL path".into()));
            }
            PathBuf::from(format!(
                r"\\wsl.localhost\{}{}",
                distro,
                linux_path.replace('/', r"\")
            ))
        }
        _ => return Err(AppError::Unsupported("Choose a local path.".into())),
    };
    if !path.is_absolute()
        || path
            .components()
            .any(|part| matches!(part, Component::ParentDir | Component::CurDir))
    {
        return Err(AppError::InvalidLocation(
            "Use a full path without parent references.".into(),
        ));
    }
    #[cfg(windows)]
    if let Some(Component::Prefix(prefix)) = path.components().next() {
        use std::path::Prefix;
        if !matches!(prefix.kind(),Prefix::Disk(_)|Prefix::UNC(..)) || path.components().any(|part| matches!(part,Component::Normal(name) if name.to_string_lossy().contains(':'))){
            return Err(AppError::InvalidLocation("Device paths and alternate streams are not supported.".into()));
        }
    }
    Ok(path)
}

pub fn uri(path: &Path) -> ResultOf<VfsUri> {
    let path = path.to_str().ok_or_else(|| {
        AppError::Unsupported("The name cannot be represented as Unicode.".into())
    })?;
    #[cfg(target_os = "windows")]
    if let Some(remote) = path.strip_prefix(r"\\") {
        let mut parts = remote.splitn(3, '\\');
        let host = parts.next().unwrap_or_default();
        if host.eq_ignore_ascii_case("wsl.localhost") || host.eq_ignore_ascii_case("wsl$") {
            let distro = parts.next().unwrap_or_default().to_string();
            let linux_path = format!("/{}", parts.next().unwrap_or_default().replace('\\', "/"));
            return Ok(VfsUri::Wsl { distro, linux_path });
        }
    }
    Ok(VfsUri::Local {
        path: path.to_owned(),
    })
}

pub fn safe_name(name: &str) -> ResultOf<()> {
    if name.trim().is_empty()
        || matches!(name, "." | "..")
        || name.contains(['\\', '/', '\0'])
        || name.chars().any(char::is_control)
    {
        return Err(AppError::InvalidLocation(
            "Choose a single valid file name.".into(),
        ));
    }
    #[cfg(windows)]
    {
        let stem = name
            .split('.')
            .next()
            .unwrap_or_default()
            .trim_end()
            .to_ascii_uppercase();
        if name.contains(['<', '>', ':', '"', '|', '?', '*'])
            || name.ends_with([' ', '.'])
            || matches!(
                stem.as_str(),
                "CON" | "PRN" | "AUX" | "NUL" | "CONIN$" | "CONOUT$"
            )
            || (stem.starts_with("COM") || stem.starts_with("LPT"))
                && stem[3..].chars().count() == 1
                && stem.ends_with(['1', '2', '3', '4', '5', '6', '7', '8', '9', '¹', '²', '³'])
        {
            return Err(AppError::InvalidLocation(
                "This name is reserved on Windows.".into(),
            ));
        }
    }
    Ok(())
}

// Preserve the complete archive suffix when adding a number or renaming
// several files. A plain ".gz" would no longer open as a TAR archive.
fn archive_suffix(name: &str) -> Option<&str> {
    const EXTENSIONS: [&str; 14] = [
        ".zip", ".7z", ".rar", ".tar", ".tar.gz", ".tgz", ".tar.xz", ".tar.zst", ".tar.bz2",
        ".tbz2", ".txz", ".tzst", ".7z.001", ".zip.001",
    ];
    EXTENSIONS.iter().find_map(|suffix| {
        let part = name.get(name.len().checked_sub(suffix.len())?..)?;
        part.eq_ignore_ascii_case(suffix).then_some(part)
    })
}

pub fn is_archive(name: &str) -> bool {
    archive_suffix(name).is_some()
}

pub(crate) fn name_parts(name: &str, directory: bool) -> (&str, &str) {
    if directory {
        return (name, "");
    }
    let index = archive_suffix(name)
        .map(|suffix| name.len() - suffix.len())
        .or_else(|| name.rfind('.'));
    index
        .filter(|&i| i > 0)
        .map_or((name, ""), |i| name.split_at(i))
}

#[cfg(windows)]
fn flags(meta: &Metadata) -> (bool, bool, bool) {
    use std::os::windows::fs::MetadataExt;
    let bits = meta.file_attributes();
    // Hidden/system, recall-on-open/offline/recall-on-access, and non-cloud reparse points.
    (
        bits & 0x6 != 0,
        bits & (0x1000 | 0x40000 | 0x400000) != 0,
        // Windows reports name-surrogate reparse tags (symlinks and
        // junctions) as symlinks. Cloud placeholders also use reparse
        // points but must remain browsable after hydration.
        meta.is_symlink(),
    )
}
#[cfg(not(windows))]
fn flags(_: &Metadata) -> (bool, bool, bool) {
    (false, false, false)
}

pub(crate) fn hidden(meta: &Metadata) -> bool {
    flags(meta).0
}
pub fn offline(meta: &Metadata) -> bool {
    flags(meta).1
}
pub fn link(meta: &Metadata) -> bool {
    meta.is_symlink() || flags(meta).2
}

pub(crate) fn modified_ms(metadata: &Metadata) -> Option<i64> {
    metadata
        .modified()
        .ok()
        .and_then(|time| time.duration_since(UNIX_EPOCH).ok())
        .map(|duration| duration.as_millis() as i64)
}

pub fn entry(path: &Path, metadata: Metadata) -> ResultOf<FileEntry> {
    let name = path
        .file_name()
        .unwrap_or(path.as_os_str())
        .to_str()
        .ok_or_else(|| AppError::Unsupported("Invalid Unicode filename.".into()))?
        .to_string();
    let (hidden, online_only, _) = flags(&metadata);
    let is_symlink = link(&metadata);
    let is_dir = metadata.is_dir()
        || (metadata.is_symlink() && !online_only && fs::metadata(path).is_ok_and(|m| m.is_dir()));
    Ok(FileEntry {
        uri: uri(path)?,
        is_dir,
        is_symlink,
        is_archive: !is_dir && is_archive(&name),
        size: (!is_dir).then_some(metadata.len()),
        modified_ms: modified_ms(&metadata),
        mime_hint: None,
        hidden: hidden || name.starts_with('.'),
        readonly: metadata.permissions().readonly(),
        online_only,
        encrypted: false,
        name,
    })
}

pub fn stat(path: &Path) -> ResultOf<FileEntry> {
    entry(path, fs::symlink_metadata(path)?)
}

#[derive(serde::Serialize, Debug, Default)]
pub struct Listing {
    pub count: usize,
    pub skipped: usize,
    /// Subset of skipped entries with a non-unique cloud path.
    pub ambiguous: usize,
    pub watching: bool,
}

/// Runs only on a blocking worker. The first small page reaches the pane before
/// later entries are even statted. Stop immediately when a page can no longer be delivered.
pub fn list(
    path: &Path,
    cancel: &CancellationToken,
    mut send: impl FnMut(Vec<FileEntry>) -> ResultOf<()>,
) -> ResultOf<Listing> {
    let mut result = Listing::default();
    let mut page = Vec::with_capacity(64);
    for child in fs::read_dir(path)? {
        if cancel.is_cancelled() {
            return Err(AppError::Cancelled("Folder closed.".into()));
        }
        let child = child
            .map_err(AppError::from)
            .and_then(|e| entry(&e.path(), e.metadata()?));
        match child {
            Ok(item) => page.push(item),
            Err(_) => {
                result.skipped += 1;
                continue;
            }
        }
        if page.len() == if result.count == 0 { 64 } else { 512 } {
            result.count += page.len();
            send(std::mem::replace(&mut page, Vec::with_capacity(512)))?;
        }
    }
    if !page.is_empty() {
        result.count += page.len();
        send(page)?;
    }
    Ok(result)
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn directory_listing_is_paged_includes_unicode_and_does_not_hide_metadata() {
        let root = tempfile::tempdir().unwrap();
        let temp = root.path();
        for i in 0..75 {
            fs::write(temp.join(format!("{i}.txt")), b"abc").unwrap();
        }
        fs::create_dir(temp.join("Følder")).unwrap();
        fs::write(temp.join(".ẩn.zip"), []).unwrap();
        let mut pages = vec![];
        let report = list(temp, &CancellationToken::new(), |batch| {
            pages.push(batch);
            Ok(())
        })
        .unwrap();
        assert_eq!(report.count, 77);
        assert_eq!(pages[0].len(), 64);
        assert_eq!(pages[1].len(), 13);
        assert!(pages.iter().flatten().any(|e| e.hidden && e.is_archive));
        assert!(pages
            .iter()
            .flatten()
            .any(|e| e.name == "Følder" && e.size.is_none()));
        assert_eq!(native(&uri(temp).unwrap()).unwrap(), temp);
        let cancel = CancellationToken::new();
        assert!(matches!(
            list(temp, &cancel, |_| {
                cancel.cancel();
                Ok(())
            }),
            Err(AppError::Cancelled(_))
        ));
    }
    #[test]
    fn refuses_traversal() {
        for name in ["..", ".", " ", "../x", "x/y", r"x\y", "bad\0name"] {
            assert!(safe_name(name).is_err());
        }
        #[cfg(windows)]
        for name in ["CoM1.txt", "con", "Thing ", "name:stream"] {
            assert!(safe_name(name).is_err());
        }
    }
}
