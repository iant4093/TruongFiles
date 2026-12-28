use serde::Serialize;
use thiserror::Error;

/// Errors crossing the Tauri boundary have a stable code and a displayable message.
/// Provider errors should supply context without including file contents or credentials.
#[derive(Debug, Error, Serialize, PartialEq)]
#[serde(tag = "code", content = "message", rename_all = "snake_case")]
pub enum AppError {
    #[error("{0}")]
    Io(String),
    #[error("{0}")]
    PermissionDenied(String),
    #[error("{0}")]
    NotFound(String),
    #[error("{0}")]
    Conflict(String),
    #[error("{0}")]
    PasswordRequired(String),
    #[error("{0}")]
    LargeFile(String),
    #[error("{0}")]
    InvalidLocation(String),
    #[error("{0}")]
    InvalidSession(String),
    #[error("{0}")]
    Window(String),
    #[error("{0}")]
    Database(String),
    #[error("{0}")]
    Unsupported(String),
    #[error("{0}")]
    Busy(String),
    #[error("{0}")]
    Cancelled(String),
    #[error("{0}")]
    Worker(String),
}

impl From<std::io::Error> for AppError {
    fn from(e: std::io::Error) -> Self {
        use std::io::ErrorKind;
        match e.kind() {
            ErrorKind::NotFound => Self::NotFound(e.to_string()),
            ErrorKind::PermissionDenied => Self::PermissionDenied(e.to_string()),
            ErrorKind::AlreadyExists => Self::Conflict(e.to_string()),
            _ => Self::Io(e.to_string()),
        }
    }
}

pub type ResultOf<T> = Result<T, AppError>;

pub async fn blocking<T: Send + 'static>(
    work: impl FnOnce() -> ResultOf<T> + Send + 'static,
) -> ResultOf<T> {
    tokio::task::spawn_blocking(work)
        .await
        .map_err(|e| AppError::Worker(e.to_string()))?
}

impl From<rusqlite::Error> for AppError {
    fn from(error: rusqlite::Error) -> Self {
        Self::Database(error.to_string())
    }
}

impl From<tauri::Error> for AppError {
    fn from(error: tauri::Error) -> Self {
        Self::Window(error.to_string())
    }
}
