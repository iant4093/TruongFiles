//! Windows file clipboard (CF_HDROP), Open With and shell extensions.
//! All shell calls are scoped to a worker STA. No shell command strings.
use crate::{
    error::{AppError, ResultOf},
    vfs::ops::Mode,
};
use ::windows::{
    core::{w, HSTRING, PCSTR, PCWSTR},
    Win32::{
        Foundation::{GlobalFree, HANDLE, HGLOBAL, HWND, POINT},
        System::{
            Com::{CoInitializeEx, CoTaskMemFree, CoUninitialize, COINIT_APARTMENTTHREADED},
            DataExchange::*,
            Memory::{GlobalAlloc, GlobalLock, GlobalSize, GlobalUnlock, GMEM_MOVEABLE},
        },
        UI::{
            Shell::{
                IContextMenu, IShellFolder, SHBindToParent, SHOpenWithDialog, SHParseDisplayName,
                CMF_NORMAL, CMINVOKECOMMANDINFO, OAIF_EXEC, OPENASINFO,
            },
            WindowsAndMessaging::{
                CreatePopupMenu, DestroyMenu, GetCursorPos, TrackPopupMenu, SW_SHOWNORMAL,
                TPM_RETURNCMD, TPM_RIGHTBUTTON,
            },
        },
    },
};
use std::{
    ffi::OsString,
    os::windows::ffi::{OsStrExt, OsStringExt},
    path::{Path, PathBuf},
};

const DROP: u32 = 15;
fn os_error(e: ::windows::core::Error) -> AppError {
    AppError::Io(e.to_string())
}
pub(crate) fn owner(window: &tauri::WebviewWindow) -> ResultOf<isize> {
    Ok(window.hwnd()?.0 as isize)
}

struct Open;
impl Drop for Open {
    fn drop(&mut self) {
        // SAFETY: each Open follows exactly one successful OpenClipboard on this thread.
        unsafe {
            let _ = CloseClipboard();
        }
    }
}
fn acquire(owner: isize) -> ResultOf<Open> {
    for _ in 0..8 {
        // SAFETY: the HWND is supplied by the invoking Tauri window.
        if unsafe { OpenClipboard(Some(HWND(owner as *mut _))) }.is_ok() {
            return Ok(Open);
        }
        std::thread::sleep(std::time::Duration::from_millis(15));
    }
    Err(AppError::Busy("Clipboard is busy. Try again.".into()))
}

pub(crate) fn sequence() -> ResultOf<u64> {
    // SAFETY: reads a scalar counter only.
    Ok(unsafe { GetClipboardSequenceNumber() } as u64)
}
fn effect() -> u32 {
    // SAFETY: constant, null-terminated format name.
    unsafe { RegisterClipboardFormatW(w!("Preferred DropEffect")) }
}
fn encode(paths: &[PathBuf]) -> ResultOf<Vec<u8>> {
    // DROPFILES header: file offset, POINT, nonclient flag, wide flag.
    let mut bytes = vec![0; 20];
    bytes[0] = 20;
    bytes[16] = 1;
    for path in paths {
        for unit in path.as_os_str().encode_wide().chain([0]) {
            bytes.extend_from_slice(&unit.to_le_bytes());
        }
        if bytes.len() > 64 * 1024 * 1024 {
            return Err(AppError::Unsupported("Too many paths to copy.".into()));
        }
    }
    bytes.extend_from_slice(&[0, 0]);
    Ok(bytes)
}

fn decode(bytes: &[u8]) -> ResultOf<Vec<PathBuf>> {
    let invalid = || AppError::InvalidLocation("Invalid file list on the clipboard.".into());
    if bytes.len() < 22 || bytes[16] == 0 {
        return Err(invalid());
    }
    let offset = u32::from_le_bytes(bytes[..4].try_into().map_err(|_| invalid())?) as usize;
    if offset < 20 || offset >= bytes.len() || !offset.is_multiple_of(2) {
        return Err(invalid());
    }
    let mut result = Vec::new();
    let mut name = Vec::new();
    for pair in bytes[offset..].chunks_exact(2) {
        let unit = u16::from_le_bytes([pair[0], pair[1]]);
        if unit != 0 {
            name.push(unit);
            if name.len() > 32767 {
                return Err(invalid());
            }
        } else if name.is_empty() {
            return Ok(result);
        } else {
            let path = PathBuf::from(OsString::from_wide(&name));
            if !path.is_absolute() || result.len() >= 100_000 {
                return Err(invalid());
            }
            result.push(path);
            name.clear();
        }
    }
    Err(invalid())
}

fn publish(_clipboard: &Open, format: u32, data: &[u8]) -> ResultOf<()> {
    if format == 0 {
        return Err(AppError::Io("Clipboard format unavailable.".into()));
    }
    // SAFETY: the buffer and write have the same size. Ownership passes to the
    // OS only on success. Until then we release it on all failure paths.
    unsafe {
        let memory = GlobalAlloc(GMEM_MOVEABLE, data.len()).map_err(os_error)?;
        let ptr = GlobalLock(memory);
        if ptr.is_null() {
            let _ = GlobalFree(Some(memory));
            return Err(AppError::Io("Clipboard memory unavailable.".into()));
        }
        std::ptr::copy_nonoverlapping(data.as_ptr(), ptr.cast::<u8>(), data.len());
        let _ = GlobalUnlock(memory);
        if let Err(e) = SetClipboardData(format, Some(HANDLE(memory.0))) {
            let _ = GlobalFree(Some(memory));
            return Err(os_error(e));
        }
    }
    Ok(())
}
fn retrieve(_clipboard: &Open, format: u32) -> Option<Vec<u8>> {
    // SAFETY: memory belongs to the OS and is read only while the clipboard
    // is open. Size comes from GlobalSize and is capped before allocating.
    unsafe {
        if format == 0 || IsClipboardFormatAvailable(format).is_err() {
            return None;
        }
        let memory = HGLOBAL(GetClipboardData(format).ok()?.0);
        let length = GlobalSize(memory);
        if length == 0 || length > 64 * 1024 * 1024 {
            return None;
        }
        let ptr = GlobalLock(memory);
        if ptr.is_null() {
            return None;
        }
        let result = std::slice::from_raw_parts(ptr.cast::<u8>(), length).to_vec();
        let _ = GlobalUnlock(memory);
        Some(result)
    }
}
pub(crate) fn write_clipboard(owner: isize, paths: &[PathBuf], mode: Mode) -> ResultOf<u64> {
    let bytes = encode(paths)?;
    let open = acquire(owner)?;
    // SAFETY: the guard owns the open clipboard.
    unsafe {
        EmptyClipboard().map_err(os_error)?;
    }
    publish(&open, DROP, &bytes)?;
    publish(
        &open,
        effect(),
        &[if mode == Mode::Move { 2 } else { 1 }, 0, 0, 0],
    )?;
    sequence()
}
pub(crate) fn read_clipboard(owner: isize) -> ResultOf<Option<(Vec<PathBuf>, Mode, u64)>> {
    let open = acquire(owner)?;
    let Some(bytes) = retrieve(&open, DROP) else {
        return Ok(None);
    };
    let paths = decode(&bytes)?;
    let cut = retrieve(&open, effect()).is_some_and(|d| d.starts_with(&[2, 0, 0, 0]));
    Ok(Some((
        paths,
        if cut { Mode::Move } else { Mode::Copy },
        sequence()?,
    )))
}
pub(crate) fn clear_move(owner: isize, expected: u64) -> ResultOf<()> {
    let open = acquire(owner)?;
    if sequence()? == expected
        && retrieve(&open, effect()).is_some_and(|d| d.starts_with(&[2, 0, 0, 0]))
    {
        // SAFETY: still the same cut operation while held open.
        unsafe {
            EmptyClipboard().map_err(os_error)?;
        }
    }
    Ok(())
}
struct Apartment;
impl Apartment {
    fn enter() -> ResultOf<Self> {
        // SAFETY: balanced on the same worker in Drop.
        unsafe {
            CoInitializeEx(None, COINIT_APARTMENTTHREADED)
                .ok()
                .map_err(os_error)?;
        }
        Ok(Self)
    }
}
impl Drop for Apartment {
    fn drop(&mut self) {
        // SAFETY: all COM objects in this scope have already been dropped.
        unsafe {
            CoUninitialize();
        }
    }
}
pub(crate) fn open_with(owner: isize, path: &Path) -> ResultOf<()> {
    let _sta = Apartment::enter()?;
    let name = HSTRING::from(path.as_os_str());
    let info = OPENASINFO {
        pcszFile: PCWSTR(name.as_ptr()),
        oaifInFlags: OAIF_EXEC,
        ..Default::default()
    };
    // SAFETY: info and the file name are valid for the full modal call.
    unsafe { SHOpenWithDialog(Some(HWND(owner as *mut _)), &info) }.map_err(os_error)
}
pub(crate) fn native_menu(owner: isize, path: &Path) -> ResultOf<()> {
    let _sta = Apartment::enter()?;
    let name = HSTRING::from(path.as_os_str());
    let hwnd = HWND(owner as *mut _);
    let mut pidl = std::ptr::null_mut();
    // SAFETY: IShellFolder's relative child points into the PIDL, which outlives
    // the interfaces and popup. We release both native allocations on every path.
    unsafe {
        SHParseDisplayName(&name, None, &mut pidl, 0, None).map_err(os_error)?;
        let result = (|| -> ::windows::core::Result<()> {
            let mut child = std::ptr::null_mut();
            let folder: IShellFolder = SHBindToParent(pidl, Some(&mut child))?;
            let menu: IContextMenu = folder.GetUIObjectOf(hwnd, &[child], None)?;
            let handle = CreatePopupMenu()?;
            let show = (|| -> ::windows::core::Result<()> {
                menu.QueryContextMenu(handle, 0, 1, 0x7fff, CMF_NORMAL)
                    .ok()?;
                let mut point = POINT::default();
                GetCursorPos(&mut point)?;
                let chosen = TrackPopupMenu(
                    handle,
                    TPM_RETURNCMD | TPM_RIGHTBUTTON,
                    point.x,
                    point.y,
                    None,
                    hwnd,
                    None,
                )
                .0;
                if (1..=0x7fff).contains(&chosen) {
                    let info = CMINVOKECOMMANDINFO {
                        cbSize: std::mem::size_of::<CMINVOKECOMMANDINFO>() as u32,
                        hwnd,
                        lpVerb: PCSTR((chosen - 1) as usize as *const u8),
                        nShow: SW_SHOWNORMAL.0,
                        ..Default::default()
                    };
                    menu.InvokeCommand(&info)?;
                }
                Ok(())
            })();
            let _ = DestroyMenu(handle);
            show
        })();
        CoTaskMemFree(Some(pidl.cast()));
        result.map_err(os_error)
    }
}
#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn dropfiles_unicode_multiselect_and_malformed_offset() {
        let paths = vec![
            PathBuf::from(r"C:\temp\茶 cake.txt"),
            PathBuf::from(r"\\server\share\試験"),
        ];
        let mut bytes = encode(&paths).unwrap();
        assert_eq!(decode(&bytes).unwrap(), paths);
        bytes[2] = 255;
        assert!(decode(&bytes).is_err());
        assert!(decode(&[0; 10]).is_err());
    }
}
