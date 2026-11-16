use std::fmt;

/// Exit codes are part of the interface: agents branch on them.
pub const NOT_FOUND: i32 = 1;
pub const USAGE: i32 = 2;
pub const PARSE: i32 = 3;
/// The edited text does not parse: the transaction was not applied.
pub const INVALID: i32 = 4;
/// A stale hash or a target that cannot be re-resolved.
pub const CONFLICT: i32 = 5;
/// Cannot write the result.
pub const IO: i32 = 6;
/// Verification found errors; the transaction was rolled back.
pub const VERIFY: i32 = 7;

#[derive(Debug)]
pub struct Failure {
    pub code: i32,
    pub msg: String,
}

impl Failure {
    pub fn new(code: i32, msg: impl Into<String>) -> Self {
        Self {
            code,
            msg: msg.into(),
        }
    }

    pub fn usage(msg: impl Into<String>) -> Self {
        Self::new(USAGE, msg)
    }

    pub fn not_found(msg: impl Into<String>) -> Self {
        Self::new(NOT_FOUND, msg)
    }
}

impl fmt::Display for Failure {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(&self.msg)
    }
}

impl std::error::Error for Failure {}

pub type Result<T> = std::result::Result<T, Failure>;
