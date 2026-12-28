pub const COMPUTER: &str = "This Mac";
#[path = "macos_ui.rs"]
mod ui;
pub(crate) use ui::*;

pub(crate) fn rename_new(from: &std::path::Path, to: &std::path::Path) -> std::io::Result<()> {
    use std::{ffi::CString, os::unix::ffi::OsStrExt};
    let source = CString::new(from.as_os_str().as_bytes())?;
    let dest = CString::new(to.as_os_str().as_bytes())?;
    // SAFETY: both paths are valid C strings for the duration of the call.
    if unsafe { libc::renamex_np(source.as_ptr(), dest.as_ptr(), libc::RENAME_EXCL) } == 0 {
        Ok(())
    } else {
        Err(std::io::Error::last_os_error())
    }
}

/// On APFS a copy-on-write clone keeps large same-volume copies fast. Other
/// volumes use a cancellable copy and retain the original extended attributes.
pub(crate) fn copy_file_new(
    from: &std::path::Path,
    to: &std::path::Path,
    mut progress: impl FnMut(u64) -> bool + Send,
) -> std::io::Result<()> {
    use std::{
        ffi::CString,
        fs::{self, File, OpenOptions},
        io::{self, Read, Write},
        os::{
            fd::AsRawFd,
            unix::{
                ffi::OsStrExt,
                fs::{OpenOptionsExt, PermissionsExt},
            },
        },
    };
    let source = CString::new(from.as_os_str().as_bytes())?;
    let dest = CString::new(to.as_os_str().as_bytes())?;
    // SAFETY: the C paths live through this synchronous call. CLONE_FORCE
    // implies exclusive creation and no traversal of a source symlink.
    if unsafe {
        libc::copyfile(
            source.as_ptr(),
            dest.as_ptr(),
            std::ptr::null_mut(),
            libc::COPYFILE_CLONE_FORCE,
        )
    } == 0
    {
        return Ok(());
    }
    let mut input = OpenOptions::new()
        .read(true)
        .custom_flags(libc::O_NOFOLLOW)
        .open(from)?;
    let old = input.metadata()?;
    let mut output = File::create_new(to)?;
    let mut buffer = vec![0; old.len().clamp(4096, 1024 * 1024) as usize];
    let mut written = 0;
    loop {
        let count = input.read(&mut buffer)?;
        if count == 0 {
            break;
        }
        output.write_all(&buffer[..count])?;
        written += count as u64;
        if !progress(written) {
            return Err(io::ErrorKind::Interrupted.into());
        }
    }
    // SAFETY: both descriptors are held open, metadata only. In particular
    // this keeps Finder tags, quarantine metadata and resource forks.
    if unsafe {
        libc::fcopyfile(
            input.as_raw_fd(),
            output.as_raw_fd(),
            std::ptr::null_mut(),
            libc::COPYFILE_XATTR,
        )
    } != 0
    {
        return Err(io::Error::last_os_error());
    }
    if let Ok(modified) = old.modified() {
        output.set_modified(modified)?;
    }
    output.set_permissions(fs::Permissions::from_mode(old.permissions().mode() & 0o777))?;
    output.sync_all()
}
