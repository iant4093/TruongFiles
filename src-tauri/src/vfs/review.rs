//! Compact destination reviews for pastes and generated files. Content
//! comparisons and full directory scans are never needed to show this dialog.
use super::{
    local,
    ops::{self, Stamp},
    ConflictPolicy,
};
use crate::error::{AppError, ResultOf};
use serde::{Deserialize, Serialize};
use std::{
    collections::HashSet,
    fs::Metadata,
    path::{Path, PathBuf},
    time::UNIX_EPOCH,
};

/// Values shown when the user made their selection. Re-read them in the
/// worker after the confirmation and queue delay. A file must never turn
/// into a recursive directory removal because the name was reused.
#[derive(Clone, Copy, Debug, Deserialize)]
pub struct RemovalCheck(bool, bool, Option<u64>, Option<i64>);

impl RemovalCheck {
    #[cfg(test)]
    pub(crate) fn for_entry(item: &super::FileEntry) -> Self {
        Self(item.is_dir, item.is_symlink, item.size, item.modified_ms)
    }

    pub(crate) fn check(&self, current: &super::FileEntry) -> ResultOf<()> {
        let Self(directory, link, size, modified) = *self;
        // Cloud services can synthesize a fresh directory time for every
        // request. Only compare actual file times or local directory times.
        let reliable_time = !directory || !matches!(current.uri, super::VfsUri::Cloud { .. });
        if current.is_dir != directory
            || current.is_symlink != link
            || (size.is_some() && size != current.size)
            || (reliable_time && modified.is_some() && modified != current.modified_ms)
        {
            return Err(AppError::Conflict(format!(
                "“{}” changed after selection. It was left in place. Refresh before trying again.",
                current.name
            )));
        }
        Ok(())
    }
}

// The tuples keep the wire format small for a large batch of conflicts.
#[derive(Serialize, Clone, Copy, Debug)]
pub(crate) struct ItemInfo(&'static str, Option<u64>, Option<i64>);
impl ItemInfo {
    pub(crate) const ARCHIVE: Self = Self("archive", None, None);
    pub(crate) const FOLDER: Self = Self("folder", None, None);
    pub(crate) fn is_file(&self) -> bool {
        self.0 == "file"
    }
    pub(crate) fn file(size: Option<u64>, modified: Option<i64>) -> Self {
        Self("file", size, modified)
    }
    pub(crate) fn local(meta: &Metadata) -> Self {
        if local::link(meta) {
            return Self("link", None, None);
        }
        if local::offline(meta) {
            return Self("online", None, None);
        }
        if meta.is_dir() {
            return Self::FOLDER;
        }
        let modified = meta
            .modified()
            .ok()
            .and_then(|value| value.duration_since(UNIX_EPOCH).ok())
            .map(|age| age.as_millis() as i64);
        Self::file(Some(meta.len()), modified)
    }
}

#[derive(Serialize, Default)]
pub struct Conflicts {
    pub collisions: usize,
    pub folders: usize,
    pub duplicates: usize,
    #[serde(skip_serializing_if = "Vec::is_empty")]
    pub(crate) reviewed: Vec<String>,
    #[serde(skip_serializing_if = "Vec::is_empty")]
    details: Vec<(String, Option<ItemInfo>, Option<ItemInfo>)>,
    #[serde(skip)]
    seen: HashSet<String>,
}
impl Conflicts {
    pub(crate) fn local_target(&mut self, target: &Path) -> ResultOf<Option<ItemInfo>> {
        Ok(ops::existing(target)?.map(|meta| {
            self.reviewed.push(local_version(target, &meta));
            let mut item = ItemInfo::local(&meta);
            if item.0 == "file" && meta.permissions().readonly() {
                item.0 = "read_only";
            }
            item
        }))
    }

    pub(crate) fn note(
        &mut self,
        name: &str,
        incoming: Option<ItemInfo>,
        existing: Option<ItemInfo>,
        same: bool,
    ) {
        let duplicate = !self.seen.insert(name.to_lowercase());
        if duplicate {
            self.duplicates += 1;
        }
        if existing.is_some() || duplicate {
            self.collisions += 1;
            self.details.push((name.to_owned(), incoming, existing));
        }
        if let Some(old) = existing {
            if same || old.0 != "file" || incoming.is_none_or(|new| new.0 != "file") {
                self.folders += 1;
            }
        }
    }
}

/// Match generated output names to writable, non-source files. Keep the
/// native stamps from the same reads that populated the review. A later
/// output with the same name gets a new name, never a second replacement.
pub(crate) fn output_review(
    sources: &[PathBuf],
    targets: &[PathBuf],
    mut check: impl FnMut() -> ResultOf<()>,
) -> ResultOf<(Conflicts, Vec<Option<Stamp>>)> {
    let mut review = Conflicts::default();
    let mut selected = HashSet::new();
    let mut seen = HashSet::new();
    let mut stamps = Vec::with_capacity(targets.len());
    for target in targets {
        check()?;
        let Some(meta) = ops::existing(target)? else {
            stamps.push(None);
            continue;
        };
        let name = ops::leaf(target)?;
        if !meta.is_file()
            || local::link(&meta)
            || local::offline(&meta)
            || meta.permissions().readonly()
        {
            return Err(AppError::Conflict(format!(
                "“{name}” cannot be replaced. Choose Keep both or Skip, or use another name."
            )));
        }
        if selected.is_empty() {
            for file in sources {
                check()?;
                selected.insert(std::fs::canonicalize(file)?);
            }
        }
        let actual = std::fs::canonicalize(target)?;
        if selected.contains(&actual) {
            return Err(AppError::Conflict(format!(
                "“{name}” is a selected source. Choose Keep both or use another name."
            )));
        }
        if !seen.insert(actual) {
            review.duplicates += 1;
            stamps.push(None);
            continue;
        }
        review.reviewed.push(local_version(target, &meta));
        review.collisions += 1;
        review
            .details
            .push((name.to_owned(), None, Some(ItemInfo::local(&meta))));
        stamps.push(Some(Stamp::from(&meta)));
    }
    Ok((review, stamps))
}

/// Replace is scoped to the exact destinations reviewed by the user. A
/// new conflict in a queued batch never inherits permission from a sibling.
pub(crate) struct TransferPolicy {
    pub(crate) conflict: ConflictPolicy,
    reviewed: HashSet<String>,
}

impl From<ConflictPolicy> for TransferPolicy {
    fn from(conflict: ConflictPolicy) -> Self {
        Self {
            conflict,
            reviewed: Default::default(),
        }
    }
}

impl TransferPolicy {
    pub(crate) fn new(conflict: ConflictPolicy, reviewed: Vec<String>) -> Self {
        Self {
            conflict,
            reviewed: reviewed.into_iter().collect(),
        }
    }

    pub(crate) fn complete(&self, replacements: usize) -> ResultOf<()> {
        if matches!(self.conflict, ConflictPolicy::Overwrite) && replacements != self.reviewed.len()
        {
            return Err(AppError::Conflict(
                "The destination changed since review. Paste again to check the latest files."
                    .into(),
            ));
        }
        Ok(())
    }

    pub(crate) fn check(&self, version: &str) -> ResultOf<()> {
        if !self.reviewed.contains(version) {
            return Err(AppError::Conflict(
                "A destination file appeared or changed since review. Paste again to review it."
                    .into(),
            ));
        }
        Ok(())
    }
}

// Short, opaque change markers travel through the dialog. Keep the native
// path and full timestamp precision out of JavaScript number conversions.
fn version(value: impl std::hash::Hash) -> String {
    use std::hash::{DefaultHasher, Hasher};
    let mut hasher = DefaultHasher::new();
    value.hash(&mut hasher);
    format!("{:016x}", hasher.finish())
}

pub(crate) fn local_version(path: &Path, meta: &Metadata) -> String {
    version((
        path,
        Stamp::from(meta),
        meta.permissions().readonly(),
        local::offline(meta),
    ))
}

pub(crate) fn remote_version(
    uri: &super::VfsUri,
    size: Option<u64>,
    modified_ms: Option<i64>,
) -> String {
    version((uri, size, modified_ms))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn summaries_preserve_counts_and_explain_a_replacement() {
        let file = ItemInfo::file(Some(128), Some(112));
        for old in [None, Some(file), Some(ItemInfo::FOLDER)] {
            let mut conflicts = Conflicts::default();
            conflicts.note("Notes.txt", Some(file), old, false);
            conflicts.note("notes.TXT", Some(file), old, false);
            assert_eq!(conflicts.duplicates, 1);
            assert_eq!(conflicts.collisions, if old.is_some() { 2 } else { 1 });
            assert_eq!(conflicts.details.len(), conflicts.collisions);
            assert_eq!(
                conflicts.folders,
                if old.is_some_and(|x| x.0 == "folder") {
                    2
                } else {
                    0
                }
            );
            let json = serde_json::to_value(conflicts).unwrap();
            assert_eq!(json["details"][0][1], serde_json::json!(["file", 128, 112]));
            assert!(json.get("seen").is_none());
        }
    }

    #[test]
    fn the_same_file_or_a_non_file_can_never_offer_replace() {
        let file = ItemInfo::file(Some(12), None);
        let mut report = Conflicts::default();
        report.note("same", Some(file), Some(file), true);
        report.note("archive", Some(ItemInfo::ARCHIVE), Some(file), false);
        report.note("folder", Some(ItemInfo::FOLDER), Some(file), false);
        assert_eq!(report.folders, 3);
        assert_eq!(report.duplicates, 0);
    }
}
