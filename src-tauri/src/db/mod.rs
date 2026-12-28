//! Open from a blocking worker. Migrations and their version stamps commit together.
use crate::error::AppError;
use rusqlite::{params, Connection, TransactionBehavior};
use std::collections::BTreeMap;
use std::path::Path;
use std::time::Duration;

pub type Layouts = BTreeMap<usize, String>;
const STATE_MIGRATIONS: &[&str] = &[include_str!("schema.sql")];
const INDEX_MIGRATIONS: &[&str] = &[
    include_str!("index.sql"),
    include_str!("search_settings.sql"),
];

fn open(path: &Path, migrations: &[&str]) -> Result<Connection, AppError> {
    let mut db = Connection::open(path)?;
    db.busy_timeout(Duration::from_secs(3))?;
    db.pragma_update(None, "foreign_keys", true)?;
    db.pragma_update(None, "journal_mode", "WAL")?;
    db.pragma_update(None, "synchronous", "NORMAL")?;
    migrate(&mut db, migrations)?;
    Ok(db)
}

fn migrate(db: &mut Connection, migrations: &[&str]) -> Result<(), AppError> {
    if db.pragma_query_value(None, "user_version", |r| r.get::<_, u32>(0))? as usize
        == migrations.len()
    {
        return Ok(());
    }
    let tx = db.transaction_with_behavior(TransactionBehavior::Immediate)?;
    let version = tx.pragma_query_value(None, "user_version", |row| row.get::<_, u32>(0))? as usize;
    if version > migrations.len() {
        return Err(AppError::Database(
            "This database requires a newer version of TruongFiles.".into(),
        ));
    }
    for (index, sql) in migrations.iter().enumerate().skip(version) {
        tx.execute_batch(sql)?;
        tx.pragma_update(None, "user_version", (index + 1) as i64)?;
    }
    tx.commit()?;
    Ok(())
}

pub struct Database(pub(crate) Connection);

impl Database {
    pub fn open(data: &Path) -> Result<Self, AppError> {
        open(&data.join("truongfiles.sqlite3"), STATE_MIGRATIONS).map(Self)
    }

    pub fn load_layouts(&self) -> Result<Layouts, AppError> {
        let mut query = self
            .0
            .prepare("SELECT slot,layout FROM sessions ORDER BY slot")?;
        let rows = query.query_map([], |row| Ok((row.get::<_, u32>(0)? as usize, row.get(1)?)))?;
        Ok(rows.collect::<rusqlite::Result<_>>()?)
    }

    pub fn save_layouts(&mut self, layouts: &Layouts) -> Result<(), AppError> {
        let tx = self.0.transaction()?;
        tx.execute("DELETE FROM sessions", [])?;
        {
            let mut insert = tx.prepare("INSERT INTO sessions (slot,layout) VALUES (?1,?2)")?;
            for (slot, layout) in layouts {
                insert.execute(params![*slot as i64, layout])?;
            }
        }
        tx.commit()?;
        Ok(())
    }
}

pub fn open_index(cache: &Path) -> Result<Connection, AppError> {
    open(&cache.join("search.sqlite3"), INDEX_MIGRATIONS)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn durable_layouts_are_atomic_and_versioned() {
        let dir = tempfile::tempdir().unwrap();
        let mut db = Database::open(dir.path()).unwrap();
        let layouts = Layouts::from([(0, "{}".into()), (2, r#"{"split":true}"#.into())]);
        db.save_layouts(&layouts).unwrap();
        assert!(db
            .save_layouts(&Layouts::from([(1, "not json".into())]))
            .is_err());
        drop(db);
        let db = Database::open(dir.path()).unwrap();
        assert_eq!(db.load_layouts().unwrap(), layouts);
        let mode: String =
            db.0.pragma_query_value(None, "journal_mode", |row| row.get(0))
                .unwrap();
        assert_eq!(mode, "wal");
    }

    #[test]
    fn migration_rolls_back_on_error_and_rejects_newer_schemas() {
        let mut db = Connection::open_in_memory().unwrap();
        assert!(migrate(&mut db, &["CREATE TABLE abc(x);", "invalid sql"]).is_err());
        migrate(&mut db, &["CREATE TABLE abc(x);"]).unwrap();
        assert!(migrate(&mut db, &[]).is_err());
    }

    #[test]
    fn search_metadata_follows_updates_and_root_removal() {
        let dir = tempfile::tempdir().unwrap();
        let db = open_index(dir.path()).unwrap();
        let matches = |term| {
            db.query_row(
                "SELECT count(*) FROM entries_fts WHERE entries_fts MATCH ?1",
                [term],
                |row| row.get::<_, i64>(0),
            )
            .unwrap()
        };
        db.execute_batch("INSERT INTO roots(id,uri_json,kind,label,last_scan) VALUES(1,'{}','local','Test',NULL);
            INSERT INTO entries(root_id,parent_path,path,name,is_dir) VALUES(1,'/','/foo','foo',0);").unwrap();
        assert_eq!(matches("foo"), 1);
        db.execute("UPDATE entries SET name='bar',path='/bar'", [])
            .unwrap();
        assert_eq!(matches("foo"), 0);
        assert_eq!(matches("bar"), 1);
        db.execute("DELETE FROM roots", []).unwrap();
        assert_eq!(matches("bar"), 0);
    }
}
