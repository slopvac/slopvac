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
    pub(crate) fn notice_with_data(&self, notice: slopvac_model::Notice) -> slopvac_model::Notice {
        let Some(data) = &self.data else {
            return notice;
        };
        let path = notice.path;
        let message = slopvac_model::NoticeMessage::new(notice.code, notice.message);
        let mut notice =
            slopvac_model::Notice::from_catalog_data(notice.level, message, (**data).clone());
        if notice.code.as_str() == "rules-budget-exceeded" {
            notice.data.remove("limit");
        }
        notice.path = path;
        notice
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

    /// An error built with another code takes the code of its data, and so does its notice,
    /// which carries the data's keys.
    #[test]
    fn an_error_and_its_notice_take_the_code_of_the_data() -> Result<(), Box<dyn std::error::Error>>
    {
        let error = CliError::new("lint-failed", "docs/a.md: too many tags").with_data(
            slopvac_model::NoticeData::context_budget_exceeded("tags", 9, "docs/a.md"),
        );
        assert_eq!(error.code, "context-budget-exceeded");
        let bare = slopvac_model::Notice {
            code: slopvac_model::KebabName::new("lint-failed")?,
            level: slopvac_model::NoticeLevel::Warning,
            message: slopvac_model::NonEmptyString::new("docs/a.md: too many tags")?,
            path: Some("docs/a.md".to_owned()),
            data: serde_json::Map::new(),
        };
        let notice = error.notice_with_data(bare);
        assert_eq!(notice.code.as_str(), "context-budget-exceeded");
        assert_eq!(notice.path.as_deref(), Some("docs/a.md"));
        assert_eq!(
            serde_json::Value::Object(notice.data),
            serde_json::json!({"budget": "tags", "limit": 9, "path": "docs/a.md"})
        );
        Ok(())
    }
}
