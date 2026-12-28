//! All functions here run on blocking workers. A named destination appears
//! only after writing the entire file or tree to a sibling staging area.
pub(crate) use super::review::{local_version, remote_version, TransferPolicy};
use crate::{
    db::Database,
    error::{AppError, ResultOf},
    jobs::Job,
    platform::rename_new,
    vfs::{
        local::{self, safe_name},
        ConflictPolicy, DeleteMode,
    },
};
use rusqlite::{params, OptionalExtension};
use serde::{Deserialize, Serialize};
use sha2::{Digest, Sha256};
use std::{
    fs::{self, File, Metadata},
    io::{ErrorKind, Read},
    path::{Path, PathBuf},
    time::SystemTime,
};
use tempfile::NamedTempFile;
use walkdir::WalkDir;
#[cfg(test)]
#[path = "ops_tests.rs"]
mod tests;

pub fn existing(path: &Path) -> ResultOf<Option<Metadata>> {
    match fs::symlink_metadata(path) {
        Ok(m) => Ok(Some(m)),
        Err(e) if e.kind() == ErrorKind::NotFound => Ok(None),
        Err(e) => Err(e.into()),
    }
}

pub fn leaf(path: &Path) -> ResultOf<&str> {
    let name = path.file_name().and_then(|v| v.to_str()).ok_or_else(|| {
        AppError::InvalidLocation("A volume or share root cannot be changed.".into())
    })?;
    safe_name(name)?;
    Ok(name)
}

pub fn parent(path: &Path) -> ResultOf<&Path> {
    path.parent()
        .ok_or_else(|| AppError::InvalidLocation("Choose a parent folder.".into()))
}

pub fn destination(path: &Path, policy: ConflictPolicy, is_dir: bool) -> ResultOf<Option<PathBuf>> {
    leaf(path)?;
    let Some(old) = existing(path)? else {
        return Ok(Some(path.into()));
    };
    match policy {
        ConflictPolicy::Skip => Ok(None),
        ConflictPolicy::Overwrite
            if !local::link(&old) && !local::offline(&old) && old.is_file() && !old.permissions().readonly() && !is_dir =>
        {
            Ok(Some(path.into()))
        }
        ConflictPolicy::Overwrite => Err(AppError::Conflict(
            "Folders, links, read-only and online-only items can’t be replaced. Choose Keep both or Skip."
                .into(),
        )),
        ConflictPolicy::AutoRename => {
            let file = leaf(path)?;
            let (stem, suffix) = local::name_parts(file, is_dir);
            for number in 2..=100_000 {
                let new = path.with_file_name(format!("{stem} ({number}){suffix}"));
                if existing(&new)?.is_none() {
                    return Ok(Some(new));
                }
            }
            Err(AppError::Conflict(
                "No available name. Rename the file and try again.".into(),
            ))
        }
    }
}

pub fn staging(path: &Path) -> ResultOf<NamedTempFile> {
    leaf(path)?;
    Ok(tempfile::Builder::new()
        .prefix(".truongfiles-")
        .tempfile_in(parent(path)?)?)
}

/// Re-check after flushing, especially on slow volumes. A disappeared file is
/// a change too. Permission to replace it cannot be used to recreate it.
pub(crate) fn check_replacement(path: &Path, expected: &Stamp) -> ResultOf<()> {
    let safe = existing(path)?.is_some_and(|meta| {
        meta.is_file()
            && !local::link(&meta)
            && !local::offline(&meta)
            && !meta.permissions().readonly()
            && Stamp::from(&meta) == *expected
    });
    if !safe {
        return Err(AppError::Conflict(format!(
            "“{}” changed or is no longer writable. Refresh before trying again.",
            leaf(path)?
        )));
    }
    Ok(())
}

pub(crate) fn publish_path(staged: &Path, target: &Path, prior: Option<&Stamp>) -> ResultOf<()> {
    if let Some(expected) = prior {
        check_replacement(target, expected)?;
        fs::rename(staged, target)?;
    } else {
        rename_new(staged, target)?;
    }
    Ok(())
}

pub fn commit(file: NamedTempFile, path: &Path, expected: Option<&Stamp>) -> ResultOf<()> {
    file.as_file().sync_all()?;
    if let Some(prior) = expected {
        check_replacement(path, prior)?;
        file.persist(path).map_err(|e| e.error)?;
    } else {
        file.persist_noclobber(path).map_err(|e| e.error)?;
    }
    Ok(())
}

pub fn delete(path: &Path, mode: DeleteMode) -> ResultOf<()> {
    delete_checked(path, mode, None)
}

pub(crate) fn delete_checked(
    path: &Path,
    mode: DeleteMode,
    expected: Option<&Stamp>,
) -> ResultOf<()> {
    leaf(path)?;
    let meta = fs::symlink_metadata(path)?;
    if expected.is_some_and(|before| *before != Stamp::from(&meta)) {
        return Err(AppError::Conflict(format!(
            "“{}” changed during removal. It was left in place. Refresh before trying again.",
            leaf(path)?
        )));
    }
    match mode {
        DeleteMode::Trash => {
            if path.to_string_lossy().starts_with(r"\\") {
                return Err(AppError::Unsupported(
                    "This share has no local Recycle Bin. The item was left in place.".into(),
                ));
            }
            trash::delete(path)
                .map_err(|e| AppError::Io(format!("Couldn’t move the item to the Trash. {e}")))?;
        }
        DeleteMode::PermanentConfirmed => {
            if meta.is_dir() && !local::link(&meta) {
                fs::remove_dir_all(path)?;
            } else {
                fs::remove_file(path)?;
            }
        }
    }
    Ok(())
}

#[derive(Clone, Serialize, Deserialize, PartialEq, Eq, Debug, Hash)]
pub struct Stamp {
    size: u64,
    modified: Option<SystemTime>,
    created: Option<SystemTime>,
    directory: bool,
    link: bool,
}

impl From<&Metadata> for Stamp {
    fn from(meta: &Metadata) -> Self {
        Self {
            size: meta.len(),
            modified: meta.modified().ok(),
            created: meta.created().ok(),
            directory: meta.is_dir(),
            link: local::link(meta),
        }
    }
}

pub fn stamp(path: &Path) -> ResultOf<Stamp> {
    Ok(Stamp::from(&fs::symlink_metadata(path)?))
}

#[derive(Debug, Serialize, Deserialize)]
pub struct Reverse {
    current: PathBuf,
    previous: Option<PathBuf>,
    fingerprint: Stamp,
    #[serde(default)]
    grouped: bool,
}
impl Reverse {
    pub fn capture(current: &Path, previous: Option<PathBuf>) -> ResultOf<Self> {
        Ok(Self {
            current: current.into(),
            previous,
            fingerprint: stamp(current)?,
            grouped: false,
        })
    }
    fn check(&self) -> ResultOf<()> {
        leaf(&self.current)?;
        if stamp(&self.current)? != self.fingerprint {
            return Err(AppError::Conflict(format!(
                "“{}” has changed since the operation.",
                leaf(&self.current)?
            )));
        }
        if let Some(previous) = &self.previous {
            leaf(previous)?;
            if existing(previous)?.is_some() && !case_change(&self.current, previous) {
                return Err(AppError::Conflict(
                    "The original name is now in use. Nothing was replaced.".into(),
                ));
            }
        }
        Ok(())
    }
}

#[derive(Serialize)]
pub struct UndoInfo {
    pub id: i64,
    pub label: String,
}

pub fn record(db: &Database, kind: &str, items: &[Reverse]) -> ResultOf<()> {
    if items.is_empty() {
        return Ok(());
    }
    let json = serde_json::to_string(items).map_err(|e| AppError::Database(e.to_string()))?;
    db.0.execute(
        "INSERT INTO undo_log (op_type,payload_json,created_ms) VALUES (?1,?2,unixepoch()*1000)",
        params![kind, json],
    )?;
    db.0.execute(
        "DELETE FROM undo_log WHERE id NOT IN (SELECT id FROM undo_log ORDER BY id DESC LIMIT 100)",
        [],
    )?;
    Ok(())
}

pub fn peek(db: &Database) -> ResultOf<Option<UndoInfo>> {
    Ok(db
        .0
        .query_row(
            "SELECT id,op_type FROM undo_log ORDER BY id DESC LIMIT 1",
            [],
            |row| {
                Ok(UndoInfo {
                    id: row.get(0)?,
                    label: row.get(1)?,
                })
            },
        )
        .optional()?)
}

pub fn undo(db: &mut Database, id: i64, discard: bool) -> ResultOf<()> {
    let tx =
        db.0.transaction_with_behavior(rusqlite::TransactionBehavior::Immediate)?;
    let latest: Option<(i64, String)> = tx
        .query_row(
            "SELECT id,payload_json FROM undo_log ORDER BY id DESC LIMIT 1",
            [],
            |row| Ok((row.get(0)?, row.get(1)?)),
        )
        .optional()?;
    let (_, json) = latest.filter(|(key, _)| *key == id).ok_or_else(|| {
        AppError::Conflict("The undo history has changed. Check the latest operation.".into())
    })?;
    if !discard {
        let steps: Vec<Reverse> =
            serde_json::from_str(&json).map_err(|e| AppError::Database(e.to_string()))?;
        if steps.first().is_some_and(|item| item.grouped) {
            let items = steps
                .into_iter()
                .map(|item| {
                    Ok(Rename {
                        from: item.current,
                        to: item.previous.ok_or_else(group_failure)?,
                        stamp: item.fingerprint,
                    })
                })
                .collect::<ResultOf<Vec<_>>>()?;
            let changes = group_names(&items, || Ok(()))?;
            let result = tx
                .execute("DELETE FROM undo_log WHERE id=?1", [id])
                .and_then(|_| tx.commit());
            if let Err(error) = result {
                restore_stage(&changes, changes.len())?;
                return Err(error.into());
            }
            return Ok(());
        }
        for step in &steps {
            step.check()?;
        }
        let mut reversed: Vec<&Reverse> = vec![];
        for item in steps.iter().rev() {
            let result = if let Some(path) = &item.previous {
                change_name(&item.current, path)
            } else {
                fs::remove_dir(&item.current)
            };
            if let Err(e) = result {
                for done in reversed.iter().rev() {
                    if let Some(p) = &done.previous {
                        if change_name(p, &done.current).is_err() {
                            return Err(AppError::Conflict(
                                "Some items were restored. Check both folders before retrying."
                                    .into(),
                            ));
                        }
                    }
                }
                return Err(e.into());
            }
            reversed.push(item);
        }
    }
    tx.execute("DELETE FROM undo_log WHERE id=?1", [id])?;
    tx.commit()?;
    Ok(())
}

fn case_change(from: &Path, to: &Path) -> bool {
    if from == to || from.parent() != to.parent() {
        return false;
    }
    if from.file_name().map(|s| s.to_string_lossy().to_lowercase())
        != to.file_name().map(|s| s.to_string_lossy().to_lowercase())
    {
        return false;
    }
    if !fs::symlink_metadata(from).is_ok_and(|m| !local::link(&m))
        || !fs::symlink_metadata(to).is_ok_and(|m| !local::link(&m))
    {
        return false;
    }
    matches!((fs::canonicalize(from),fs::canonicalize(to)),(Ok(a),Ok(b)) if a==b)
}

fn change_name(from: &Path, to: &Path) -> std::io::Result<()> {
    if !case_change(from, to) {
        return rename_new(from, to);
    }
    let temporary = from.with_file_name(format!(".truongfiles-{}", uuid::Uuid::new_v4()));
    rename_new(from, &temporary)?;
    if let Err(error) = rename_new(&temporary, to) {
        if rename_new(&temporary, from).is_err() {
            return Err(std::io::Error::other(format!(
                "Could not restore the original name. The file remains at {}.",
                temporary.display()
            )));
        }
        return Err(error);
    }
    Ok(())
}

pub fn rename(from: &Path, to: &Path, policy: ConflictPolicy) -> ResultOf<Option<PathBuf>> {
    leaf(from)?;
    let meta = fs::symlink_metadata(from)?;
    if from == to {
        return Ok(None);
    }
    if case_change(from, to) {
        change_name(from, to)?;
        return Ok(Some(to.to_owned()));
    }
    let Some(target) = destination(to, policy, meta.is_dir())? else {
        return Ok(None);
    };
    if matches!(policy, ConflictPolicy::Overwrite) && existing(&target)?.is_some() {
        if local::link(&meta) || !meta.is_file() {
            return Err(AppError::Conflict(
                "Only regular files can be replaced.".into(),
            ));
        }
        fs::rename(from, &target)?;
    } else {
        rename_new(from, &target)?;
    }
    Ok(Some(target))
}

pub fn regular(path: &Path) -> ResultOf<Metadata> {
    let meta = fs::symlink_metadata(path)?;
    if local::link(&meta) || !(meta.is_dir() || meta.is_file()) {
        return Err(AppError::Unsupported(format!(
            "Can’t copy a link or special file “{}”.",
            path.display()
        )));
    }
    if local::offline(&meta) {
        return Err(AppError::Unsupported(format!(
            "“{}” is online only. Download it first.",
            path.display()
        )));
    }
    Ok(meta)
}

pub fn checksum(path: &Path, mut tick: impl FnMut(u64) -> ResultOf<()>) -> ResultOf<String> {
    let before = stamp(path)?;
    if !regular(path)?.is_file() {
        return Err(AppError::Unsupported("Choose a regular file.".into()));
    }
    let mut input = File::open(path)?;
    let mut buffer = vec![0; 512 * 1024];
    let mut hash = Sha256::new();
    let mut total = 0;
    loop {
        tick(total)?;
        let n = input.read(&mut buffer)?;
        if n == 0 {
            break;
        }
        hash.update(&buffer[..n]);
        total += n as u64;
    }
    if total != before.size || stamp(path)? != before {
        return Err(AppError::Conflict(
            "The file changed during hashing.".into(),
        ));
    }
    Ok(format!("{:x}", hash.finalize()))
}

#[derive(Clone, Copy, Deserialize, Serialize, PartialEq, Eq)]
#[serde(rename_all = "snake_case")]
pub enum Mode {
    Copy,
    Move,
}

struct CopyRun<'a> {
    job: &'a mut Job,
    verify: bool,
    done: u64,
    total: Option<u64>,
    files: Option<tempfile::TempDir>,
}
impl CopyRun<'_> {
    fn file(&mut self, from: &Path, to: &Path) -> ResultOf<()> {
        let old = regular(from)?;
        if !old.is_file() {
            return Err(AppError::Conflict("The selected file changed type.".into()));
        }
        self.job.checkpoint()?;
        let result = crate::platform::copy_file_new(from, to, |transferred| {
            if self.job.checkpoint().is_err() {
                return false;
            }
            // Native callbacks may count secondary streams. Job totals
            // describe the main data length displayed by the file browser.
            self.job.report(
                self.done.saturating_add(transferred.min(old.len())),
                self.total,
            );
            true
        });
        self.job.checkpoint()?;
        result?;
        let copied = regular(to)?;
        if !copied.is_file() || copied.len() != old.len() || stamp(from)? != Stamp::from(&old) {
            return Err(AppError::Conflict(format!(
                "“{}” changed while copying.",
                leaf(from)?
            )));
        }
        if self.verify {
            let before = checksum(from, |_| self.job.checkpoint())?;
            let after = checksum(to, |_| self.job.checkpoint())?;
            if before != after || stamp(from)? != Stamp::from(&old) {
                return Err(AppError::Conflict(
                    "Verification failed. The source was kept.".into(),
                ));
            }
        }
        self.done = self.done.saturating_add(old.len());
        self.job.report(self.done, self.total);
        Ok(())
    }

    // Reuse a single private sibling directory for consecutive files under
    // the same parent. Native copy needs a *new* file, and publishing it by
    // rename keeps the attributes copied by the OS intact.
    fn stage_file(&mut self, target: &Path) -> ResultOf<PathBuf> {
        let folder = parent(target)?;
        if let Some(stage) = &self.files {
            if stage.path().parent() == Some(folder) {
                return Ok(stage.path().join("item"));
            }
        }
        let stage = tempfile::Builder::new()
            .prefix(".truongfiles-")
            .tempdir_in(folder)?;
        let path = stage.path().join("item");
        self.files = Some(stage);
        Ok(path)
    }

    fn publish(&self, staged: &Path, target: &Path, prior: Option<&Stamp>) -> ResultOf<()> {
        self.job.checkpoint()?;
        publish_path(staged, target, prior)
    }

    fn staged(
        &mut self,
        source: &Path,
        target: &Path,
        prior: Option<&Stamp>,
        recycle: impl FnOnce(&Path) -> ResultOf<()>,
    ) -> ResultOf<()> {
        let original = stamp(source)?;
        let mut snapshot = Vec::new();
        if original.directory {
            let stage = tempfile::Builder::new()
                .prefix(".truongfiles-")
                .tempdir_in(parent(target)?)?;
            for result in WalkDir::new(source)
                .follow_links(false)
                .follow_root_links(false)
                .min_depth(1)
            {
                self.job.checkpoint()?;
                let entry = result.map_err(|e| AppError::Io(e.to_string()))?;
                let src = entry.path();
                let meta = regular(src)?;
                let relative = src
                    .strip_prefix(source)
                    .map_err(|_| AppError::InvalidLocation("Invalid child.".into()))?;
                let dest = stage.path().join(relative);
                if self.verify {
                    snapshot.push((relative.to_owned(), Stamp::from(&meta)));
                }
                if meta.is_dir() {
                    fs::create_dir(&dest)?;
                } else {
                    self.file(src, &dest)?;
                }
            }
            self.job.checkpoint()?;
            rename_new(stage.path(), target)?;
            let _ = stage.keep();
        } else {
            let dest = self.stage_file(target)?;
            self.file(source, &dest)?;
            self.publish(&dest, target, prior)?;
        }
        if self.verify {
            // A cross-volume move never unlinks the source directly. On a
            // volume without Trash support the copy remains on both sides.
            for (relative, expected) in snapshot {
                self.job.checkpoint()?;
                if stamp(&source.join(relative))? != expected {
                    return Err(AppError::Conflict(
                        "Source changed. Both copies were kept.".into(),
                    ));
                }
            }
            self.job.checkpoint()?;
            if original != stamp(source)? {
                return Err(AppError::Conflict(
                    "Source changed. Both copies were kept.".into(),
                ));
            }
            recycle(source)
                .map_err(|e| AppError::Io(format!("Copy verified. Original retained. {e}")))?;
        }
        Ok(())
    }
}

/// An overwrite policy applies to files in the destination, never to another
/// item in the same job. Validate all names before moving the first source.
pub(crate) fn check_incoming_name(
    seen: &mut std::collections::HashSet<String>,
    name: &str,
    policy: ConflictPolicy,
) -> ResultOf<()> {
    if matches!(policy, ConflictPolicy::Overwrite) && !seen.insert(name.to_lowercase()) {
        return Err(AppError::Conflict(
            "Several incoming items have the same name. Choose Keep both or Skip.".into(),
        ));
    }
    Ok(())
}

pub(crate) fn transfer(
    db: &Database,
    job: &mut Job,
    sources: &[PathBuf],
    dest: &Path,
    mode: Mode,
    rules: impl Into<TransferPolicy>,
) -> ResultOf<String> {
    let rules = rules.into();
    if sources.is_empty() {
        return Err(AppError::InvalidLocation("Choose files first.".into()));
    }
    let resolved = fs::canonicalize(dest)?;
    if !fs::metadata(&resolved)?.is_dir() {
        return Err(AppError::InvalidLocation(
            "Choose a folder as the destination.".into(),
        ));
    }
    let mut total = Some(0u64);
    let mut seen = std::collections::HashSet::new();
    // Check the entire replacement set before publishing anything. Retain
    // precise versions only for the files needing destructive operations.
    let replacing = matches!(rules.conflict, ConflictPolicy::Overwrite);
    let mut replacements = std::collections::HashMap::new();
    let mut move_stamps = Vec::new();
    for (i, source) in sources.iter().enumerate() {
        job.checkpoint()?;
        check_incoming_name(&mut seen, leaf(source)?, rules.conflict)?;
        let meta = fs::symlink_metadata(source)?;
        if mode == Mode::Move {
            move_stamps.push(Stamp::from(&meta));
        }
        if replacing {
            let desired = dest.join(leaf(source)?);
            if let Some(old) = existing(&desired)? {
                rules.check(&local_version(&desired, &old))?;
                if !old.is_file()
                    || local::link(&old)
                    || local::offline(&old)
                    || old.permissions().readonly()
                    || !meta.is_file()
                    || local::link(&meta)
                    || local::offline(&meta)
                    || fs::canonicalize(source)? == fs::canonicalize(&desired)?
                {
                    return Err(AppError::Conflict(format!(
                        "“{}” cannot be replaced. Choose Keep both or Skip.",
                        leaf(source)?
                    )));
                }
                replacements.insert(i, (Stamp::from(&meta), Stamp::from(&old)));
            }
        }
        if meta.is_dir() && resolved.starts_with(fs::canonicalize(source)?) {
            return Err(AppError::Conflict(
                "Can’t put a folder inside itself.".into(),
            ));
        }
        total = if meta.is_dir() {
            None
        } else {
            total.and_then(|n| n.checked_add(meta.len()))
        };
    }
    rules.complete(replacements.len())?;
    job.report(0, total);
    let mut run = CopyRun {
        job,
        verify: mode == Mode::Move,
        done: 0,
        total,
        files: None,
    };
    let mut moved = vec![];
    let mut complete = 0usize;
    let work = (|| -> ResultOf<()> {
        for (i, source) in sources.iter().enumerate() {
            run.job.checkpoint()?;
            let desired = dest.join(leaf(source)?);
            let meta = fs::symlink_metadata(source)?;
            let old = existing(&desired)?;
            let prior = replacements.get(&i);
            let expected = prior
                .map(|(incoming, _)| incoming)
                .or_else(|| move_stamps.get(i));
            if expected.is_some_and(|stamp| stamp != &Stamp::from(&meta)) {
                return Err(AppError::Conflict(format!(
                    "“{}” changed during transfer. Refresh and try again.",
                    leaf(source)?
                )));
            }
            let policy = if replacing {
                if prior.map(|(_, target)| target) != old.as_ref().map(Stamp::from).as_ref() {
                    return Err(AppError::Conflict(format!(
                        "“{}” changed during transfer. Paste again to review it.",
                        leaf(&desired)?
                    )));
                }
                if prior.is_some() {
                    ConflictPolicy::Overwrite
                } else {
                    ConflictPolicy::Skip
                }
            } else {
                rules.conflict
            };
            if old.is_some()
                && fs::canonicalize(&desired)? == fs::canonicalize(source)?
                && (mode == Mode::Move || !matches!(policy, ConflictPolicy::AutoRename))
            {
                continue;
            }
            let Some(target) = destination(&desired, policy, meta.is_dir())? else {
                continue;
            };
            let prior = prior.map(|(_, target)| target);
            if mode == Mode::Move {
                let attempt = if let Some(expected) = prior {
                    check_replacement(&target, expected)?;
                    if !meta.is_file() || local::link(&meta) {
                        return Err(AppError::Conflict(
                            "Only regular files can be replaced.".into(),
                        ));
                    }
                    fs::rename(source, &target)
                } else {
                    rename_new(source, &target)
                };
                match attempt {
                    Ok(()) => {
                        if prior.is_none() {
                            moved.push(Reverse::capture(&target, Some(source.clone()))?);
                        }
                        run.done += meta.len();
                        run.job.report(run.done, total);
                        complete += 1;
                        continue;
                    }
                    Err(e) if e.kind() == ErrorKind::CrossesDevices => {}
                    Err(e) => return Err(e.into()),
                }
            }
            regular(source)?;
            run.staged(source, &target, prior, |path| {
                delete(path, DeleteMode::Trash)
            })?;
            complete += 1;
        }
        Ok(())
    })();
    if let Some(first) = moved.first() {
        let name = first
            .current
            .file_name()
            .unwrap_or_default()
            .to_string_lossy();
        let description = match moved.len() {
            1 => format!("Move “{name}”"),
            n => format!("Move {n} items including “{name}”"),
        };
        let folder = first.current.parent().unwrap_or(&first.current);
        record(
            db,
            &format!("{description} to {}", folder.display()),
            &moved,
        )?;
    }
    work?;
    let skipped = sources.len() - complete;
    Ok(if skipped == 0 {
        format!("{complete} completed")
    } else {
        format!("{complete} completed · {skipped} skipped")
    })
}

// Rename one sibling group without replacing anything. Staging all names is
// necessary for swaps, numbered shifts, and case changes on Windows/macOS.
#[derive(Clone)]
pub(crate) struct Rename {
    pub from: PathBuf,
    pub to: PathBuf,
    pub stamp: Stamp,
}

fn group_failure() -> AppError {
    AppError::Conflict("Some names could not be restored. Check the folder for .truongfiles-rename- entries before retrying.".into())
}
fn restore_stage(staged: &[(Rename, PathBuf)], published: usize) -> ResultOf<()> {
    let mut failed = false;
    for (item, temp) in staged[..published].iter().rev() {
        if stamp(&item.to).ok().as_ref() != Some(&item.stamp) || rename_new(&item.to, temp).is_err()
        {
            failed = true;
        }
    }
    for (item, temp) in staged.iter().rev() {
        if stamp(temp).ok().as_ref() != Some(&item.stamp) || rename_new(temp, &item.from).is_err() {
            failed = true;
        }
    }
    if failed {
        Err(group_failure())
    } else {
        Ok(())
    }
}
fn group_names(
    items: &[Rename],
    mut check: impl FnMut() -> ResultOf<()>,
) -> ResultOf<Vec<(Rename, PathBuf)>> {
    use std::collections::HashSet;
    let source_dir = parent(&items.first().ok_or_else(group_failure)?.from)?;
    let mut sources = HashSet::new();
    let mut outputs = HashSet::new();
    for item in items {
        check()?;
        if parent(&item.from)? != source_dir
            || parent(&item.to)? != source_dir
            || !sources.insert(leaf(&item.from)?.to_lowercase())
            || !outputs.insert(leaf(&item.to)?.to_lowercase())
        {
            return Err(AppError::Conflict(
                "Every file needs a unique name in the same folder.".into(),
            ));
        }
        if Stamp::from(&regular(&item.from)?) != item.stamp {
            return Err(AppError::Conflict(
                "The selection has changed. Preview the names again.".into(),
            ));
        }
    }
    for item in items {
        if existing(&item.to)?.is_some() && !sources.contains(&leaf(&item.to)?.to_lowercase()) {
            return Err(AppError::Conflict(
                "A name is already in use. Nothing was replaced.".into(),
            ));
        }
    }
    let mut staged = Vec::with_capacity(items.len());
    for item in items {
        let temp = source_dir.join(format!(".truongfiles-rename-{}", uuid::Uuid::new_v4()));
        let stage = || -> ResultOf<()> {
            if Stamp::from(&regular(&item.from)?) != item.stamp {
                return Err(AppError::Conflict(
                    "The selection changed during rename.".into(),
                ));
            }
            rename_new(&item.from, &temp)?;
            Ok(())
        };
        if let Err(error) = check().and_then(|()| stage()) {
            restore_stage(&staged, 0)?;
            return Err(error);
        }
        staged.push((item.clone(), temp));
    }
    for (i, (item, temp)) in staged.iter().enumerate() {
        if let Err(error) = check().and_then(|()| rename_new(temp, &item.to).map_err(Into::into)) {
            restore_stage(&staged, i)?;
            return Err(error);
        }
    }
    Ok(staged)
}

pub(crate) fn rename_many(db: &Database, items: &[Rename], job: &Job) -> ResultOf<()> {
    let staged = group_names(items, || job.checkpoint())?;
    let journal = || -> ResultOf<()> {
        let tx = db.0.unchecked_transaction()?;
        let reverse = items
            .iter()
            .map(|item| {
                let mut entry = Reverse::capture(&item.to, Some(item.from.clone()))?;
                entry.grouped = true;
                Ok(entry)
            })
            .collect::<ResultOf<Vec<_>>>()?;
        record(
            db,
            &format!(
                "Batch rename · {} {}",
                items.len(),
                if items.len() == 1 { "item" } else { "items" }
            ),
            &reverse,
        )?;
        tx.commit()?;
        Ok(())
    };
    if let Err(e) = journal() {
        restore_stage(&staged, staged.len())?;
        return Err(e);
    }
    Ok(())
}

/// Reuse the copy engine and verify staged bytes before publishing a sync
/// result. Both preflight stamps must still match the user's comparison.
pub(crate) struct SyncRun<'a>(CopyRun<'a>);
impl<'a> SyncRun<'a> {
    pub(crate) fn new(job: &'a mut Job, total: u64) -> Self {
        Self(CopyRun {
            job,
            verify: true,
            done: 0,
            total: Some(total),
            files: None,
        })
    }
    pub(crate) fn checkpoint(&self) -> ResultOf<()> {
        self.0.job.checkpoint()
    }
    pub(crate) fn file(
        &mut self,
        source: &Path,
        target: &Path,
        before: &Stamp,
        prior: Option<&Stamp>,
    ) -> ResultOf<()> {
        let meta = regular(source)?;
        if !meta.is_file() || &Stamp::from(&meta) != before {
            return Err(AppError::Conflict(
                "The source changed. Compare again.".into(),
            ));
        }
        let path = self.0.stage_file(target)?;
        self.0.file(source, &path)?;
        self.checkpoint()?;
        if &stamp(source)? != before
            || existing(target)?.as_ref().map(Stamp::from).as_ref() != prior
        {
            return Err(AppError::Conflict(
                "A file changed during sync. Compare again.".into(),
            ));
        }
        self.0.publish(&path, target, prior)
    }
}
