//! Errors with stable codes.

use std::fmt;
use std::path::{Path, PathBuf};

use slopvac_config::ConfigError;
use slopvac_config::schema::{Shape, config_shape};
use slopvac_messages::Catalog;
use slopvac_model::{KebabName, NonEmptyString, Notice, NoticeLevel, NoticeMessage};

use crate::messages::{self, AgentsMessage, AgentsText, codes};

/// The registered code for a text that passes a budget. The `slopvac` binary reports the
/// engine's budget errors under the same code.
// TODO(8l4.21.6): take this code from the message registry. `slopvac_context::Error::code()`
// answers `context-tag-limit`, and the binary writes `context-budget-exceeded` as a literal in
// `engine.rs`, so no exported constant carries it yet.
const BUDGET_EXCEEDED: &str = "context-budget-exceeded";

/// The `data.budget` of a claims comparison past the alignment work limit.
const WORK_BUDGET: &str = "claims-alignment-work";

/// A setup or steering failure. Each variant has a stable kebab-case code.
///
/// Every path a variant carries is relative to the project root, or to the working
/// directory for a file the user named on the command line. None is joined to the root, so a
/// caller shows `root.join(path)` and never has to guess whether the root is already in it.
#[derive(Debug, thiserror::Error)]
pub enum AgentsError {
    /// The target escapes the project or is not a Markdown file.
    #[error("{}", messages::unsafe_target(.0))]
    UnsafeTarget(String),
    /// The begin/end markers are missing one half or repeated.
    #[error("{}", messages::markers_malformed(.0))]
    MalformedMarkers(PathBuf),
    /// The file has an unterminated code fence that would hide the block.
    #[error("{}", messages::fence_unclosed(.0))]
    UnclosedFence(PathBuf),
    /// The file is not UTF-8.
    #[error("{}", messages::not_utf8(.0))]
    NotUtf8(PathBuf),
    /// The file changed between read and write.
    #[error("{}", messages::conflict(.0))]
    Conflict(PathBuf),
    /// The path holds a file slopvac did not write.
    #[error("{}", messages::not_managed(.0))]
    NotManaged(PathBuf),
    /// A usage mistake.
    #[error("{0}")]
    Usage(String),
    /// A review policy refusal with its own stable code.
    #[error("{message}")]
    #[non_exhaustive]
    Coded {
        /// The stable code.
        code: &'static str,
        /// The message.
        message: String,
        /// The failure behind it, when there is one.
        #[source]
        source: Option<Box<dyn std::error::Error + Send + Sync>>,
    },
    /// The config could not be loaded; the code is the config crate's.
    ///
    /// Display carries only the redacted summary. The snippets are behind
    /// [`AgentsError::diagnostics`].
    #[error("{source}")]
    Config {
        /// The `config-*` code.
        code: &'static str,
        /// The cause, with its values redacted.
        #[source]
        source: ConfigFailure,
    },
    /// `slopvac-text` failed to segment or tokenize.
    #[error("{}", messages::text_failed(.0))]
    Text(#[from] slopvac_text::TextError),
    /// A context budget was passed: the text holds more sentences than its size allows.
    #[error(transparent)]
    Context(#[from] slopvac_context::Error),
    /// An input passed a context budget. `shown` is its path as the user gave it, under the
    /// working directory, or `<external>/<file name>` outside it.
    #[error("{}: {source}", slopvac_sanitize::line(.shown))]
    InputBudget {
        /// The input, as shown to the user.
        shown: String,
        /// The budget refusal. Boxed, so the variant stays small.
        #[source]
        source: Box<slopvac_context::Error>,
    },
    /// A claims comparison would do more work than its size allows. `shown` is the revised
    /// input as shown to the user, once the command has named it.
    #[error("{}", messages::work_limit(*.limit))]
    WorkBudget {
        /// The most work the comparison was allowed to do, in steps.
        limit: usize,
        /// The revised input, as shown to the user.
        shown: Option<String>,
    },
    /// A step failed after earlier files were already written.
    #[error("{}", messages::partial(.source, .changed))]
    Partial {
        /// Display paths of the files written before the failure.
        changed: Vec<String>,
        /// The failure.
        #[source]
        source: Box<AgentsError>,
    },
    /// An I/O failure.
    #[error("{}", messages::io_failure(.path, .source))]
    Io {
        /// The file involved.
        path: PathBuf,
        /// The cause.
        source: std::io::Error,
    },
    /// An I/O failure on a file the user named on the command line. The label is final:
    /// `AgentsError::named_label` classified the path as the read resolves it, and the
    /// caller must show it as it is, without resolving it again.
    #[error("{}", messages::io_failure(Path::new(.label), .source))]
    IoNamed {
        /// The redacted label of the file.
        label: String,
        /// The cause.
        source: std::io::Error,
    },
}

/// A [`ConfigError`] whose `Display` and `Debug` never print config values.
///
/// The wrapped error renders source snippets, and a snippet of an invalid setting can hold
/// the vocabulary terms the user wrote. This wrapper shows the stable code, the key path and
/// `file:line:column` only, so an error chain is safe to log. Callers who may show the
/// snippets to the user ask for them with [`ConfigFailure::diagnostics`]. The wrapped
/// error is not a `source()`, because its own `Display` is not redacted.
pub struct ConfigFailure {
    error: ConfigError,
    /// The file label is final: it was classified as the read resolves it.
    labelled: bool,
}

impl ConfigFailure {
    /// Wrap `error`. With `root`, the path of an unreadable or oversized file is replaced
    /// by its label under the root (policies.md section 1.7), classified physically as the
    /// read resolves it (see `AgentsError::named_label_in`), so no form of the error shows a
    /// directory above the project and `link/..` cannot place an external file in the project.
    /// That label is final: [`ConfigFailure::paths`] leaves it out, so the caller does not
    /// resolve it again. Discovery already gives root-relative paths and passes `None`.
    pub(crate) fn new(mut error: ConfigError, root: Option<&Path>) -> Self {
        let mut labelled = false;
        if let (Some(root), ConfigError::Io { path, .. } | ConfigError::TooLarge { path, .. }) =
            (root, &mut error)
        {
            // The read resolves a relative path from the process directory, so label that
            // path, classified against the project root made absolute the same way.
            let base = std::env::current_dir().unwrap_or_default();
            *path = AgentsError::named_label_in(&base.join(path.as_str()), &base.join(root));
            labelled = true;
        }
        Self { error, labelled }
    }

    /// The stable `config-*` code.
    #[must_use]
    pub fn code(&self) -> &'static str {
        self.error.code().as_str()
    }

    /// Each path the diagnostics print, exactly as they print it, so a caller can replace
    /// it whole instead of guessing where a path ends. A path that already carries its final
    /// label is not listed.
    #[must_use]
    pub fn paths(&self) -> Vec<String> {
        match &self.error {
            ConfigError::Io { path, .. } | ConfigError::TooLarge { path, .. } if !self.labelled => {
                vec![path.clone()]
            }
            _ => Vec::new(),
        }
    }

    /// The rendered diagnostics, with source snippets. May contain config values: show
    /// them to the user, never log them.
    #[must_use]
    pub fn diagnostics(&self) -> String {
        self.error.render()
    }
}

/// The key path as a JSON pointer that names only what the schema defines.
///
/// Unknown keys and data keys (such as rule names) come from the user's repository and may
/// be private terms, so each shows as `<key>`. A list index shows as the number. The full
/// path stays in [`ConfigFailure::diagnostics`].
fn redacted_pointer(path: &[String]) -> String {
    if path.is_empty() {
        return "(document)".to_owned();
    }
    let root = config_shape();
    let mut shape = Some(&root);
    let mut out = String::new();
    for segment in path {
        out.push('/');
        // `Either` is a table when the path goes on into a key.
        if let Some(Shape::Either { table, .. }) = shape {
            shape = Some(table);
        }
        match shape {
            Some(Shape::Table(t)) => {
                if let Some((name, next)) = t.fields.iter().find(|(name, _)| name == segment) {
                    out.push_str(name);
                    shape = Some(next);
                } else {
                    out.push_str("<key>");
                    shape = None;
                }
            }
            Some(Shape::Map { value, .. }) => {
                out.push_str("<key>");
                shape = Some(value);
            }
            Some(Shape::List { item, .. }) if segment.bytes().all(|b| b.is_ascii_digit()) => {
                out.push_str(segment);
                shape = Some(item);
            }
            _ => {
                out.push_str("<key>");
                shape = None;
            }
        }
    }
    out
}

impl fmt::Display for ConfigFailure {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match &self.error {
            // The path is the one the caller gave and the reason is a fixed phrase.
            ConfigError::Io { .. } | ConfigError::TooLarge { .. } => f.write_str(
                &AgentsText::ConfigFailureLine {
                    code: self.code().to_owned(),
                    message: self.error.to_string(),
                }
                .to_string(),
            ),
            ConfigError::Rejected(r) => {
                for (i, d) in r.diagnostics.iter().enumerate() {
                    if i > 0 {
                        f.write_str("\n")?;
                    }
                    let key = redacted_pointer(&d.path);
                    let text = match d.position(&r.text) {
                        Some((line, column)) => AgentsText::ConfigInvalidSetting {
                            code: d.code.as_str().to_owned(),
                            key,
                            file: r.file.clone(),
                            line,
                            column,
                        }
                        .to_string(),
                        None => AgentsText::ConfigInvalidSettingUnplaced {
                            code: d.code.as_str().to_owned(),
                            key,
                            file: r.file.clone(),
                        }
                        .to_string(),
                    };
                    f.write_str(&text)?;
                }
                Ok(())
            }
        }
    }
}

impl fmt::Debug for ConfigFailure {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_tuple("ConfigFailure")
            .field(&format_args!("{self}"))
            .finish()
    }
}

impl std::error::Error for ConfigFailure {
    fn source(&self) -> Option<&(dyn std::error::Error + 'static)> {
        match &self.error {
            // The operating-system error carries no config value.
            ConfigError::Io { source, .. } => Some(source),
            ConfigError::TooLarge { .. } | ConfigError::Rejected(_) => None,
        }
    }
}

impl AgentsError {
    /// The stable error code.
    #[must_use]
    pub fn code(&self) -> &'static str {
        match self {
            Self::UnsafeTarget(_) => codes::UNSAFE_TARGET,
            Self::MalformedMarkers(_) | Self::UnclosedFence(_) => codes::MALFORMED,
            Self::NotUtf8(_) => codes::NOT_UTF8,
            Self::Conflict(_) => codes::CONFLICT,
            Self::NotManaged(_) => codes::NOT_MANAGED,
            Self::Usage(_) => codes::USAGE,
            Self::Coded { code, .. } | Self::Config { code, .. } => code,
            Self::Partial { source, .. } => source.code(),
            Self::Text(_) => codes::TEXT_FAILED,
            Self::Context(_) | Self::InputBudget { .. } | Self::WorkBudget { .. } => {
                BUDGET_EXCEEDED
            }
            Self::Io { .. } | Self::IoNamed { .. } => codes::IO,
        }
    }

    /// The budget this error reports as passed, with its limit, when it is a context budget
    /// refusal: `("tags", n)`, `("sentences", n)` or `("claims-alignment-work", n)`.
    #[must_use]
    pub fn budget(&self) -> Option<(&'static str, usize)> {
        match self {
            Self::Context(error) => error.budget(),
            Self::InputBudget { source, .. } => source.budget(),
            Self::WorkBudget { limit, .. } => Some((WORK_BUDGET, *limit)),
            Self::Partial { source, .. } => source.budget(),
            _ => None,
        }
    }

    /// The input a budget refusal names, as shown to the user.
    #[must_use]
    pub fn input_path(&self) -> Option<&str> {
        match self {
            Self::InputBudget { shown, .. } => Some(shown),
            Self::WorkBudget { shown, .. } => shown.as_deref(),
            Self::Partial { source, .. } => source.input_path(),
            _ => None,
        }
    }

    /// The config diagnostics with source snippets, when this is a config error. They may hold
    /// config values: show them to the user, never log them.
    #[must_use]
    pub fn diagnostics(&self) -> Option<String> {
        match self {
            Self::Config { source, .. } => Some(source.diagnostics()),
            _ => None,
        }
    }

    /// A refusal with the stable `code` and the text `message`, and no cause behind it.
    #[must_use]
    pub fn new_coded(code: &'static str, message: impl Into<String>) -> Self {
        Self::Coded {
            code,
            message: message.into(),
            source: None,
        }
    }

    /// This error with `source` as its cause. An error without a code field is returned as it is.
    #[must_use]
    pub fn with_source(mut self, source: impl std::error::Error + Send + Sync + 'static) -> Self {
        if let Self::Coded { source: slot, .. } = &mut self {
            *slot = Some(Box::new(source));
        }
        self
    }

    /// This error with its code kept and its text, its paths and its cause replaced by the
    /// `recipe-plugin-text-withheld` sentence: what a caller may see of a recipe failure when the
    /// plugin that chose the paths receives environment variables (config.md, section 1.3.1).
    #[must_use]
    pub(crate) fn withheld(self) -> Self {
        Self::new_coded(
            self.code(),
            messages::AgentsPhrase::RecipePluginTextWithheld.as_static(),
        )
    }

    /// A refusal with the stable code and the rendered text of `message`.
    pub(crate) fn coded(message: &AgentsMessage) -> Self {
        Self::new_coded(message.code(), message.to_string())
    }

    /// A usage failure with the text `message`.
    pub(crate) fn usage(message: impl Into<String>) -> Self {
        Self::Usage(
            AgentsMessage::Usage {
                message: message.into(),
            }
            .to_string(),
        )
    }

    /// The label of a file the user named on the command line.
    ///
    /// The full path is classified physically, as the read resolves it: `link/..` names the
    /// directory the read reaches, and a final symlink counts as the file it points at. A file
    /// inside the working directory shows under it, with the name as the user gave it, also
    /// when that name is a link, even one to a missing file there
    /// (`slopvac_fs::display_physical`). A file whose physical destination is outside shows as
    /// `<external>/<name as given>`, and an absolute path never appears.
    pub(crate) fn named_label(path: &Path) -> String {
        let cwd = std::env::current_dir().unwrap_or_else(|_| PathBuf::from("."));
        Self::named_label_in(path, &cwd)
    }

    /// [`Self::named_label`] for an explicit working directory `cwd`.
    pub(crate) fn named_label_in(path: &Path, cwd: &Path) -> String {
        let (Some(name), Some(dir)) = (path.file_name(), path.parent()) else {
            return slopvac_fs::display_physical(&cwd.join(path), cwd);
        };
        let (Some(root), Some(full)) = (
            slopvac_fs::resolve_physical(cwd),
            slopvac_fs::resolve_physical(&cwd.join(path)),
        ) else {
            // The read found no file here. A dangling link still has a name to show.
            return slopvac_fs::display_physical(&cwd.join(path), cwd);
        };
        if !full.starts_with(&root) {
            return slopvac_fs::display_external(Path::new(name));
        }
        match slopvac_fs::resolve_physical(&cwd.join(dir)) {
            Some(dir) => slopvac_fs::display_under_root(&dir.join(name), &root),
            None => slopvac_fs::display_external(path),
        }
    }

    /// An I/O failure on a file the user named on the command line, with its
    /// `named_label`. No absolute path reaches Display, Debug or the cause.
    pub(crate) fn io_named(path: &Path, source: std::io::Error) -> Self {
        Self::IoNamed {
            label: Self::named_label(path),
            source,
        }
    }

    pub(crate) fn io(path: impl Into<PathBuf>, source: std::io::Error) -> Self {
        Self::Io {
            path: path.into(),
            source,
        }
    }
}

/// Build a [`Notice`] from a notice message of the catalog.
///
/// # Errors
/// The code is not kebab-case or the message is empty. Both are coding mistakes.
pub(crate) fn notice(level: NoticeLevel, message: &AgentsMessage) -> Result<Notice, AgentsError> {
    let code = message.code();
    let invalid = |what: String| {
        AgentsError::coded(&AgentsMessage::NoticeInvalid {
            notice_code: code.to_owned(),
            reason: what,
        })
    };
    let kebab = KebabName::new(code).map_err(|e| invalid(e.to_string()))?;
    let text = NonEmptyString::new(message.to_string()).map_err(|e| invalid(e.to_string()))?;
    Ok(Notice::from_catalog(level, NoticeMessage::new(kebab, text)))
}

#[cfg(all(test, unix))]
mod tests {
    use slopvac_fs::fork_fence::FencedCommand as _;
    use std::os::unix::fs::symlink;

    use super::*;

    /// A working directory and an outside directory, both temporary.
    fn dirs() -> (tempfile::TempDir, tempfile::TempDir) {
        (tempfile::tempdir().unwrap(), tempfile::tempdir().unwrap())
    }

    fn label(cwd: &tempfile::TempDir, path: &str) -> String {
        let cwd = cwd.path().canonicalize().unwrap();
        AgentsError::named_label_in(Path::new(path), &cwd)
    }

    #[test]
    fn a_final_symlink_to_an_external_file_shows_as_external_with_the_given_name() {
        let (root, outside) = dirs();
        let target = outside.path().join("secret-dir/unreadable.md");
        std::fs::create_dir_all(target.parent().unwrap()).unwrap();
        symlink(&target, root.path().join("alias.md")).unwrap();
        assert_eq!(label(&root, "alias.md"), "<external>/alias.md");
    }

    #[test]
    fn a_final_symlink_to_a_file_inside_the_root_keeps_its_given_name() {
        let (root, _) = dirs();
        std::fs::write(root.path().join("real.md"), "x").unwrap();
        symlink("real.md", root.path().join("alias.md")).unwrap();
        assert_eq!(label(&root, "alias.md"), "alias.md");
    }

    #[test]
    fn dot_dot_after_a_link_names_the_physical_parent() {
        let (root, outside) = dirs();
        std::fs::create_dir(outside.path().join("sub")).unwrap();
        symlink(outside.path().join("sub"), root.path().join("link")).unwrap();
        std::fs::write(root.path().join("x.md"), "in project").unwrap();
        // Lexically `link/../x.md` is `x.md` in the project; physically it is outside.
        assert_eq!(label(&root, "link/../x.md"), "<external>/x.md");
    }

    #[test]
    fn an_absolute_path_outside_the_root_shows_only_its_file_name() {
        let (root, outside) = dirs();
        let shown = label(&root, outside.path().join("a.md").to_str().unwrap());
        assert_eq!(shown, "<external>/a.md");
    }

    fn config_label(root: &Path, path: &str) -> String {
        let missing = std::io::Error::from(std::io::ErrorKind::NotFound);
        let failure = ConfigFailure::new(ConfigError::io(path, missing), Some(root));
        failure.to_string()
    }

    #[test]
    fn a_relative_config_is_labelled_from_the_process_directory_with_a_dot_root() {
        // The read opens `x.toml` in the process directory, which is inside root ".".
        let shown = config_label(Path::new("."), "x.toml");
        assert!(shown.contains("cannot read x.toml"), "{shown}");
        assert!(!shown.contains("<external>"), "{shown}");
    }

    const LINK_CHILD: &str = "SLOPVAC_TEST_DOT_ROOT_LINK_CHILD";

    /// The label resolves "." from the process directory, so the test re-runs itself in a
    /// child whose working directory is a `TempDir` holding the link; this process's
    /// working directory is never written.
    #[test]
    fn a_relative_config_behind_a_link_is_external_with_a_dot_root() {
        if std::env::var_os(LINK_CHILD).is_some() {
            let shown = config_label(Path::new("."), "link/../x.toml");
            assert!(shown.contains("cannot read <external>/x.toml"), "{shown}");
            return;
        }
        let (cwd, outside) = dirs();
        symlink(outside.path(), cwd.path().join("link")).unwrap();
        let name = "error::tests::a_relative_config_behind_a_link_is_external_with_a_dot_root";
        let out = std::process::Command::new(std::env::current_exe().unwrap())
            .args(["--exact", name, "--test-threads=1", "--nocapture"])
            .current_dir(cwd.path())
            .env(LINK_CHILD, "1")
            .output_fenced()
            .unwrap();
        let text = String::from_utf8_lossy(&out.stdout) + String::from_utf8_lossy(&out.stderr);
        assert!(out.status.success(), "{text}");
        assert!(text.contains("1 passed"), "the child ran no test: {text}");
    }
}

#[cfg(test)]
mod unplaced_tests {
    #![allow(clippy::unwrap_used, reason = "test code: a panic is a failed test")]
    use super::*;

    /// A refused config whose first diagnostic is a failure of the parser: the diagnostic of
    /// malformed TOML, marked as caused by no position.
    fn unplaced() -> ConfigFailure {
        let mut err = slopvac_config::check_text("slopvac.toml", "a = \n".to_owned())
            .expect_err("malformed TOML is refused");
        if let ConfigError::Rejected(rejected) = &mut err {
            rejected.diagnostics[0].located = false;
        }
        ConfigFailure::new(err, None)
    }

    /// The library display names the file and no line or column.
    #[test]
    fn an_unplaced_diagnostic_displays_the_file_with_no_position() {
        let shown = unplaced().to_string();
        assert!(shown.contains("config-parse"), "{shown}");
        assert!(shown.contains("at slopvac.toml"), "{shown}");
        assert!(!shown.contains("slopvac.toml:"), "{shown}");
    }

    /// The renderer of the config crate, which the CLI agents path shows, names the file with
    /// no line or column either.
    #[test]
    fn an_unplaced_diagnostic_renders_with_no_position_in_the_config_renderer() {
        let rendered = unplaced().diagnostics();
        let pointer = rendered
            .lines()
            .find(|l| l.contains("slopvac.toml"))
            .expect("a pointer line");
        assert!(!pointer.contains("slopvac.toml:"), "{rendered}");
    }
}
