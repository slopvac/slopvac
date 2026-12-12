//! Pins which `schemas/v3/*.schema.json` files are generated. A file is either in `ARTIFACTS`
//! or on `NOT_GENERATED` with the bead that will generate it, so dropping an `ARTIFACTS` entry
//! cannot quietly turn a generated schema back into a hand-written one.

use std::collections::BTreeSet;
use std::error::Error;
use std::ffi::{OsStr, OsString};
use std::fs;
use std::io;
use std::path::{Path, PathBuf};

use rstest::rstest;
use serde_json::Value;
use slopvac_schemas::{ARTIFACTS, Artifact, SCHEMA_DIR};

/// Schema files that are still hand-written, each with the bead that will generate it.
/// A file that is generated now must leave this list, so the list only shrinks.
const NOT_GENERATED: &[(&str, &str)] = &[];

/// The schema directory, or one entry in it, could not be read.
#[derive(Debug, thiserror::Error)]
#[error("cannot read {}", path.display())]
struct ScanError {
    path: PathBuf,
    #[source]
    source: io::Error,
}

/// The `*.schema.json` names directly under `root/schemas/v3` that are files. A symlink counts
/// as what it points to, and a directory with such a name is not a schema file. A dangling
/// symlink points to nothing, so it is not a schema file either; any other error while looking
/// up an entry fails the scan with that entry's path.
///
/// Names stay `OsString`, so a name that is not UTF-8 never equals a listed `&str` name, not
/// even one with a literal U+FFFD. Messages render such a name lossily.
///
/// An error while listing one entry reports the directory: `read_dir` cannot be made to fail
/// per entry without a fault layer, so that branch has no test of its own.
fn schema_files(root: &Path) -> Result<BTreeSet<OsString>, ScanError> {
    let dir = root.join(SCHEMA_DIR);
    let scan = |source| ScanError {
        path: dir.clone(),
        source,
    };
    let mut names = BTreeSet::new();
    for entry in fs::read_dir(&dir).map_err(scan)? {
        let entry = entry.map_err(scan)?;
        let name = entry.file_name();
        if !name.as_encoded_bytes().ends_with(b".schema.json") {
            continue;
        }
        let path = entry.path();
        match fs::metadata(&path) {
            Ok(meta) if meta.is_file() => {
                names.insert(name);
            }
            Ok(_) => {}
            Err(err) if err.kind() == io::ErrorKind::NotFound => {}
            Err(source) => return Err(ScanError { path, source }),
        }
    }
    Ok(names)
}

/// Every way the schema files under `root` disagree with `artifacts` and `not_generated`.
fn problems(
    root: &Path,
    artifacts: &[Artifact],
    not_generated: &[(&str, &str)],
) -> Result<Vec<String>, ScanError> {
    let disk = schema_files(root)?;
    let generated: BTreeSet<&OsStr> = artifacts.iter().map(|a| OsStr::new(a.file)).collect();
    let mut problems = Vec::new();

    for file in &disk {
        let listed = not_generated
            .iter()
            .any(|(name, _)| file.as_os_str() == OsStr::new(name));
        if !generated.contains(file.as_os_str()) && !listed {
            problems.push(format!(
                "{} is neither in ARTIFACTS nor in NOT_GENERATED: generate it, or list it \
                 in NOT_GENERATED with the bead that will",
                file.display()
            ));
        }
    }
    for (file, bead) in not_generated {
        if generated.contains(OsStr::new(file)) {
            problems.push(format!(
                "{file} is generated now: drop it from NOT_GENERATED (it named {bead})"
            ));
        }
        if !disk.contains(OsStr::new(file)) {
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
        let is_file = match fs::metadata(&path) {
            Ok(meta) => meta.is_file(),
            Err(err) if err.kind() == io::ErrorKind::NotFound => false,
            Err(source) => return Err(ScanError { path, source }),
        };
        if !is_file {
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
        build: || Ok(Value::Null),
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
    assert_eq!(problems(root.path(), &[], &[])?, [UNLISTED_A]);
    Ok(())
}

const UNLISTED_A: &str = "a.schema.json is neither in ARTIFACTS nor in NOT_GENERATED: generate it, \
                          or list it in NOT_GENERATED with the bead that will";

#[cfg(unix)]
#[test]
fn an_unlisted_symlink_to_a_file_is_reported() -> Result<(), Box<dyn Error>> {
    let root = tree(&[])?;
    let target = root.path().join("target.txt");
    fs::write(&target, "{}")?;
    std::os::unix::fs::symlink(&target, root.path().join(SCHEMA_DIR).join("a.schema.json"))?;
    assert_eq!(problems(root.path(), &[], &[])?, [UNLISTED_A]);
    Ok(())
}

#[cfg(target_os = "linux")]
#[test]
fn an_unlisted_file_with_a_non_utf8_name_is_reported() -> Result<(), Box<dyn Error>> {
    use std::os::unix::ffi::OsStrExt;

    let root = tree(&[])?;
    let name = OsStr::from_bytes(b"\xff.schema.json");
    fs::write(root.path().join(SCHEMA_DIR).join(name), "{}")?;
    let found = problems(root.path(), &[], &[])?;
    assert_eq!(
        found,
        [UNLISTED_A.replace("a.schema.json", "\u{fffd}.schema.json")]
    );
    Ok(())
}

#[cfg(target_os = "linux")]
#[test]
fn a_non_utf8_name_does_not_match_a_listed_replacement_character() -> Result<(), Box<dyn Error>> {
    use std::os::unix::ffi::OsStrExt;

    let listed = "\u{fffd}.schema.json";
    let root = tree(&[listed])?;
    let unlisted = OsStr::from_bytes(b"\xff.schema.json");
    fs::write(root.path().join(SCHEMA_DIR).join(unlisted), "{}")?;
    let found = problems(root.path(), &[], &[(listed, "slopvac-1")])?;
    assert_eq!(found, [UNLISTED_A.replace("a.schema.json", listed)]);
    Ok(())
}

/// Gives a locked directory its owner's permissions back when dropped, so the tempdir can be
/// removed even after a failed assertion.
#[cfg(unix)]
struct Unlock<'a>(&'a Path);

#[cfg(unix)]
impl Drop for Unlock<'_> {
    fn drop(&mut self) {
        use std::os::unix::fs::PermissionsExt;

        // A failure here only leaves the tempdir behind, and a panic in drop would hide the
        // test's own result.
        let _ = fs::set_permissions(self.0, fs::Permissions::from_mode(0o700));
    }
}

#[cfg(unix)]
#[test]
fn a_schema_symlink_that_cannot_be_followed_is_an_error_naming_the_entry()
-> Result<(), Box<dyn Error>> {
    use std::os::unix::fs::PermissionsExt;

    let root = tree(&[])?;
    let locked = root.path().join("locked");
    fs::create_dir(&locked)?;
    let target = locked.join("target.json");
    fs::write(&target, "{}")?;
    let link = root.path().join(SCHEMA_DIR).join("a.schema.json");
    std::os::unix::fs::symlink(&target, &link)?;
    let _unlock = Unlock(&locked);
    fs::set_permissions(&locked, fs::Permissions::from_mode(0o000))?;
    if fs::metadata(&target).is_ok() {
        eprintln!("skipped: this process reads through a mode 0o000 directory (running as root?)");
        return Ok(());
    }
    let err = scan_error(problems(root.path(), &[], &[]), &link)?;
    assert_eq!(io_source(&err)?.kind(), io::ErrorKind::PermissionDenied);
    Ok(())
}

/// The scan failure in `result`, checked to name `path` in its message.
fn scan_error<T>(result: Result<T, ScanError>, path: &Path) -> Result<ScanError, Box<dyn Error>> {
    let Err(err) = result else {
        return Err(format!("the scan passed instead of failing on {}", path.display()).into());
    };
    assert_eq!(err.to_string(), format!("cannot read {}", path.display()));
    Ok(err)
}

/// The `io::Error` kept as the source of `err`.
fn io_source(err: &ScanError) -> Result<&io::Error, Box<dyn Error>> {
    err.source()
        .and_then(|source| source.downcast_ref::<io::Error>())
        .ok_or_else(|| "the io error is not kept as the source".into())
}

/// A symlink loop is a failed lookup, not a missing file, and no permission check hides it, so
/// this runs as root too. The errno is whatever the platform reports for a direct probe of the
/// same path, so no value is hard-coded.
#[cfg(unix)]
#[test]
fn a_schema_symlink_loop_is_an_error_naming_the_entry() -> Result<(), Box<dyn Error>> {
    let root = tree(&[])?;
    let link = root.path().join(SCHEMA_DIR).join("a.schema.json");
    std::os::unix::fs::symlink(&link, &link)?;
    let probe = fs::metadata(&link).err().and_then(|err| err.raw_os_error());
    assert!(
        probe.is_some(),
        "the probe of the loop must fail with an os error"
    );
    let err = scan_error(problems(root.path(), &[], &[]), &link)?;
    assert_eq!(io_source(&err)?.raw_os_error(), probe);
    Ok(())
}

/// A nested `Artifact::file` resolves below the schema directory, so the top-level listing
/// does not hold it and the presence check must follow the resolved path.
#[test]
fn a_nested_artifact_is_found_at_its_resolved_path() -> Result<(), Box<dyn Error>> {
    let root = tree(&[])?;
    let nested = root.path().join(SCHEMA_DIR).join("nested");
    fs::create_dir(&nested)?;
    fs::write(nested.join("a.schema.json"), "{}")?;
    let found = problems(root.path(), &[artifact("nested/a.schema.json")], &[])?;
    assert_eq!(found, Vec::<String>::new());
    Ok(())
}

#[cfg(unix)]
#[test]
fn an_artifact_that_cannot_be_checked_is_an_error_naming_the_path() -> Result<(), Box<dyn Error>> {
    use std::os::unix::fs::PermissionsExt;

    let root = tree(&[])?;
    let locked = root.path().join(SCHEMA_DIR).join("locked");
    fs::create_dir(&locked)?;
    let path = locked.join("a.schema.json");
    fs::write(&path, "{}")?;
    let _unlock = Unlock(&locked);
    fs::set_permissions(&locked, fs::Permissions::from_mode(0o000))?;
    if fs::metadata(&path).is_ok() {
        eprintln!("skipped: this process reads through a mode 0o000 directory (running as root?)");
        return Ok(());
    }
    let result = problems(root.path(), &[artifact("locked/a.schema.json")], &[]);
    let err = scan_error(result, &path)?;
    assert_eq!(io_source(&err)?.kind(), io::ErrorKind::PermissionDenied);
    Ok(())
}

#[cfg(unix)]
#[test]
fn a_dangling_schema_symlink_is_not_a_schema_file() -> Result<(), Box<dyn Error>> {
    let root = tree(&[])?;
    let link = root.path().join(SCHEMA_DIR).join("a.schema.json");
    std::os::unix::fs::symlink(root.path().join("missing.json"), link)?;
    assert_eq!(problems(root.path(), &[], &[])?, Vec::<String>::new());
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

/// The diagnostic for an `ARTIFACTS` entry that is not a file at `root/schemas/v3/a.schema.json`.
fn missing_artifact(root: &Path) -> String {
    format!(
        "a.schema.json is in ARTIFACTS but {} is not a file: write the schemas again",
        root.join(SCHEMA_DIR).join("a.schema.json").display()
    )
}

#[test]
fn an_artifact_missing_from_disk_is_reported() -> Result<(), Box<dyn Error>> {
    let root = tree(&[])?;
    let found = problems(root.path(), &[artifact("a.schema.json")], &[])?;
    assert_eq!(found, [missing_artifact(root.path())]);
    Ok(())
}

#[test]
fn a_directory_named_like_an_artifact_is_not_the_artifact() -> Result<(), Box<dyn Error>> {
    let root = tree(&[])?;
    fs::create_dir(root.path().join(SCHEMA_DIR).join("a.schema.json"))?;
    let found = problems(root.path(), &[artifact("a.schema.json")], &[])?;
    assert_eq!(found, [missing_artifact(root.path())]);
    Ok(())
}

#[test]
fn an_artifact_with_another_suffix_is_found_at_its_path() -> Result<(), Box<dyn Error>> {
    let root = tree(&["data.json"])?;
    let found = problems(root.path(), &[artifact("data.json")], &[])?;
    assert_eq!(found, Vec::<String>::new());
    Ok(())
}

const BLANK_A: &str =
    "a.schema.json is in NOT_GENERATED without a bead: name the bead that will generate it";

#[rstest]
#[case::empty("", &[BLANK_A])]
#[case::spaces("   ", &[BLANK_A])]
#[case::tab_and_newline("\t\n", &[BLANK_A])]
#[case::named("slopvac-1", &[])]
fn a_blank_bead_is_reported_once(
    #[case] bead: &str,
    #[case] expected: &[&str],
) -> Result<(), Box<dyn Error>> {
    let root = tree(&["a.schema.json"])?;
    let found = problems(root.path(), &[], &[("a.schema.json", bead)])?;
    assert_eq!(found, expected);
    Ok(())
}

#[test]
fn a_missing_schema_directory_is_an_error_naming_the_path() -> Result<(), Box<dyn Error>> {
    let root = tempfile::tempdir()?;
    let Err(err) = problems(root.path(), &[], &[]) else {
        return Err("a tree without schemas/v3 passed".into());
    };
    let dir = root.path().join(SCHEMA_DIR);
    assert_eq!(err.to_string(), format!("cannot read {}", dir.display()));
    assert!(err.source().is_some(), "the io error is kept as the source");
    Ok(())
}
