use std::collections::BTreeMap;
use std::fs;
use std::path::{Path, PathBuf};

use serde_json::Value;
use slopvac_model::schema_id;

use crate::artifacts::{ARTIFACTS, Artifact};
use crate::canonical::to_canonical_json;
use crate::error::{Error, Result};
use crate::link::{inline_defs, is_alias_of, link_shared_defs_keeping, resolve_refs};

/// Where the generated schemas live, relative to the repository root.
pub const SCHEMA_DIR: &str = "schemas/v3";
/// Where the generated data files live, relative to the repository root.
const REFERENCE_DIR: &str = "docs/reference";
/// The section 10 code tables of the plugin protocol, generated from the host's code table.
const PROTOCOL_CODES_FILE: &str = "plugin-protocol-codes.json";
/// The code list of the message registry, generated from the registry.
const ERROR_CODES_FILE: &str = "error-codes.json";
/// The 2.x to 3 migration guide, generated from the migrate crate's guide source.
const GUIDE_DIR: &str = "docs";
const GUIDE_FILE: &str = "migrate-2-to-3.md";
const DIALECT: &str = "https://json-schema.org/draft/2020-12/schema";

/// One generated file.
#[derive(Debug, Clone, PartialEq, Eq)]
#[non_exhaustive]
pub struct Generated {
    /// The directory of the file, relative to the repository root.
    pub dir: &'static str,
    /// File name inside that directory.
    pub file: &'static str,
    /// The text of the file: canonical JSON for a schema or data file.
    pub text: String,
}

/// What [`write()`] did under the repository root.
#[derive(Debug, Clone, PartialEq, Eq)]
#[non_exhaustive]
pub struct Written {
    /// Every generated file, as written.
    pub generated: Vec<Generated>,
    /// The `*.schema.json` files that no artifact generates any more, now deleted.
    pub removed: Vec<PathBuf>,
}

/// Generate every artifact in [`ARTIFACTS`] in memory, then the data files under
/// `docs/reference` (the code tables the docs site reads and the registry's code list), the
/// migration guide and the TypeScript SDK's message module.
pub fn generate() -> Result<Vec<Generated>> {
    generate_after(slopvac_context::genre_schema)
}

/// [`generate`], with the genre schema builder handed in so a test can make it fail.
fn generate_after(
    genre: impl FnOnce() -> std::result::Result<schemars::Schema, slopvac_context::GenreSchemaError>,
) -> Result<Vec<Generated>> {
    crate::artifacts::genre_from(genre)?;
    let mut files = generate_from(ARTIFACTS)?;
    files.push(Generated {
        dir: REFERENCE_DIR,
        file: PROTOCOL_CODES_FILE,
        text: protocol_codes_text()?,
    });
    files.push(Generated {
        dir: REFERENCE_DIR,
        file: ERROR_CODES_FILE,
        text: error_codes_text()?,
    });
    files.push(Generated {
        dir: GUIDE_DIR,
        file: GUIDE_FILE,
        text: slopvac_migrate::guide_doc(),
    });
    files.push(Generated {
        dir: slopvac_plugins::TS_SDK_MESSAGES_DIR,
        file: slopvac_plugins::TS_SDK_MESSAGES_FILE,
        text: slopvac_plugins::ts_sdk_messages_module(),
    });
    Ok(files)
}

/// The host's section 10 tables as canonical JSON.
fn protocol_codes_text() -> Result<String> {
    let value = serde_json::to_value(slopvac_plugins::protocol_codes()).map_err(|source| {
        Error::Serialize {
            file: PROTOCOL_CODES_FILE,
            source,
        }
    })?;
    Ok(to_canonical_json(&value))
}

/// The registry's code list as canonical JSON.
fn error_codes_text() -> Result<String> {
    let value = serde_json::to_value(slopvac_cli::messages::code_list()).map_err(|source| {
        Error::Serialize {
            file: ERROR_CODES_FILE,
            source,
        }
    })?;
    Ok(to_canonical_json(&value))
}

/// Generate the given artifacts in memory, in order. Each artifact may import only the files
/// listed before it.
pub fn generate_from(artifacts: &[Artifact]) -> Result<Vec<Generated>> {
    let mut done: Vec<(&'static str, Value)> = Vec::new();
    let mut publisher: BTreeMap<String, &'static str> = BTreeMap::new();
    let mut copies: Vec<(&'static str, String, Value)> = Vec::new();
    for artifact in artifacts {
        let (schema, written) = build(artifact, artifacts, &done)?;
        for (name, body) in schema
            .get("$defs")
            .and_then(Value::as_object)
            .into_iter()
            .flatten()
        {
            if let Some(first) = publisher.get(name.as_str()).copied() {
                if is_alias_of(body, first, name) {
                    continue;
                }
                return Err(Error::DuplicateDef {
                    def: name.clone(),
                    first,
                    second: artifact.file,
                });
            }
            publisher.insert(name.clone(), artifact.file);
        }
        done.push((artifact.file, schema));
        copies.extend(
            written
                .into_iter()
                .map(|(def, body)| (artifact.file, def, body)),
        );
    }
    for (file, def, copy) in &copies {
        check_copy(file, def, copy, &publisher, &done)?;
    }
    Ok(done
        .into_iter()
        .map(|(file, schema)| Generated {
            dir: SCHEMA_DIR,
            file,
            text: to_canonical_json(&schema),
        })
        .collect())
}

/// Fail when a copy that `file` writes in place for `def` differs from the definition another
/// artifact publishes under that name. `copy` is one copy as written at one reference, with a
/// `description` beside the reference set back to the definition's own, and its references
/// resolved ([`resolve_refs`]); the published one is resolved the same way before they are
/// compared.
fn check_copy(
    file: &'static str,
    def: &str,
    copy: &Value,
    owners: &BTreeMap<String, &'static str>,
    done: &[(&'static str, Value)],
) -> Result<()> {
    let Some(owner) = owners.get(def).copied() else {
        return Ok(());
    };
    let published = done
        .iter()
        .find(|(name, _)| *name == owner)
        .and_then(|(_, schema)| schema.get("$defs")?.get(def));
    let Some(published) = published else {
        return Ok(());
    };
    let mut published = published.clone();
    resolve_refs(owner, &mut published, &[])?;
    if *copy == published {
        Ok(())
    } else {
        Err(Error::InlinedDefDiffers {
            file,
            def: def.to_owned(),
            owner,
        })
    }
}

fn build(
    artifact: &Artifact,
    artifacts: &[Artifact],
    done: &[(&'static str, Value)],
) -> Result<(Value, Vec<(String, Value)>)> {
    let mut schema = (artifact.build)()?;
    let Some(object) = schema.as_object_mut() else {
        return Err(Error::NotAnObject {
            file: artifact.file,
        });
    };
    object.insert("$schema".into(), DIALECT.into());
    object.insert("$id".into(), schema_id(artifact.file).into());
    object.insert("title".into(), artifact.title.into());
    if let Some(description) = artifact.description {
        object.insert("description".into(), description.into());
    }
    let mut imports = Vec::new();
    for import in artifact.imports {
        let Some((file, schema)) = done.iter().find(|(file, _)| file == import) else {
            return Err(Error::UnknownImport {
                file: artifact.file,
                import,
            });
        };
        imports.push((*file, schema));
    }
    // Inline before linking: a shared definition is compared with the importer's copy, and
    // the published copy already has its owner's inlined definitions written in place.
    let mut inline: Vec<&str> = artifact.inline.to_vec();
    let local = |def: &str| schema.get("$defs").and_then(|defs| defs.get(def)).is_some();
    for import in artifact.imports {
        if let Some(owner) = artifacts.iter().find(|a| a.file == *import) {
            inline.extend(owner.inline.iter().filter(|def| local(def)));
        }
    }
    let mut written = inline_defs(artifact.file, &mut schema, &inline)?;
    for (_, body) in &mut written {
        resolve_refs(artifact.file, body, &imports)?;
    }
    link_shared_defs_keeping(artifact.file, &mut schema, &imports, artifact.keep)?;
    Ok((schema, written))
}

/// Write every generated file under `root`, then delete the `schemas/v3/*.schema.json`
/// files that no artifact generates. The generator owns that directory's schema files, so a
/// dropped or renamed artifact leaves a deletion for `git status` to show instead of a stale
/// file. Other files in the directory (the compatibility tables, the conformance corpus) are
/// not generated and stay.
pub fn write(root: &Path) -> Result<Written> {
    write_after(root, slopvac_context::genre_schema)
}

/// [`write()`], with the genre schema builder handed in so a test can make it fail.
fn write_after(
    root: &Path,
    genre: impl FnOnce() -> std::result::Result<schemars::Schema, slopvac_context::GenreSchemaError>,
) -> Result<Written> {
    let generated = generate_after(genre)?;
    for file in &generated {
        let path = file.path(root);
        if let Some(parent) = path.parent() {
            fs::create_dir_all(parent).map_err(|source| Error::Io {
                path: parent.to_path_buf(),
                source,
            })?;
        }
        fs::write(&path, &file.text).map_err(|source| Error::Io { path, source })?;
    }
    let removed = remove_orphans(root, &generated)?;
    Ok(Written { generated, removed })
}

/// Delete every `*.schema.json` entry directly under `root/schemas/v3` that is not in
/// `generated`, and return the paths.
fn remove_orphans(root: &Path, generated: &[Generated]) -> Result<Vec<PathBuf>> {
    let dir = root.join(SCHEMA_DIR);
    let io = |path: &Path| {
        let path = path.to_path_buf();
        move |source| Error::Io { path, source }
    };
    let mut removed = Vec::new();
    for entry in fs::read_dir(&dir).map_err(io(&dir))? {
        let entry = entry.map_err(io(&dir))?;
        let name = entry.file_name();
        if !name.as_encoded_bytes().ends_with(b".schema.json")
            || generated.iter().any(|g| name == g.file)
        {
            continue;
        }
        let path = entry.path();
        fs::remove_file(&path).map_err(io(&path))?;
        removed.push(path);
    }
    removed.sort();
    Ok(removed)
}

/// The one place that joins a repository root, a directory and a file name.
fn resolve(root: &Path, dir: &str, file: &str) -> PathBuf {
    root.join(dir).join(file)
}

impl Generated {
    /// Where this file lives under the repository `root`.
    #[must_use]
    pub fn path(&self, root: &Path) -> PathBuf {
        resolve(root, self.dir, self.file)
    }
}

impl Artifact {
    /// Where the generator writes this artifact under the repository `root`.
    #[must_use]
    pub fn path(&self, root: &Path) -> PathBuf {
        resolve(root, SCHEMA_DIR, self.file)
    }
}

#[cfg(test)]
#[allow(clippy::unwrap_used, reason = "test code: a panic is a failed test")]
mod tests {
    use std::error::Error as _;

    use super::*;

    #[test]
    fn artifact_path_matches_the_generated_path()
    -> std::result::Result<(), Box<dyn std::error::Error>> {
        let root = Path::new("/repo");
        let generated = generate_from(ARTIFACTS)?;
        assert_eq!(generated.len(), ARTIFACTS.len());
        for artifact in ARTIFACTS {
            let Some(file) = generated.iter().find(|g| g.file == artifact.file) else {
                panic!("{} was not generated", artifact.file);
            };
            assert_eq!(artifact.path(root), file.path(root), "{}", artifact.file);
        }
        Ok(())
    }

    /// The cause that the builder's error must carry: a JSON error with a known message.
    fn cause() -> serde_json::Error {
        serde_json::from_str::<Value>("{").unwrap_err()
    }

    fn cause_text() -> String {
        cause().to_string()
    }

    fn failing_build() -> Result<Value> {
        Err(Error::Build {
            file: "failing.schema.json",
            source: Box::new(cause()),
        })
    }

    #[test]
    fn generate_from_keeps_the_typed_cause_of_a_failed_builder() {
        let failing = Artifact {
            file: "failing.schema.json",
            title: "failing",
            description: None,
            imports: &[],
            inline: &[],
            keep: &[],
            build: failing_build,
        };
        let err = generate_from(&[failing]).unwrap_err();
        assert!(
            matches!(
                err,
                Error::Build {
                    file: "failing.schema.json",
                    ..
                }
            ),
            "{err:?}"
        );
        let source = err.source().expect("Error::Build keeps its source");
        assert_eq!(source.to_string(), cause_text());
    }

    /// A builder whose conversion failed with [`cause`].
    fn failing() -> std::result::Result<schemars::Schema, slopvac_context::GenreSchemaError> {
        Err(slopvac_context::GenreSchemaError::InvalidConfigDefinition {
            name: "Ref".into(),
            source: cause(),
        })
    }

    #[test]
    fn a_failed_genre_builder_is_a_build_error_that_carries_its_cause_and_writes_nothing() {
        let dir = tempfile::tempdir().unwrap();
        let err = write_after(dir.path(), failing).unwrap_err();
        assert!(
            matches!(
                err,
                Error::Build {
                    file: "genre.schema.json",
                    ..
                }
            ),
            "{err:?}"
        );
        let schema_error = err
            .source()
            .and_then(|source| source.downcast_ref::<slopvac_context::GenreSchemaError>())
            .expect("Error::Build keeps the schema error as its source");
        assert!(
            matches!(
                schema_error,
                slopvac_context::GenreSchemaError::InvalidConfigDefinition { name, .. } if name == "Ref"
            ),
            "{schema_error:?}"
        );
        let cause = schema_error
            .source()
            .expect("the schema error keeps the conversion cause");
        assert_eq!(cause.to_string(), cause_text());
        assert_eq!(fs::read_dir(dir.path()).unwrap().count(), 0);
    }
}
