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
}

impl CliError {
    /// Build an error. Credentials in URLs are stripped from the message.
    #[must_use]
    pub fn new(code: &'static str, message: impl Into<String>) -> Self {
        Self {
            code,
            message: crate::redact::strip_url_userinfo(&message.into()),
            data: None,
            report_message: None,
        }
    }

    /// Build an error whose `raw` message holds untrusted text. The error text is `raw`
    /// escaped once for the terminal, and the report notice keeps `raw`.
    #[must_use]
    pub fn escaping(code: &'static str, raw: &str) -> Self {
        Self::new(code, slopvac_sanitize::line(raw)).with_report_message(raw)
    }

    /// Set the message a report notice carries, when it differs from the error text.
    #[must_use]
    pub fn with_report_message(mut self, raw: &str) -> Self {
        self.report_message = Some(crate::redact::strip_url_userinfo(raw));
        self
    }

    /// Attach the machine-readable detail of this error. The caller passes the data of this
    /// error's own code, so the report notice can carry it.
    #[must_use]
    pub fn with_data(mut self, data: slopvac_model::NoticeData) -> Self {
        self.data = Some(Box::new(data));
        self
    }

    /// The report notice of this error: `notice` with this error's data, when it has data for
    /// the notice's code.
    pub(crate) fn notice_with_data(&self, notice: slopvac_model::Notice) -> slopvac_model::Notice {
        match &self.data {
            // `Notice::with` refuses data of another code; the notice then carries none, so it
            // never holds a shape its code does not declare.
            Some(data) => notice.clone().with((**data).clone()).unwrap_or(notice),
            None => notice,
        }
    }
}

impl fmt::Display for CliError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(f, "error[{}]: {}", self.code, self.message)
    }
}

impl std::error::Error for CliError {}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn renders_the_code_in_brackets() {
        assert_eq!(
            CliError::new("no-input", "pass paths").to_string(),
            "error[no-input]: pass paths"
        );
    }

    #[test]
    fn message_credentials_are_stripped() {
        let e = CliError::new("x", "GET https://u:p@host/a failed");
        assert_eq!(e.message, "GET https://host/a failed");
    }
}
