//! Core error types; `Display` is for logs (the app crate localizes UI strings).

use std::fmt;

use crate::dialect::Encoding;

#[derive(Debug)]
pub enum SaveError {
    NoPath,
    Loading,
    Busy,
    Unencodable { encoding: Encoding, value: String },
    Io(std::io::Error),
}

impl fmt::Display for SaveError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            SaveError::NoPath => write!(f, "no destination path"),
            SaveError::Loading => write!(f, "cannot save while the file is loading"),
            SaveError::Busy => write!(f, "the file is in use by a background task"),
            SaveError::Unencodable { encoding, value } => {
                write!(f, "{value:?} cannot be represented in {}", encoding.label())
            }
            SaveError::Io(e) => write!(f, "{e}"),
        }
    }
}

impl std::error::Error for SaveError {
    fn source(&self) -> Option<&(dyn std::error::Error + 'static)> {
        match self {
            SaveError::Io(e) => Some(e),
            _ => None,
        }
    }
}

impl From<std::io::Error> for SaveError {
    fn from(e: std::io::Error) -> Self {
        SaveError::Io(e)
    }
}

impl SaveError {
    pub(crate) fn other(e: impl fmt::Display) -> Self {
        SaveError::Io(std::io::Error::other(e.to_string()))
    }
}
