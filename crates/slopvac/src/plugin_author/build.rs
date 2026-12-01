//! `slopvac plugins build`: pack a plugin in place into an OCI image layout, with the
//! canonical statement that its publisher signs outside slopvac.

use std::collections::BTreeMap;
use std::io::Write;
use std::path::Path;

use clap::ArgMatches;
use slopvac_model::RESERVED_ID;
use slopvac_plugins::author::{self, Subject};
use slopvac_plugins::oci::Reference;

use super::messages::AuthorText;
use super::{Loaded, load, plugin, refusal, say, shown};
use crate::errors::CliError;
use crate::exit;

/// The variable that sets the statement's `notBefore`, in seconds since 1970-01-01 UTC.
const EPOCH_VAR: &str = "SOURCE_DATE_EPOCH";
/// The last second that `YYYY-MM-DDTHH:MM:SSZ` can show: 9999-12-31T23:59:59Z.
const LAST_SECOND: i64 = 253_402_300_799;
/// The scheme that `--to` takes.
const OCI_SCHEME: &str = "oci://";
/// The top-level directory that holds build output. The build leaves it out of the layer.
const TARGET_DIR: &str = "target";

/// The repository that `--to` names, without a tag or digest.
struct Destination {
    registry: String,
    repository: String,
}

impl Destination {
    /// Parse `oci://<host>/<namespace>/<name>`. The namespace is the first segment of the
    /// repository, and a repository of one segment has none.
    fn parse(text: &str) -> Option<Self> {
        let rest = text.strip_prefix(OCI_SCHEME)?;
        let (registry, repository, target) = Reference::parse_parts(rest).ok()?;
        let (namespace, _) = repository.split_once('/')?;
        (target.is_none() && namespace != RESERVED_ID).then_some(Self {
            registry,
            repository,
        })
    }

    fn namespace(&self) -> &str {
        self.repository
            .split_once('/')
            .map_or(self.repository.as_str(), |(n, _)| n)
    }
}

impl std::fmt::Display for Destination {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        write!(f, "{OCI_SCHEME}{}/{}", self.registry, self.repository)
    }
}

/// The `notBefore` time that `SOURCE_DATE_EPOCH` gives.
fn not_before() -> Result<String, CliError> {
    let secs = std::env::var(EPOCH_VAR)
        .ok()
        .and_then(|v| v.parse::<i64>().ok())
        .filter(|s| (0..=LAST_SECOND).contains(s))
        .ok_or_else(|| {
            refusal(&AuthorText::EpochRequired {
                var: EPOCH_VAR.to_owned(),
            })
        })?;
    Ok(slopvac_plugins::sign::utc_time(secs))
}

/// The key id as the statement carries it: 16 uppercase hex digits.
fn key_id(text: &str) -> Result<String, CliError> {
    if text.len() == 16 && text.bytes().all(|b| b.is_ascii_hexdigit()) {
        Ok(text.to_ascii_uppercase())
    } else {
        Err(refusal(&AuthorText::KeyIdInvalid))
    }
}

/// Every file of the plugin under `dir`, by its path relative to `root`, for the layer. Names
/// that start with a dot, and the top-level `target` directory, are left out.
fn collect(
    root: &Path,
    dir: &Path,
    cwd: &Path,
    files: &mut BTreeMap<String, Vec<u8>>,
) -> Result<(), CliError> {
    let unreadable = |path: &Path, e: &std::io::Error| {
        refusal(&AuthorText::DirUnreadable {
            path: shown(path, cwd),
            kind: e.kind().to_string(),
        })
    };
    let entries = std::fs::read_dir(dir).map_err(|e| unreadable(dir, &e))?;
    for entry in entries {
        let entry = entry.map_err(|e| unreadable(dir, &e))?;
        let path = entry.path();
        let name = entry.file_name();
        let Some(name) = name.to_str() else {
            return Err(refusal(&AuthorText::EntryRefused {
                path: shown(&path, cwd),
            }));
        };
        if name.starts_with('.') || (dir == root && name == TARGET_DIR) {
            continue;
        }
        let kind = entry.file_type().map_err(|e| unreadable(&path, &e))?;
        if kind.is_dir() {
            collect(root, &path, cwd, files)?;
        } else if kind.is_file() {
            let bytes = std::fs::read(&path).map_err(|e| unreadable(&path, &e))?;
            let rel = path
                .strip_prefix(root)
                .ok()
                .and_then(Path::to_str)
                .map(|r| r.replace(std::path::MAIN_SEPARATOR, "/"))
                .ok_or_else(|| {
                    refusal(&AuthorText::EntryRefused {
                        path: shown(&path, cwd),
                    })
                })?;
            files.insert(rel, bytes);
        } else {
            // A symbolic link, a socket or a device has no place in a plugin artifact.
            return Err(refusal(&AuthorText::EntryRefused {
                path: shown(&path, cwd),
            }));
        }
    }
    Ok(())
}

/// `plugins build [path] --to oci://<host>/<namespace>/<name> --key-id <hex>`.
pub(super) fn build(
    m: &ArgMatches,
    dir: &Path,
    cwd: &Path,
    out: &mut dyn Write,
) -> Result<u8, CliError> {
    let to = m.get_one::<String>("to").map_or("", String::as_str);
    let destination =
        Destination::parse(to).ok_or_else(|| refusal(&AuthorText::DestinationInvalid))?;
    let key_id = key_id(m.get_one::<String>("key-id").map_or("", String::as_str))?;
    let not_before = not_before()?;
    let packs = match load(dir, cwd)? {
        Loaded::Plugin(packs) => packs,
        Loaded::Invalid(problem) => return Err(problem),
    };
    let Some(pack) = plugin(&packs) else {
        return Ok(exit::INCOMPLETE);
    };
    let manifest = pack.manifest();
    let id = manifest.id.as_str().to_owned();
    let version = manifest.version.to_string();
    let artifact_type = match manifest.kind {
        slopvac_packs::PackKind::Data => slopvac_plugins::sync::ARTIFACT_TYPE_DATA,
        // The enum is open; every kind but data runs code.
        _ => slopvac_plugins::sync::ARTIFACT_TYPE_CODE,
    };
    let mut files = BTreeMap::new();
    collect(dir, dir, cwd, &mut files)?;
    let layout = dir.join(author::LAYOUT_DIR);
    let write_failed = |e: &std::io::Error| {
        refusal(&AuthorText::WriteFailed {
            path: shown(&layout, cwd),
            kind: e.kind().to_string(),
        })
    };
    let layer = author::pack_layer(&files).map_err(|e| write_failed(&e))?;
    let unsigned = author::unsigned(
        &Subject {
            id: &id,
            version: &version,
            namespace: destination.namespace(),
            artifact_type,
            key_id: &key_id,
            not_before: &not_before,
        },
        layer,
    );
    unsigned
        .write_layout(&layout, &version, &destination.to_string())
        .map_err(|e| write_failed(&e))?;
    say(
        out,
        &AuthorText::Built {
            id,
            version,
            destination: destination.to_string(),
            path: shown(&layout, cwd),
        },
    )?;
    say(
        out,
        &AuthorText::BuildNext {
            statement: shown(&layout.join(author::STATEMENT_FILE), cwd),
        },
    )?;
    Ok(exit::PASS)
}
