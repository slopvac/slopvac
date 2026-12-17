//! The directory-walk rule that `lint` and `validate` share.

/// Directory names a walk never enters (below the target itself). A walk also skips every
/// symlink it meets below the target. `lint` and `validate` both apply this rule, so a
/// directory walk selects the same documents in both.
pub const SKIP_DIRS: &[&str] = &[
    ".git",
    ".hg",
    ".svn",
    ".venv",
    "venv",
    "node_modules",
    "vendor",
    "build",
    "dist",
    "target",
    "__pycache__",
];
