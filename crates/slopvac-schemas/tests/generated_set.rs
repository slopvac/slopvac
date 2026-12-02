//! Pins which `schemas/v3/*.schema.json` files are generated. A file is either in `ARTIFACTS`
//! or on `NOT_GENERATED` with the bead that will generate it, so dropping an `ARTIFACTS` entry
//! cannot quietly turn a generated schema back into a hand-written one.

use std::collections::BTreeSet;
use std::error::Error;
use std::fs;
use std::path::Path;

use serde_json::Value;
use slopvac_schemas::{ARTIFACTS, Artifact, SCHEMA_DIR};

/// Schema files that are still hand-written, each with the bead that will generate it.
/// A file that is generated now must leave this list, so the list only shrinks.
const NOT_GENERATED: &[(&str, &str)] = &[];

/// The regular `*.schema.json` files directly under `root/schemas/v3`. A directory with such a
/// name is not a schema file.
fn schema_files(root: &Path) -> Result<BTreeSet<String>, String> {
    let dir = root.join(SCHEMA_DIR);
    let entries = fs::read_dir(&dir).map_err(|e| format!("cannot read {}: {e}", dir.display()))?;
    let mut names = BTreeSet::new();
    for entry in entries {
        let entry = entry.map_err(|e| format!("cannot list {}: {e}", dir.display()))?;
        let path = entry.path();
        let kind = entry
            .file_type()
            .map_err(|e| format!("cannot stat {}: {e}", path.display()))?;
        let name = entry.file_name().into_string().map_err(|name| {
            format!(
                "{} has a non-UTF-8 name {name}",
                dir.display(),
                name = name.display()
            )
        })?;
        if kind.is_file() && name.ends_with(".schema.json") {
            names.insert(name);
        }
    }
    Ok(names)
}

/// Every way the schema files under `root` disagree with `artifacts` and `not_generated`.
fn problems(
    root: &Path,
    artifacts: &[Artifact],
    not_generated: &[(&str, &str)],
) -> Result<Vec<String>, String> {
    let disk = schema_files(root)?;
    let generated: BTreeSet<&str> = artifacts.iter().map(|a| a.file).collect();
    let mut problems = Vec::new();

    for file in &disk {
        let listed = not_generated.iter().any(|(name, _)| name == file);
        if !generated.contains(file.as_str()) && !listed {
            problems.push(format!(
                "{file} is neither in ARTIFACTS nor in NOT_GENERATED: generate it, or list it \
                 in NOT_GENERATED with the bead that will"
            ));
        }
    }
    for (file, bead) in not_generated {
        if generated.contains(file) {
            problems.push(format!(
                "{file} is generated now: drop it from NOT_GENERATED (it named {bead})"
            ));
        }
        if !disk.contains::<str>(file) {
            problems.push(format!(
                "{file} is in NOT_GENERATED but not on disk: remove the entry"
            ));
        }
        if bead.trim().is_empty() {
            problems.push(format!(
                "{file} is in NOT_GENERATED without a bead: name the bead that will generate it"
            ));
        }
    }
    for artifact in artifacts {
        let path = artifact.path(root);
        if !path.is_file() {
            problems.push(format!(
                "{} is in ARTIFACTS but {} is not a file: write the schemas again",
                artifact.file,
                path.display()
            ));
        }
    }
    Ok(problems)
}

#[test]
fn every_schema_file_is_generated_or_owned() -> Result<(), Box<dyn Error>> {
    let root = Path::new(env!("CARGO_MANIFEST_DIR")).join("../..");
    let problems = problems(&root, ARTIFACTS, NOT_GENERATED)?;
    assert!(problems.is_empty(), "\n{}", problems.join("\n"));
    Ok(())
}

fn artifact(file: &'static str) -> Artifact {
    Artifact {
        file,
        title: "x",
        description: None,
        imports: &[],
        inline: &[],
        keep: &[],
        build: || Value::Null,
    }
}

/// A repository root whose `schemas/v3` holds an empty file for each of `files`.
fn tree(files: &[&str]) -> Result<tempfile::TempDir, Box<dyn Error>> {
    let root = tempfile::tempdir()?;
    let dir = root.path().join(SCHEMA_DIR);
    fs::create_dir_all(&dir)?;
    for file in files {
        fs::write(dir.join(file), "{}")?;
    }
    Ok(root)
}

#[test]
fn a_consistent_tree_has_no_problems() -> Result<(), Box<dyn Error>> {
    let root = tree(&["a.schema.json", "b.schema.json"])?;
    let found = problems(
        root.path(),
        &[artifact("a.schema.json")],
        &[("b.schema.json", "slopvac-1")],
    )?;
    assert_eq!(found, Vec::<String>::new());
    Ok(())
}

#[test]
fn an_unlisted_schema_file_is_reported() -> Result<(), Box<dyn Error>> {
    let root = tree(&["a.schema.json"])?;
    let found = problems(root.path(), &[], &[])?;
    assert_eq!(found.len(), 1, "{found:?}");
    assert!(
        found[0].starts_with("a.schema.json is neither in ARTIFACTS nor in NOT_GENERATED"),
        "{found:?}"
    );
    Ok(())
}

#[test]
fn a_generated_file_still_on_not_generated_is_reported() -> Result<(), Box<dyn Error>> {
    let root = tree(&["a.schema.json"])?;
    let found = problems(
        root.path(),
        &[artifact("a.schema.json")],
        &[("a.schema.json", "slopvac-1")],
    )?;
    assert_eq!(
        found,
        ["a.schema.json is generated now: drop it from NOT_GENERATED (it named slopvac-1)"]
    );
    Ok(())
}

#[test]
fn a_not_generated_file_missing_from_disk_is_reported() -> Result<(), Box<dyn Error>> {
    let root = tree(&[])?;
    let found = problems(root.path(), &[], &[("a.schema.json", "slopvac-1")])?;
    assert_eq!(
        found,
        ["a.schema.json is in NOT_GENERATED but not on disk: remove the entry"]
    );
    Ok(())
}

#[test]
fn an_artifact_missing_from_disk_is_reported() -> Result<(), Box<dyn Error>> {
    let root = tree(&[])?;
    let found = problems(root.path(), &[artifact("a.schema.json")], &[])?;
    assert_eq!(found.len(), 1, "{found:?}");
    assert!(
        found[0].starts_with("a.schema.json is in ARTIFACTS but "),
        "{found:?}"
    );
    Ok(())
}

#[test]
fn a_directory_named_like_an_artifact_is_not_the_artifact() -> Result<(), Box<dyn Error>> {
    let root = tree(&[])?;
    fs::create_dir(root.path().join(SCHEMA_DIR).join("a.schema.json"))?;
    let found = problems(root.path(), &[artifact("a.schema.json")], &[])?;
    assert_eq!(found.len(), 1, "{found:?}");
    assert!(
        found[0].starts_with("a.schema.json is in ARTIFACTS but "),
        "{found:?}"
    );
    Ok(())
}

#[test]
fn an_artifact_with_another_suffix_is_found_at_its_path() -> Result<(), Box<dyn Error>> {
    let root = tree(&["data.json"])?;
    let found = problems(root.path(), &[artifact("data.json")], &[])?;
    assert_eq!(found, Vec::<String>::new());
    Ok(())
}

#[test]
fn a_blank_bead_is_reported() -> Result<(), Box<dyn Error>> {
    let root = tree(&["a.schema.json", "b.schema.json"])?;
    let found = problems(
        root.path(),
        &[],
        &[("a.schema.json", ""), ("b.schema.json", "  \t")],
    )?;
    assert_eq!(found.len(), 2, "{found:?}");
    assert!(
        found
            .iter()
            .all(|p| p.contains("is in NOT_GENERATED without a bead")),
        "{found:?}"
    );
    Ok(())
}

#[test]
fn a_missing_schema_directory_is_an_error_with_its_path() -> Result<(), Box<dyn Error>> {
    let root = tempfile::tempdir()?;
    let Err(err) = problems(root.path(), &[], &[]) else {
        return Err("a tree without schemas/v3 passed".into());
    };
    assert!(
        err.contains("cannot read ") && err.contains(SCHEMA_DIR),
        "{err}"
    );
    Ok(())
}
