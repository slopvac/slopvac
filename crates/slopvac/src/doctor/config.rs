//! The `config` section of `slopvac doctor`: every file the command preflight resolved, each
//! with a status and a fixed message (docs/contract/doctor.md, section 2.3).
//!
//! The loader checks each file before it reads the files that file extends, and stops at the
//! first failure. The files it read before the failure are `ok`, in read order; the failing file
//! keeps its place, so the files its earlier `extends` entries loaded follow it. The loader's own
//! diagnostics can quote keys and values, so each failure class maps to a fixed text here.

use std::path::{Path, PathBuf};
use std::sync::Arc;

use slopvac_config::{Code, ConfigBudget, ConfigError, Diagnostic, LoadedConfig, Rejected};
use slopvac_messages::{Catalog, Entry};

use super::{ConfigScan, RawSource, SourceStatus};

/// The `error` text of a config source that is not `ok`. None holds file content.
#[derive(Debug, Clone, PartialEq, Eq, Catalog)]
enum SourceError {
    /// The file does not exist.
    #[code("doctor-config-not-found")]
    #[text("file not found")]
    NotFound,
    /// The file is over the config size cap.
    #[code("doctor-config-too-large")]
    #[text("larger than {cap} bytes")]
    TooLarge {
        /// The cap, in bytes.
        #[count]
        cap: u64,
    },
    /// The file is not valid UTF-8.
    #[code("doctor-config-not-utf8")]
    #[text("not valid UTF-8")]
    NotUtf8,
    /// Any other read failure.
    #[code("doctor-config-unreadable")]
    #[text("cannot read the file")]
    Unreadable,
    /// A 2.x file.
    #[code("doctor-config-legacy")]
    #[text("2.x configuration: run `slopvac migrate`")]
    Legacy,
    /// The file is not valid TOML.
    #[code("doctor-config-not-toml")]
    #[text("not valid TOML (line {line})")]
    NotToml {
        /// The one-based line of the first problem.
        line: String,
    },
    /// The TOML parser failed on the file, so no line caused it.
    #[code("doctor-config-parser-failed")]
    #[text("the TOML parser failed on this file")]
    ParserFailed,
    /// A `schema_version` newer than this build reads.
    #[code("doctor-config-unsupported-version")]
    #[text("unsupported schema_version")]
    UnsupportedVersion,
    /// A key the schema does not define.
    #[code("doctor-config-unknown-key")]
    #[text("unknown key (line {line})")]
    UnknownKey {
        /// The one-based line of the first problem.
        line: String,
    },
    /// Any other validation failure.
    #[code("doctor-config-invalid")]
    #[text("invalid configuration (line {line})")]
    Invalid {
        /// The one-based line of the first problem.
        line: String,
    },
    /// The `extends` entries form a loop.
    #[code("doctor-config-extends-loop")]
    #[text("the `extends` entries form a loop (line {line})")]
    ExtendsLoop {
        /// The one-based line of the entry that closes the loop.
        line: String,
    },
    /// An `extends` budget is passed.
    #[code("doctor-config-extends-budget")]
    #[text("the `extends` chain is over its budget (line {line})")]
    ExtendsBudget {
        /// The one-based line of the entry that passes the budget.
        line: String,
    },
    /// An `extends` entry names a plugin config that is not available.
    #[code("doctor-config-extends-no-plugin")]
    #[text("an `extends` entry names a plugin config that is not available (line {line})")]
    ExtendsNoPlugin {
        /// The one-based line of the entry.
        line: String,
    },
}

/// The entries of the doctor config messages, for the message registry.
#[must_use]
pub fn message_entries() -> &'static [Entry] {
    SourceError::entries()
}

/// The config sources of a doctor run, from the preflight's resolution of `cwd`. `explicit` is
/// the `--config` value, relative to `cwd`.
#[must_use]
pub fn scan(
    cwd: &Path,
    explicit: Option<&Path>,
    outcome: &Result<Option<Arc<LoadedConfig>>, ConfigError>,
) -> ConfigScan {
    let top = if explicit.is_some() {
        "explicit"
    } else {
        "project"
    };
    let layer = |index: usize| if index == 0 { top } else { "extends" };
    match outcome {
        Ok(None) => ConfigScan::default(),
        Ok(Some(config)) => {
            let network = crate::preflight::Network::of(config);
            ConfigScan {
                sources: config
                    .dependencies()
                    .iter()
                    .enumerate()
                    .map(|(i, path)| ok(layer(i), path))
                    .collect(),
                offline: network.offline,
                update_check: network.update_check,
                unresolved: false,
            }
        }
        Err(err) => ConfigScan {
            sources: failed(cwd, explicit, err, &layer),
            offline: false,
            update_check: None,
            unresolved: true,
        },
    }
}

fn ok(layer: &'static str, path: &Path) -> RawSource {
    RawSource {
        layer,
        path: path.to_owned(),
        status: SourceStatus::Ok,
        error: None,
        code: None,
    }
}

fn source(
    layer: &'static str,
    path: &Path,
    status: SourceStatus,
    error: &SourceError,
    code: Code,
) -> RawSource {
    RawSource {
        layer,
        path: path.to_owned(),
        status,
        error: Some(error.to_string()),
        code: Some(code.as_str()),
    }
}

fn too_large() -> SourceError {
    SourceError::TooLarge {
        cap: slopvac_config::MAX_CONFIG_BYTES,
    }
}

/// The sources up to and including the one that failed.
fn failed(
    cwd: &Path,
    explicit: Option<&Path>,
    err: &ConfigError,
    layer: &dyn Fn(usize) -> &'static str,
) -> Vec<RawSource> {
    // A read failure of the top file names that file, or nothing when `--config` names a path
    // that does not resolve.
    let top = || {
        err.source_file()
            .map(Path::to_path_buf)
            .or_else(|| explicit.map(|given| cwd.join(given)))
    };
    match err {
        ConfigError::Io { source: cause, .. } => {
            let Some(path) = top() else {
                return Vec::new();
            };
            let (status, error) = match cause.kind() {
                std::io::ErrorKind::NotFound => (SourceStatus::Missing, SourceError::NotFound),
                std::io::ErrorKind::InvalidData => (SourceStatus::Unreadable, SourceError::NotUtf8),
                _ => (SourceStatus::Unreadable, SourceError::Unreadable),
            };
            vec![source(layer(0), &path, status, &error, Code::Io)]
        }
        ConfigError::TooLarge { .. } => top().map_or_else(Vec::new, |path| {
            vec![source(
                layer(0),
                &path,
                SourceStatus::Unreadable,
                &too_large(),
                Code::TooLarge,
            )]
        }),
        ConfigError::Rejected(rejected) => refused(rejected, layer),
    }
}

/// The sources of a refused load: the files it reached, in read order, with the one that failed.
fn refused(rejected: &Rejected, layer: &dyn Fn(usize) -> &'static str) -> Vec<RawSource> {
    let reads = &rejected.reads;
    let Some(first) = rejected.diagnostics.first() else {
        return Vec::new();
    };
    // An extended file that could not be read takes the failure. The loader records it last,
    // before it reads it, and the file that names it stays `ok`.
    if let Some(target) = unread_target(rejected, first) {
        let mut sources: Vec<RawSource> = reads[..reads.len() - 1]
            .iter()
            .enumerate()
            .map(|(i, path)| ok(layer(i), path))
            .collect();
        let (status, error) = if first.code == Code::TooLarge {
            (SourceStatus::Unreadable, too_large())
        } else if first.code == Code::ExtendsMissing {
            (SourceStatus::Missing, SourceError::NotFound)
        } else {
            (SourceStatus::Unreadable, SourceError::Unreadable)
        };
        sources.push(source(
            layer(reads.len() - 1),
            target,
            status,
            &error,
            first.code,
        ));
        return sources;
    }
    let Some(path) = rejected.path.as_deref() else {
        return Vec::new();
    };
    // Every file the load read keeps its place in the read order. The files after the failing
    // one are the files its earlier `extends` entries loaded before a later entry was refused,
    // so they are `ok`. The file that the refused entry names was recorded but not loaded, so it
    // is not listed. A failing file the load never recorded as read goes last.
    let skipped = refused_entry_target(rejected, first, path);
    let (status, error) = classify(rejected, first);
    let mut sources: Vec<RawSource> = Vec::with_capacity(reads.len());
    for p in reads.iter().filter(|p| Some(*p) != skipped) {
        let i = sources.len();
        sources.push(if p == path {
            source(layer(i), p, status, &error, first.code)
        } else {
            ok(layer(i), p)
        });
    }
    if !reads.iter().any(|p| p == path) {
        sources.push(source(
            layer(sources.len()),
            path,
            status,
            &error,
            first.code,
        ));
    }
    sources
}

/// The file name of the `extends` entry that the first diagnostic points at, when the entry
/// names a file and not a plugin config.
fn extends_entry(rejected: &Rejected, first: &Diagnostic) -> Option<String> {
    if first.path != ["extends"] {
        return None;
    }
    let entry = rejected.text.get(first.span.clone())?;
    let name = toml::from_str::<toml::Table>(&format!("v = {entry}"))
        .ok()?
        .get("v")?
        .as_str()?
        .to_owned();
    // The loader's rule for a plugin config: `<plugin>:<name>`, never an absolute path.
    if name.contains(':') && !Path::new(&name).is_absolute() {
        return None;
    }
    Some(name)
}

/// The extended file whose read failed, when that is the refusal: the last file the load
/// reached, named by a path entry and not by a plugin config.
fn unread_target<'a>(rejected: &'a Rejected, first: &Diagnostic) -> Option<&'a PathBuf> {
    if !matches!(first.code, Code::TooLarge | Code::ExtendsMissing | Code::Io) {
        return None;
    }
    extends_entry(rejected, first)?;
    let target = rejected.reads.last()?;
    (rejected.path.as_ref() != Some(target)).then_some(target)
}

/// The file that the refused `extends` entry of `holder` names, when the load recorded it last
/// and did not load it, as it does when the entry passes a budget.
fn refused_entry_target<'a>(
    rejected: &'a Rejected,
    first: &Diagnostic,
    holder: &Path,
) -> Option<&'a PathBuf> {
    let name = extends_entry(rejected, first)?;
    let target = slopvac_fs::lexical_normalize(&holder.parent()?.join(name));
    rejected
        .reads
        .last()
        .filter(|last| **last == target && last.as_path() != holder)
}

/// The status and text of the file that holds the first problem.
fn classify(rejected: &Rejected, first: &Diagnostic) -> (SourceStatus, SourceError) {
    let line = first.location(&rejected.text).0.to_string();
    match first.code {
        Code::LegacyVersion => (SourceStatus::Legacy, SourceError::Legacy),
        Code::UnsupportedVersion => (SourceStatus::Invalid, SourceError::UnsupportedVersion),
        Code::Parse if !first.located => (SourceStatus::Invalid, SourceError::ParserFailed),
        Code::Parse => (SourceStatus::Invalid, SourceError::NotToml { line }),
        Code::UnknownKey => (SourceStatus::Invalid, SourceError::UnknownKey { line }),
        Code::ExtendsCycle => (SourceStatus::Invalid, SourceError::ExtendsLoop { line }),
        Code::ExtendsMissing => (SourceStatus::Invalid, SourceError::ExtendsNoPlugin { line }),
        Code::BudgetExceeded
            if first.data.as_deref().is_some_and(|d| {
                matches!(
                    d.budget,
                    ConfigBudget::ExtendsDepth
                        | ConfigBudget::ExtendsFiles
                        | ConfigBudget::ExtendsBytes
                        | ConfigBudget::ExtendsAppliedBytes
                )
            }) =>
        {
            (SourceStatus::Invalid, SourceError::ExtendsBudget { line })
        }
        _ => (SourceStatus::Invalid, SourceError::Invalid { line }),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// A refused config whose first diagnostic is a failure of the parser: the diagnostic of
    /// malformed TOML, marked as caused by no position.
    fn parser_failure() -> ConfigError {
        let mut err = slopvac_config::check_text("slopvac.toml", "a = \n".to_owned())
            .expect_err("malformed TOML is refused");
        if let ConfigError::Rejected(rejected) = &mut err {
            rejected.diagnostics[0].located = false;
            rejected.path = Some(PathBuf::from("slopvac.toml"));
            rejected.reads = vec![PathBuf::from("slopvac.toml")];
        }
        err
    }

    /// A failure of the parser is an `invalid` source with its own fixed message, which names
    /// no line; the report is then not ok, which is what makes doctor exit 2.
    #[test]
    fn a_parser_failure_is_an_invalid_source_with_no_line() {
        let scan = scan(Path::new("."), None, &Err(parser_failure()));
        assert_eq!(scan.sources.len(), 1, "{:?}", scan.sources);
        assert_eq!(scan.sources[0].status, SourceStatus::Invalid);
        assert_eq!(
            scan.sources[0].error.as_deref(),
            Some("the TOML parser failed on this file")
        );
        assert!(scan.unresolved);
    }
}
