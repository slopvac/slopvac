//! `slopvac plugins build`: pack a plugin in place into an OCI image layout, with the
//! canonical statement that its publisher signs outside slopvac.

use std::collections::BTreeMap;
use std::io::Write;
use std::path::Path;

use clap::ArgMatches;
use slopvac_messages::Catalog as _;
use slopvac_model::RESERVED_ID;

use slopvac_plugins::author::{self, Subject};
use slopvac_plugins::oci::{Reference, Target};

use super::messages::AuthorText;
use super::{Loaded, load_captured, plugin, refusal, say, shown};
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

/// The repository that `--to` names, without a tag or digest. `plugins publish` parses its own
/// `--to` the same way, so the destination it checks the layout against comes from the user.
pub(super) struct Destination {
    registry: String,
    repository: String,
}

impl Destination {
    /// Parse `oci://<host>/<namespace>/<name>`. The namespace is the first segment of the
    /// repository, and a repository of one segment has none.
    pub(super) fn parse(text: &str) -> Option<Self> {
        let rest = text.strip_prefix(OCI_SCHEME)?;
        let (registry, repository, target) = Reference::parse_parts(rest).ok()?;
        let (namespace, _) = repository.split_once('/')?;
        // The verifier refuses a statement whose namespace is not a name, so build refuses one
        // that OCI allows and the verifier does not, such as `acme_tools`.
        let signable = slopvac_plugins::sign::is_name(namespace) && namespace != RESERVED_ID;
        (target.is_none() && signable).then_some(Self {
            registry,
            repository,
        })
    }

    pub(super) fn namespace(&self) -> &str {
        self.repository
            .split_once('/')
            .map_or(self.repository.as_str(), |(n, _)| n)
    }

    /// The registry host.
    pub(super) fn registry(&self) -> &str {
        &self.registry
    }

    /// The repository as a reference with the tag `version`.
    pub(super) fn reference(&self, version: &str) -> Reference {
        Reference {
            registry: self.registry.clone(),
            repository: self.repository.clone(),
            target: Target::Tag(version.to_owned()),
        }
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
/// holds every input that the plugin loads from. The command of a code plugin is one of them:
/// the loader runs it from the plugin's tree, a name without a slash included.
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
    .chain(manifest.plugin.iter().map(|t| t.command.as_str()));
    for path in declared {
        if excluded(path) {
            return Err(refusal(&AuthorText::InputExcluded {
                path: path.to_owned(),
            }));
        }
    }
    Ok(())
}

/// Refuse the build of a code plugin when the captured files lack its command, or, for a
/// Python plugin, the lock or a wheel that sync builds the environment from.
fn refuse_missing_inputs(
    manifest: &slopvac_packs::Manifest,
    files: &BTreeMap<String, Vec<u8>>,
    dir: &Path,
    cwd: &Path,
) -> Result<(), CliError> {
    let Some(table) = &manifest.plugin else {
        return Ok(());
    };
    let missing = |path: &str| {
        // A file that the build leaves out is missing from the captured files too.
        refusal(&if excluded(path) {
            AuthorText::InputExcluded {
                path: path.to_owned(),
            }
        } else {
            AuthorText::InputMissing {
                path: path.to_owned(),
            }
        })
    };
    if !files.contains_key(&table.command) {
        return Err(missing(&table.command));
    }
    if table.runtime != slopvac_packs::PluginRuntime::Python {
        return Ok(());
    }
    author::check_python_inputs(files).map_err(|e| match e {
        author::AuthorError::InputMissing { path } => missing(&path),
        e => {
            let invalid = AuthorText::Invalid {
                path: shown(dir, cwd),
                reason: e.to_string(),
            };
            CliError::escaping(invalid.code(), &slopvac_messages::render(&invalid))
        }
    })
}

/// The plugin in `dir`, read once: a handle on `dir`, and every file that goes into the layer by
/// its relative path, the manifest included. The listing passes over [`excluded`] entries before
/// it counts them, and otherwise lists as the load does. Each file is read through the handle,
/// opening every component without following a link, and must be a regular file with one link,
/// checked on the opened file. The reads together stay within the expanded size that sync
/// extracts. The load, the checks and the layer all use these bytes, so no file is read twice.
fn capture(
    dir: &Path,
    cwd: &Path,
) -> Result<(cap_std::fs::Dir, BTreeMap<String, Vec<u8>>), CliError> {
    let unreadable = |path: &Path, kind: String| {
        refusal(&AuthorText::DirUnreadable {
            path: shown(path, cwd),
            kind,
        })
    };
    let root = cap_std::fs::Dir::open_ambient_dir(dir, cap_std::ambient_authority())
        .map_err(|e| unreadable(dir, e.kind().to_string()))?;
    let mut listed = slopvac_packs::list_files_in(&root, &excluded).map_err(|e| match e {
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
    let mut budget = slopvac_plugins::extract::Limits::default().expanded_bytes;
    let mut files = BTreeMap::new();
    for rel in listed {
        let path = dir.join(&rel);
        let bytes = match slopvac_fs::read_capped_regular_in(&root, Path::new(&rel), budget) {
            Ok(bytes) => bytes,
            // The load reports a missing manifest with its own code.
            Err(e)
                if rel == slopvac_packs::MANIFEST_FILE
                    && e.input_kind() == Some(slopvac_fs::InputKind::NotFound) =>
            {
                continue;
            }
            Err(e) => {
                return Err(match e.input_kind() {
                    Some(slopvac_fs::InputKind::TooLarge) => refusal(&AuthorText::LayerRefused {
                        reason: e.to_string(),
                    }),
                    Some(slopvac_fs::InputKind::Io) | None => unreadable(&path, e.to_string()),
                    // A link, a second hard link, or a special file.
                    Some(_) => refusal(&AuthorText::EntryRefused {
                        path: shown(&path, cwd),
                    }),
                });
            }
        };
        budget -= bytes.len() as u64;
        files.insert(rel, bytes);
    }
    Ok((root, files))
}

/// The options of one build, as `plugins build` parses them.
struct Options {
    destination: Destination,
    key_id: String,
    not_before: String,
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
    let options = Options {
        destination,
        key_id,
        not_before,
    };
    build_with(&options, dir, cwd, out, &mut || {})
}

/// Build the plugin in `dir` with `options`. `validated` runs once the plugin has passed the
/// checks of the load and before the layer is packed, so a test can change the files there.
fn build_with(
    options: &Options,
    dir: &Path,
    cwd: &Path,
    out: &mut dyn Write,
    validated: &mut dyn FnMut(),
) -> Result<u8, CliError> {
    let Options {
        destination,
        key_id,
        not_before,
    } = options;
    let (root, files) = capture(dir, cwd)?;
    // A file that the manifest declares and the capture left out would fail the load as a
    // missing file, so the manifest is checked for one first. A manifest that does not parse
    // fails the load with its own code.
    if let Some(manifest) = files
        .get(slopvac_packs::MANIFEST_FILE)
        .and_then(|bytes| slopvac_packs::Manifest::from_reader(bytes.as_slice()).ok())
    {
        refuse_excluded_inputs(&manifest)?;
    }
    let source = slopvac_packs::MemorySource::new(files);
    let packs = match load_captured(dir, cwd, &source)? {
        Loaded::Plugin(packs) => packs,
        Loaded::Invalid(problem) => return Err(problem),
    };
    let Some(pack) = plugin(&packs) else {
        return Ok(exit::INCOMPLETE);
    };
    let manifest = pack.manifest();
    let id = manifest.id.as_str().to_owned();
    let version = manifest.version.to_string();
    if !author::is_tag(&version) {
        return Err(refusal(&AuthorText::VersionUntaggable { version }));
    }
    let artifact_type = match manifest.kind {
        slopvac_packs::PackKind::Data => slopvac_plugins::sync::ARTIFACT_TYPE_DATA,
        // The enum is open; every kind but data runs code.
        _ => slopvac_plugins::sync::ARTIFACT_TYPE_CODE,
    };
    refuse_missing_inputs(manifest, source.entries(), dir, cwd)?;
    validated();
    let layout = dir.join(author::LAYOUT_DIR);
    let write_failed = |e: &author::AuthorError| {
        refusal(&match e {
            author::AuthorError::Occupied { entry } => AuthorText::OutputOccupied {
                path: shown(&dir.join(entry), cwd),
            },
            author::AuthorError::Io(e) => AuthorText::WriteFailed {
                path: shown(&layout, cwd),
                kind: e.kind().to_string(),
            },
            e => AuthorText::WriteFailed {
                path: shown(&layout, cwd),
                kind: e.to_string(),
            },
        })
    };
    let layer = author::pack_layer(source.entries()).map_err(|e| write_failed(&e))?;
    author::check_layer(&layer).map_err(|e| {
        refusal(&AuthorText::LayerRefused {
            reason: e.to_string(),
        })
    })?;
    let unsigned = author::unsigned(
        &Subject::new(
            &id,
            &version,
            destination.namespace(),
            artifact_type,
            key_id,
            not_before,
        ),
        layer,
    );
    let wrote = unsigned
        .write_layout(&root, &version, &destination.to_string())
        .map_err(|e| write_failed(&e))?;
    report_built(
        out,
        &AuthorText::Built {
            id,
            version,
            destination: destination.to_string(),
            path: shown(&layout, cwd),
        },
        wrote.leftover.map(|aside| shown(&dir.join(aside), cwd)),
        &AuthorText::BuildNext {
            statement: shown(&layout.join(author::STATEMENT_FILE), cwd),
        },
    )
}

/// Print the lines of a build that wrote its layout: `built`, then a warning that names
/// `leftover`, the directory that still holds the earlier layout when the build could not
/// remove it, and then `next`. The build exits 0, because the new layout is in place.
fn report_built(
    out: &mut dyn Write,
    built: &AuthorText,
    leftover: Option<String>,
    next: &AuthorText,
) -> Result<u8, CliError> {
    say(out, built)?;
    if let Some(path) = leftover {
        say(out, &AuthorText::EarlierLayoutKept { path })?;
    }
    say(out, next)?;
    Ok(exit::PASS)
}

#[cfg(test)]
#[allow(
    clippy::unwrap_used,
    clippy::panic,
    reason = "test code: a panic is a failed test"
)]
mod tests {
    use super::*;

    /// A data plugin from the templates of `plugins new`, in `dir`.
    fn new_plugin(dir: &Path) {
        let api = format!(
            "slopvac_api = {}\n",
            slopvac_model::ApiVersion::highest_supported().get()
        );
        std::fs::create_dir_all(dir.join("categories")).unwrap();
        std::fs::write(
            dir.join(slopvac_packs::MANIFEST_FILE),
            super::super::MANIFEST_TEMPLATE
                .replace("{id}", "acme")
                .replace(super::super::TEMPLATE_API_LINE, &api),
        )
        .unwrap();
        std::fs::write(
            dir.join("categories/words.json"),
            super::super::CATEGORY_TEMPLATE,
        )
        .unwrap();
    }

    /// The files of the pack layer in the layout under `dir`.
    fn layer_files(dir: &Path) -> BTreeMap<String, Vec<u8>> {
        let layout = dir.join(author::LAYOUT_DIR);
        let read_json = |p: &Path| -> serde_json::Value {
            serde_json::from_slice(&std::fs::read(p).unwrap()).unwrap()
        };
        let blob = |digest: &str| {
            std::fs::read(
                layout
                    .join("blobs/sha256")
                    .join(digest.strip_prefix("sha256:").unwrap()),
            )
            .unwrap()
        };
        let index = read_json(&layout.join("index.json"));
        let manifest: serde_json::Value =
            serde_json::from_slice(&blob(index["manifests"][0]["digest"].as_str().unwrap()))
                .unwrap();
        let layer = blob(manifest["layers"][0]["digest"].as_str().unwrap());
        let mut archive = tar::Archive::new(flate2::read::GzDecoder::new(layer.as_slice()));
        let mut seen = BTreeMap::new();
        for entry in archive.entries().unwrap() {
            let mut entry = entry.unwrap();
            let path = entry.path().unwrap().to_string_lossy().into_owned();
            let mut bytes = Vec::new();
            std::io::Read::read_to_end(&mut entry, &mut bytes).unwrap();
            seen.insert(path, bytes);
        }
        seen
    }

    /// A file that changes after the checks of the load cannot reach the layer: the build
    /// packs the bytes that it validated.
    #[test]
    fn a_file_changed_after_validation_does_not_reach_the_layer() {
        let tmp = tempfile::tempdir().unwrap();
        let dir = tmp.path().join("acme");
        new_plugin(&dir);
        let options = Options {
            destination: Destination::parse("oci://ghcr.io/acme/slopvac-acme").unwrap(),
            key_id: "0123456789ABCDEF".to_owned(),
            not_before: "2023-11-14T22:13:20Z".to_owned(),
        };
        let category = dir.join("categories/words.json");
        let validated = std::fs::read(&category).unwrap();
        let mut out = Vec::new();
        let code = build_with(&options, &dir, tmp.path(), &mut out, &mut || {
            // A category that does not load.
            std::fs::write(&category, "{").unwrap();
        })
        .unwrap_or_else(|e| panic!("{}: {}", e.code, e.message));
        assert_eq!(code, exit::PASS);
        assert_eq!(
            layer_files(&dir).get("categories/words.json"),
            Some(&validated)
        );
    }

    /// A build that could not remove the earlier layout still exits 0, because the new layout is
    /// in place, and warns with the directory that holds the earlier one.
    #[test]
    fn a_build_that_keeps_the_earlier_layout_exits_0_and_names_it() {
        let mut out = Vec::new();
        let built = AuthorText::Built {
            id: "acme".to_owned(),
            version: "0.1.0".to_owned(),
            destination: "oci://r.example/acme/x".to_owned(),
            path: "acme/target/plugin".to_owned(),
        };
        let next = AuthorText::BuildNext {
            statement: "acme/target/plugin/statement.json".to_owned(),
        };
        let aside = "acme/target/.plugin-old-0123456789abcdef";
        let code = report_built(&mut out, &built, Some(aside.to_owned()), &next).unwrap();
        assert_eq!(code, exit::PASS);
        let text = String::from_utf8(out).unwrap();
        let warning = text.lines().nth(1).unwrap();
        assert!(
            warning.starts_with("warning: ") && warning.contains(aside),
            "{text}"
        );
    }
}
