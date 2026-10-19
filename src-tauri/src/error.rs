//! Unified error type for the Omni Music application.
//!
//! All internal functions return `Result<T, AppError>`. At the Tauri command
//! boundary the error is converted to `String` via the blanket `Into<String>`
//! implementation (Tauri requires `Result<T, String>`).

use thiserror::Error;

/// Domain-level error variants for Omni Music.
#[derive(Debug, Error)]
pub enum AppError {
    #[error("Database error: {0}")]
    Db(#[from] rusqlite::Error),

    #[error("IO error: {0}")]
    Io(#[from] std::io::Error),

    #[error("HTTP error: {0}")]
    Http(#[from] reqwest::Error),

    #[error("JSON error: {0}")]
    Json(#[from] serde_json::Error),

    #[error("Lock poisoned")]
    LockPoisoned,

    #[error("Not found: {0}")]
    NotFound(String),

    #[error("LLM error: {0}")]
    Llm(String),

    #[error("Validation error: {0}")]
    Validation(String),

    #[error("{0}")]
    Generic(String),
}

impl From<String> for AppError {
    fn from(s: String) -> Self {
        AppError::Generic(s)
    }
}

impl From<&str> for AppError {
    fn from(s: &str) -> Self {
        AppError::Generic(s.to_string())
    }
}

/// Convert a poisoned `MutexGuard` error into `AppError::LockPoisoned`.
/// Usage: `state.conn.lock().map_err(lock_err)?`
pub fn lock_err<T>(_: std::sync::PoisonError<T>) -> AppError {
    AppError::LockPoisoned
}
