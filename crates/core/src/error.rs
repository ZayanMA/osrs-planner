//! Shared error type for the planner crates (not axum-specific — the server crate maps these
//! to HTTP responses). Mirrors the kinds of failure the TS backend just threw and let the
//! `/api` error handler in index.ts catch.

use std::fmt;

#[derive(Debug, thiserror::Error)]
pub enum Error {
    #[error("io error: {0}")]
    Io(#[from] std::io::Error),
    #[error("json error: {0}")]
    Json(#[from] serde_json::Error),
    /// A plain message, for cases the TS code expressed as `throw new Error("...")`.
    #[error("{0}")]
    Message(String),
}

impl Error {
    pub fn msg(message: impl fmt::Display) -> Self {
        Error::Message(message.to_string())
    }
}

pub type Result<T> = std::result::Result<T, Error>;
