//! Errors returned by the coin library.
//!
//! One enum covers every failure path: reading files, parsing JSON, and the
//! coin's own rules (bad signatures, not enough coins, and so on). Callers print
//! it with [`std::fmt::Display`], which is why the message text stays stable for tests.

use std::fmt;
use std::io;

/// Something went wrong while opening data, checking a block, or signing a payment.
#[derive(Debug)]
pub enum Error {
    /// A file could not be read or written.
    Io(io::Error),
    /// A ledger, mempool, or wallet file was not valid JSON.
    Json(String),
    /// A coin rule failed (bad signature, wrong nonce, not enough coins, …).
    Message(String),
}

impl Error {
    /// True when the printed message contains `needle`. Handy in tests.
    pub fn contains(&self, needle: &str) -> bool {
        self.to_string().contains(needle)
    }
}

impl fmt::Display for Error {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::Io(err) => write!(f, "{err}"),
            Self::Json(err) | Self::Message(err) => write!(f, "{err}"),
        }
    }
}

impl std::error::Error for Error {
    fn source(&self) -> Option<&(dyn std::error::Error + 'static)> {
        match self {
            Self::Io(err) => Some(err),
            Self::Json(_) | Self::Message(_) => None,
        }
    }
}

/// Lets `?` turn an [`io::Error`] into our [`Error`].
impl From<io::Error> for Error {
    fn from(err: io::Error) -> Self {
        Self::Io(err)
    }
}

/// Lets `?` turn a [`serde_json::Error`] into our [`Error`].
impl From<serde_json::Error> for Error {
    fn from(err: serde_json::Error) -> Self {
        Self::Json(err.to_string())
    }
}

impl From<String> for Error {
    fn from(message: String) -> Self {
        Self::Message(message)
    }
}

impl From<&str> for Error {
    fn from(message: &str) -> Self {
        Self::Message(message.to_string())
    }
}

impl PartialEq for Error {
    fn eq(&self, other: &Self) -> bool {
        match (self, other) {
            (Self::Message(a), Self::Message(b)) | (Self::Json(a), Self::Json(b)) => a == b,
            (Self::Io(a), Self::Io(b)) => a.kind() == b.kind() && a.to_string() == b.to_string(),
            _ => false,
        }
    }
}

impl Eq for Error {}

impl PartialEq<&str> for Error {
    fn eq(&self, other: &&str) -> bool {
        match self {
            Self::Json(err) | Self::Message(err) => err == *other,
            Self::Io(err) => err.to_string() == *other,
        }
    }
}

impl PartialEq<Error> for &str {
    fn eq(&self, other: &Error) -> bool {
        other == self
    }
}
