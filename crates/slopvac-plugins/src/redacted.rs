//! Values that never print in full: a path outside every project, and the value of an
//! environment variable that a plugin receives.

use std::fmt;
use std::ops::Deref;
use std::path::{Path, PathBuf};

/// A path in a per-user directory outside every project, such as the trust store or an
/// environment record.
///
/// The path itself stays available through [`Deref`], so code that reads the file or builds a
/// message from it is unchanged. `Debug` prints only `<external>/<file name>`, so `{:?}` of an
/// error that holds one names no absolute path (policies section 1.7). The type has no
/// `Display`: a message takes the path through the redaction helpers of `slopvac-fs`.
#[derive(Clone, PartialEq, Eq)]
pub struct ExternalPath(PathBuf);

impl fmt::Debug for ExternalPath {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        fmt::Debug::fmt(&slopvac_fs::display_external(&self.0), f)
    }
}

impl Deref for ExternalPath {
    type Target = Path;

    fn deref(&self) -> &Path {
        &self.0
    }
}

impl From<PathBuf> for ExternalPath {
    fn from(path: PathBuf) -> Self {
        Self(path)
    }
}

impl From<&Path> for ExternalPath {
    fn from(path: &Path) -> Self {
        Self(path.to_path_buf())
    }
}

/// The value of an environment variable that the host passes to a plugin. It may be a secret.
///
/// `Debug` prints `<redacted>` and the type has no `Display`, so a spec, a trust input or an
/// error that holds one never shows the value (config.md, section 1.3.1). The launch and the
/// trust hash read it through [`EnvValue::expose`].
#[derive(Clone, PartialEq, Eq)]
pub struct EnvValue(String);

impl EnvValue {
    /// The value itself, for the launch and the trust commitment only.
    #[must_use]
    pub fn expose(&self) -> &str {
        &self.0
    }
}

impl fmt::Debug for EnvValue {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str("<redacted>")
    }
}

impl From<String> for EnvValue {
    fn from(value: String) -> Self {
        Self(value)
    }
}

impl From<&str> for EnvValue {
    fn from(value: &str) -> Self {
        Self(value.to_owned())
    }
}
