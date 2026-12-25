use std::fmt;

/// The numbers are part of the C interface.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
#[repr(i32)]
pub enum Kind {
    /// The caller has passed something wrong.
    Argument = -1,
    /// The other program does not answer.
    Unreachable = -2,
    /// The token of the adapter is wrong or lacks a right.
    NoAccess = -3,
    /// The player has not proven who they are.
    Refused = -4,
    /// The player is banned.
    Banned = -5,
    /// A failure in the library or in the other program.
    Internal = -6,
    /// The game was not started by a Crustline program.
    NoSession = -7,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Error {
    pub kind: Kind,
    /// For people.
    pub message: String,
    /// For [`Kind::Banned`]: a JSON object with `reason` and `expires`.
    pub details: Option<String>,
}

impl Error {
    pub(crate) fn new(kind: Kind, message: impl Into<String>) -> Self {
        Self {
            kind,
            message: message.into(),
            details: None,
        }
    }
}

impl fmt::Display for Error {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(&self.message)
    }
}

impl std::error::Error for Error {}
