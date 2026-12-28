use crate::{
    error::{AppError, ResultOf},
    vfs::ops::Mode,
};
use std::{
    path::{Path, PathBuf},
    process::Command,
};

pub(crate) fn owner(_: &tauri::WebviewWindow) -> ResultOf<isize> {
    Ok(0)
}

use objc2::{
    rc::{autoreleasepool, Retained},
    runtime::ProtocolObject,
};
use objc2_app_kit::{NSPasteboard, NSPasteboardTypeFileURL, NSPasteboardWriting};
use objc2_foundation::{NSArray, NSString, NSURL};

// All pasteboard calls run under the clipboard lock on a blocking worker. Keep
// AppKit objects on that thread and release temporary objects before returning.
pub(crate) fn sequence() -> ResultOf<u64> {
    Ok(autoreleasepool(|_| {
        NSPasteboard::generalPasteboard().changeCount() as u64
    }))
}

fn file_object(path: &Path) -> ResultOf<Retained<ProtocolObject<dyn NSPasteboardWriting>>> {
    // Avoid statting the entire selection, especially on mounted shares.
    NSURL::from_file_path(path)
        .map(ProtocolObject::from_retained)
        .ok_or_else(|| {
            AppError::InvalidLocation("Couldn’t convert this path to a file URL.".into())
        })
}

pub(crate) fn write_clipboard(_: isize, paths: &[PathBuf], _: Mode) -> ResultOf<u64> {
    autoreleasepool(|_| {
        // Validate the whole selection before replacing the user's clipboard.
        let urls = paths
            .iter()
            .map(|p| file_object(p))
            .collect::<ResultOf<Vec<_>>>()?;
        let objects = NSArray::from_retained_slice(&urls);
        let board = NSPasteboard::generalPasteboard();
        board.clearContents();
        if !board.writeObjects(&objects) {
            return Err(AppError::Io("Couldn’t copy files to the clipboard.".into()));
        }
        Ok(board.changeCount() as u64)
    })
}

fn file_path(text: &NSString) -> Option<PathBuf> {
    let url = NSURL::URLWithString(text)?;
    if !url.isFileURL() {
        return None;
    }
    if let Some(host) = url.host() {
        let name = host.to_string();
        if !name.is_empty() && !name.eq_ignore_ascii_case("localhost") {
            return None;
        }
    }
    // Finder can supply a reference by file identifier instead of a path.
    let url = if url.isFileReferenceURL() {
        url.filePathURL()?
    } else {
        url
    };
    url.to_file_path().filter(|p| p.is_absolute())
}

pub(crate) fn read_clipboard(_: isize) -> ResultOf<Option<(Vec<PathBuf>, Mode, u64)>> {
    autoreleasepool(|_| {
        let board = NSPasteboard::generalPasteboard();
        let count = board.changeCount() as u64;
        let Some(items) = board.pasteboardItems() else {
            return Ok(None);
        };
        if items.len() > 100_000 {
            return Err(AppError::InvalidLocation(
                "Select up to 100,000 items.".into(),
            ));
        }
        // SAFETY: AppKit exports this immutable file URL type on all supported systems.
        let kind = unsafe { NSPasteboardTypeFileURL };
        let mut paths = Vec::with_capacity(items.len());
        for item in items.iter() {
            if let Some(value) = item.stringForType(kind) {
                let path = file_path(&value).ok_or_else(|| {
                    AppError::InvalidLocation(
                        "A clipboard file has no usable local path. Copy the files again.".into(),
                    )
                })?;
                paths.push(path);
            }
        }
        if board.changeCount() as u64 != count {
            return Err(AppError::Io(
                "The clipboard changed. Try pasting again.".into(),
            ));
        }
        // Finder's copied file URLs never implicitly authorize a move.
        Ok((!paths.is_empty()).then_some((paths, Mode::Copy, count)))
    })
}

pub(crate) fn clear_move(_: isize, expected: u64) -> ResultOf<()> {
    autoreleasepool(|_| {
        let board = NSPasteboard::generalPasteboard();
        if board.changeCount() as u64 == expected {
            board.clearContents();
        }
    });
    Ok(())
}

pub(crate) fn open_with(_: isize, path: &Path) -> ResultOf<()> {
    let choice = Command::new("/usr/bin/osascript")
        .args(["-e", "POSIX path of (choose application as alias)"])
        .output()?;
    if choice.status.success() {
        let name = String::from_utf8_lossy(&choice.stdout);
        let result = Command::new("/usr/bin/open")
            .arg("-a")
            .arg(name.trim())
            .arg("--")
            .arg(path)
            .status()?;
        if !result.success() {
            return Err(AppError::Io("Couldn’t open the file.".into()));
        }
    }
    Ok(())
}
pub(crate) fn native_menu(_: isize, path: &Path) -> ResultOf<()> {
    if !Command::new("/usr/bin/open")
        .arg("-R")
        .arg(path)
        .status()?
        .success()
    {
        return Err(AppError::Io("Couldn’t reveal the file in Finder.".into()));
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn finder_urls_preserve_special_characters_and_exclude_nonlocal_urls() {
        autoreleasepool(|_| {
            let path = Path::new("/Volumes/Example/a #1 % 📷.jpg");
            let url = NSURL::from_file_path(path).unwrap();
            assert_eq!(
                file_path(&url.absoluteString().unwrap()).as_deref(),
                Some(path)
            );
            assert!(file_object(path).is_ok());
            assert!(file_object(Path::new("/a/\0b")).is_err());
            for invalid in [
                "https://example.com/path",
                "file://example.com/etc/a",
                "notes.txt",
            ] {
                assert_eq!(file_path(&NSString::from_str(invalid)), None);
            }
        });
    }
}
