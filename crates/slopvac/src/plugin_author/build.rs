//! `slopvac plugins build`: pack a plugin in place into an OCI image layout, with the
//! canonical statement that its publisher signs outside slopvac.

use std::collections::BTreeMap;
use std::io::Write;
use std::path::Path;

use clap::ArgMatches;
use slopvac_messages::Catalog as _;
use slopvac_model::RESERVED_ID;
use slopvac_packs::PackSource as _;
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

/// Whether the build leaves `rel` out of the layer: a path with a segment that starts with a
/// dot, or a path under the top-level `target` directory.
fn excluded(rel: &str) -> bool {
    rel.split('/').any(|s| s.starts_with('.')) || rel.split('/').next() == Some(TARGET_DIR)
}

/// Refuse the build when it would leave out a file that the manifest declares, so the artifact
/// holds every input that the plugin loads from.
fn refuse_excluded_inputs(manifest: &slopvac_packs::Manifest) -> Result<(), CliError> {
    let p = &manifest.provides;
    let declared = [
        &p.categories,
        &p.styles,
        &p.genres,
        &p.terms,
        &p.taggers,
        &p.configs,
        &p.prime,
        &p.blocklists,
    ]
    .into_iter()
    .flatten()
    .map(slopvac_packs::PackPath::as_str)
    // A command without a slash is a bare name that the plugin's environment provides.
    .chain(
        manifest
            .plugin
            .iter()
            .map(|t| t.command.as_str())
            .filter(|c| c.contains('/')),
    );
    for path in declared {
        if excluded(path) {
            return Err(refusal(&AuthorText::InputExcluded {
                path: path.to_owned(),
            }));
        }
    }
    Ok(())
}

/// Every file of the plugin in `dir` that goes into the layer, by its relative path: the files
/// that the load lists, less [`excluded`] ones. Each file is read through a handle on `dir`
/// that opens every component without following a link, and must be a regular file with one
/// link, checked on the opened file. The reads together stay within the expanded size that
/// sync extracts.
fn collect(dir: &Path, cwd: &Path) -> Result<BTreeMap<String, Vec<u8>>, CliError> {
    let unreadable = |path: &Path, kind: String| {
        refusal(&AuthorText::DirUnreadable {
            path: shown(path, cwd),
            kind,
        })
    };
    let mut listed = slopvac_packs::DirSource::new(dir)
        .files()
        .map_err(|e| match e {
            slopvac_packs::SourceError::Read(e) => unreadable(dir, e.to_string()),
            e => {
                let invalid = AuthorText::Invalid {
                    path: shown(dir, cwd),
                    reason: e.to_string(),
                };
                CliError::new(
                    e.code().unwrap_or(invalid.code()),
                    slopvac_messages::render(&invalid),
                )
            }
        })?;
    listed.push(slopvac_packs::MANIFEST_FILE.to_owned());
    let root = cap_std::fs::Dir::open_ambient_dir(dir, cap_std::ambient_authority())
        .map_err(|e| unreadable(dir, e.kind().to_string()))?;
    let mut budget = slopvac_plugins::extract::Limits::default().expanded_bytes;
    let mut files = BTreeMap::new();
    for rel in listed.into_iter().filter(|r| !excluded(r)) {
        let path = dir.join(&rel);
        let bytes = slopvac_fs::read_capped_regular_in(&root, Path::new(&rel), budget).map_err(
            |e| match e.input_kind() {
                Some(slopvac_fs::InputKind::TooLarge) => refusal(&AuthorText::LayerRefused {
                    reason: e.to_string(),
                }),
                Some(slopvac_fs::InputKind::Io) | None => unreadable(&path, e.to_string()),
                // A link, a second hard link, a special file or a name that is not UTF-8.
                Some(_) => refusal(&AuthorText::EntryRefused {
                    path: shown(&path, cwd),
                }),
            },
        )?;
        budget -= bytes.len() as u64;
        files.insert(rel, bytes);
    }
    Ok(files)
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
    refuse_excluded_inputs(manifest)?;
    let files = collect(dir, cwd)?;
    let layout = dir.join(author::LAYOUT_DIR);
    let write_failed = |e: &std::io::Error| {
        refusal(&AuthorText::WriteFailed {
            path: shown(&layout, cwd),
            kind: e.kind().to_string(),
        })
    };
    let layer = author::pack_layer(&files).map_err(|e| write_failed(&e))?;
    author::check_layer(&layer).map_err(|e| {
        refusal(&AuthorText::LayerRefused {
            reason: e.to_string(),
        })
    })?;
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
