//! One error type for the whole CLI. `kind` mirrors the Python exception class names
//! (WrapbookError, AuthError, TimeError, ...) because `--json` prints it as `{"error": kind}`.

use std::fmt;

#[derive(Debug, Clone)]
pub struct WbError {
    pub kind: &'static str,
    pub message: String,
    /// Usage / safety-gate problems exit with code 2, everything else with 1.
    pub usage: bool,
}

pub type Result<T> = std::result::Result<T, WbError>;

impl WbError {
    pub fn new(kind: &'static str, message: impl Into<String>) -> Self {
        WbError { kind, message: message.into(), usage: false }
    }
    pub fn usage(message: impl Into<String>) -> Self {
        WbError { kind: "UsageError", message: message.into(), usage: true }
    }
    pub fn exit_code(&self) -> i32 {
        if self.usage { 2 } else { 1 }
    }
}

impl fmt::Display for WbError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(&self.message)
    }
}

impl std::error::Error for WbError {}

/// `err!("TimeError", "bad time {x}")` -> WbError
#[macro_export]
macro_rules! err {
    ($kind:expr, $($arg:tt)*) => { $crate::error::WbError::new($kind, format!($($arg)*)) };
}

/// `bail!("KitError", "...")` -> return Err(...)
#[macro_export]
macro_rules! bail {
    ($kind:expr, $($arg:tt)*) => { return Err($crate::err!($kind, $($arg)*)) };
}

/// Plain backend failure (Python's WrapbookError).
pub fn wb(msg: impl Into<String>) -> WbError {
    WbError::new("WrapbookError", msg)
}

impl From<std::io::Error> for WbError {
    fn from(e: std::io::Error) -> Self {
        WbError::new("OSError", e.to_string())
    }
}

impl From<serde_json::Error> for WbError {
    fn from(e: serde_json::Error) -> Self {
        WbError::new("ValueError", format!("JSON: {e}"))
    }
}
