//! Google Drive can hold distinct files or folders at the same path. A
//! path-based operation must never pick whichever one rclone returns first.
use super::{invalid, AppError, FileEntry, Item, Job, Listing, RcClient, Remote, ResultOf};
use crate::vfs::review::ItemInfo;
use serde_json::{json, Value};
use std::collections::{HashMap, HashSet};

fn ambiguous() -> AppError {
    AppError::Conflict("More than one cloud item has this path. Give the items distinct names in the provider’s app and refresh the folder.".into())
}

fn duplicate_paths(
    values: &[Value],
    mut check: impl FnMut() -> ResultOf<()>,
) -> ResultOf<HashSet<String>> {
    let mut seen = HashSet::with_capacity(values.len());
    let mut duplicates = HashSet::new();
    for value in values {
        check()?;
        if let Some(path) = value["Path"].as_str() {
            if !seen.insert(path) {
                duplicates.insert(path.to_owned());
            }
        }
    }
    Ok(duplicates)
}

fn ambiguous_path(mut path: &str, duplicates: &HashSet<String>) -> bool {
    if duplicates.is_empty() {
        return false;
    }
    loop {
        if duplicates.contains(path) {
            return true;
        }
        let Some((parent, _)) = path.rsplit_once('/') else {
            return false;
        };
        path = parent;
    }
}

pub(super) fn emit(
    root: &Remote,
    recurse: bool,
    values: &mut [Value],
    job: &mut Job,
    mut send: impl FnMut(Vec<FileEntry>) -> ResultOf<()>,
) -> ResultOf<Listing> {
    // A duplicate can be separated from its partner by multiple IPC pages.
    // Check the complete RC reply before emitting even the first row.
    let duplicates = duplicate_paths(values, || job.checkpoint())?;
    let mut info = Listing::default();
    let mut page = Vec::with_capacity(256);
    let prefix = if root.path.is_empty() {
        String::new()
    } else {
        format!("{}/", root.path)
    };
    for value in values {
        job.checkpoint()?;
        if value["Path"]
            .as_str()
            .is_some_and(|path| ambiguous_path(path, &duplicates))
        {
            info.skipped += 1;
            info.ambiguous += 1;
            continue;
        }
        let Some(item) = serde_json::from_value::<Item>(value.take())
            .ok()
            .filter(|item| {
                item.path
                    .strip_prefix(&prefix)
                    .is_some_and(|p| !p.is_empty() && (recurse || !p.contains('/')))
            })
            .and_then(|item| item.entry(root).ok())
        else {
            info.skipped += 1;
            continue;
        };
        page.push(item);
        info.count += 1;
        if page.len() == 256 {
            send(std::mem::take(&mut page))?;
        }
    }
    if !page.is_empty() {
        send(page)?;
    }
    Ok(info)
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum EntryKind {
    File {
        size: Option<u64>,
        modified: Option<i64>,
    },
    Directory,
    Ambiguous,
}

impl EntryKind {
    fn info(self) -> ResultOf<ItemInfo> {
        match self {
            Self::File { size, modified } => Ok(ItemInfo::file(size, modified)),
            Self::Directory => Ok(ItemInfo::FOLDER),
            Self::Ambiguous => Err(ambiguous()),
        }
    }
}

// Only this operation reuses ancestor listings. A later operation checks
// again, even when the user reached an item through a saved address.
#[derive(Default)]
pub(super) struct PathCheck {
    drive: HashMap<String, bool>,
    folders: HashMap<Remote, HashMap<String, EntryKind>>,
}
impl PathCheck {
    fn check_with(
        &mut self,
        target: &Remote,
        mut list: impl FnMut(&Remote) -> ResultOf<Value>,
    ) -> ResultOf<Option<EntryKind>> {
        let mut current = EntryKind::Directory;
        let mut parent = Remote {
            remote: target.remote.clone(),
            path: String::new(),
        };
        for name in target.path.split('/').filter(|part| !part.is_empty()) {
            if current != EntryKind::Directory {
                return Err(invalid());
            }
            let children = match self.folders.entry(parent.clone()) {
                std::collections::hash_map::Entry::Occupied(entry) => entry.into_mut(),
                std::collections::hash_map::Entry::Vacant(entry) => {
                    let reply = list(&parent)?;
                    let mut children = HashMap::new();
                    for row in reply["list"].as_array().ok_or_else(invalid)? {
                        let key = row["Name"].as_str().ok_or_else(invalid)?;
                        let kind = if row["IsDir"].as_bool().ok_or_else(invalid)? {
                            EntryKind::Directory
                        } else {
                            EntryKind::File {
                                size: row["Size"].as_u64(),
                                modified: super::modified_ms(row["ModTime"].as_str()),
                            }
                        };
                        children
                            .entry(key.to_owned())
                            .and_modify(|existing| *existing = EntryKind::Ambiguous)
                            .or_insert(kind);
                    }
                    entry.insert(children)
                }
            };
            match children.get(name) {
                Some(EntryKind::Ambiguous) => return Err(ambiguous()),
                None => return Ok(None),
                Some(kind) => current = *kind,
            }
            parent = parent.child(name)?;
        }
        Ok(Some(current))
    }
    fn is_drive(&mut self, rc: &RcClient, target: &Remote) -> ResultOf<bool> {
        let drive = match self.drive.entry(target.remote.clone()) {
            std::collections::hash_map::Entry::Occupied(entry) => *entry.get(),
            std::collections::hash_map::Entry::Vacant(entry) => {
                *entry.insert(rc.require_account(&target.remote)?.kind == "drive")
            }
        };
        Ok(drive)
    }
    fn drive_entry(
        &mut self,
        rc: &RcClient,
        target: &Remote,
        mut job: Option<&mut Job>,
    ) -> ResultOf<Option<EntryKind>> {
        self.check_with(target, |parent| {
            let mut args = parent.args();
            args["opt"] = json!({"noMimeType":true,"noModTime":job.is_none()});
            if let Some(task) = job.as_deref_mut() {
                rc.task("operations/list", args, task, 0)
            } else {
                rc.call("operations/list", args)
            }
        })
    }

    pub(super) fn check(&mut self, rc: &RcClient, target: &Remote) -> ResultOf<()> {
        if self.is_drive(rc, target)? {
            self.drive_entry(rc, target, None)?;
        }
        Ok(())
    }
}

pub(crate) struct ConflictProbe {
    rc: std::sync::Arc<RcClient>,
    checked: PathCheck,
    job: Job,
}
impl ConflictProbe {
    // Drive's ambiguity check already reads the siblings. Include the
    // metadata needed for review so a batch does not require a stat per file.
    fn item(&mut self, target: &Remote) -> ResultOf<Option<EntryKind>> {
        self.job.checkpoint()?;
        if self.checked.is_drive(&self.rc, target)? {
            self.checked
                .drive_entry(&self.rc, target, Some(&mut self.job))
        } else {
            Ok(self.rc.lookup(target)?.map(|entry| {
                if entry.is_dir {
                    EntryKind::Directory
                } else {
                    EntryKind::File {
                        size: entry.size,
                        modified: entry.modified_ms,
                    }
                }
            }))
        }
    }
    pub(crate) fn source(&mut self, target: &Remote) -> ResultOf<Option<ItemInfo>> {
        self.item(target)?.map(EntryKind::info).transpose()
    }
    pub(crate) fn destination(
        &mut self,
        target: &Remote,
        reviewed: &mut Vec<String>,
    ) -> ResultOf<Option<ItemInfo>> {
        let Some(kind) = self.item(target)? else {
            return Ok(None);
        };
        if let EntryKind::File { size, modified } = kind {
            reviewed.push(crate::vfs::ops::remote_version(
                &target.uri(),
                size,
                modified,
            ));
        }
        Ok(Some(kind.info()?))
    }
}
impl super::RcloneProvider {
    pub(crate) fn conflict_probe(
        &self,
        cancel: tokio_util::sync::CancellationToken,
    ) -> ResultOf<ConflictProbe> {
        Ok(ConflictProbe {
            rc: self.0.client()?,
            checked: PathCheck::default(),
            job: Job::detached(cancel),
        })
    }
}

// Recursive sync can otherwise skip a duplicate deep in a selected folder
// and still report success. Never start a move or copy of an ambiguous tree.
pub(super) fn check_tree(rc: &RcClient, src: &Remote, job: &mut Job) -> ResultOf<()> {
    if rc.require_account(&src.remote)?.kind != "drive" {
        return Ok(());
    }
    let mut args = src.args();
    args["opt"] = json!({"noMimeType":true,"noModTime":true,"recurse":true});
    let reply = rc.task("operations/list", args, job, 0)?;
    let values = reply["list"].as_array().ok_or_else(invalid)?;
    if !duplicate_paths(values, || job.checkpoint())?.is_empty() {
        return Err(ambiguous());
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;
    fn target(path: &str) -> Remote {
        Remote {
            remote: "Cloud".into(),
            path: path.into(),
        }
    }
    fn row(path: &str, dir: bool) -> Value {
        json!({"Name":path.rsplit('/').next().unwrap(), "Path":path,"Size":11,"IsDir":dir})
    }

    #[test]
    fn duplicates_and_children_are_excluded_even_across_different_pages() {
        let mut rows = vec![
            row("top/a", true),
            row("top/a/file", false),
            row("top/file", false),
        ];
        rows.extend((0..513).map(|i| row(&format!("top/archive/{i}"), false)));
        rows.extend([
            row("top/a", true),
            row("top/file", false),
            row("top/a/deep/hidden", false),
            row("top/file (2)", false),
            row("top/File", false),
            row("outside", false),
        ]);
        let mut pages = vec![];
        let report = emit(
            &target("top"),
            true,
            &mut rows,
            &mut Job::for_test(),
            |page| {
                pages.push(page);
                Ok(())
            },
        )
        .unwrap();
        assert_eq!(report.count, 515);
        assert_eq!(report.skipped, 7);
        assert_eq!(report.ambiguous, 6);
        assert_eq!(
            pages.iter().map(Vec::len).collect::<Vec<_>>(),
            [256, 256, 3]
        );
        let names: Vec<_> = pages.into_iter().flatten().map(|i| i.name).collect();
        assert_eq!(names[0], "0");
        assert_eq!(&names[513..], ["file (2)", "File"]);
    }

    #[test]
    fn typed_paths_check_all_ancestors_and_share_one_lookup_per_batch() {
        let mut calls = Vec::new();
        let mut check = PathCheck::default();
        let mut list = |dir: &Remote| {
            calls.push(dir.path.clone());
            let rows = match dir.path.as_str() {
                "" => vec![row("twin", true), row("twin", true), row("books", true)],
                "books" => vec![
                    row("books/one", true),
                    row("books/one", false),
                    row("books/story", false),
                ],
                _ => panic!("should not enter missing or ambiguous directories"),
            };
            Ok(json!({"list":rows}))
        };
        for path in [
            "twin",
            "twin/a",
            "twin/a/b",
            "books/one",
            "books/one/nested",
        ] {
            assert!(matches!(
                check.check_with(&target(path), &mut list),
                Err(AppError::Conflict(_))
            ));
        }
        for (path, expected) in [
            ("", Some(true)),
            ("books", Some(true)),
            ("books/story", Some(false)),
            ("books/new", None),
            ("new/new", None),
        ] {
            assert_eq!(
                check
                    .check_with(&target(path), &mut list)
                    .unwrap()
                    .map(|kind| kind == EntryKind::Directory),
                expected
            );
        }
        assert!(check
            .check_with(&target("books/story/chapter"), &mut list)
            .is_err());
        for n in 0..1000 {
            assert_eq!(
                check
                    .check_with(&target(&format!("books/title-{n}")), &mut list)
                    .unwrap(),
                None
            );
        }
        assert_eq!(calls, ["", "books"]);
        // A later command sees newly created duplicates.
        assert!(PathCheck::default()
            .check_with(&target("books"), |_| Ok(
                json!({"list":[row("books",true),row("books",true)]})
            ))
            .is_err());
    }

    #[test]
    fn cancelled_and_malformed_lookups_never_publish_unchecked_items() {
        let values = vec![row("A", false)];
        assert!(duplicate_paths(&values, || Err(super::super::cancelled())).is_err());
        assert!(PathCheck::default()
            .check_with(&target("Name"), |_| Ok(json!({"list":[{}]})))
            .is_err());
    }
}
