//! Directory pages usually repeat the same full path and scheme for every
//! child. Keep the exact wire prefix once, including native path separators.
//! Unusual entries that cannot be represented this way retain their full URI.
use crate::vfs::{FileEntry, VfsUri};
use serde::Serialize;

#[derive(Serialize)]
#[serde(untagged)]
pub(crate) enum DirectoryPage {
    Children { base: VfsUri, rows: Vec<Row> },
    Entries(Vec<FileEntry>),
}

// Keep in sync with src/lib/directoryPage.ts.
#[derive(Serialize)]
pub(crate) struct Row(String, u8, Option<u64>, Option<i64>, Option<String>);

fn path_mut(uri: &mut VfsUri) -> &mut String {
    match uri {
        VfsUri::Local { path } | VfsUri::Cloud { path, .. } => path,
        VfsUri::Wsl { linux_path, .. } => linux_path,
        VfsUri::Archive { inner_path, .. } => inner_path,
    }
}

fn under(base: &VfsUri, item: &FileEntry) -> bool {
    let (prefix, path) = match (base, &item.uri) {
        (VfsUri::Local { path: p }, VfsUri::Local { path }) => (p, path),
        (VfsUri::Cloud { remote: a, path: p }, VfsUri::Cloud { remote: b, path }) if a == b => {
            (p, path)
        }
        (
            VfsUri::Wsl {
                distro: a,
                linux_path: p,
            },
            VfsUri::Wsl {
                distro: b,
                linux_path: path,
            },
        ) if a == b => (p, path),
        (
            VfsUri::Archive {
                outer: a,
                inner_path: p,
            },
            VfsUri::Archive {
                outer: b,
                inner_path: path,
            },
        ) if a == b => (p, path),
        _ => return false,
    };
    path.strip_prefix(prefix) == Some(item.name.as_str())
}

impl From<Vec<FileEntry>> for DirectoryPage {
    fn from(entries: Vec<FileEntry>) -> Self {
        let Some(first) = entries.first() else {
            return Self::Entries(entries);
        };
        let mut base = first.uri.clone();
        let path = path_mut(&mut base);
        let Some(prefix) = path.strip_suffix(&first.name) else {
            return Self::Entries(entries);
        };
        path.truncate(prefix.len());
        if !entries.iter().skip(1).all(|item| under(&base, item)) {
            return Self::Entries(entries);
        }
        let rows = entries
            .into_iter()
            .map(|item| {
                let flags = u8::from(item.is_dir)
                    | (u8::from(item.is_archive) << 1)
                    | (u8::from(item.is_symlink) << 2)
                    | (u8::from(item.hidden) << 3)
                    | (u8::from(item.readonly) << 4)
                    | (u8::from(item.online_only) << 5)
                    | (u8::from(item.encrypted) << 6);
                Row(
                    item.name,
                    flags,
                    item.size,
                    item.modified_ms,
                    item.mime_hint,
                )
            })
            .collect();
        Self::Children { base, rows }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::{json, to_value};
    fn file(mut base: VfsUri, name: &str) -> FileEntry {
        path_mut(&mut base).push_str(name);
        FileEntry {
            uri: base,
            name: name.into(),
            is_dir: false,
            is_archive: true,
            is_symlink: false,
            size: Some(4_294_967_297),
            modified_ms: Some(1_700_000_000_000),
            mime_hint: Some("application/zip".into()),
            hidden: true,
            readonly: false,
            online_only: true,
            encrypted: true,
        }
    }
    #[test]
    fn page_keeps_exact_prefix_for_each_provider_and_compacts_every_flag() {
        for base in [
            VfsUri::Local {
                path: r"C:\Test\".into(),
            },
            VfsUri::Local {
                path: r"\\host\share\a\".into(),
            },
            VfsUri::Local {
                path: "/tmp/".into(),
            },
            VfsUri::Cloud {
                remote: "Drive".into(),
                path: "".into(),
            },
            VfsUri::Wsl {
                distro: "Ubuntu".into(),
                linux_path: "/home/".into(),
            },
            VfsUri::Archive {
                outer: Box::new(VfsUri::Local {
                    path: "/a.zip".into(),
                }),
                inner_path: "photos/".into(),
            },
        ] {
            let first = file(base.clone(), "Ảnh 📷.zip");
            let mut second = file(base.clone(), "Folder");
            second.is_dir = true;
            second.is_archive = false;
            second.is_symlink = true;
            second.hidden = false;
            second.readonly = true;
            second.online_only = false;
            second.encrypted = false;
            second.size = None;
            second.modified_ms = None;
            second.mime_hint = None;
            let encoded = to_value(DirectoryPage::from(vec![first, second])).unwrap();
            assert_eq!(
                encoded,
                json!({"base":base,"rows":[["Ảnh 📷.zip",106,4294967297_u64,1700000000000_i64,"application/zip"],["Folder",21,null,null,null]]})
            );
        }
    }

    #[test]
    fn incomplete_prefix_or_mixed_accounts_never_change_an_address() {
        let items = vec![
            file(
                VfsUri::Cloud {
                    remote: "One".into(),
                    path: "".into(),
                },
                "a.zip",
            ),
            file(
                VfsUri::Cloud {
                    remote: "Two".into(),
                    path: "".into(),
                },
                "b.zip",
            ),
        ];
        assert_eq!(
            to_value(DirectoryPage::from(items.clone())).unwrap(),
            to_value(items).unwrap()
        );
        let mut item = file(
            VfsUri::Local {
                path: "/home/".into(),
            },
            "file.zip",
        );
        item.name = "different.zip".into();
        assert!(matches!(
            DirectoryPage::from(vec![item]),
            DirectoryPage::Entries(_)
        ));
    }
}
