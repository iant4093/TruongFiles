//! In-process, offline conversion and preview primitives. No GUI or network dependencies.
pub mod data;
pub mod documents;
pub mod pdf;
pub mod pictures;
pub mod raw;
use std::io;
use thiserror::Error;

#[derive(Debug, Error)]
pub enum Error {
    #[error("{0}")]
    Invalid(String),
    #[error("Cancelled.")]
    Cancelled,
    #[error("{0}")]
    Io(#[from] io::Error),
    #[error("Couldn’t process this image. {0}")]
    Image(#[from] image::ImageError),
    #[error("Invalid delimited text. {0}")]
    Csv(#[from] csv::Error),
    #[error("Invalid JSON. {0}")]
    Json(#[from] serde_json::Error),
    #[error("Couldn’t process Parquet. {0}")]
    Parquet(#[from] parquet::errors::ParquetError),
}
pub type Result<T> = std::result::Result<T, Error>;
