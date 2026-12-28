//! Small, session-only labels and locations shared by the transfer drawers.
//! Never store the job request here. It may contain a password.
use crate::vfs::VfsUri;
use serde::Serialize;
use std::path::Path;

#[derive(Clone, Serialize)]
pub(crate) struct Description {
    pub(super) label: String,
    #[serde(skip_serializing_if = "Option::is_none")]
    destination: Option<VfsUri>,
    #[serde(skip_serializing_if = "Option::is_none")]
    source_folder: Option<VfsUri>,
    refresh_all: bool,
}

fn leaf(uri: &VfsUri) -> Option<&str> {
    match uri {
        VfsUri::Local { path } => Path::new(path).file_name()?.to_str(),
        VfsUri::Cloud { path, .. }
        | VfsUri::Wsl {
            linux_path: path, ..
        }
        | VfsUri::Archive {
            inner_path: path, ..
        } => path.rsplit('/').next().filter(|s| !s.is_empty()),
    }
}

// Purely lexical. Describing queued work must not contact a service,
// mount a share or resolve a link.
fn parent(uri: &VfsUri) -> Option<VfsUri> {
    Some(match uri {
        VfsUri::Local { path } => VfsUri::Local {
            path: Path::new(path).parent()?.to_str()?.to_owned(),
        },
        VfsUri::Cloud { remote, path } => VfsUri::Cloud {
            remote: remote.clone(),
            path: path.rsplit_once('/').map_or("", |(p, _)| p).to_owned(),
        },
        VfsUri::Wsl { distro, linux_path } => {
            let path = linux_path.rsplit_once('/')?.0;
            VfsUri::Wsl {
                distro: distro.clone(),
                linux_path: if path.is_empty() { "/" } else { path }.to_owned(),
            }
        }
        VfsUri::Archive { .. } => return None,
    })
}

pub(crate) fn count_label(verb: &str, n: usize) -> String {
    format!("{verb} · {n} {}", if n == 1 { "item" } else { "items" })
}

impl Description {
    pub(crate) fn new(label: String, destination: Option<VfsUri>) -> Self {
        Self {
            label,
            destination,
            source_folder: None,
            refresh_all: false,
        }
    }
    pub(crate) fn with_source(mut self, source: Option<VfsUri>) -> Self {
        self.refresh_all = source.is_none();
        self.source_folder = source;
        self
    }
    pub(crate) fn files(
        verb: &str,
        sources: &[VfsUri],
        destination: Option<&VfsUri>,
        moves_source: bool,
    ) -> Self {
        let label = match sources {
            [one] => leaf(one)
                .map(|name| format!("{verb} · {name}"))
                .unwrap_or_else(|| count_label(verb, 1)),
            _ => count_label(verb, sources.len()),
        };
        let task = Self::new(label, destination.cloned());
        if !moves_source {
            return task;
        }
        let directory = sources.first().and_then(parent).filter(|folder| {
            sources.iter().skip(1).all(|s| match (s, folder) {
                (VfsUri::Local { path }, VfsUri::Local { path: dir }) => {
                    Path::new(path).parent() == Some(Path::new(dir))
                }
                (
                    VfsUri::Cloud { remote, path },
                    VfsUri::Cloud {
                        remote: account,
                        path: dir,
                    },
                ) => remote == account && path.rsplit_once('/').map_or("", |(p, _)| p) == dir,
                _ => parent(s).as_ref() == Some(folder),
            })
        });
        task.with_source(directory)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    fn cloud(remote: &str, path: &str) -> VfsUri {
        VfsUri::Cloud {
            remote: remote.into(),
            path: path.into(),
        }
    }
    #[test]
    fn queue_descriptions_distinguish_inputs_and_restrict_refreshes() {
        let src = cloud("Drive", "Inbox/Budget.xlsx");
        let dest = cloud("Work", "Archive");
        let copy = Description::files("Copy", std::slice::from_ref(&src), Some(&dest), false);
        assert_eq!(copy.label, "Copy · Budget.xlsx");
        assert_eq!(copy.destination, Some(dest.clone()));
        assert!(copy.source_folder.is_none());
        let mut sources = vec![src, cloud("Drive", "Inbox/Other.txt")];
        let moved = Description::files("Move", &sources, Some(&dest), true);
        assert_eq!(moved.label, "Move · 2 items");
        assert_eq!(moved.source_folder, Some(cloud("Drive", "Inbox")));
        assert!(!moved.refresh_all);
        sources.push(cloud("Other", "Inbox/Budget.xlsx"));
        assert!(Description::files("Move", &sources, Some(&dest), true).refresh_all);
        let root = cloud("Drive", "README");
        assert_eq!(parent(&root), Some(cloud("Drive", "")));
        let wsl = VfsUri::Wsl {
            distro: "Ubuntu".into(),
            linux_path: "/notes".into(),
        };
        assert!(matches!(parent(&wsl),Some(VfsUri::Wsl{linux_path,..}) if linux_path=="/"));
    }
}
