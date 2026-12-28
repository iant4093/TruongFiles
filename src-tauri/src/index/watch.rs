use super::{cache, scan, Root};
use crate::error::{blocking, AppError, ResultOf};
use globset::GlobSet;
use notify::{EventKind, RecommendedWatcher, RecursiveMode, Watcher};
use std::{
    collections::HashSet,
    path::{Path, PathBuf},
    sync::{
        atomic::{AtomicBool, Ordering},
        Arc,
    },
    time::Duration,
};
use tauri::AppHandle;
use tokio::sync::mpsc;

pub(super) struct Watch {
    _watcher: RecommendedWatcher,
    rx: mpsc::Receiver<Vec<PathBuf>>,
    overflow: Arc<AtomicBool>,
}
pub(super) fn begin(path: &Path) -> Option<Watch> {
    if path.to_string_lossy().starts_with(r"\\") {
        return None;
    }
    let (tx, rx) = mpsc::channel(128);
    let overflow = Arc::new(AtomicBool::new(false));
    let full = overflow.clone();
    let mut watcher = notify::recommended_watcher(move |event: notify::Result<notify::Event>| {
        let paths = match event {
            Ok(e) if matches!(e.kind, EventKind::Access(_)) => return,
            Ok(e) if !e.need_rescan() => e.paths,
            _ => vec![],
        };
        if tx.try_send(paths).is_err() {
            full.store(true, Ordering::Release);
        }
    })
    .ok()?;
    watcher.watch(path, RecursiveMode::Recursive).ok()?;
    Some(Watch {
        _watcher: watcher,
        rx,
        overflow,
    })
}

pub(super) fn listen(
    mut watch: Watch,
    app: AppHandle,
    root: Arc<Root>,
    cache: Arc<cache::Store>,
    base: PathBuf,
    filters: Arc<GlobSet>,
) {
    tauri::async_runtime::spawn(async move {
        loop {
            let batch = tokio::select! {
                _=root.cancel.cancelled()=>break,
                event=watch.rx.recv()=>match event{Some(v)=>v,None=>break}
            };
            tokio::time::sleep(Duration::from_millis(450)).await;
            let mut full = batch.is_empty();
            let mut paths: HashSet<_> = batch.into_iter().collect();
            while let Ok(next) = watch.rx.try_recv() {
                full |= next.is_empty();
                paths.extend(next);
            }
            if root.cancel.is_cancelled() {
                break;
            }
            full |= watch.overflow.swap(false, Ordering::AcqRel)
                || paths.len() > 1000
                || paths.contains(&base);
            let (base, task, cache, ignore) =
                (base.clone(), root.clone(), cache.clone(), filters.clone());
            let result = blocking(move || refresh(&base, &task, &cache, ignore, paths, full)).await;
            root.finish(result, &app, None);
        }
        tauri::async_runtime::spawn_blocking(move || drop(watch));
    });
}

fn refresh(
    base: &Path,
    root: &Root,
    cache: &cache::Store,
    filters: Arc<GlobSet>,
    mut paths: HashSet<PathBuf>,
    full: bool,
) -> ResultOf<()> {
    let info = root.info.lock().clone();
    if full {
        let rows = scan::collect(base, filters, &root.cancel, |_| {})?;
        let time = cache::publish(cache, &info, &rows, None, &root.cancel)?;
        root.replace_rows(truongfiles_search::Arena::tracked(rows));
        root.info.lock().last_scan = Some(time);
        return Ok(());
    }
    paths.retain(|p| {
        p.starts_with(base)
            && !p.starts_with(&cache.path)
            && !p
                .ancestors()
                .take_while(|a| *a != base)
                .any(|a| filters.is_match(a))
    });
    let parents = paths.clone();
    paths.retain(|p| !p.ancestors().skip(1).any(|part| parents.contains(part)));
    if paths.is_empty() {
        return Ok(());
    }
    let mut incoming = vec![];
    for path in &paths {
        scan::check(&root.cancel)?;
        match std::fs::symlink_metadata(path) {
            Ok(meta) if !crate::vfs::local::link(&meta) => {
                if let Some(row) = scan::single(path) {
                    incoming.push(row);
                }
                if meta.is_dir() && !crate::vfs::local::offline(&meta) {
                    incoming.extend(scan::collect(path, filters.clone(), &root.cancel, |_| {})?);
                }
            }
            Err(e) if e.kind() != std::io::ErrorKind::NotFound => return Err(AppError::from(e)),
            _ => {}
        }
    }
    let mut removed = Vec::new();
    {
        let rows = root.rows.read();
        for path in &paths {
            scan::check(&root.cancel)?;
            if let Some(path) = path.to_str() {
                rows.subtree(
                    &scan::native_key(path),
                    std::path::MAIN_SEPARATOR,
                    &mut removed,
                );
            }
        }
    }
    let time = cache::publish(cache, &info, &incoming, Some(&removed), &root.cancel)?;
    scan::check(&root.cancel)?;
    root.rows.write().update_paths(&removed, incoming);
    root.info.lock().last_scan = Some(time);
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::{index::Source, vfs::local};
    use std::{collections::BTreeMap, fs};
    use truongfiles_search::Record;

    #[test]
    fn changed_paths_keep_live_names_sqlite_and_text_results_in_sync() {
        let cache_dir = tempfile::tempdir().unwrap();
        let scratch = tempfile::tempdir().unwrap();
        let cache = cache_dir.path();
        let base = scratch.path();
        let store = cache::Store::new(cache.to_owned());
        let path = base.join("DCIM");
        let sibling = base.join("DCIM-old");
        fs::create_dir_all(path.join("Photos")).unwrap();
        fs::create_dir_all(&sibling).unwrap();
        let a = path.join("Photos/Ảnh.txt");
        fs::write(&a, "oldterm").unwrap();
        fs::write(sibling.join("other.txt"), "retained").unwrap();
        let uri = local::uri(base).unwrap();
        let id = cache::save(cache, &uri, "Local", &[], true).unwrap();
        let root = Root::new(Source::new(id, uri, "Local".into(), vec![], true));
        let ignore = Arc::new(scan::rules(&[]).unwrap());
        let apply = |paths: Vec<PathBuf>, full: bool| {
            refresh(
                base,
                &root,
                &store,
                ignore.clone(),
                paths.into_iter().collect(),
                full,
            )
            .unwrap();
            let names = |rows: &[Record]| {
                rows.iter()
                    .map(|r| (r.path.to_string(), r.size))
                    .collect::<BTreeMap<_, _>>()
            };
            let direct = scan::collect(base, ignore.clone(), &root.cancel, |_| {}).unwrap();
            let disk = cache::entries(cache, id, &root.cancel).unwrap();
            assert_eq!(names(&root.rows.read()), names(&direct));
            assert_eq!(names(&disk), names(&direct));
        };
        apply(vec![], true);
        let hits = |term| {
            cache::content_matches(cache, term, &root.cancel)
                .unwrap()
                .remove(&id)
                .unwrap_or_default()
        };
        assert_eq!(hits("oldterm").len(), 1);
        fs::write(&a, "newterm here").unwrap();
        apply(vec![a], false);
        assert!(hits("oldterm").is_empty());
        assert_eq!(hits("newterm").len(), 1);
        let dst = base.join("Camera");
        fs::rename(&path, &dst).unwrap();
        apply(vec![path, dst.clone(), dst.join("Photos")], false);
        assert!(hits("newterm")
            .iter()
            .all(|p| Path::new(p).starts_with(&dst)));
        assert_eq!(hits("newterm").len(), 1);
        assert_eq!(hits("retained").len(), 1);
        let file = dst.join("Photos/Ảnh.txt");
        fs::remove_file(&file).unwrap();
        apply(vec![file], false);
        assert!(hits("newterm").is_empty());
    }
}
