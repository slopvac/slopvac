//! The `schema_version` gate. It runs before validation so a 2.x file gets one clear error.

use crate::diag::{Code, Diagnostic};
use crate::messages::{ConfigPhrase, ConfigText};
use crate::tree::{Node, Value};
use slopvac_model::SchemaVersion;
use std::sync::OnceLock;

/// The schema version this build reads. It is `SchemaVersion::VALUE`, the one number the schemas
/// and the config and style readers share.
pub const SUPPORTED: i64 = SchemaVersion::VALUE as i64;

/// How the running binary upgrades itself, as the install channel decides.
///
/// The config crate cannot detect the channel, so the binary registers a [`UpgradeProvider`] with
/// [`register_upgrade_path`].
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct UpgradePath {
    /// The command that upgrades this install, or `None` when no safe command exists.
    pub command: Option<&'static str>,
    /// The page of signed releases, for an install with no upgrade command.
    pub releases: &'static str,
}

/// Looks up the [`UpgradePath`] of the running binary. It runs only when a refusal needs it.
pub type UpgradeProvider = fn() -> UpgradePath;

static UPGRADE: OnceLock<UpgradeProvider> = OnceLock::new();

/// Register the lookup behind the upgrade help of a `schema_version` above the supported one.
///
/// The first registration wins; a later one is ignored. Without one, the help is the generic
/// `upgrade slopvac`.
pub fn register_upgrade_path(provider: UpgradeProvider) {
    let _ = UPGRADE.set(provider);
}

/// The help line of a version above the supported one.
pub(crate) fn upgrade_help() -> String {
    help_for(UPGRADE.get().map(|provider| provider()))
}

fn help_for(path: Option<UpgradePath>) -> String {
    match path {
        None => ConfigPhrase::HelpUpgrade.text(),
        Some(UpgradePath {
            command: Some(command),
            ..
        }) => ConfigText::HelpUpgradeCommand {
            command: command.to_owned(),
        }
        .to_string(),
        Some(UpgradePath {
            command: None,
            releases,
        }) => ConfigText::HelpUpgradeDownload {
            url: releases.to_owned(),
        }
        .to_string(),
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
            data: None,
        }),
        Value::Int(n) if n > SUPPORTED => Err(Diagnostic {
            code: Code::UnsupportedVersion,
            message: ConfigText::SchemaVersionNewer {
                version: n.to_string(),
            }
            .to_string(),
            label: ConfigText::SchemaVersionNewerLabel {
                supported: SUPPORTED.to_string(),
            }
            .to_string(),
            span: entry.node.span.clone(),
            help: Some(upgrade_help()),
            path,
            excerpt: true,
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
    fn the_upgrade_help_names_the_command_or_the_releases_page() {
        assert_eq!(help_for(None), "upgrade slopvac");
        let with = |command| {
            help_for(Some(UpgradePath {
                command,
                releases: "https://example.test/releases",
            }))
        };
        assert_eq!(
            with(Some("brew upgrade x")),
            "upgrade slopvac with `brew upgrade x`"
        );
        assert_eq!(
            with(None),
            "download the latest slopvac release from https://example.test/releases"
        );
    }

    #[test]
    fn a_non_integer_version_is_left_to_the_schema() {
        assert_eq!(gate("schema_version = \"3\"\n"), None);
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
