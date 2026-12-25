//! CLI errors with stable codes (docs/contract/policies.md, 3.5).
//!
//! Text output renders `error[<code>]: <message>`. Codes are kebab-case and
//! never change meaning; message text can.

use std::fmt;

/// An error a command reports before it exits with code 2.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct CliError {
    /// Stable kebab-case code.
    pub code: &'static str,
    /// Human message. Not an interface.
    pub message: String,
    /// Machine-readable detail for a code that documents keys, such as a budget refusal. The
    /// report notice of the error carries it as its `data`. `None` for most errors. Boxed, so
    /// an error stays small.
    pub data: Option<Box<slopvac_model::NoticeData>>,
    /// The message a report notice carries when it differs from [`CliError::message`]: the
    /// same text before its untrusted parts (file names, config values) were escaped for
    /// stderr. Each report format escapes the notice for its own output.
    pub report_message: Option<String>,
    /// What failed underneath, reduced to what policies 1.7 allows in an error chain. Read it
    /// through [`std::error::Error::source`]. It never changes the text of the error.
    pub cause: Option<Box<Cause>>,
    /// The file the error is about, as a report shows a path: relative to the root, or
    /// `<external>/<name>`. The report notice carries it as its `path`.
    pub path: Option<String>,
}

/// An error with a stable code and its own rendered text, which [`CliError::from_coded`] turns
/// into a [`CliError`]. It lets an error of another crate, or one whose code the data decides,
/// keep its own text.
pub trait Coded: fmt::Display {
    /// The stable kebab-case code.
    fn code(&self) -> &'static str;
}

impl Coded for slopvac_plugins::RunError {
    fn code(&self) -> &'static str {
        slopvac_plugins::RunError::code(self)
    }
}

impl Coded for slopvac_plugins::revoke::RevocationError {
    fn code(&self) -> &'static str {
        slopvac_plugins::revoke::RevocationError::code(self)
    }
}

impl Coded for slopvac_migrate::CliFailure {
    fn code(&self) -> &'static str {
        slopvac_migrate::CliFailure::code(self)
    }
}

impl Coded for crate::plugin_loader::LoadRefusal {
    fn code(&self) -> &'static str {
        crate::plugin_loader::LoadRefusal::code(self)
    }
}

/// The safe cause of a [`CliError`]: the kind and raw OS code of an I/O error, or the code of a
/// renderer failure. It holds no path and no document text, because the source errors it
/// replaces can carry both.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Cause {
    /// An I/O error, reduced to its kind and raw OS code.
    Io {
        /// The kind of the error.
        kind: std::io::ErrorKind,
        /// The raw OS code, when the error came from the operating system.
        os_code: Option<i32>,
    },
    /// A renderer refused: the catalog code of its error.
    Render {
        /// The code of the renderer's error.
        code: &'static str,
    },
}

impl Cause {
    /// The cause of an I/O error: its kind and raw OS code, never its message.
    #[must_use]
    pub fn io(err: &std::io::Error) -> Self {
        Self::Io {
            kind: err.kind(),
            os_code: err.raw_os_error(),
        }
    }
}

impl fmt::Display for Cause {
    /// The system's own words for the OS code or the kind, or the renderer's code. It never
    /// holds a path, because it is built from the code or the kind alone.
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::Io {
                os_code: Some(code),
                ..
            } => fmt::Display::fmt(&std::io::Error::from_raw_os_error(*code), f),
            Self::Io {
                kind,
                os_code: None,
            } => fmt::Display::fmt(kind, f),
            Self::Render { code } => f.write_str(code),
        }
    }
}

impl std::error::Error for Cause {}

impl CliError {
    /// Build an error. Credentials in URLs are stripped from the message. Private: every error
    /// is built from a catalog entry, from an error with its own code, or by [`Self::escaping`].
    fn raw(code: &'static str, message: impl Into<String>) -> Self {
        Self {
            code,
            message: crate::redact::strip_url_userinfo(&message.into()),
            data: None,
            report_message: None,
            cause: None,
            path: None,
        }
    }

    /// The error of a catalog message: its code and its rendered text.
    #[must_use]
    pub fn from_catalog(message: &dyn slopvac_messages::Catalog) -> Self {
        Self::raw(message.code(), slopvac_messages::render(message))
    }

    /// The text of a catalog message under the stable error `code`, when the entry's own code
    /// names a sentence and not the error that reports it.
    #[must_use]
    pub fn under_code(code: &'static str, message: &dyn slopvac_messages::Catalog) -> Self {
        Self::raw(code, slopvac_messages::render(message))
    }

    /// An error with `code` and an already rendered `text`. Prefer [`Self::from_catalog`],
    /// [`Self::under_code`] and [`Self::from_coded`]: this admits a code that no catalog entry
    /// backs. The migration to those constructors is partial, so some callers still pass a
    /// code and text that a first-party catalog entry could supply.
    #[must_use]
    pub fn from_text(code: &'static str, text: impl Into<String>) -> Self {
        Self::raw(code, text)
    }

    /// The error of a type with a code and text of its own, such as another crate's error.
    #[must_use]
    pub fn from_coded(error: &(impl Coded + ?Sized)) -> Self {
        Self::raw(error.code(), error.to_string())
    }

    /// Name the file this error is about, as a report shows a path.
    #[must_use]
    pub fn with_path(mut self, path: impl Into<String>) -> Self {
        self.path = Some(path.into());
        self
    }

    /// Keep `cause` as the source of this error.
    #[must_use]
    pub fn with_cause(mut self, cause: Cause) -> Self {
        self.cause = Some(Box::new(cause));
        self
    }

    /// Build an error whose `raw` message holds untrusted text. The error text is `raw`
    /// escaped once for the terminal, and the report notice keeps `raw`.
    #[must_use]
    pub fn escaping(code: &'static str, raw: &str) -> Self {
        Self::raw(code, slopvac_sanitize::line(raw)).with_report_message(raw)
    }

    /// Set the message a report notice carries, when it differs from the error text.
    #[must_use]
    pub fn with_report_message(mut self, raw: &str) -> Self {
        self.report_message = Some(crate::redact::strip_url_userinfo(raw));
        self
    }

    /// Attach the machine-readable detail of this error. The error takes the code of `data`,
    /// so its code and its data always agree.
    #[must_use]
    pub fn with_data(mut self, data: slopvac_model::NoticeData) -> Self {
        self.code = data.code();
        self.data = Some(Box::new(data));
        self
    }

    /// The report notice of this error: `notice` with this error's data, when it has data.
    /// The notice then takes its code from the data, so it never holds a shape that its code
    /// does not declare.
    pub(crate) fn notice_with_data(
        &self,
        mut notice: slopvac_model::Notice,
    ) -> slopvac_model::Notice {
        if notice.path.is_none() {
            notice.path.clone_from(&self.path);
        }
        let Some(data) = &self.data else {
            return notice;
        };
        let path = notice.path;
        let message = slopvac_model::NoticeMessage::new(notice.code, notice.message);
        let mut notice =
            slopvac_model::Notice::from_catalog_data(notice.level, message, (**data).clone());
        notice.path = path;
        notice
    }
}

impl fmt::Display for CliError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(f, "error[{}]: {}", self.code, self.message)
    }
}

impl std::error::Error for CliError {
    fn source(&self) -> Option<&(dyn std::error::Error + 'static)> {
        self.cause
            .as_ref()
            .map(|cause| &**cause as &(dyn std::error::Error + 'static))
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn renders_the_code_in_brackets() {
        assert_eq!(
            CliError::from_text("no-input", "pass paths").to_string(),
            "error[no-input]: pass paths"
        );
    }

    #[test]
    fn message_credentials_are_stripped() {
        let e = CliError::from_text("x", "GET https://u:p@host/a failed");
        assert_eq!(e.message, "GET https://host/a failed");
    }

    /// An error built with another code takes the code of its data, and so does its notice,
    /// which carries the data's keys.
    #[test]
    fn an_error_and_its_notice_take_the_code_of_the_data() -> Result<(), Box<dyn std::error::Error>>
    {
        let error = CliError::from_text("lint-failed", "docs/a.md: too many tags").with_data(
            slopvac_model::NoticeData::context_budget_exceeded("tags", 9, "docs/a.md"),
        );
        assert_eq!(error.code, "context-budget-exceeded");
        let bare = slopvac_model::Notice::from_catalog(
            slopvac_model::NoticeLevel::Warning,
            slopvac_model::NoticeMessage::new(
                slopvac_model::KebabName::new("lint-failed")?,
                slopvac_model::NonEmptyString::new("docs/a.md: too many tags")?,
            ),
        )
        .with_path("docs/a.md");
        let notice = error.notice_with_data(bare);
        assert_eq!(notice.code.as_str(), "context-budget-exceeded");
        assert_eq!(notice.path.as_deref(), Some("docs/a.md"));
        assert_eq!(
            serde_json::Value::Object(notice.data),
            serde_json::json!({"budget": "tags", "limit": 9, "path": "docs/a.md"})
        );
        Ok(())
    }

    /// The cause of an error is its source, and it never changes the error text.
    #[test]
    fn the_cause_is_the_source_and_leaves_the_text_alone() {
        let plain = CliError::from_text("output-failed", "cannot write the report");
        assert!(std::error::Error::source(&plain).is_none());
        let io = std::io::Error::from_raw_os_error(28);
        let with = CliError::from_text("output-failed", "cannot write the report")
            .with_cause(Cause::io(&io));
        assert_eq!(with.to_string(), plain.to_string());
        let source = std::error::Error::source(&with).expect("a source");
        assert_eq!(source.to_string(), io.to_string());
    }

    /// A cause built from an error that holds a path shows neither the path nor the message.
    #[test]
    fn an_io_cause_drops_a_custom_message() {
        let io = std::io::Error::new(std::io::ErrorKind::NotFound, "/home/u/secret.md");
        let shown = Cause::io(&io).to_string();
        assert!(!shown.contains("secret"), "{shown}");
        assert_eq!(
            shown,
            std::io::Error::from(std::io::ErrorKind::NotFound).to_string()
        );
    }
}
