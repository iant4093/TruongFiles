//! Logical sizes. Links are not followed. The same rows feed the table and treemap.
use super::{scan, Index, Source};
use crate::{
    cloud::Cloud,
    db::open_index,
    error::{blocking, AppError, ResultOf},
    vfs::{local, rclone::RcloneProvider, VfsUri},
};
use parking_lot::Mutex;
use rusqlite::{params, OptionalExtension, Transaction};
use serde::Serialize;
use serde_json::json;
use std::{
    collections::{HashMap, HashSet},
    path::Path,
    sync::Arc,
    time::{Duration, Instant},
};
use tauri::{ipc::Channel, Manager, State, WebviewWindow};
use tokio_util::sync::CancellationToken;
use truongfiles_search::Record;

#[derive(Debug, Serialize, Default, Clone, Copy, PartialEq, Eq)]
pub struct Totals {
    bytes: u64,
    files: u64,
    folders: u64,
}
impl Totals {
    fn add(&mut self, other: Totals) {
        self.bytes = self.bytes.saturating_add(other.bytes);
        self.files = self.files.saturating_add(other.files);
        self.folders = self.folders.saturating_add(other.folders);
    }
    fn item(dir: bool, size: u64) -> Self {
        if dir {
            Self {
                folders: 1,
                ..Self::default()
            }
        } else {
            Self {
                bytes: size,
                files: 1,
                folders: 0,
            }
        }
    }
}
fn location(uri: &VfsUri) -> ResultOf<&str> {
    match uri {
        VfsUri::Local { path } | VfsUri::Cloud { path, .. } => Ok(path.as_str()),
        _ => Err(AppError::Unsupported(
            "Choose a local or cloud folder.".into(),
        )),
    }
}
fn child_uri(parent: &VfsUri, path: String) -> VfsUri {
    match parent {
        VfsUri::Cloud { remote, .. } => VfsUri::Cloud {
            remote: remote.clone(),
            path,
        },
        _ => VfsUri::Local { path },
    }
}
fn parent(path: &str) -> Option<&str> {
    Path::new(path).parent()?.to_str()
}
const UPSERT:&str="INSERT INTO dir_stats(root_id,path,total_size,file_count,dir_count,updated_ms)
    VALUES(?1,?2,?3,?4,?5,?6) ON CONFLICT(root_id,path) DO UPDATE SET
    total_size=excluded.total_size,file_count=excluded.file_count,dir_count=excluded.dir_count,updated_ms=excluded.updated_ms";

/// Build a bottom-up rollup in O(entries + folders * log(folders)). On watcher
/// updates, recompute just the affected ancestor chains from their direct children.
pub(super) fn update(
    tx: &Transaction<'_>,
    info: &Source,
    rows: &[Record],
    removed: Option<&[String]>,
    stamp: i64,
    cancel: &CancellationToken,
) -> ResultOf<()> {
    let base = location(&info.uri)?;
    let mut upsert = tx.prepare_cached(UPSERT)?;
    let mut save = |path: &str, n: Totals| -> ResultOf<()> {
        upsert.execute(params![
            info.id,
            path,
            n.bytes.min(i64::MAX as u64) as i64,
            n.files as i64,
            n.folders as i64,
            stamp
        ])?;
        Ok(())
    };
    if let Some(removed) = removed {
        let mut changed = HashSet::new();
        let mut discard =
            tx.prepare_cached("DELETE FROM dir_stats WHERE root_id=?1 AND path=?2")?;
        for path in removed {
            scan::check(cancel)?;
            discard.execute(params![info.id, path])?;
        }
        for path in removed
            .iter()
            .map(String::as_str)
            .chain(rows.iter().map(|r| r.path.as_ref()))
        {
            let mut at = path;
            while at != base {
                let Some(p) = parent(at) else { break };
                if !Path::new(p).starts_with(base) || !changed.insert(p) {
                    break;
                }
                at = p;
            }
        }
        for row in rows.iter().filter(|row| row.size.is_none()) {
            changed.insert(row.path.as_ref());
        }
        let mut changed: Vec<_> = changed.into_iter().collect();
        changed.sort_unstable_by_key(|s| std::cmp::Reverse(s.len()));
        let mut stats=tx.prepare_cached(
            "SELECT COALESCE(SUM(COALESCE(e.size,d.total_size,0)),0),
                    COALESCE(SUM(CASE WHEN e.is_dir THEN COALESCE(d.file_count,0) ELSE 1 END),0),
                    COALESCE(SUM(e.is_dir+COALESCE(d.dir_count,0)),0)
             FROM entries e LEFT JOIN dir_stats d ON e.is_dir=1 AND d.root_id=e.root_id AND d.path=e.path
             WHERE e.root_id=?1 AND e.parent_path=?2")?;
        for path in changed {
            scan::check(cancel)?;
            if path!=base&&!tx.query_row("SELECT EXISTS(SELECT 1 FROM entries WHERE root_id=?1 AND path=?2 AND is_dir=1)",params![info.id,path],|r|r.get::<_,bool>(0))?{continue}
            let value = stats.query_row(params![info.id, path], |r| {
                Ok(Totals {
                    bytes: r.get::<_, i64>(0)?.max(0) as u64,
                    files: r.get::<_, i64>(1)?.max(0) as u64,
                    folders: r.get::<_, i64>(2)?.max(0) as u64,
                })
            })?;
            save(path, value)?;
        }
        return Ok(());
    }
    tx.execute("DELETE FROM dir_stats WHERE root_id=?1", [info.id])?;
    let mut sums = HashMap::<&str, Totals>::new();
    sums.insert(base, Totals::default());
    for row in rows {
        scan::check(cancel)?;
        if row.size.is_none() {
            sums.entry(&row.path).or_default();
        }
        sums.entry(row.parent())
            .or_default()
            .add(Totals::item(row.size.is_none(), row.size.unwrap_or(0)));
    }
    let mut keys: Vec<_> = sums.keys().copied().collect();
    keys.sort_unstable_by_key(|s| std::cmp::Reverse(s.len()));
    for path in keys {
        scan::check(cancel)?;
        let value = sums[path];
        save(path, value)?;
        if path != base {
            if let Some(folder) = parent(path).and_then(|p| sums.get_mut(p)) {
                folder.add(value)
            }
        }
    }
    Ok(())
}

#[derive(Serialize, Debug)]
pub struct Usage {
    pub uri: VfsUri,
    name: String,
    is_dir: bool,
    modified_ms: Option<i64>,
    #[serde(flatten)]
    totals: Totals,
}
#[derive(Serialize, Debug)]
pub struct Breakdown {
    rows: Vec<Usage>,
    totals: Totals,
    indexed_ms: Option<i64>,
    skipped: usize,
}
fn finish(mut rows: Vec<Usage>, indexed_ms: Option<i64>, skipped: usize) -> Breakdown {
    let mut totals = Totals::default();
    for row in &rows {
        totals.add(row.totals);
        totals.folders += u64::from(row.is_dir);
    }
    rows.sort_unstable_by(|a, b| {
        b.totals
            .bytes
            .cmp(&a.totals.bytes)
            .then_with(|| a.name.cmp(&b.name))
    });
    Breakdown {
        rows,
        totals,
        indexed_ms,
        skipped,
    }
}
fn cached(cache: &Path, uri: &VfsUri, cancel: &CancellationToken) -> ResultOf<Option<Breakdown>> {
    let Ok(path) = location(uri) else {
        return Ok(None);
    };
    let normalized;
    let path = if matches!(uri, VfsUri::Local { .. }) {
        normalized = scan::native_key(path);
        normalized.as_str()
    } else {
        path
    };
    let db = open_index(cache)?;
    let mut sources = super::cache::load(cache)?;
    sources.retain(|s| super::query::matches_scope(&s.uri, uri));
    sources.sort_by_key(|s| std::cmp::Reverse(location(&s.uri).map_or(0, |s| s.len())));
    for source in sources {
        let tx = db.unchecked_transaction()?;
        let stamp = tx
            .query_row(
                "SELECT updated_ms FROM dir_stats WHERE root_id=?1 AND path=?2",
                params![source.id, path],
                |r| r.get::<_, i64>(0),
            )
            .optional()?;
        if stamp.is_none() {
            continue;
        }
        let mut stmt=tx.prepare(
            "SELECT e.path,e.name,e.is_dir,COALESCE(e.size,d.total_size,0),
                    CASE WHEN e.is_dir THEN COALESCE(d.file_count,0) ELSE 1 END,COALESCE(d.dir_count,0),e.modified_ms
                    FROM entries e LEFT JOIN dir_stats d ON e.is_dir=1 AND d.root_id=e.root_id AND d.path=e.path
                    WHERE e.root_id=?1 AND e.parent_path=?2")?;
        let records = stmt.query_map(params![source.id, path], |row| {
            Ok(Usage {
                uri: child_uri(uri, row.get(0)?),
                name: row.get(1)?,
                is_dir: row.get(2)?,
                modified_ms: row.get(6)?,
                totals: Totals {
                    bytes: row.get::<_, i64>(3)?.max(0) as u64,
                    files: row.get::<_, i64>(4)?.max(0) as u64,
                    folders: row.get::<_, i64>(5)?.max(0) as u64,
                },
            })
        })?;
        let mut rows = Vec::new();
        for record in records {
            scan::check(cancel)?;
            rows.push(record?);
        }
        return Ok(Some(finish(rows, stamp, 0)));
    }
    Ok(None)
}

#[derive(Serialize, Clone, Default)]
pub struct ScanProgress {
    entries: u64,
    folders: u64,
    bytes: u64,
    skipped: usize,
}
struct Scan<'a> {
    cancel: &'a CancellationToken,
    output: Option<&'a Channel<ScanProgress>>,
    last: Instant,
    progress: ScanProgress,
    totals_only: bool,
    items: HashMap<String, Usage>,
}
impl<'a> Scan<'a> {
    fn new(cancel: &'a CancellationToken, output: Option<&'a Channel<ScanProgress>>) -> Self {
        Self {
            cancel,
            output,
            last: Instant::now(),
            progress: ScanProgress::default(),
            totals_only: false,
            items: HashMap::new(),
        }
    }
    fn entry(
        &mut self,
        first: &str,
        nested: bool,
        dir: bool,
        size: u64,
        modified_ms: Option<i64>,
        uri: impl FnOnce() -> ResultOf<VfsUri>,
    ) -> ResultOf<()> {
        scan::check(self.cancel)?;
        if !self.totals_only {
            // Most entries are descendants of a few top-level directories.
            // Reuse the row and skip a second hash lookup for those entries.
            let row = if let Some(row) = self.items.get_mut(first) {
                row
            } else {
                self.items.entry(first.to_owned()).or_insert(Usage {
                    uri: uri()?,
                    name: first.to_owned(),
                    is_dir: nested || dir,
                    modified_ms: None,
                    totals: Totals::default(),
                })
            };
            if !nested {
                row.modified_ms = modified_ms;
            }
            if nested || !dir {
                row.totals.add(Totals::item(dir, size));
            }
        }
        if dir {
            self.progress.folders += 1;
        }
        self.progress.entries += 1;
        if !dir {
            self.progress.bytes = self.progress.bytes.saturating_add(size);
        }
        if self.last.elapsed() >= Duration::from_millis(120) {
            if let Some(output) = self.output {
                output.send(self.progress.clone())?;
            }
            self.last = Instant::now();
        }
        Ok(())
    }
    fn local(&mut self, base: &Path) -> ResultOf<()> {
        use jwalk::{Parallelism, WalkDir};
        let meta = std::fs::symlink_metadata(base)?;
        if !meta.is_dir() || local::link(&meta) || local::offline(&meta) {
            return Err(AppError::InvalidLocation(
                "Choose a downloaded folder outside of a link.".into(),
            ));
        }
        drop(std::fs::read_dir(base)?);
        let token = self.cancel.clone();
        let walker = WalkDir::new(base)
            .parallelism(if self.totals_only {
                // A selection can include thousands of small folders.
                // Reuse this worker instead of starting a pool for each.
                Parallelism::Serial
            } else {
                Parallelism::RayonNewPool(2)
            })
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
                for item in children.iter_mut().flatten() {
                    if item.file_type().is_dir()
                        && item
                            .metadata()
                            .map_or(true, |m| local::link(&m) || local::offline(&m))
                    {
                        item.read_children_path = None;
                    }
                }
            });
        for next in walker {
            scan::check(self.cancel)?;
            let Ok(entry) = next else {
                self.progress.skipped += 1;
                continue;
            };
            if entry.depth() == 0 {
                continue;
            }
            let path = entry.path();
            let Ok(m) = std::fs::symlink_metadata(&path) else {
                self.progress.skipped += 1;
                continue;
            };
            if local::link(&m) || !(m.is_dir() || m.is_file()) {
                self.progress.skipped += 1;
                continue;
            }
            if local::offline(&m) && m.is_dir() {
                self.progress.skipped += 1;
            }
            let Some(first) = path
                .strip_prefix(base)
                .ok()
                .and_then(|rel| rel.iter().next())
                .and_then(|s| s.to_str())
            else {
                self.progress.skipped += 1;
                continue;
            };
            let modified = if entry.depth() == 1 {
                local::modified_ms(&m)
            } else {
                None
            };
            self.entry(
                first,
                entry.depth() > 1,
                m.is_dir(),
                m.len(),
                modified,
                || local::uri(&base.join(first)),
            )?;
        }
        scan::check(self.cancel)
    }
    fn remote(&mut self, provider: &RcloneProvider, uri: &VfsUri) -> ResultOf<()> {
        let base = crate::vfs::rclone::Remote::parse(uri)?;
        let prefix = if base.path.is_empty() {
            String::new()
        } else {
            format!("{}/", base.path)
        };
        let found = provider.list(uri, true, self.cancel, |page| {
            for item in page {
                let VfsUri::Cloud { path, .. } = item.uri else {
                    continue;
                };
                let Some(relative) = path.strip_prefix(&prefix) else {
                    continue;
                };
                let (first, nested) = relative
                    .split_once('/')
                    .map_or((relative, false), |(name, _)| (name, true));
                if !item.is_dir && item.size.is_none() {
                    self.progress.skipped += 1;
                }
                self.entry(
                    first,
                    nested,
                    item.is_dir,
                    item.size.unwrap_or(0),
                    item.modified_ms,
                    || Ok(base.child(first)?.uri()),
                )?;
            }
            Ok(())
        })?;
        self.progress.skipped += found.skipped;
        Ok(())
    }
    /// Count descendants without retaining a row per file. The list in
    /// Properties already accounts for the selected top-level items.
    fn measure(mut self, folders: &[VfsUri], provider: &RcloneProvider) -> ResultOf<ScanProgress> {
        self.totals_only = true;
        for uri in folders {
            scan::check(self.cancel)?;
            uri.validate()?;
            if matches!(uri, VfsUri::Cloud { .. }) {
                self.remote(provider, uri)?;
            } else {
                self.local(&local::native(uri)?)?;
            }
        }
        scan::check(self.cancel)?;
        Ok(self.progress)
    }

    fn finish(self) -> Breakdown {
        finish(
            self.items.into_values().collect(),
            None,
            self.progress.skipped,
        )
    }
}

#[derive(Serialize)]
pub struct Quota {
    used: Option<u64>,
    total: Option<u64>,
    free: Option<u64>,
}
#[tauri::command]
pub async fn cloud_quota(cloud: State<'_, Cloud>, remote: String) -> ResultOf<Quota> {
    let service = cloud.inner().clone();
    blocking(move || {
        let rc = service.client()?;
        rc.require_account(&remote)?;
        let info = rc.call("operations/about", json!({"fs":format!("{remote}:")}))?;
        let amount = |key: &str| info[key].as_u64();
        Ok(Quota {
            used: amount("used"),
            total: amount("total"),
            free: amount("free"),
        })
    })
    .await
}

#[derive(Default, Clone)]
pub(crate) struct Scans(Arc<Mutex<HashMap<String, (u64, CancellationToken)>>>);
impl Scans {
    pub(crate) fn stop(&self, label: &str, request: Option<u64>) {
        let mut live = self.0.lock();
        // Keep the most recent id until window close. A cancellation can
        // arrive before the corresponding scan starts on the worker.
        if let Some(request) = request {
            if live.get(label).is_some_and(|(id, _)| *id > request) {
                return;
            }
            let stopped = CancellationToken::new();
            stopped.cancel();
            if let Some((_, token)) = live.insert(label.to_owned(), (request, stopped)) {
                token.cancel();
            }
        } else if let Some((_, token)) = live.remove(label) {
            token.cancel();
        }
    }
    fn begin(&self, label: &str, request: u64) -> ResultOf<CancellationToken> {
        let token = CancellationToken::new();
        let mut live = self.0.lock();
        if live.get(label).is_some_and(|(id, _)| *id >= request) {
            return Err(AppError::Cancelled(
                "A newer storage scan is active.".into(),
            ));
        }
        if let Some((_, old)) = live.insert(label.into(), (request, token.clone())) {
            old.cancel();
        }
        Ok(token)
    }
}
#[tauri::command]
pub fn storage_cancel(window: WebviewWindow, request: u64) {
    window.state::<Scans>().stop(window.label(), Some(request))
}
#[tauri::command]
pub async fn storage_measure(
    window: WebviewWindow,
    folders: Vec<VfsUri>,
    request: u64,
    on_progress: Channel<ScanProgress>,
) -> ResultOf<ScanProgress> {
    let scans = window.state::<Scans>().inner().clone();
    let files = RcloneProvider(window.state::<Cloud>().inner().clone());
    let token = scans.begin(window.label(), request)?;
    blocking(move || Scan::new(&token, Some(&on_progress)).measure(&folders, &files)).await
}

#[tauri::command]
pub async fn storage_analyze(
    window: WebviewWindow,
    uri: VfsUri,
    request: u64,
    fresh: bool,
    on_progress: Channel<ScanProgress>,
) -> ResultOf<Breakdown> {
    uri.validate()?;
    let scans = window.state::<Scans>().inner().clone();
    let cache = window.state::<Index>().cache.clone();
    let files = RcloneProvider(window.state::<Cloud>().inner().clone());
    let token = scans.begin(window.label(), request)?;
    blocking(move || {
        if !fresh {
            if let Ok(Some(snapshot)) = cached(&cache.path, &uri, &token) {
                return Ok(snapshot);
            }
        }
        let mut scan = Scan::new(&token, Some(&on_progress));
        if matches!(uri, VfsUri::Cloud { .. }) {
            scan.remote(&files, &uri)?;
        } else {
            scan.local(&local::native(&uri)?)?;
        }
        Ok(scan.finish())
    })
    .await
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::index::cache;
    use std::fs;
    #[test]
    fn storage_walk_matches_actual_logical_lengths_and_cached_deltas() {
        let cache = tempfile::tempdir().unwrap();
        let src = tempfile::tempdir().unwrap();
        let root = src.path();
        let uri = local::uri(root).unwrap();
        fs::create_dir_all(root.join("Photos/Originals")).unwrap();
        fs::create_dir_all(root.join("Empty")).unwrap();
        fs::write(root.join("Photos/cover.jpg"), [1u8; 105]).unwrap();
        let nested = root.join("Photos/Originals/negative.bin");
        fs::write(&nested, [3u8; 4096]).unwrap();
        fs::write(root.join(".notes"), [0u8; 4]).unwrap();
        let token = CancellationToken::new();
        let mut live = Scan::new(&token, None);
        live.local(root).unwrap();
        let usage = live.finish();
        let expected: u64 = walkdir::WalkDir::new(root)
            .into_iter()
            .flatten()
            .filter(|e| e.file_type().is_file())
            .map(|e| e.metadata().unwrap().len())
            .sum();
        assert_eq!(
            usage.totals,
            Totals {
                bytes: expected,
                files: 3,
                folders: 3
            }
        );
        assert_eq!(usage.rows[0].name, "Photos");
        assert_eq!(
            usage.rows[0].totals,
            Totals {
                bytes: 4201,
                files: 2,
                folders: 1
            }
        );
        assert_eq!(usage.rows.last().unwrap().name, "Empty");
        let store = cache::Store::new(cache.path().to_owned());
        let id = cache::save(cache.path(), &uri, "Local", &[], false).unwrap();
        let info = Source::new(id, uri.clone(), "Local".into(), vec![], false);
        let rows =
            scan::collect(root, Arc::new(scan::rules(&[]).unwrap()), &token, |_| {}).unwrap();
        cache::publish(&store, &info, &rows, None, &token).unwrap();
        let get = |uri: &VfsUri| cached(cache.path(), uri, &token).unwrap().unwrap();
        let saved = get(&uri);
        assert_eq!(saved.totals, usage.totals);
        for (memory, snapshot) in usage.rows.iter().zip(&saved.rows) {
            let original = local::stat(&root.join(&memory.name)).unwrap();
            assert!(original.modified_ms.is_some());
            assert_eq!(memory.modified_ms, original.modified_ms);
            assert_eq!(snapshot.modified_ms, original.modified_ms);
        }
        assert!(saved.indexed_ms.is_some());
        let photos = local::uri(&root.join("Photos")).unwrap();
        assert_eq!(get(&photos).totals.bytes, 4201);
        let path = nested.to_str().unwrap().to_owned();
        fs::write(&nested, b"2").unwrap();
        cache::publish(
            &store,
            &info,
            &[scan::single(&nested).unwrap()],
            Some(std::slice::from_ref(&path)),
            &token,
        )
        .unwrap();
        assert_eq!(get(&photos).totals.bytes, 106);
        assert_eq!(get(&uri).totals.bytes, 110);
        cache::publish(&store, &info, &[], Some(&[path]), &token).unwrap();
        assert_eq!(
            get(&uri).totals,
            Totals {
                bytes: 109,
                files: 2,
                folders: 3
            }
        );
        token.cancel();
        assert!(Scan::new(&token, None).local(root).is_err());
    }
    #[test]
    fn measuring_folders_includes_only_their_descendants_and_obeys_cancel() {
        let src = tempfile::tempdir().unwrap();
        let root = src.path();
        let first = root.join("photos");
        let second = root.join("docs");
        fs::create_dir_all(first.join("nested")).unwrap();
        fs::create_dir_all(second.join("empty")).unwrap();
        fs::write(first.join("nested/photo.png"), [0; 2000]).unwrap();
        fs::write(second.join("file.txt"), b"text").unwrap();
        fs::write(root.join("unselected.txt"), [0; 99]).unwrap();
        let provider = RcloneProvider(Cloud::fixture(root));
        let folders = [local::uri(&first).unwrap(), local::uri(&second).unwrap()];
        let token = CancellationToken::new();
        let stats = Scan::new(&token, None)
            .measure(&folders, &provider)
            .unwrap();
        assert_eq!(
            (stats.folders, stats.entries, stats.bytes, stats.skipped),
            (2, 4, 2004, 0)
        );
        token.cancel();
        assert!(matches!(
            Scan::new(&token, None).measure(&folders, &provider),
            Err(AppError::Cancelled(_))
        ));
    }

    #[test]
    fn storage_newer_scan_survives_late_cancellation() {
        let scans = Scans::default();
        scans.stop("left", Some(0));
        assert!(scans.begin("left", 0).is_err());
        let initial = scans.begin("left", 1).unwrap();
        let current = scans.begin("left", 2).unwrap();
        scans.stop("left", Some(1));
        assert!(initial.is_cancelled());
        assert!(!current.is_cancelled());
        scans.stop("left", None);
        assert!(current.is_cancelled());
    }
    #[test]
    #[ignore = "requires staged rclone"]
    fn storage_cloud_rollup_matches_live_and_indexed_sizes() {
        let tmp = tempfile::tempdir().unwrap();
        let service = Cloud::fixture(tmp.path());
        let rc = service.connect(true).unwrap();
        rc.call(
            "config/create",
            json!({"name":"Storage","type":"memory","parameters":{},"opt":{"nonInteractive":true}}),
        )
        .unwrap();
        let provider = RcloneProvider(service);
        let uri = |path: &str| VfsUri::Cloud {
            remote: "Storage".into(),
            path: path.into(),
        };
        provider
            .write_bytes(&uri("bucket/Photo.jpg"), b"abcdef", false)
            .unwrap();
        provider
            .write_bytes(&uri("bucket/Documents/Notes"), b"1234", false)
            .unwrap();
        let token = CancellationToken::new();
        let mut scan = Scan::new(&token, None);
        scan.remote(&provider, &uri("bucket")).unwrap();
        let live = scan.finish();
        assert_eq!(
            live.totals,
            Totals {
                bytes: 10,
                files: 2,
                folders: 1
            }
        );
        let docs = Scan::new(&token, None)
            .measure(&[uri("bucket/Documents")], &provider)
            .unwrap();
        assert_eq!(
            (docs.folders, docs.entries, docs.bytes, docs.skipped),
            (0, 1, 4, 0)
        );
        let id = cache::save(tmp.path(), &uri("bucket"), "Storage", &[], false).unwrap();
        let info = Source::new(id, uri("bucket"), "Storage".into(), vec![], false);
        let rows =
            crate::index::cloud_sync::collect(&provider, &info.uri, &[], &token, |_| {}).unwrap();
        cache::publish(
            &cache::Store::new(tmp.path().to_owned()),
            &info,
            &rows,
            None,
            &token,
        )
        .unwrap();
        assert_eq!(
            cached(tmp.path(), &info.uri, &token)
                .unwrap()
                .unwrap()
                .totals,
            live.totals
        );
        provider.0.shutdown();
    }
}
