//! The `schema_version` gate. It runs before validation so a 2.x file gets one clear error.

use crate::diag::{Code, Diagnostic};
use crate::error::ConfigError;
use crate::messages::{ConfigPhrase, ConfigText};
use crate::tree::{Node, Value};
use slopvac_model::SchemaVersion;

/// The schema version this build reads. It is `SchemaVersion::VALUE`, the one number the schemas
/// and the config and style readers share.
pub const SUPPORTED: i64 = SchemaVersion::VALUE as i64;

/// The help line of a `schema_version` above the supported one: how to upgrade slopvac.
///
/// The binary looks up its install channel once per run and hands the help to
/// [`crate::Discovery::with_upgrade`]. The default names no command, for a caller without that
/// lookup.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct UpgradeHelp(String);

impl Default for UpgradeHelp {
    fn default() -> Self {
        Self(ConfigPhrase::HelpUpgrade.text())
    }
}

impl UpgradeHelp {
    /// Help that names `command`, the upgrade command of the channel that owns the binary.
    #[must_use]
    pub fn command(command: &str) -> Self {
        Self(
            ConfigText::HelpUpgradeCommand {
                command: command.to_owned(),
            }
            .to_string(),
        )
    }

    /// Help that points at `url`, the releases page, when no channel is proven to own the binary.
    #[must_use]
    pub fn releases(url: &str) -> Self {
        Self(
            ConfigText::HelpUpgradeDownload {
                url: url.to_owned(),
            }
            .to_string(),
        )
    }

    /// The help line.
    #[must_use]
    pub fn text(&self) -> &str {
        &self.0
    }

    /// `error` with this help on each diagnostic of a version above the supported one.
    pub(crate) fn apply(&self, mut error: ConfigError) -> ConfigError {
        if let ConfigError::Rejected(rejected) = &mut error {
            for d in &mut rejected.diagnostics {
                if d.code == Code::UnsupportedVersion {
                    d.help = Some(self.0.clone());
                }
            }
        }
        error
    }
}

/// Refuse a 2.x config, or a config from a newer slopvac, with one diagnostic.
///
/// A missing `schema_version` and a version below 3 both mean a 2.x config. Anything that is
/// not an integer is left to the schema, which reports the wrong type.
#[expect(
    clippy::result_large_err,
    reason = "the boxed `data` field on `Diagnostic` brings it to 128 bytes, and it is the public error type of this function and of its callers"
)]
pub fn check_version(root: &Node, text: &str) -> Result<(), Diagnostic> {
    let path = vec!["schema_version".to_owned()];
    let Some(entry) = root.entry("schema_version") else {
        return Err(Diagnostic {
            code: Code::LegacyVersion,
            message: ConfigPhrase::NoSchemaVersion.text(),
            label: only_supported_label(),
            span: first_line(text),
            help: Some(ConfigPhrase::HelpMigrate.text()),
            path,
            excerpt: true,
            located: true,
            data: None,
        });
    };
    match entry.node.value {
        Value::Int(n) if n < SUPPORTED => Err(Diagnostic {
            code: Code::LegacyVersion,
            message: ConfigText::SchemaVersionLegacy {
                version: n.to_string(),
            }
            .to_string(),
            label: only_supported_label(),
            span: entry.node.span.clone(),
            help: Some(ConfigPhrase::HelpMigrate.text()),
            path,
            excerpt: true,
            located: true,
            data: None,
        }),
        Value::Int(n) if n > SUPPORTED => Err(Diagnostic {
            code: Code::UnsupportedVersion,
            message: ConfigText::SchemaVersionNewer {
                version: n.to_string(),
                supported: SUPPORTED.to_string(),
            }
            .to_string(),
            label: ConfigText::SchemaVersionNewerLabel {
                supported: SUPPORTED.to_string(),
            }
            .to_string(),
            span: entry.node.span.clone(),
            help: Some(ConfigPhrase::HelpUpgrade.text()),
            path,
            excerpt: true,
            located: true,
            data: None,
        }),
        _ => Ok(()),
    }
}

fn only_supported_label() -> String {
    ConfigText::LabelOnlySupportedVersion {
        supported: SUPPORTED.to_string(),
    }
    .to_string()
}

fn first_line(text: &str) -> std::ops::Range<usize> {
    0..text.find('\n').unwrap_or(text.len())
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::tree::parse_toml;

    fn gate(text: &str) -> Option<Code> {
        check_version(&parse_toml(text).unwrap(), text)
            .err()
            .map(|d| d.code)
    }

    #[test]
    fn version_three_passes() {
        assert_eq!(gate("schema_version = 3\n"), None);
    }

    #[test]
    fn missing_and_old_versions_are_legacy() {
        assert_eq!(gate("profile = \"strict\"\n"), Some(Code::LegacyVersion));
        assert_eq!(gate("schema_version = 2\n"), Some(Code::LegacyVersion));
    }

    #[test]
    fn a_newer_version_asks_for_an_upgrade() {
        assert_eq!(gate("schema_version = 4\n"), Some(Code::UnsupportedVersion));
    }

    #[test]
    fn a_non_integer_version_is_left_to_the_schema() {
        assert_eq!(gate("schema_version = \"3\"\n"), None);
    }

    /// A refusal of `text` with the diagnostic of its version check.
    fn refused(text: &str) -> ConfigError {
        let d = check_version(&parse_toml(text).unwrap(), text).unwrap_err();
        ConfigError::Rejected(Box::new(crate::error::Rejected {
            file: "slopvac.toml".to_owned(),
            path: None,
            reads: Vec::new(),
            unloaded: None,
            unloaded_label: None,
            text: text.to_owned(),
            diagnostics: vec![d],
        }))
    }

    fn help(error: &ConfigError) -> Option<&str> {
        match error {
            ConfigError::Rejected(r) => r.diagnostics[0].help.as_deref(),
            _ => None,
        }
    }

    #[test]
    fn the_upgrade_help_replaces_the_help_of_a_newer_version_only() {
        let upgrade = UpgradeHelp::command("brew upgrade x");
        let newer = upgrade.apply(refused("schema_version = 4\n"));
        assert_eq!(help(&newer), Some("upgrade slopvac with `brew upgrade x`"));
        let legacy = upgrade.apply(refused("schema_version = 2\n"));
        assert_eq!(help(&legacy), Some("run `slopvac migrate` to convert it"));
    }

    #[test]
    fn the_default_and_the_releases_help() {
        assert_eq!(UpgradeHelp::default().text(), "upgrade slopvac");
        assert_eq!(
            UpgradeHelp::releases("https://example.test/r").text(),
            "download the latest slopvac release from https://example.test/r"
        );
    }

    #[test]
    fn legacy_error_points_at_migrate() {
        let text = "mode = \"prose\"\n";
        let d = check_version(&parse_toml(text).unwrap(), text).unwrap_err();
        assert_eq!(
            d.help.as_deref(),
            Some("run `slopvac migrate` to convert it")
        );
        assert_eq!(&text[d.span], "mode = \"prose\"");
    }
}
