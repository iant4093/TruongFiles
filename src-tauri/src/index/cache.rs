use super::{scan, Source};
use crate::{
    db::open_index,
    error::{AppError, ResultOf},
    vfs::VfsUri,
};
use rusqlite::{params, Connection, OptionalExtension};
use std::{
    collections::{HashMap, HashSet},
    path::{Path, PathBuf},
};
use tokio_util::sync::CancellationToken;
use truongfiles_search::Record;

// SQLite has one writer. Collect files and stage rows independently,
// then serialize only the commit and changes to the configured roots.
// A slow publish no longer makes a second writer miss its busy timeout.
pub(super) struct Store {
    pub path: PathBuf,
    pub edits: parking_lot::Mutex<()>,
}
impl Store {
    pub fn new(path: PathBuf) -> Self {
        Self {
            path,
            edits: Default::default(),
        }
    }
}

pub fn key(uri: &VfsUri) -> ResultOf<String> {
    serde_json::to_string(uri).map_err(|e| AppError::Database(e.to_string()))
}
pub fn save(
    cache: &Path,
    uri: &VfsUri,
    label: &str,
    ignore: &[String],
    content: bool,
) -> ResultOf<i64> {
    let mut conn = open_index(cache)?;
    let db = conn.transaction_with_behavior(rusqlite::TransactionBehavior::Immediate)?;
    let kind = if matches!(uri, VfsUri::Cloud { .. }) {
        "cloud"
    } else {
        "local"
    };
    let patterns = serde_json::to_string(ignore).map_err(|e| AppError::Database(e.to_string()))?;
    let json = key(uri)?;
    let prior = db
        .query_row(
            "SELECT ignore_globs FROM roots WHERE uri_json=?1",
            [&json],
            |row| row.get::<_, String>(0),
        )
        .optional()?;
    let reset = prior.is_some_and(|before| before != patterns);
    let id = db.query_row(
        "INSERT INTO roots(uri_json,kind,label,ignore_globs,content) VALUES(?1,?2,?3,?4,?5)
         ON CONFLICT(uri_json) DO UPDATE SET ignore_globs=excluded.ignore_globs,
             content=excluded.content, last_scan=CASE WHEN ?6 THEN NULL ELSE roots.last_scan END
         RETURNING id",
        params![json, kind, label, patterns, content, reset],
        |r| r.get(0),
    )?;
    if reset {
        // The previous list can contain names and text now explicitly
        // excluded. Retire it even if the replacement scan cannot finish.
        db.execute("DELETE FROM entries WHERE root_id=?1", [id])?;
        db.execute("DELETE FROM dir_stats WHERE root_id=?1", [id])?;
    } else if !content {
        db.execute(
            "DELETE FROM documents WHERE rowid IN (SELECT id FROM entries WHERE root_id=?1)",
            [id],
        )?;
    }
    db.commit()?;
    Ok(id)
}
pub fn load(cache: &Path) -> ResultOf<Vec<Source>> {
    let db = open_index(cache)?;
    let mut query = db.prepare(
        "SELECT id,uri_json,label,ignore_globs,content,last_scan FROM roots ORDER BY id",
    )?;
    let rows = query.query_map([], |r| {
        Ok((
            r.get(0)?,
            r.get::<_, String>(1)?,
            r.get(2)?,
            r.get::<_, String>(3)?,
            r.get(4)?,
            r.get(5)?,
        ))
    })?;
    let mut result = Vec::new();
    for row in rows {
        let (id, json, label, patterns, content, last_scan) = row?;
        let Ok(uri) = serde_json::from_str::<VfsUri>(&json) else {
            continue;
        };
        if uri.validate().is_err() {
            continue;
        }
        let mut info = Source::new(
            id,
            uri,
            label,
            serde_json::from_str(&patterns).unwrap_or_default(),
            content,
        );
        info.last_scan = last_scan;
        result.push(info);
    }
    Ok(result)
}

pub fn entries(cache: &Path, id: i64, cancel: &CancellationToken) -> ResultOf<Vec<Record>> {
    scan::check(cancel)?;
    let db = open_index(cache)?;
    let mut query = db.prepare("SELECT path,size,modified_ms FROM entries WHERE root_id=?1")?;
    let rows = query.query_map([id], |r| {
        Ok(Record::new(
            r.get(0)?,
            r.get::<_, Option<i64>>(1)?.map(|s| s as u64),
            r.get(2)?,
        ))
    })?;
    let mut result = Vec::new();
    for row in rows {
        scan::check(cancel)?;
        result.push(row?);
    }
    Ok(result)
}

fn stage(
    db: &mut Connection,
    rows: &[Record],
    content: bool,
    cancel: &CancellationToken,
) -> ResultOf<()> {
    db.execute_batch("CREATE TEMP TABLE incoming(parent TEXT,path TEXT PRIMARY KEY,name TEXT,dir INTEGER,size INTEGER,modified INTEGER,ext TEXT,body TEXT) WITHOUT ROWID")?;
    let tx = db.transaction()?;
    {
        let mut query =
            tx.prepare("INSERT OR REPLACE INTO incoming VALUES(?1,?2,?3,?4,?5,?6,?7,?8)")?;
        for row in rows {
            scan::check(cancel)?;
            let text = if content { scan::text(row) } else { None };
            let ext = row
                .name()
                .rsplit_once('.')
                .map(|(_, ext)| ext.to_ascii_lowercase());
            query.execute(params![
                row.parent(),
                row.path.as_ref(),
                row.name(),
                row.size.is_none(),
                row.size.map(|n| n.min(i64::MAX as u64) as i64),
                row.modified,
                ext,
                text
            ])?;
        }
    }
    tx.commit()?;
    Ok(())
}

fn update_documents(
    tx: &rusqlite::Transaction<'_>,
    id: i64,
    cancel: &CancellationToken,
) -> ResultOf<usize> {
    // Compare actual bodies, including NULL for unsupported/unavailable
    // files. Preserved mtimes and equal-length edits must still be found.
    // Drive the lookup from incoming so a one-file watcher event only
    // probes one entry, even when the index has hundreds of thousands.
    tx.execute(
        "CREATE TEMP TABLE changed_docs AS
                SELECT e.id, i.path FROM incoming i
                CROSS JOIN entries e ON e.root_id=?1 AND e.path=i.path
                LEFT JOIN documents d ON d.rowid=e.id
                WHERE i.body IS NOT d.body",
        [id],
    )?;
    scan::check(cancel)?;
    tx.execute(
        "DELETE FROM documents WHERE rowid IN (SELECT id FROM changed_docs)",
        [],
    )?;
    let writes = tx.execute(
        "INSERT INTO documents(rowid,body)
                SELECT c.id,i.body FROM changed_docs c
                CROSS JOIN incoming i ON i.path=c.path
                WHERE i.body IS NOT NULL;",
        [],
    )?;
    Ok(writes)
}

pub fn publish(
    cache: &Store,
    info: &Source,
    rows: &[Record],
    removed: Option<&[String]>,
    cancel: &CancellationToken,
) -> ResultOf<i64> {
    let normalized;
    let removed = match removed {
        Some(paths)
            if cfg!(windows)
                && matches!(info.uri, VfsUri::Local { .. })
                && paths.iter().any(|s| s.contains('/')) =>
        {
            normalized = paths
                .iter()
                .map(|s| scan::native_key(s))
                .collect::<Vec<_>>();
            Some(normalized.as_slice())
        }
        other => other,
    };
    scan::check(cancel)?;
    let mut db = open_index(&cache.path)?;
    stage(&mut db, rows, info.content, cancel)?;
    let _edit = cache.edits.lock();
    scan::check(cancel)?;
    let tx = db.transaction_with_behavior(rusqlite::TransactionBehavior::Immediate)?;
    scan::check(cancel)?;
    let id = info.id;
    if let Some(removed) = removed {
        // A watcher lists the previous subtree as removed and supplies
        // current rows separately. Preserve the IDs of paths still present.
        let mut stmt = tx.prepare(
            "DELETE FROM entries WHERE root_id=?1 AND path=?2
            AND NOT EXISTS (SELECT 1 FROM incoming WHERE path=?2)",
        )?;
        for path in removed {
            scan::check(cancel)?;
            stmt.execute(params![id, path])?;
        }
    } else {
        tx.execute("DELETE FROM entries WHERE root_id=?1 AND NOT EXISTS (SELECT 1 FROM incoming WHERE incoming.path=entries.path)",[id])?;
    }
    scan::check(cancel)?;
    tx.execute("INSERT INTO entries(root_id,parent_path,path,name,is_dir,size,modified_ms,ext)
        SELECT ?1,parent,path,name,dir,size,modified,ext FROM incoming WHERE true
        ON CONFLICT(root_id,path) DO UPDATE SET size=excluded.size,modified_ms=excluded.modified_ms,is_dir=excluded.is_dir
        WHERE entries.modified_ms IS NOT excluded.modified_ms OR entries.size IS NOT excluded.size OR entries.is_dir<>excluded.is_dir",[id])?;
    if info.content {
        update_documents(&tx, id, cancel)?;
    }
    let stamp = tx.query_row(
        "UPDATE roots SET last_scan=unixepoch()*1000 WHERE id=?1 RETURNING last_scan",
        [id],
        |r| r.get(0),
    )?;
    super::storage::update(&tx, info, rows, removed, stamp, cancel)?;
    scan::check(cancel)?;
    tx.commit()?;
    Ok(stamp)
}

// Group full-text hits once per root. Name filtering can then borrow the
// path from the search arena instead of allocating a String for every entry.
pub fn content_matches(
    cache: &Path,
    word: &str,
    cancel: &CancellationToken,
) -> ResultOf<HashMap<i64, HashSet<String>>> {
    let mut groups = HashMap::<i64, HashSet<String>>::new();
    if word.is_empty() {
        return Ok(groups);
    }
    scan::check(cancel)?;
    let db = open_index(cache)?;
    let mut stmt=db.prepare("SELECT e.root_id,e.path FROM documents JOIN entries e ON e.id=documents.rowid JOIN roots r ON r.id=e.root_id WHERE documents MATCH ?1 AND r.content=1")?;
    let escaped = format!("\"{}\"*", word.replace('"', "\"\""));
    let mut rows = stmt.query([escaped])?;
    while let Some(record) = rows.next()? {
        scan::check(cancel)?;
        groups
            .entry(record.get(0)?)
            .or_default()
            .insert(record.get(1)?);
    }
    Ok(groups)
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::vfs::local;

    #[test]
    fn updating_ignores_discards_previous_results_even_if_the_next_scan_stops() {
        let dir = tempfile::tempdir().unwrap();
        let store = Store::new(dir.path().to_owned());
        let uri = local::uri(dir.path()).unwrap();
        let id = save(dir.path(), &uri, "docs", &[], true).unwrap();
        let info = load(dir.path()).unwrap().remove(0);
        let token = CancellationToken::new();
        let path = dir.path().join("draft.md");
        std::fs::write(&path, "beginning").unwrap();
        publish(&store, &info, &[scan::single(&path).unwrap()], None, &token).unwrap();
        assert_eq!(save(dir.path(), &uri, "docs", &[], true).unwrap(), id);
        assert_eq!(entries(dir.path(), id, &token).unwrap().len(), 1);
        assert!(!content_matches(dir.path(), "begin", &token)
            .unwrap()
            .is_empty());
        let ignored = vec!["draft.*".to_string()];
        assert_eq!(save(dir.path(), &uri, "docs", &ignored, true).unwrap(), id);
        let info = load(dir.path()).unwrap().remove(0);
        assert_eq!(info.ignore, ignored);
        assert!(info.last_scan.is_none());
        assert!(entries(dir.path(), id, &token).unwrap().is_empty());
        assert!(content_matches(dir.path(), "begin", &token)
            .unwrap()
            .is_empty());
        assert_eq!(
            open_index(dir.path())
                .unwrap()
                .query_row("SELECT count(*) FROM dir_stats", [], |r| r.get::<_, i64>(0))
                .unwrap(),
            0
        );
    }
    #[test]
    fn text_refresh_compares_bytes_and_opt_out_removes_stored_content() {
        let dir = tempfile::tempdir().unwrap();
        let store = Store::new(dir.path().to_owned());
        let uri = local::uri(dir.path()).unwrap();
        let id = save(dir.path(), &uri, "docs", &[], true).unwrap();
        let info = load(dir.path()).unwrap().remove(0);
        let token = CancellationToken::new();
        let file = dir.path().join("alpha.md");
        let second = dir.path().join("second.txt");
        std::fs::write(&file, "apple").unwrap();
        std::fs::write(&second, "banana").unwrap();
        let rows = [scan::single(&file).unwrap(), scan::single(&second).unwrap()];
        publish(&store, &info, &rows, None, &token).unwrap();
        let lookup = |word: &str| content_matches(dir.path(), word, &token).unwrap();
        let unchanged_id = || {
            open_index(dir.path())
                .unwrap()
                .query_row(
                    "SELECT id FROM entries WHERE path=?1",
                    [rows[0].path.as_ref()],
                    |r| r.get::<_, i64>(0),
                )
                .unwrap()
        };
        let before = unchanged_id();
        let changes = || {
            let mut db = open_index(dir.path()).unwrap();
            stage(&mut db, &rows, true, &token).unwrap();
            let tx = db.transaction().unwrap();
            let writes = update_documents(&tx, id, &token).unwrap();
            tx.rollback().unwrap();
            writes
        };
        assert_eq!(changes(), 0);
        // Supply the original metadata. Size and timestamp alone cannot
        // identify an unchanged file after an external edit.
        std::fs::write(&file, "grape").unwrap();
        assert_eq!(changes(), 1);
        publish(
            &store,
            &info,
            &rows[..1],
            Some(&[rows[0].path.to_string()]),
            &token,
        )
        .unwrap();
        assert_eq!(unchanged_id(), before);
        assert!(lookup("apple").is_empty());
        assert_eq!(lookup("grape")[&id].len(), 1);
        assert_eq!(lookup("banana")[&id].len(), 1);
        assert_eq!(changes(), 0);
        std::fs::write(&file, b"a\0bcd").unwrap();
        publish(&store, &info, &rows, None, &token).unwrap();
        assert!(lookup("grape").is_empty());
        assert_eq!(lookup("banana")[&id].len(), 1);
        assert_eq!(save(dir.path(), &uri, "docs", &[], false).unwrap(), id);
        assert!(lookup("banana").is_empty());
        let total = open_index(dir.path())
            .unwrap()
            .query_row("SELECT count(*) FROM documents", [], |r| r.get::<_, i64>(0))
            .unwrap();
        assert_eq!(total, 0);
    }

    #[test]
    fn published_rows_rebuild_from_cache_and_content_is_opt_in() {
        let tmp = tempfile::tempdir().unwrap();
        let dir = tmp.path();
        let store = Store::new(dir.to_owned());
        let path = dir.join("report.txt");
        std::fs::write(&path, "elephants crossing a river").unwrap();
        let uri = local::uri(dir).unwrap();
        let id = save(dir, &uri, "test", &[], false).unwrap();
        let mut root = load(dir).unwrap().remove(0);
        let rows = vec![scan::single(&path).unwrap()];
        let token = CancellationToken::new();
        publish(&store, &root, &rows, None, &token).unwrap();
        assert_eq!(entries(dir, id, &token).unwrap().len(), 1);
        assert!(content_matches(dir, "ele", &token).unwrap().is_empty());
        save(dir, &uri, "test", &[], true).unwrap();
        root.content = true;
        publish(&store, &root, &rows, None, &token).unwrap();
        assert_eq!(content_matches(dir, "ele", &token).unwrap()[&id].len(), 1);
        assert!(content_matches(dir, "crossing a riv", &token).unwrap()[&id]
            .contains(path.to_str().unwrap()));
        assert!(content_matches(dir, "river crossing", &token)
            .unwrap()
            .is_empty());
        publish(
            &store,
            &root,
            &[],
            Some(&[rows[0].path.to_string()]),
            &token,
        )
        .unwrap();
        assert!(content_matches(dir, "ele", &token).unwrap().is_empty());
        assert_eq!(entries(dir, id, &token).unwrap().len(), 0);
    }
}
