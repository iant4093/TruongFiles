use crate::{
    error::{blocking, AppError, ResultOf},
    vfs::VfsUri,
};
use std::path::PathBuf;

#[cfg(any(windows, test))]
pub(super) fn decode_wsl(stdout: &[u8]) -> Vec<String> {
    let text = String::from_utf16_lossy(
        &stdout
            .chunks_exact(2)
            .map(|p| u16::from_le_bytes([p[0], p[1]]))
            .collect::<Vec<_>>(),
    );
    text.lines()
        .map(|line| {
            line.trim_matches(|c: char| c.is_whitespace() || matches!(c, '\0' | '\u{feff}'))
        })
        .filter(|name| {
            !name.is_empty()
                && !name.starts_with('-')
                && !name.contains(['\\', '/', ':', '\0'])
                && !matches!(*name, "." | "..")
        })
        .map(str::to_string)
        .collect()
}

pub fn hidden(cmd: &mut std::process::Command) {
    #[cfg(windows)]
    {
        use std::os::windows::process::CommandExt;
        cmd.creation_flags(0x08000000);
    }
    #[cfg(not(windows))]
    let _ = cmd;
}

#[cfg(target_os = "windows")]
pub fn wsl_exe() -> PathBuf {
    PathBuf::from(std::env::var_os("SystemRoot").unwrap_or_else(|| "C:\\Windows".into()))
        .join("System32")
        .join("wsl.exe")
}

#[cfg(target_os = "windows")]
fn distros() -> ResultOf<Vec<VfsUri>> {
    let mut cmd = std::process::Command::new(wsl_exe());
    hidden(&mut cmd);
    let out = cmd.args(["-l", "-q"]).output()?;
    if !out.status.success() {
        return Err(AppError::Unsupported(
            "Windows Subsystem for Linux is unavailable.".into(),
        ));
    }
    Ok(decode_wsl(&out.stdout)
        .into_iter()
        .map(|distro| VfsUri::Wsl {
            distro,
            linux_path: "/".into(),
        })
        .collect())
}

#[cfg(target_os = "windows")]
fn network() -> ResultOf<Vec<VfsUri>> {
    use ::windows::Win32::{
        Foundation::{ERROR_NO_MORE_ITEMS, ERROR_SUCCESS, HANDLE},
        NetworkManagement::WNet::*,
    };
    let mut handle = HANDLE::default();
    let mut shares = Vec::new();
    // SAFETY: WNet enumerates only connected disks. The buffer has pointer
    // alignment. Copy strings before refilling the buffer or closing the handle.
    unsafe {
        let result = WNetOpenEnumW(
            RESOURCE_CONNECTED,
            RESOURCETYPE_DISK,
            RESOURCEUSAGE_NONE,
            None,
            &mut handle,
        );
        if result != ERROR_SUCCESS {
            return Err(AppError::Io(
                std::io::Error::from_raw_os_error(result.0 as i32).to_string(),
            ));
        }
        let mut buf = vec![0usize; 8192];
        loop {
            let mut bytes = std::mem::size_of_val(buf.as_slice()) as u32;
            let mut count = u32::MAX;
            let result = WNetEnumResourceW(handle, &mut count, buf.as_mut_ptr().cast(), &mut bytes);
            if result == ERROR_NO_MORE_ITEMS || count == 0 {
                break;
            }
            if result != ERROR_SUCCESS
                || count as usize
                    > std::mem::size_of_val(buf.as_slice()) / std::mem::size_of::<NETRESOURCEW>()
            {
                break;
            }
            for item in
                std::slice::from_raw_parts(buf.as_ptr().cast::<NETRESOURCEW>(), count as usize)
            {
                if !item.lpRemoteName.is_null() {
                    if let Ok(path) = item.lpRemoteName.to_string() {
                        let uri = VfsUri::Local { path };
                        if uri.validate().is_ok() && !shares.contains(&uri) {
                            shares.push(uri);
                        }
                    }
                }
            }
        }
        let _ = WNetCloseEnum(handle);
    }
    Ok(shares)
}
#[cfg(target_os = "macos")]
fn network() -> ResultOf<Vec<VfsUri>> {
    let mut paths = vec![];
    for item in std::fs::read_dir(PathBuf::from("/Volumes"))?.flatten() {
        if let Ok(uri) = crate::vfs::local::uri(&item.path()) {
            paths.push(uri);
        }
    }
    Ok(paths)
}

#[tauri::command]
pub async fn system_locations(kind: String) -> ResultOf<Vec<VfsUri>> {
    blocking(move || match kind.as_str() {
        #[cfg(windows)]
        "linux" => distros(),
        "network" => network(),
        _ => Err(AppError::Unsupported(
            "This location isn’t available on this system.".into(),
        )),
    })
    .await
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn utf16_distributions_strip_bom_nulls_and_space() {
        let data: Vec<_> = "\u{feff}Ubuntu\0\r\n 日本語 \0\r\n\0\n..\nBad/Name"
            .encode_utf16()
            .flat_map(u16::to_le_bytes)
            .collect();
        assert_eq!(decode_wsl(&data), ["Ubuntu", "日本語"]);
    }
}
