use std::fmt;

use crate::MAX_DEPTH;

/// Why a [`Schemaless`](crate::Schemaless) refused a document, a value or a path.
#[derive(Debug)]
#[non_exhaustive]
pub enum Error {
    /// The document would nest more than [`MAX_DEPTH`] levels of objects and lists.
    TooDeep,
    /// The value is a scalar (a string, a number or a boolean) where an object or a list is needed.
    NotAnArray,
    /// A path with no segments.
    EmptyPath,
    /// A key that `serde_json` keeps for itself (`$serde_json::private::Number` or `...::RawValue`): a document that
    /// held it could not be read back.
    ReservedKey,
    /// The text is not JSON that `serde_json` can read. This includes a text that nests deeper than its own limit,
    /// which is the same [`MAX_DEPTH`].
    Json(serde_json::Error),
}

impl fmt::Display for Error {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::TooDeep => write!(formatter, "the document would nest more than {MAX_DEPTH} levels"),
            Self::NotAnArray => formatter.write_str("expected a JSON object or list"),
            Self::EmptyPath => formatter.write_str("the path has no segments"),
            Self::ReservedKey => formatter.write_str("the key is reserved by serde_json"),
            Self::Json(error) => write!(formatter, "invalid JSON: {error}"),
        }
    }
}

impl std::error::Error for Error {
    fn source(&self) -> Option<&(dyn std::error::Error + 'static)> {
        match self {
            Self::Json(error) => Some(error),
            Self::TooDeep | Self::NotAnArray | Self::EmptyPath | Self::ReservedKey => None,
        }
    }
}
