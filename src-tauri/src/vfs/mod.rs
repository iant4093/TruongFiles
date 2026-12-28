//! Shared location and bounded-stream contracts.
pub mod archive;
pub mod archive_clock;
pub mod archive_provider;
pub use archive_provider::ArchiveProvider;
pub mod local;
pub mod ops;
mod provider;
pub(crate) mod rclone;
pub(crate) mod review;
use crate::error::AppError;
use async_trait::async_trait;
pub use provider::LocalProvider;
use serde::{Deserialize, Serialize};
use tokio::io::AsyncRead;
use tokio::sync::mpsc;
use tokio_util::sync::CancellationToken;

#[derive(Debug, Clone, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(tag = "scheme", rename_all = "snake_case", deny_unknown_fields)]
pub enum VfsUri {
    Local {
        path: String,
    },
    Wsl {
        distro: String,
        linux_path: String,
    },
    Cloud {
        remote: String,
        path: String,
    },
    Archive {
        outer: Box<VfsUri>,
        inner_path: String,
    },
}

impl VfsUri {
    /// Validate the shape without touching the filesystem. Providers remain responsible
    /// for native path rules, access checks, links and containment at operation time.
    pub fn validate(&self) -> Result<(), AppError> {
        let mut current = self;
        for depth in 0..=8 {
            let valid = match current {
                Self::Local { path } => {
                    let drive = matches!(
                        path.as_bytes(),
                        [b'a'..=b'z' | b'A'..=b'Z', b':', b'\\' | b'/', ..]
                    );
                    let unc = path.strip_prefix(r"\\").is_some_and(|s| {
                        let mut parts = s.split(['/', '\\']);
                        parts.next().is_some_and(valid_name) && parts.next().is_some_and(valid_name)
                    });
                    !path.contains('\0') && (drive || unc || path.starts_with('/'))
                }
                Self::Wsl { distro, linux_path } => {
                    valid_name(distro) && linux_path.starts_with('/') && !linux_path.contains('\0')
                }
                Self::Cloud { remote, path } => valid_name(remote) && relative_path(path),
                Self::Archive { inner_path, outer } => {
                    if depth < 8 && relative_path(inner_path) {
                        current = outer;
                        continue;
                    }
                    false
                }
            };
            if valid {
                return Ok(());
            }
            break;
        }
        Err(AppError::InvalidLocation("Invalid file location".into()))
    }
}

fn valid_name(name: &str) -> bool {
    !matches!(name, "" | "." | ".." | "?") && !name.contains(['/', '\\', ':', '\0'])
}

fn relative_path(path: &str) -> bool {
    path.is_empty() || path.split('/').all(valid_name)
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct FileEntry {
    pub uri: VfsUri,
    pub name: String,
    pub is_dir: bool,
    pub is_archive: bool,
    pub is_symlink: bool,
    pub size: Option<u64>,
    pub modified_ms: Option<i64>,
    pub mime_hint: Option<String>,
    pub hidden: bool,
    pub readonly: bool,
    pub online_only: bool,
    /// An archive file or a directory containing at least one protected file.
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub encrypted: bool,
}

#[derive(Clone, Copy, Debug, Default, Serialize)]
pub struct Capabilities {
    pub write: bool,
    pub rename: bool,
    pub trash: bool,
    pub permanent_delete: bool,
    pub share_link: bool,
}

#[derive(Clone, Copy, Debug, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum ConflictPolicy {
    Skip,
    AutoRename,
    Overwrite,
}

#[derive(Clone, Copy, Debug)]
pub enum DeleteMode {
    Trash,
    PermanentConfirmed,
}

pub type ByteStream = Box<dyn AsyncRead + Send + Unpin>;

/// Bounded batches provide backpressure. A consumer can abandon a listing when
/// a tab changes location. Large files never have to fit into one IPC message.
#[async_trait]
pub trait FileProvider: Send + Sync {
    fn capabilities(&self, uri: &VfsUri) -> Capabilities;
    async fn list_dir(
        &self,
        uri: &VfsUri,
        batches: mpsc::Sender<Vec<FileEntry>>,
        cancel: CancellationToken,
    ) -> Result<(), AppError>;
    async fn stat(&self, uri: &VfsUri) -> Result<FileEntry, AppError>;
    async fn mkdir(&self, uri: &VfsUri) -> Result<(), AppError>;
    async fn rename(
        &self,
        from: &VfsUri,
        to: &VfsUri,
        conflict: ConflictPolicy,
    ) -> Result<(), AppError>;
    async fn delete(&self, uri: &VfsUri, mode: DeleteMode) -> Result<(), AppError>;
    async fn read(&self, uri: &VfsUri) -> Result<ByteStream, AppError>;
    async fn write(
        &self,
        uri: &VfsUri,
        contents: ByteStream,
        conflict: ConflictPolicy,
        cancel: CancellationToken,
    ) -> Result<(), AppError>;
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    #[test]
    fn wire_format_round_trips_across_providers() {
        for json in [
            json!({"scheme":"local","path":r"C:\Users\Ian\A + B"}),
            json!({"scheme":"local","path":r"\\nas\Fotos\東京"}),
            json!({"scheme":"local","path":"/Volumes/SD Card/DCIM"}),
            json!({"scheme":"wsl","distro":"Ubuntu","linux_path":"/home/me"}),
            json!({"scheme":"cloud","remote":"Drive","path":""}),
            json!({"scheme":"archive","outer":{"scheme":"cloud","remote":"Drive","path":"photos.zip"},"inner_path":"東京/1.jpg"}),
        ] {
            let uri: VfsUri = serde_json::from_value(json.clone()).unwrap();
            uri.validate().unwrap();
            assert_eq!(serde_json::to_value(uri).unwrap(), json);
        }
    }

    #[test]
    fn rejects_unrooted_paths_and_archive_escapes() {
        for path in ["", "C:temp", "a/b", r"\\host", "C:\\test\0"] {
            assert!(VfsUri::Local { path: path.into() }.validate().is_err());
        }
        let mut outer = VfsUri::Local {
            path: "/a.zip".into(),
        };
        for entry in ["../a", "/root", "x/../../a", r"..\windows", "c:/file"] {
            assert!(VfsUri::Archive {
                outer: Box::new(outer.clone()),
                inner_path: entry.into()
            }
            .validate()
            .is_err());
        }
        for _ in 0..9 {
            outer = VfsUri::Archive {
                outer: Box::new(outer),
                inner_path: "a.zip".into(),
            };
        }
        assert!(outer.validate().is_err());
    }

    #[test]
    fn structured_error_contract() {
        assert_eq!(
            serde_json::to_value(AppError::Busy("In use".into())).unwrap(),
            json!({"code":"busy", "message":"In use"})
        );
    }
}
