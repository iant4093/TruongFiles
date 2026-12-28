pub const COMPUTER: &str = "This PC";
#[path = "windows_ui.rs"]
mod ui;
pub(crate) use ui::*;

use ::windows::core::HSTRING;
use std::path::Path;

/// Use extended-length syntax for long absolute paths. Resolving symlinks
/// here would rename their targets instead of the links themselves.
fn move_path(path: &Path) -> std::io::Result<HSTRING> {
    use std::{
        ffi::OsString,
        os::windows::ffi::OsStrExt,
        path::{Component, Prefix},
    };
    if path.as_os_str().encode_wide().take(248).count() < 248 {
        return Ok(HSTRING::from(path.as_os_str()));
    }
    let full = std::path::absolute(path)?;
    let Some(Component::Prefix(prefix)) = full.components().next() else {
        return Err(std::io::Error::from(std::io::ErrorKind::InvalidInput));
    };
    let mut extended = OsString::from(r"\\?\");
    match prefix.kind() {
        Prefix::Disk(_) => extended.push(full.as_os_str()),
        Prefix::UNC(server, share) => {
            extended.push(r"UNC\");
            extended.push(server);
            extended.push(r"\");
            extended.push(share);
            for component in full.components().skip(2) {
                extended.push(r"\");
                extended.push(component.as_os_str());
            }
        }
        _ => return Ok(HSTRING::from(full.as_os_str())),
    }
    Ok(HSTRING::from(extended.as_os_str()))
}

/// MoveFileW permits implicit cross-volume copies. Pass zero flags to
/// MoveFileExW so a destination on another volume triggers our verified
/// copy and recycle path. Never replace an existing entry here.
pub(crate) fn rename_new(from: &Path, to: &Path) -> std::io::Result<()> {
    use ::windows::Win32::Storage::FileSystem::{MoveFileExW, MOVE_FILE_FLAGS};
    let source = move_path(from)?;
    let dest = move_path(to)?;
    // SAFETY: the two NUL-terminated UTF-16 paths live through the call.
    unsafe { MoveFileExW(&source, &dest, MOVE_FILE_FLAGS(0)) }
        .map_err(|e| std::io::Error::from_raw_os_error(e.code().0 & 0xffff))
}

/// Copy into a fresh staging path. Let Windows carry the file's attributes
/// and named streams along with its main data, including download provenance.
pub(crate) fn copy_file_new(
    from: &Path,
    to: &Path,
    mut progress: impl FnMut(u64) -> bool + Send,
) -> std::io::Result<()> {
    use ::windows::Win32::{
        Foundation::HANDLE,
        Storage::FileSystem::{
            CopyFileExW, COPYPROGRESSROUTINE_PROGRESS, COPY_FILE_COPY_SYMLINK,
            COPY_FILE_FAIL_IF_EXISTS, LPPROGRESS_ROUTINE_CALLBACK_REASON, PROGRESS_CANCEL,
            PROGRESS_CONTINUE,
        },
    };
    use std::{
        ffi::c_void,
        panic::{catch_unwind, AssertUnwindSafe},
        sync::Mutex,
    };

    type Callback<'a> = Mutex<&'a mut (dyn FnMut(u64) -> bool + Send)>;

    unsafe extern "system" fn tick(
        _: i64,
        transferred: i64,
        _: i64,
        _: i64,
        _: u32,
        _: LPPROGRESS_ROUTINE_CALLBACK_REASON,
        _: HANDLE,
        _: HANDLE,
        ctx: *const c_void,
    ) -> COPYPROGRESSROUTINE_PROGRESS {
        // SAFETY: CopyFileExW is synchronous. The callback cannot outlive
        // its context on this stack. Serialize access even for a system
        // worker callback, and never unwind through the Windows ABI.
        let callback = unsafe { &*ctx.cast::<Callback<'_>>() };
        let keep_going = catch_unwind(AssertUnwindSafe(|| {
            callback
                .lock()
                .is_ok_and(|mut write| write(transferred.max(0) as u64))
        }));
        if matches!(keep_going, Ok(true)) {
            PROGRESS_CONTINUE
        } else {
            PROGRESS_CANCEL
        }
    }

    let source = move_path(from)?;
    let dest = move_path(to)?;
    let callback: Callback<'_> = Mutex::new(&mut progress);
    // SAFETY: paths and callback storage remain valid until the call returns.
    // Never follow a source changed to a symlink or overwrite a staged file.
    unsafe {
        CopyFileExW(
            &source,
            &dest,
            Some(tick),
            Some(std::ptr::from_ref(&callback).cast()),
            None,
            COPY_FILE_FAIL_IF_EXISTS | COPY_FILE_COPY_SYMLINK,
        )
    }
    .map_err(|e| std::io::Error::from_raw_os_error(e.code().0 & 0xffff))
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::io::ErrorKind;

    #[test]
    fn handles_long_unicode_names_and_never_replaces() {
        let dir = tempfile::tempdir().unwrap();
        let leaf = dir.path().join("long".repeat(30)).join("photo".repeat(29));
        std::fs::create_dir_all(&leaf).unwrap();
        let old = leaf.join("Chào.txt");
        let new = leaf.join("Trương.txt");
        std::fs::write(&old, "abc").unwrap();
        std::fs::write(&new, "kept").unwrap();
        assert_eq!(
            rename_new(&old, &new).unwrap_err().kind(),
            ErrorKind::AlreadyExists
        );
        assert_eq!(std::fs::read_to_string(&new).unwrap(), "kept");
        let target = leaf.join("renamed.txt");
        rename_new(&old, &target).unwrap();
        assert_eq!(std::fs::read_to_string(target).unwrap(), "abc");
        assert!(!old.exists());
    }

    #[test]
    fn unc_path_extension_is_lexical_and_error_kind_selects_cross_volume_copy() {
        let path = format!(r"\\server\share\{}\{}", "x".repeat(160), "y".repeat(110));
        let rendered = move_path(Path::new(&path)).unwrap();
        assert_eq!(
            rendered.to_string_lossy(),
            format!(r"\\?\UNC\{}", &path[2..])
        );
        let error = ::windows::Win32::Foundation::ERROR_NOT_SAME_DEVICE;
        assert_eq!(
            std::io::Error::from_raw_os_error(error.0 as i32).kind(),
            ErrorKind::CrossesDevices
        );
    }
}
