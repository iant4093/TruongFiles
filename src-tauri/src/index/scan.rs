use crate::{
    error::{AppError, ResultOf},
    vfs::local,
};
use globset::{GlobBuilder, GlobSet, GlobSetBuilder};
use jwalk::{Parallelism, WalkDir};
use std::{fs, io::Read, path::Path, sync::Arc};
use tokio_util::sync::CancellationToken;
use truongfiles_search::Record;

pub fn rules(extra: &[String]) -> ResultOf<GlobSet> {
    if extra.len() > 128 || extra.iter().any(|s| s.len() > 512) {
        return Err(AppError::InvalidLocation(
            "Use up to 128 short ignore patterns.".into(),
        ));
    }
    let mut builder = GlobSetBuilder::new();
    for s in [
        "$RECYCLE.BIN",
        "System Volume Information",
        ".git/objects",
        "node_modules/.cache",
        ".Trashes",
        ".Spotlight-V100",
        ".fseventsd",
        ".truongfiles-*",
        ".TruongFiles-Trash",
    ]
    .into_iter()
    .chain(extra.iter().map(String::as_str))
    {
        let text = s.trim().trim_matches('/').replace('\\', "/");
        if text.is_empty() {
            continue;
        }
        let pattern = if text.starts_with("**/") {
            text
        } else {
            format!("**/{text}")
        };
        let glob = GlobBuilder::new(&pattern)
            .case_insensitive(cfg!(windows))
            .literal_separator(true)
            .build()
            .map_err(|e| AppError::InvalidLocation(e.to_string()))?;
        builder.add(glob);
    }
    builder
        .build()
        .map_err(|e| AppError::InvalidLocation(e.to_string()))
}

/// Explorer accepts either separator, including mixed separators. SQLite
/// treats separators literally, so watcher events and walks need one key.
pub fn native_key(path: &str) -> String {
    if cfg!(windows) && path.contains('/') {
        path.replace('/', r"\")
    } else {
        path.to_owned()
    }
}
fn make_row(path: &Path, meta: &fs::Metadata) -> Option<Record> {
    if local::link(meta) || !(meta.is_file() || meta.is_dir()) {
        return None;
    }
    let modified = local::modified_ms(meta);
    Some(Record::new(
        native_key(path.to_str()?),
        meta.is_file().then_some(meta.len()),
        modified,
    ))
}

pub fn text(file: &Record) -> Option<String> {
    const MAX: u64 = 128 * 1024;
    let size = file.size?;
    if size == 0 || size > MAX {
        return None;
    }
    let (_, suffix) = file.name().rsplit_once('.')?;
    if file.name().starts_with('.')
        || !matches!(
            suffix.to_ascii_lowercase().as_str(),
            "txt"
                | "md"
                | "rst"
                | "srt"
                | "csv"
                | "tsv"
                | "rs"
                | "py"
                | "go"
                | "tsx"
                | "jsx"
                | "css"
                | "htm"
                | "html"
                | "js"
                | "ts"
                | "c"
                | "cpp"
                | "h"
        )
    {
        return None;
    }
    let path = Path::new(file.path.as_ref());
    let meta = fs::symlink_metadata(path).ok()?;
    if !meta.is_file() || meta.len() != size || local::offline(&meta) || local::link(&meta) {
        return None;
    }
    // If a file grows between enumeration and indexing, never publish
    // a prefix of it as though the entire document were within the limit.
    let mut s = String::with_capacity(size as usize);
    fs::File::open(path)
        .ok()?
        .take(size + 1)
        .read_to_string(&mut s)
        .ok()?;
    (s.len() as u64 == size && !s.contains('\0')).then_some(s)
}

pub fn check(cancel: &CancellationToken) -> ResultOf<()> {
    if cancel.is_cancelled() {
        return Err(AppError::Cancelled("Search stopped.".into()));
    }
    Ok(())
}

pub fn collect(
    path: &Path,
    filters: Arc<GlobSet>,
    cancel: &CancellationToken,
    progress: impl FnMut(usize),
) -> ResultOf<Vec<Record>> {
    collect_limited(path, filters, cancel, progress, usize::MAX)
}

pub(super) fn limit_error(limit: usize) -> AppError {
    AppError::LargeFile(format!(
        "More than {limit} entries. Search a smaller folder."
    ))
}

pub(super) fn collect_limited(
    path: &Path,
    filters: Arc<GlobSet>,
    cancel: &CancellationToken,
    mut progress: impl FnMut(usize),
    limit: usize,
) -> ResultOf<Vec<Record>> {
    check(cancel)?;
    let meta = fs::symlink_metadata(path)?;
    if local::link(&meta) || local::offline(&meta) {
        return Err(AppError::Unsupported(
            "Choose a downloaded folder, outside any links.".into(),
        ));
    }
    if meta.is_file() {
        return Ok(make_row(path, &meta).into_iter().collect());
    }
    if !meta.is_dir() {
        return Err(AppError::Unsupported("Choose a folder.".into()));
    }
    // Detect a missing mount or an inaccessible root before replacing cached results.
    drop(fs::read_dir(path)?);
    let token = cancel.clone();
    let walker = WalkDir::new(path)
        .parallelism(Parallelism::RayonNewPool(2))
        .skip_hidden(false)
        .follow_links(false)
        .process_read_dir(move |depth, _, _, children| {
            if token.is_cancelled() {
                children.clear();
                return;
            }
            if depth.is_none() {
                return;
            }
            children.retain_mut(|item| {
                let Ok(entry) = item else {
                    return false;
                };
                if entry.file_type().is_symlink() || filters.is_match(entry.path()) {
                    return false;
                }
                if entry.file_type().is_dir() {
                    let Ok(metadata) = entry.metadata() else {
                        return false;
                    };
                    if local::link(&metadata) {
                        return false;
                    }
                    if local::offline(&metadata) {
                        entry.read_children_path = None;
                    }
                }
                true
            });
        });
    let mut rows = Vec::new();
    for result in walker {
        check(cancel)?;
        let Ok(entry) = result else {
            continue;
        };
        if entry.depth() == 0 {
            continue;
        }
        if let Ok(meta) = entry.metadata() {
            if let Some(row) = make_row(&entry.path(), &meta) {
                if rows.len() == limit {
                    return Err(limit_error(limit));
                }
                rows.push(row);
                if rows.len() % 500 == 0 {
                    progress(rows.len());
                }
            }
        }
    }
    check(cancel)?;
    Ok(rows)
}

pub fn single(path: &Path) -> Option<Record> {
    make_row(path, &fs::symlink_metadata(path).ok()?)
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn text_index_rechecks_file_size_and_never_keeps_a_prefix() {
        let tmp = tempfile::tempdir().unwrap();
        let path = tmp.path().join("sized.txt");
        fs::write(&path, "tiny").unwrap();
        let old = single(&path).unwrap();
        fs::write(&path, [b'a'; 128 * 1024]).unwrap();
        assert!(text(&old).is_none());
        let max = single(&path).unwrap();
        assert_eq!(text(&max).unwrap().len(), 128 * 1024);
        fs::write(&path, vec![b'a'; 128 * 1024 + 1]).unwrap();
        assert!(text(&max).is_none());
        assert!(text(&single(&path).unwrap()).is_none());
        fs::write(&path, "a").unwrap();
        assert!(text(&old).is_none());
    }

    #[test]
    fn ignores_build_noise_opt_out_and_large_content() {
        let tmp = tempfile::tempdir().unwrap();
        for name in [".git/objects", "node_modules/.cache", "skip", "notes"] {
            let p = tmp.path().join(name);
            fs::create_dir_all(&p).unwrap();
            fs::write(p.join("sample.txt"), "a test").unwrap();
        }
        let token = CancellationToken::new();
        let rows = collect(
            tmp.path(),
            Arc::new(rules(&["skip".to_string()]).unwrap()),
            &token,
            |_| {},
        )
        .unwrap();
        let files: Vec<_> = rows.iter().filter(|r| r.size.is_some()).collect();
        assert_eq!(files.len(), 1);
        assert_eq!(text(files[0]).unwrap(), "a test");
        token.cancel();
        assert!(collect(tmp.path(), Arc::new(rules(&[]).unwrap()), &token, |_| {}).is_err());
    }
}
