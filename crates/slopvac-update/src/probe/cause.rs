//! Why a probe's output is not a slopvac version document.

use thiserror::Error;

/// Why the output is not a slopvac version document.
#[derive(Debug, Error)]
pub(crate) enum Unparseable {
    /// The child has no standard output pipe to read.
    #[error("the child has no standard output pipe")]
    MissingStdout,
    /// The first byte that is not white space is not `{`.
    #[error("the output is not a JSON object")]
    NotAnObject,
    /// The output is not UTF-8.
    #[error("the output is not UTF-8")]
    NotUtf8(#[source] std::str::Utf8Error),
    /// The output does not parse as a version document.
    #[error("the output is not a version document")]
    Document(#[source] serde_json::Error),
    /// The document names another program.
    #[error("the document names a program other than slopvac")]
    WrongName,
    /// The `version` member is not a semantic version.
    #[error("the version is not a semantic version")]
    Version(#[source] semver::Error),
}
