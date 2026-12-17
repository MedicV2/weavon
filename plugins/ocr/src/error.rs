//! The failures of a run and their exit codes.

use std::fmt;

/// Why a run failed. Each kind has its own exit code, so the caller can
/// tell a bad input from a bad pack without reading the message.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Failure {
    /// The command line is wrong.
    Usage(String),
    /// The input is malformed, or it uses a feature that the program does
    /// not read.
    Input(String),
    /// The input passes a size limit.
    Limit(String),
    /// The pack is missing, damaged, or breaks a licence rule.
    Pack(String),
    /// The recognition backend failed or gave output of the wrong shape.
    Backend(String),
}

impl Failure {
    /// Returns the exit code of the failure.
    pub fn exit_code(&self) -> u8 {
        match self {
            Failure::Usage(_) => 2,
            Failure::Input(_) => 3,
            Failure::Limit(_) => 4,
            Failure::Pack(_) => 5,
            Failure::Backend(_) => 6,
        }
    }
}

impl fmt::Display for Failure {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Failure::Usage(message)
            | Failure::Input(message)
            | Failure::Limit(message)
            | Failure::Pack(message)
            | Failure::Backend(message) => f.write_str(message),
        }
    }
}

/// The result of each step of a run.
pub type Result<T> = std::result::Result<T, Failure>;
