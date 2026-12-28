//! Request the kind, size and timestamp with each name. Per-result metadata
//! calls through the Windows share are prohibitively slow on a large tree.
use super::scan;
use crate::{
    error::{blocking, AppError, ResultOf},
    platform::locations::wsl_exe,
    vfs::{local, VfsUri},
};
use std::{path::Path, process::Stdio, sync::Arc, time::Duration};
use tokio::io::{AsyncBufReadExt, AsyncReadExt, BufReader};
use tokio_util::sync::CancellationToken;
use truongfiles_search::Record;

const MAX_ENTRIES: usize = 500_000;
const MAX_ROW: u64 = 64 * 1024;
const STALL: Duration = Duration::from_secs(12);

fn timestamp(raw: &str) -> Option<i64> {
    // GNU find emits decimal seconds with sub-nanosecond padding. Avoid
    // floating point rounding into the next millisecond.
    let (seconds, fraction) = raw.split_once(['.', ',']).unwrap_or((raw, ""));
    if !fraction.bytes().all(|b| b.is_ascii_digit()) {
        return None;
    }
    let mut digits = fraction.bytes().chain(std::iter::repeat(b'0'));
    let ms = (0..3).fold(0, |n, _| {
        n * 10 + i64::from(digits.next().unwrap_or(b'0') - b'0')
    });
    let whole = seconds.parse::<i64>().ok()?.checked_mul(1000)?;
    whole.checked_add(if seconds.starts_with('-') { -ms } else { ms })
}

fn decode(root: &str, data: &[u8]) -> Option<Record> {
    let mut fields = std::str::from_utf8(data).ok()?.splitn(4, ' ');
    let kind = fields.next()?;
    let bytes = fields.next()?.parse::<u64>().ok()?;
    let modified = timestamp(fields.next()?)?;
    let path = fields.next()?;
    // Only return descendants that can be addressed unambiguously over UNC.
    let relative = path
        .strip_prefix(root.trim_end_matches('/'))?
        .strip_prefix('/')?;
    if relative
        .split('/')
        .any(|s| matches!(s, "" | "." | "..") || s.contains(['\\', ':', '\0']))
    {
        return None;
    }
    let size = match kind {
        "f" => Some(bytes),
        "d" => None,
        _ => return None,
    };
    Some(Record::new(path.to_owned(), size, Some(modified)))
}

fn stalled(_: tokio::time::error::Elapsed) -> AppError {
    AppError::Io(
        "The Linux distribution stopped responding. Check the folder and try again.".into(),
    )
}

async fn find(
    distro: &str,
    path: &str,
    progress: &mut impl FnMut(usize),
) -> ResultOf<Option<Vec<Record>>> {
    // A failed --cd can leave WSL in the inherited working directory.
    // Use an absolute starting point, including when the folder disappeared.
    let mut child = tokio::process::Command::new(wsl_exe())
        .args([
            "-d",
            distro,
            "--cd",
            "/",
            "--exec",
            "/usr/bin/find",
            path,
            "-mindepth",
            "1",
            "-xdev",
            "(",
            "-name",
            ".git",
            "-o",
            "-path",
            "*/node_modules/.cache",
            "-o",
            "-name",
            ".truongfiles-*",
            ")",
            "-prune",
            "-o",
            "(",
            "-type",
            "f",
            "-o",
            "-type",
            "d",
            ")",
            "-printf",
            r"%y %s %T@ %p\0",
        ])
        .creation_flags(0x08000000)
        .stdin(Stdio::null())
        .stdout(Stdio::piped())
        .stderr(Stdio::null())
        .kill_on_drop(true)
        .spawn()?;
    let pipe = child
        .stdout
        .take()
        .ok_or_else(|| AppError::Io("Missing Linux search output.".into()))?;
    let mut output = BufReader::with_capacity(64 * 1024, pipe);
    let mut data = vec![];
    let mut rows = vec![];
    loop {
        data.clear();
        let n = tokio::time::timeout(
            STALL,
            (&mut output).take(MAX_ROW + 1).read_until(0, &mut data),
        )
        .await
        .map_err(stalled)??;
        if n == 0 {
            break;
        }
        if n as u64 > MAX_ROW || data.pop() != Some(0) {
            // WSL itself can write a diagnostic to stdout.
            return Ok(None);
        }
        if let Some(row) = decode(path, &data) {
            if rows.len() == MAX_ENTRIES {
                return Err(scan::limit_error(MAX_ENTRIES));
            }
            rows.push(row);
            if rows.len() % 500 == 0 {
                progress(rows.len());
            }
        }
    }
    let status = tokio::time::timeout(STALL, child.wait())
        .await
        .map_err(stalled)??;
    // find also returns a non-zero status when some subdirectories are
    // inaccessible. Keep its accessible matches, as for local searches.
    Ok((status.success() || !rows.is_empty()).then_some(rows))
}

pub(super) async fn collect(
    uri: &VfsUri,
    stop: &CancellationToken,
    mut progress: impl FnMut(usize) + Send + 'static,
) -> ResultOf<Vec<Record>> {
    let native = local::native(uri)?;
    let VfsUri::Wsl { distro, linux_path } = uri else {
        return Err(AppError::InvalidLocation("Choose a Linux folder.".into()));
    };
    if distro.starts_with('-') {
        return Err(AppError::InvalidLocation(
            "Invalid distribution name.".into(),
        ));
    }
    let root = linux_path.trim_end_matches('/');
    let path = if root.is_empty() { "/" } else { root };
    let cancel = stop.clone();
    tokio::select! {
        biased;
        _ = stop.cancelled() => Err(AppError::Cancelled("Search stopped.".into())),
        result = async move {
            if let Some(rows) = find(distro, path, &mut progress).await? {
                return Ok(rows);
            }
            // Minimal distributions may not ship GNU find. The share is also
            // authoritative for missing or inaccessible folders.
            blocking(move || {
                let rules = scan::rules(&[".git".into()])?;
                let mut rows = scan::collect_limited(&native, Arc::new(rules), &cancel, progress, MAX_ENTRIES)?;
                for row in &mut rows {
                    scan::check(&cancel)?;
                    let VfsUri::Wsl { linux_path, .. } = local::uri(Path::new(row.path.as_ref()))? else {
                        return Err(AppError::InvalidLocation("Unexpected Linux search path.".into()));
                    };
                    *row = Record::new(linux_path, row.size, row.modified);
                }
                Ok(rows)
            }).await
        } => result
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn files_and_directories_retain_metadata_and_exact_unicode_paths() {
        let file = decode(
            "/tmp/ab/",
            "f 26 1798417439.0441952950 /tmp/ab/Đà Nẵng\nnew.txt".as_bytes(),
        )
        .unwrap();
        assert_eq!(file.name(), "Đà Nẵng\nnew.txt");
        assert_eq!(file.modified, Some(1798417439044));
        assert_eq!(file.size, Some(26));
        let dir = decode("/", b"d 4096 1720000000.9999999990 /Pictures").unwrap();
        assert_eq!(dir.name(), "Pictures");
        assert_eq!(dir.size, None);
        assert_eq!(dir.modified, Some(1720000000999));
        assert_eq!(decode("/", b"f 0 1,1 /empty file").unwrap().size, Some(0));
        assert_eq!(timestamp("1,1"), Some(1100));
        assert_eq!(timestamp("-0.025"), Some(-25));
    }

    #[test]
    fn ignores_invalid_or_out_of_scope_linux_rows() {
        for data in [
            "f 0 1 /tmp/abc/a",
            "f 0 1 /tmp/ab/../a",
            "f 0 1 /tmp/ab/./a",
            "f 0 1 /tmp/ab//child",
            "f 0 1 /tmp/ab/a:b",
            "f 0 1 /tmp/ab/sub\\name",
            "l 0 1 /tmp/ab/link",
            "f ? 1 /tmp/ab/bad",
            "f 0 nan /tmp/ab/bad",
            "d 1 1 /tmp/ab",
            "message from WSL",
        ] {
            assert!(decode("/tmp/ab", data.as_bytes()).is_none(), "{data}");
        }
    }

    #[tokio::test]
    async fn cancelled_queries_stop_before_starting_a_distribution() {
        let stop = CancellationToken::new();
        stop.cancel();
        let root = VfsUri::Wsl {
            distro: "Test".into(),
            linux_path: "/".into(),
        };
        assert!(matches!(
            collect(&root, &stop, |_| {}).await,
            Err(AppError::Cancelled(_))
        ));
    }

    #[tokio::test]
    #[ignore = "requires an explicit isolated WSL fixture on Windows"]
    async fn real_linux_fixture_and_missing_directory() {
        let Ok(folder) = std::env::var("TRUONGFILES_WSL_FIXTURE") else {
            return;
        };
        let uri = local::uri(Path::new(&folder)).unwrap();
        let VfsUri::Wsl { distro, linux_path } = &uri else {
            panic!("expected a WSL test folder")
        };
        assert!(linux_path.starts_with("/var/tmp/truongfiles-fixture-"));
        let rows = find(distro, linux_path, &mut |_| {})
            .await
            .unwrap()
            .unwrap();
        assert_eq!(rows.len(), 3);
        assert!(rows
            .iter()
            .any(|r| r.name() == "Pictures" && r.size.is_none()));
        assert!(rows
            .iter()
            .any(|r| r.name() == "Đà Nẵng.txt" && r.size == Some(26) && r.modified.is_some()));
        let missing = local::uri(&Path::new(&folder).join("absent")).unwrap();
        assert!(collect(&missing, &CancellationToken::new(), |_| {})
            .await
            .is_err());
    }
}
