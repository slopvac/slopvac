//! Installed-binary smoke tests for the commands whose logic lives in owner crates:
//! `terms`, `genre`, `validate`, `setup` and `prime`. Each gets its help and one real
//! behaviour, plus path redaction where the command prints a user path.
#![allow(
    clippy::expect_used,
    clippy::unwrap_used,
    reason = "test code: a panic is a failed test"
)]

use assert_cmd::Command;
use predicates::prelude::*;
#[cfg(unix)]
use slopvac_fs::fork_fence::FencedCommand as _;
use std::fs;
use std::path::Path;

use crate::stderr_mode;

fn slopvac(dir: &Path) -> Command {
    let mut cmd = Command::cargo_bin("slopvac").expect("binary builds");
    // Tests stay off the network: the update notice may refresh its cache after lint, doctor and prime.
    cmd.env("SLOPVAC_NO_UPDATE_CHECK", "1");
    for var in [
        "SLOPVAC_OFFLINE",
        "SLOPVAC_LOG",
        "FORCE_COLOR",
        "CLICOLOR_FORCE",
    ] {
        cmd.env_remove(var);
    }
    for var in stderr_mode::TERMINAL_STDERR {
        cmd.env_remove(var);
    }
    cmd.env("NO_COLOR", "1").current_dir(dir);
    cmd
}

#[test]
fn every_wired_command_has_help() {
    let dir = tempfile::tempdir().unwrap();
    for (name, about) in [
        ("terms", "Manage project terms"),
        ("genre", "Print the genre of each file"),
        (
            "validate",
            "Check config, front matter and inline directives",
        ),
        ("setup", "Install or remove project-local steering"),
        ("prime", "Print guidance for agents"),
    ] {
        slopvac(dir.path())
            .args([name, "--help"])
            .assert()
            .code(0)
            .stdout(predicate::str::contains(about));
    }
}

#[test]
fn terms_lists_the_built_in_terms() {
    let dir = tempfile::tempdir().unwrap();
    slopvac(dir.path())
        .args(["terms", "list", "--builtin"])
        .assert()
        .code(0)
        .stdout(predicate::str::contains("Python\tlanguage\tbuiltin\n"));
}

#[test]
fn terms_add_writes_the_project_terms_file() {
    let dir = tempfile::tempdir().unwrap();
    fs::write(dir.path().join("slopvac.toml"), "schema_version = 3\n").unwrap();
    slopvac(dir.path())
        .args(["terms", "add", "Foo"])
        .assert()
        .code(0)
        .stdout(predicate::str::starts_with("added Foo"));
    assert!(dir.path().join(".slopvac/terms.toml").is_file());
}

/// Without `--files`, `terms add` in a subdirectory writes `.slopvac/terms.toml` at the root of
/// the working directory's config, the file that `lint` reads, and none under the working
/// directory.
#[test]
fn terms_add_writes_the_default_file_at_the_config_root() {
    let dir = tempfile::tempdir().unwrap();
    fs::write(dir.path().join("slopvac.toml"), "schema_version = 3\n").unwrap();
    let docs = dir.path().join("docs");
    fs::create_dir(&docs).unwrap();

    slopvac(&docs)
        .args(["terms", "add", "Foo"])
        .assert()
        .code(0);

    assert!(dir.path().join(".slopvac/terms.toml").is_file());
    assert!(!docs.join(".slopvac").exists());
}

/// A working directory under no config has no default terms file, as a configless file reads
/// none in `lint`: a command that changes the file stops and writes nothing, and a listing
/// still shows the built-in terms.
///
/// PR-justified: five binary runs, about 1.2 s on a debug build. Each command that changes a
/// file has its own path to the refusal.
#[test]
fn terms_without_files_and_without_a_config_changes_no_file() {
    let dir = tempfile::tempdir().unwrap();
    fs::write(dir.path().join("notes.md"), "Zorblax Zorblax\n").unwrap();

    fs::write(dir.path().join("words.txt"), "Zorblax\n").unwrap();
    for args in [
        &["terms", "add", "Foo"][..],
        &["terms", "remove", "Foo"],
        &["terms", "import", "--from", "codespell", "words.txt"],
        &["terms", "suggest", "notes.md", "--accept", "Zorblax"],
    ] {
        let out = slopvac(dir.path()).args(args).output().unwrap();
        assert_eq!(out.status.code(), Some(2), "{args:?}");
        let err = String::from_utf8_lossy(&out.stderr);
        assert!(
            err.starts_with(
                "error[usage]: No slopvac.toml applies to the working directory, so there is no default terms file."
            ),
            "{args:?}: {err}"
        );
    }
    assert!(!dir.path().join(".slopvac").exists());
    slopvac(dir.path())
        .args(["terms", "list", "--builtin"])
        .assert()
        .code(0);
}

/// A config that sets `terms.files` names the files `lint` reads: `terms list` reads them, and
/// a command that changes a file writes the one listed file and no default file.
#[test]
fn terms_follows_the_terms_files_of_the_config() {
    let dir = tempfile::tempdir().unwrap();
    fs::write(
        dir.path().join("slopvac.toml"),
        "schema_version = 3\n\n[terms]\nfiles = [\"vocab.toml\"]\n",
    )
    .unwrap();
    let vocab = "schema_version = 3\n\n[[terms]]\nterm = \"Zorblax\"\n";
    fs::write(dir.path().join("vocab.toml"), vocab).unwrap();

    let added = slopvac(dir.path())
        .args(["terms", "add", "Foo"])
        .output()
        .unwrap();
    let listed = slopvac(dir.path())
        .args(["terms", "list"])
        .output()
        .unwrap();

    assert_eq!(added.status.code(), Some(0));
    assert!(!dir.path().join(".slopvac").exists());
    assert_eq!(listed.status.code(), Some(0), "{listed:?}");
    let rows: Vec<&str> = std::str::from_utf8(&listed.stdout)
        .unwrap()
        .lines()
        .filter_map(|row| row.split('\t').next())
        .collect();
    assert!(rows.contains(&"Zorblax"), "{rows:?}");
    assert!(rows.contains(&"Foo"), "{rows:?}");
}

/// Two listed files have no one target: a change without `--files` stops and writes nothing.
#[test]
fn terms_refuses_a_change_when_terms_files_lists_two_files() {
    let dir = tempfile::tempdir().unwrap();
    fs::write(
        dir.path().join("slopvac.toml"),
        "schema_version = 3\n\n[terms]\nfiles = [\"a.toml\", \"b.toml\"]\n",
    )
    .unwrap();
    let vocab = "schema_version = 3\n\n[[terms]]\nterm = \"Zorblax\"\n";
    fs::write(dir.path().join("a.toml"), vocab).unwrap();
    fs::write(dir.path().join("b.toml"), vocab).unwrap();

    let added = slopvac(dir.path())
        .args(["terms", "add", "Foo"])
        .output()
        .unwrap();

    assert_eq!(added.status.code(), Some(2));
    assert!(!dir.path().join(".slopvac").exists());
    assert_eq!(
        fs::read_to_string(dir.path().join("a.toml")).unwrap(),
        vocab
    );
    assert_eq!(
        fs::read_to_string(dir.path().join("b.toml")).unwrap(),
        vocab
    );
}

/// One listed file is no one target when an `[[overrides]]` block scopes `terms.files`: a
/// change without a document stops with `cli-terms-files-scoped`, which names the override,
/// and the listed file keeps its bytes.
#[test]
fn terms_refuses_a_change_to_the_one_listed_file_when_an_override_scopes_terms_files() {
    let dir = tempfile::tempdir().unwrap();
    fs::write(
        dir.path().join("slopvac.toml"),
        "schema_version = 3\n\n[terms]\nfiles = [\"vocab.toml\"]\n\n[[overrides]]\nfiles = [\"docs/**\"]\n\n[overrides.terms]\nfiles = [\"docs/terms.toml\"]\n",
    )
    .unwrap();
    let vocab = "schema_version = 3\n\n[[terms]]\nterm = \"Zorblax\"\n";
    fs::write(dir.path().join("vocab.toml"), vocab).unwrap();

    let added = slopvac(dir.path())
        .args(["terms", "add", "Foo"])
        .output()
        .unwrap();

    let err = String::from_utf8_lossy(&added.stderr);
    assert_eq!(added.status.code(), Some(2), "{err}");
    assert!(
        err.starts_with(
            "error[usage]: slopvac.toml scopes terms.files to docs/** in an [[overrides]] block, so there is no one terms file to change."
        ),
        "{err}"
    );
    assert_eq!(
        fs::read_to_string(dir.path().join("vocab.toml")).unwrap(),
        vocab
    );
}

/// A `[[genres]]` block that scopes `terms.files` also leaves the one listed file no one target.
#[test]
fn terms_refuses_a_change_to_the_one_listed_file_when_a_genre_scopes_terms_files() {
    let dir = tempfile::tempdir().unwrap();
    fs::write(
        dir.path().join("slopvac.toml"),
        "schema_version = 3\n\n[terms]\nfiles = [\"vocab.toml\"]\n\n[[genres]]\ngenre = \"tutorial\"\nfiles = [\"docs/**\"]\n\n[genres.terms]\nfiles = [\"docs/terms.toml\"]\n",
    )
    .unwrap();
    let vocab = "schema_version = 3\n\n[[terms]]\nterm = \"Zorblax\"\n";
    fs::write(dir.path().join("vocab.toml"), vocab).unwrap();

    let added = slopvac(dir.path())
        .args(["terms", "add", "Foo"])
        .output()
        .unwrap();

    let err = String::from_utf8_lossy(&added.stderr);
    assert_eq!(added.status.code(), Some(2), "{err}");
    assert!(err.starts_with("error[usage]:"), "{err}");
    assert!(err.contains("slopvac.toml"), "{err}");
    assert!(err.contains("[[genres]] block"), "{err}");
    assert!(err.contains("docs/**"), "{err}");
    assert_eq!(
        fs::read_to_string(dir.path().join("vocab.toml")).unwrap(),
        vocab
    );
}

/// The default file of a child directory's `terms add` is confined to the root of its
/// config: a `.slopvac` directory or a terms file that a symlink leads outside that root is
/// refused with `terms-write-unsafe`, and the target outside keeps its bytes.
#[cfg(unix)]
#[test]
fn terms_add_refuses_a_default_file_that_a_symlink_leads_outside_the_root() {
    let outside = tempfile::tempdir().unwrap();
    let external = "schema_version = 3\n\n[[terms]]\nterm = \"Kept\"\n";
    fs::write(outside.path().join("terms.toml"), external).unwrap();
    for link_dir in [true, false] {
        let dir = tempfile::tempdir().unwrap();
        fs::write(dir.path().join("slopvac.toml"), "schema_version = 3\n").unwrap();
        let docs = dir.path().join("docs");
        fs::create_dir(&docs).unwrap();
        if link_dir {
            std::os::unix::fs::symlink(outside.path(), dir.path().join(".slopvac")).unwrap();
        } else {
            fs::create_dir(dir.path().join(".slopvac")).unwrap();
            std::os::unix::fs::symlink(
                outside.path().join("terms.toml"),
                dir.path().join(".slopvac/terms.toml"),
            )
            .unwrap();
        }

        let out = slopvac(&docs)
            .args(["terms", "add", "Foo"])
            .output()
            .unwrap();

        let err = String::from_utf8_lossy(&out.stderr);
        assert_eq!(out.status.code(), Some(2), "{link_dir}: {err}");
        assert!(
            err.starts_with("error[terms-write-unsafe]: "),
            "{link_dir}: {err}"
        );
        assert_eq!(
            fs::read_to_string(outside.path().join("terms.toml")).unwrap(),
            external,
            "{link_dir}"
        );
        assert_eq!(
            fs::read_dir(outside.path()).unwrap().count(),
            1,
            "{link_dir}"
        );
    }
}

/// The same link that the default file refuses is followed when `--files` names it: the
/// target comes from the flag, not from how its path compares with the default file. A
/// default file that leads outside the root is refused before it is read, so an external file
/// that does not parse still reads `terms-write-unsafe`.
#[cfg(unix)]
#[test]
fn terms_files_follows_a_link_that_the_default_file_refuses() {
    let outside = tempfile::tempdir().unwrap();
    let external = "schema_version = 3\n\n[[terms]]\nterm = \"Kept\"\n";
    fs::write(outside.path().join("terms.toml"), external).unwrap();
    fs::write(outside.path().join("broken.toml"), "not [ toml").unwrap();
    let dir = tempfile::tempdir().unwrap();
    fs::write(dir.path().join("slopvac.toml"), "schema_version = 3\n").unwrap();
    fs::create_dir(dir.path().join(".slopvac")).unwrap();
    let link = dir.path().join(".slopvac/terms.toml");
    std::os::unix::fs::symlink(outside.path().join("terms.toml"), &link).unwrap();

    let implicit = slopvac(dir.path())
        .args(["terms", "add", "Foo"])
        .output()
        .unwrap();
    let unchanged = fs::read_to_string(outside.path().join("terms.toml")).unwrap();
    let named = slopvac(dir.path())
        .args(["terms", "add", "Foo", "--files", ".slopvac/terms.toml"])
        .output()
        .unwrap();
    fs::remove_file(&link).unwrap();
    std::os::unix::fs::symlink(outside.path().join("broken.toml"), &link).unwrap();
    let broken = slopvac(dir.path())
        .args(["terms", "add", "Foo"])
        .output()
        .unwrap();

    let err = String::from_utf8_lossy(&implicit.stderr);
    assert_eq!(implicit.status.code(), Some(2), "{err}");
    assert!(err.starts_with("error[terms-write-unsafe]: "), "{err}");
    assert_eq!(unchanged, external);
    assert_eq!(named.status.code(), Some(0), "{named:?}");
    let written = fs::read_to_string(outside.path().join("terms.toml")).unwrap();
    assert!(written.contains("term = \"Kept\""), "{written}");
    assert!(written.contains("term = \"Foo\""), "{written}");
    assert!(link.is_symlink());
    let err = String::from_utf8_lossy(&broken.stderr);
    assert_eq!(broken.status.code(), Some(2), "{err}");
    assert!(err.starts_with("error[terms-write-unsafe]: "), "{err}");
    assert_eq!(
        fs::read_to_string(outside.path().join("broken.toml")).unwrap(),
        "not [ toml"
    );
}

/// `terms add` takes the lock of the file it changes before it reads the file: while another
/// writer holds it, the command is refused with `terms-write-conflict` before the read, so even
/// a file that does not parse reads as the conflict, and the file keeps its bytes. The test
/// holds the lock as that other writer, so no timing takes part.
#[test]
fn terms_add_is_refused_before_its_read_while_another_writer_holds_the_lock() {
    let dir = tempfile::tempdir().unwrap();
    fs::write(dir.path().join("slopvac.toml"), "schema_version = 3\n").unwrap();
    fs::create_dir(dir.path().join(".slopvac")).unwrap();
    let file = dir.path().join(".slopvac/terms.toml");
    fs::write(&file, "not [ toml").unwrap();
    let lock = fs::File::create(dir.path().join(".slopvac/.terms.toml.lock")).unwrap();
    lock.lock().unwrap();

    let out = slopvac(dir.path())
        .args(["terms", "add", "Foo"])
        .output()
        .unwrap();
    let named = slopvac(dir.path())
        .args(["terms", "add", "Foo", "--files", ".slopvac/terms.toml"])
        .output()
        .unwrap();
    fs::write(
        dir.path().join("notes.md"),
        "We use Zorblax here. They like Zorblax too. Ask Zorblax now.\n",
    )
    .unwrap();
    let accepted = slopvac(dir.path())
        .args(["terms", "suggest", "notes.md", "--accept", "Zorblax"])
        .output()
        .unwrap();
    drop(lock);

    for (what, out) in [("default", &out), ("named", &named), ("accept", &accepted)] {
        let err = String::from_utf8_lossy(&out.stderr);
        assert_eq!(out.status.code(), Some(2), "{what}: {err}");
        assert!(
            err.starts_with("error[terms-write-conflict]: "),
            "{what}: {err}"
        );
    }
    assert_eq!(fs::read_to_string(&file).unwrap(), "not [ toml");
}

/// The lock file that one `terms add` leaves beside the default file, once the process has
/// exited, does not block the next one.
#[test]
fn terms_add_after_an_exited_writer_is_not_blocked_by_its_lock_file() {
    let dir = tempfile::tempdir().unwrap();
    fs::write(dir.path().join("slopvac.toml"), "schema_version = 3\n").unwrap();

    for term in ["Foo", "Bar"] {
        slopvac(dir.path())
            .args(["terms", "add", term])
            .assert()
            .code(0);
    }

    assert!(dir.path().join(".slopvac/.terms.toml.lock").is_file());
    let written = fs::read_to_string(dir.path().join(".slopvac/terms.toml")).unwrap();
    assert!(written.contains("term = \"Foo\""), "{written}");
    assert!(written.contains("term = \"Bar\""), "{written}");
}

/// `remove` finds no term in the one listed file when it is missing (exit 1), and leaves it
/// missing, with no lock file beside it (config.md, section 1.1).
#[test]
fn terms_remove_leaves_a_missing_listed_file_missing() {
    let dir = tempfile::tempdir().unwrap();
    fs::write(
        dir.path().join("slopvac.toml"),
        "schema_version = 3\n\n[terms]\nfiles = [\"words.toml\"]\n",
    )
    .unwrap();

    let out = slopvac(dir.path())
        .args(["terms", "remove", "Foo"])
        .output()
        .unwrap();

    assert_eq!(out.status.code(), Some(1), "{out:?}");
    let names: Vec<_> = fs::read_dir(dir.path())
        .unwrap()
        .map(|e| e.unwrap().file_name())
        .collect();
    assert_eq!(names, ["slopvac.toml"]);
}

/// A URL listed in `terms.files` by mistake shows without its user-info, path or query in the
/// refusal of a change and in the read error of a listing.
#[test]
fn terms_never_shows_the_secrets_of_a_url_listed_as_a_file() {
    let dir = tempfile::tempdir().unwrap();
    fs::write(
        dir.path().join("slopvac.toml"),
        "schema_version = 3\n\n[terms]\nfiles = [\"https://USERSECRET:PASSSECRET@host/PATHSECRET?QUERYSECRET\"]\n",
    )
    .unwrap();

    let added = slopvac(dir.path())
        .args(["terms", "add", "Foo"])
        .output()
        .unwrap();
    let listed = slopvac(dir.path())
        .args(["terms", "list"])
        .output()
        .unwrap();

    for (what, out) in [("add", &added), ("list", &listed)] {
        let err = String::from_utf8_lossy(&out.stderr);
        assert_eq!(out.status.code(), Some(2), "{what}: {err}");
        assert!(err.contains("https://host/..."), "{what}: {err}");
        for secret in ["USERSECRET", "PASSSECRET", "PATHSECRET", "QUERYSECRET"] {
            assert!(!err.contains(secret), "{what}: {err}");
        }
    }
}

/// `terms suggest --accept` without `--files` at a root whose child directory has its own
/// config refuses a term found in the child's files: the child reads its own dictionary, so the
/// term would not reach its lint. Neither dictionary changes, and the refusal comes before the
/// lock, so no lock file and no `.slopvac` directory appear at the root, with or without a
/// root dictionary.
#[test]
fn heavy_terms_suggest_accept_refuses_a_file_of_another_dictionary() {
    for existing in [true, false] {
        suggest_accept_refuses_a_file_of_another_dictionary(existing);
    }
}

fn suggest_accept_refuses_a_file_of_another_dictionary(existing: bool) {
    let dir = tempfile::tempdir().unwrap();
    let root_terms = "schema_version = 3\n\n[[terms]]\nterm = \"Root\"\n";
    let child_terms = "schema_version = 3\n\n[[terms]]\nterm = \"Child\"\n";
    fs::write(dir.path().join("slopvac.toml"), "schema_version = 3\n").unwrap();
    if existing {
        fs::create_dir_all(dir.path().join(".slopvac")).unwrap();
        fs::write(dir.path().join(".slopvac/terms.toml"), root_terms).unwrap();
    }
    fs::create_dir_all(dir.path().join("child/.slopvac")).unwrap();
    fs::write(
        dir.path().join("child/slopvac.toml"),
        "schema_version = 3\n",
    )
    .unwrap();
    fs::write(dir.path().join("child/.slopvac/terms.toml"), child_terms).unwrap();
    fs::write(
        dir.path().join("child/notes.md"),
        "We use Zorblax here. They like Zorblax too. Ask Zorblax now.\n",
    )
    .unwrap();

    let listed = slopvac(dir.path())
        .args(["terms", "suggest", "child"])
        .output()
        .unwrap();
    let out = slopvac(dir.path())
        .args(["terms", "suggest", "child", "--accept", "Zorblax"])
        .output()
        .unwrap();

    assert!(
        String::from_utf8_lossy(&listed.stdout).starts_with("Zorblax\t"),
        "the candidate is a suggestion: {listed:?}"
    );
    let err = String::from_utf8_lossy(&out.stderr);
    assert_eq!(out.status.code(), Some(2), "{existing}: {err}");
    assert!(
        err.starts_with(
            "error[usage]: child/notes.md does not read .slopvac/terms.toml, the terms file that --accept would change"
        ),
        "{existing}: {err}"
    );
    if existing {
        assert_eq!(
            fs::read_to_string(dir.path().join(".slopvac/terms.toml")).unwrap(),
            root_terms
        );
        assert!(!dir.path().join(".slopvac/.terms.toml.lock").exists());
    } else {
        assert!(!dir.path().join(".slopvac").exists());
    }
    assert_eq!(
        fs::read_to_string(dir.path().join("child/.slopvac/terms.toml")).unwrap(),
        child_terms
    );
}

/// `terms check` fails on a terms file that `terms.files` lists and that is missing, as `lint`
/// fails on it, and passes when only the default file is missing.
#[test]
fn terms_check_requires_the_configured_terms_files() {
    let listed = tempfile::tempdir().unwrap();
    fs::write(
        listed.path().join("slopvac.toml"),
        "schema_version = 3\n\n[terms]\nfiles = [\"vocab.toml\"]\n",
    )
    .unwrap();
    let default = tempfile::tempdir().unwrap();
    fs::write(default.path().join("slopvac.toml"), "schema_version = 3\n").unwrap();
    for dir in [&listed, &default] {
        fs::write(dir.path().join("notes.md"), "Plain text.\n").unwrap();
    }

    let missing = slopvac(listed.path())
        .args(["terms", "check", "notes.md"])
        .output()
        .unwrap();
    let optional = slopvac(default.path())
        .args(["terms", "check", "notes.md"])
        .output()
        .unwrap();

    let err = String::from_utf8_lossy(&missing.stderr);
    assert_eq!(missing.status.code(), Some(2), "{err}");
    assert!(err.starts_with("error[terms-io]: "), "{err}");
    assert!(err.contains("vocab.toml"), "{err}");
    assert_eq!(optional.status.code(), Some(0), "{optional:?}");
}

/// A source named through a symlink resolves once: its config and its dictionary are those of
/// the file it leads to, not those of the directory that holds the link.
#[cfg(unix)]
#[test]
fn terms_check_follows_the_config_of_the_file_a_link_leads_to() {
    let dir = tempfile::tempdir().unwrap();
    fs::write(
        dir.path().join("slopvac.toml"),
        "schema_version = 3\n\n[terms]\nfiles = [\"missing.toml\"]\n",
    )
    .unwrap();
    fs::create_dir(dir.path().join("child")).unwrap();
    fs::write(
        dir.path().join("child/slopvac.toml"),
        "schema_version = 3\n\n[terms]\nfiles = [\"child-vocab.toml\"]\n",
    )
    .unwrap();
    fs::write(dir.path().join("child/notes.md"), "Plain text.\n").unwrap();
    std::os::unix::fs::symlink("child/notes.md", dir.path().join("notes.md")).unwrap();

    let out = slopvac(dir.path())
        .args(["terms", "check", "notes.md"])
        .output()
        .unwrap();

    let err = String::from_utf8_lossy(&out.stderr);
    assert_eq!(out.status.code(), Some(2), "{err}");
    assert!(err.contains("child-vocab.toml"), "{err}");
    assert!(!err.contains("missing.toml"), "{err}");
}

/// A `.slopvac` directory that denies access is not a missing default file: `terms check`
/// fails with `terms-io`, as `lint` does, where a missing file passes.
#[cfg(unix)]
#[test]
fn terms_check_fails_on_a_default_file_it_cannot_reach() {
    use std::os::unix::fs::PermissionsExt as _;
    let dir = tempfile::tempdir().unwrap();
    fs::write(dir.path().join("slopvac.toml"), "schema_version = 3\n").unwrap();
    fs::write(dir.path().join("notes.md"), "Plain text.\n").unwrap();
    let hidden = dir.path().join(".slopvac");
    fs::create_dir(&hidden).unwrap();
    fs::write(hidden.join("terms.toml"), "schema_version = 3\n").unwrap();
    fs::set_permissions(&hidden, fs::Permissions::from_mode(0o000)).unwrap();
    // A user that bypasses permissions reaches the file, so the case does not apply.
    let reachable = fs::metadata(hidden.join("terms.toml")).is_ok();

    let out = slopvac(dir.path())
        .args(["terms", "check", "notes.md"])
        .output()
        .unwrap();
    fs::set_permissions(&hidden, fs::Permissions::from_mode(0o755)).unwrap();

    if reachable {
        return;
    }
    let err = String::from_utf8_lossy(&out.stderr);
    assert_eq!(out.status.code(), Some(2), "{err}");
    assert!(err.starts_with("error[terms-io]: "), "{err}");
}

/// `terms --config` takes the given config in place of the working directory's: `terms add`
/// writes the default file of that config, though the working directory's config lists other
/// files and would refuse the write.
#[test]
fn terms_config_flag_wins_over_the_nearest_config() {
    let dir = tempfile::tempdir().unwrap();
    let cwd = dir.path().join("cwd");
    let other = dir.path().join("other");
    fs::create_dir_all(&cwd).unwrap();
    fs::create_dir_all(&other).unwrap();
    fs::write(
        cwd.join("slopvac.toml"),
        "schema_version = 3\n\n[terms]\nfiles = []\n",
    )
    .unwrap();
    fs::write(other.join("slopvac.toml"), "schema_version = 3\n").unwrap();

    let nearest = slopvac(&cwd)
        .args(["terms", "add", "Foo"])
        .output()
        .unwrap();
    let explicit = slopvac(&cwd)
        .args(["terms", "add", "Foo", "--config", "../other/slopvac.toml"])
        .output()
        .unwrap();

    let err = String::from_utf8_lossy(&nearest.stderr);
    assert_eq!(nearest.status.code(), Some(2), "{err}");
    assert!(
        err.starts_with(
            "error[usage]: slopvac.toml sets terms.files to an empty list, so lint reads no terms file"
        ),
        "{err}"
    );
    assert_eq!(explicit.status.code(), Some(0), "{explicit:?}");
    let written = fs::read_to_string(other.join(".slopvac/terms.toml")).unwrap();
    assert!(written.contains("term = \"Foo\""), "{written}");
    assert!(!cwd.join(".slopvac").exists());
}

/// The root config of the common layout, with an `[[overrides]]` block that gives `docs/**`
/// its own dictionary: `docs/terms.toml`, which knows `Zorblax`.
fn scoped_dictionary(config: &str) -> tempfile::TempDir {
    let dir = tempfile::tempdir().unwrap();
    fs::write(
        dir.path().join(config),
        "schema_version = 3\n\n[[overrides]]\nfiles = [\"docs/**\"]\n\n[overrides.terms]\nfiles = [\"docs/terms.toml\"]\n",
    )
    .unwrap();
    fs::create_dir(dir.path().join("docs")).unwrap();
    fs::write(dir.path().join("docs/terms.toml"), SCOPED_TERMS).unwrap();
    dir
}

const SCOPED_TERMS: &str = "schema_version = 3\n\n[[terms]]\nterm = \"Zorblax\"\n";

/// Each document of `terms check` and `terms suggest` reads the dictionary `lint` reads for it:
/// a `docs/**` override's `terms.files` applies to `docs/note.md` and not to `note.md`.
#[test]
fn terms_reads_the_dictionary_an_override_gives_each_document() {
    let dir = scoped_dictionary("slopvac.toml");
    // A word also seen in lower case is no suggestion, so the casing case has its own files.
    let wrong = "We use zorblax here.\n";
    let named = "We use Zorblax here. They like Zorblax too. Ask Zorblax now.\n";
    for (file, text) in [
        ("docs/note.md", wrong),
        ("note.md", wrong),
        ("docs/more.md", named),
        ("more.md", named),
    ] {
        fs::write(dir.path().join(file), text).unwrap();
    }

    let check = |file: &str| {
        slopvac(dir.path())
            .args(["terms", "check", file])
            .output()
            .unwrap()
    };
    let suggested = |operand: &str| -> Vec<String> {
        let out = slopvac(dir.path())
            .args(["terms", "suggest", operand])
            .output()
            .unwrap();
        assert_eq!(out.status.code(), Some(0), "{out:?}");
        String::from_utf8_lossy(&out.stdout)
            .lines()
            .filter_map(|row| row.split('\t').next().map(str::to_owned))
            .collect()
    };

    let scoped = check("docs/note.md");
    let root = check("note.md");

    assert_eq!(scoped.status.code(), Some(1), "{scoped:?}");
    assert_eq!(
        String::from_utf8_lossy(&scoped.stdout),
        "docs/note.md:1:8: zorblax -> Zorblax\n"
    );
    assert_eq!(root.status.code(), Some(0), "{root:?}");
    assert!(!suggested("docs/more.md").contains(&"Zorblax".to_owned()));
    assert!(suggested("more.md").contains(&"Zorblax".to_owned()));
}

/// A change without a document has no one dictionary when an override scopes `terms.files`:
/// `terms add`, `remove` and `import` without `--files` stop with a usage error that names the
/// override, from any directory, and write no file. `--files` still writes.
#[test]
fn terms_add_needs_files_when_an_override_scopes_a_dictionary() {
    let dir = scoped_dictionary("slopvac.toml");
    let docs = dir.path().join("docs");
    fs::write(docs.join("words.txt"), "Quuxly\n").unwrap();

    for args in [
        &["terms", "add", "Foo"][..],
        &["terms", "remove", "Zorblax"],
        &["terms", "import", "--from", "codespell", "words.txt"],
    ] {
        let out = slopvac(&docs).args(args).output().unwrap();
        let err = String::from_utf8_lossy(&out.stderr);
        assert_eq!(out.status.code(), Some(2), "{args:?}: {err}");
        assert!(
            err.starts_with(
                "error[usage]: <external>/slopvac.toml scopes terms.files to docs/** in an [[overrides]] block, so there is no one terms file to change. Pass --files"
            ),
            "{args:?}: {err}"
        );
    }
    assert!(!dir.path().join(".slopvac").exists());
    assert!(!docs.join(".slopvac").exists());
    assert_eq!(
        fs::read_to_string(docs.join("terms.toml")).unwrap(),
        SCOPED_TERMS
    );

    slopvac(&docs)
        .args(["terms", "add", "Foo", "--files", "terms.toml"])
        .assert()
        .code(0);
    let written = fs::read_to_string(docs.join("terms.toml")).unwrap();
    assert!(written.contains("term = \"Foo\""), "{written}");
}

/// A `[[genres]]` block can set `terms.files` as an override does, so `terms add` without
/// `--files` stops there too, names the block and writes no default file.
#[test]
fn terms_add_needs_files_when_a_genre_scopes_a_dictionary() {
    let dir = tempfile::tempdir().unwrap();
    fs::write(
        dir.path().join("slopvac.toml"),
        "schema_version = 3\n\n[[genres]]\ngenre = \"tutorial\"\nfiles = [\"docs/**\"]\n\n[genres.terms]\nfiles = [\"docs/terms.toml\"]\n",
    )
    .unwrap();

    let out = slopvac(dir.path())
        .args(["terms", "add", "Foo"])
        .output()
        .unwrap();
    let err = String::from_utf8_lossy(&out.stderr);

    assert_eq!(out.status.code(), Some(2), "{err}");
    assert!(err.starts_with("error[usage]:"), "{err}");
    assert!(err.contains("[[genres]]"), "{err}");
    assert!(!dir.path().join(".slopvac").exists());
}

/// `terms suggest --config` reads every walked file under that config alone, as `lint
/// --config` does: a nested config that does not load stops nothing, and the `exclude` of a
/// nested config drops no file.
#[test]
fn terms_suggest_with_config_walks_no_nested_config() {
    let dir = tempfile::tempdir().unwrap();
    fs::write(dir.path().join("custom.toml"), "schema_version = 3\n").unwrap();
    let text = "We use Zorblax here. They like Zorblax too. Ask Zorblax now.\n";
    for (sub, config) in [
        ("broken", "not [ toml"),
        (
            "excluding",
            "schema_version = 3\nexclude = [\"notes.md\"]\n",
        ),
    ] {
        fs::create_dir(dir.path().join(sub)).unwrap();
        fs::write(dir.path().join(sub).join("slopvac.toml"), config).unwrap();
        fs::write(dir.path().join(sub).join("notes.md"), text).unwrap();
    }

    for sub in ["broken", "excluding"] {
        let out = slopvac(dir.path())
            .args(["terms", "suggest", sub, "--config", "custom.toml"])
            .output()
            .unwrap();
        assert_eq!(out.status.code(), Some(0), "{sub}: {out:?}");
        let rows = String::from_utf8_lossy(&out.stdout);
        assert!(rows.starts_with("Zorblax\t3\t1\t"), "{sub}: {rows}");
    }
}

/// `terms suggest --config` hands the config to the walk, as `lint --config` does, so an
/// `exclude` re-include of a built-in skipped directory reaches the files under it.
#[test]
fn terms_suggest_with_config_walks_a_reincluded_directory() {
    let dir = tempfile::tempdir().unwrap();
    fs::write(
        dir.path().join("custom.toml"),
        "schema_version = 3\nexclude = [\"!vendor/\"]\n",
    )
    .unwrap();
    fs::create_dir(dir.path().join("vendor")).unwrap();
    fs::write(
        dir.path().join("vendor/notes.md"),
        "We use Zorblax here. They like Zorblax too. Ask Zorblax now.\n",
    )
    .unwrap();

    let out = slopvac(dir.path())
        .args(["terms", "suggest", ".", "--config", "custom.toml"])
        .output()
        .unwrap();

    assert_eq!(out.status.code(), Some(0), "{out:?}");
    let rows = String::from_utf8_lossy(&out.stdout);
    assert!(rows.starts_with("Zorblax\t3\t1\t"), "{rows}");
}

/// `terms suggest --accept` under `--config` refuses a file whose dictionary the given config
/// scopes elsewhere, as it does under the nearest config, and writes no file.
#[test]
fn terms_suggest_accept_with_config_refuses_a_scoped_dictionary() {
    let dir = scoped_dictionary("custom.toml");
    fs::write(
        dir.path().join("docs/notes.md"),
        "We use Quuxly here. They like Quuxly too. Ask Quuxly now.\n",
    )
    .unwrap();

    let out = slopvac(dir.path())
        .args([
            "terms",
            "suggest",
            "docs",
            "--accept",
            "Quuxly",
            "--config",
            "custom.toml",
        ])
        .output()
        .unwrap();

    let err = String::from_utf8_lossy(&out.stderr);
    assert_eq!(out.status.code(), Some(2), "{err}");
    assert!(
        err.starts_with(
            "error[usage]: docs/notes.md does not read .slopvac/terms.toml, the terms file that --accept would change"
        ),
        "{err}"
    );
    assert!(!dir.path().join(".slopvac").exists());
    assert_eq!(
        fs::read_to_string(dir.path().join("docs/terms.toml")).unwrap(),
        SCOPED_TERMS
    );
}

/// A `--files` operand shaped like a URL keeps its user-info out of the refusal of its lock,
/// as a URL that a config lists does.
#[cfg(unix)]
#[test]
fn terms_never_shows_the_secrets_of_a_url_given_to_files() {
    let dir = tempfile::tempdir().unwrap();
    fs::write(dir.path().join("slopvac.toml"), "schema_version = 3\n").unwrap();
    let parent = dir.path().join("https:/USERSECRET:PASSSECRET@host");
    fs::create_dir_all(&parent).unwrap();
    fs::write(parent.join("x.toml"), "schema_version = 3\n").unwrap();
    // A directory where the lock file goes: the lock cannot be opened.
    fs::create_dir(parent.join(".x.toml.lock")).unwrap();

    let out = slopvac(dir.path())
        .args([
            "terms",
            "add",
            "Foo",
            "--files",
            "https://USERSECRET:PASSSECRET@host/x.toml",
        ])
        .output()
        .unwrap();

    let err = String::from_utf8_lossy(&out.stderr);
    assert_eq!(out.status.code(), Some(2), "{err}");
    assert!(err.starts_with("error[terms-io]: "), "{err}");
    assert!(err.contains("https://host/..."), "{err}");
    for secret in ["USERSECRET", "PASSSECRET"] {
        assert!(!err.contains(secret), "{err}");
    }
}

/// `terms suggest --files` reads the named dictionary even when no document is selected: a
/// malformed one is `terms-parse` for an empty directory too.
#[test]
fn terms_suggest_parses_files_for_an_empty_directory() {
    let dir = tempfile::tempdir().unwrap();
    fs::create_dir(dir.path().join("empty")).unwrap();
    fs::write(dir.path().join("bad.toml"), "not = [valid").unwrap();

    let out = slopvac(dir.path())
        .args(["terms", "suggest", "empty", "--files", "bad.toml"])
        .output()
        .unwrap();

    let err = String::from_utf8_lossy(&out.stderr);
    assert_eq!(out.status.code(), Some(2), "{err}");
    assert!(
        err.starts_with("error[terms-parse]: cannot parse bad.toml"),
        "{err}"
    );
}

#[test]
fn terms_error_names_an_external_file_without_its_directories() {
    let dir = tempfile::tempdir().unwrap();
    let outside = tempfile::Builder::new()
        .prefix("SENTINEL ext")
        .tempdir()
        .unwrap();
    let file = outside.path().join("t.toml");
    fs::write(&file, "not = [valid").unwrap();
    let out = slopvac(dir.path())
        .args(["terms", "list", "--files"])
        .arg(&file)
        .output()
        .unwrap();
    let err = String::from_utf8_lossy(&out.stderr);
    assert_eq!(out.status.code(), Some(2));
    assert!(
        err.starts_with("error[terms-parse]: cannot parse <external>/t.toml"),
        "{err}"
    );
    assert!(!err.contains("SENTINEL"), "{err}");
}

#[test]
fn genre_prints_the_genre_and_its_scores() {
    let dir = tempfile::tempdir().unwrap();
    fs::write(dir.path().join("a.md"), "# Title\n\nWord.\n").unwrap();
    slopvac(dir.path())
        .args(["genre", "a.md"])
        .assert()
        .code(0)
        .stdout(predicate::str::starts_with("a.md: consumer (default)\n"));
}

const TUTORIAL_BLOCK: &str = "---\nslopvac:\n  v: 3\n  genre: tutorial\n---\n# Title\n";

/// `genre` reads the declared genre under the project's front matter policy, as `lint` does.
#[rstest::rstest]
#[case::default_policy(None, "a.md: tutorial (explicit)\n")]
#[case::explicitly_allowed(
    Some("[frontmatter]\nallow = [\"genre\"]\n"),
    "a.md: tutorial (explicit)\n"
)]
#[case::front_matter_disabled(
    Some("[frontmatter]\nenabled = false\n"),
    "a.md: consumer (default)\n"
)]
fn genre_reads_the_block_under_the_project_policy(
    #[case] policy: Option<&str>,
    #[case] first_line: &str,
) {
    let dir = tempfile::tempdir().unwrap();
    fs::write(dir.path().join("a.md"), TUTORIAL_BLOCK).unwrap();
    if let Some(policy) = policy {
        fs::write(
            dir.path().join("slopvac.toml"),
            format!("schema_version = 3\n\n{policy}"),
        )
        .unwrap();
    }
    slopvac(dir.path())
        .args(["genre", "a.md"])
        .assert()
        .code(0)
        .stdout(predicate::str::starts_with(first_line));
}

#[test]
fn genre_reports_block_errors_with_a_code_and_exit_2() {
    let dir = tempfile::tempdir().unwrap();
    fs::write(
        dir.path().join("a.md"),
        "---\nslopvac:\n  v: 3\n  genre: tutorial\n  locale: PRIVATE_SENTINEL\n---\n# Title\n",
    )
    .unwrap();
    fs::write(
        dir.path().join("slopvac.toml"),
        "schema_version = 3\n\n[frontmatter]\nallow = [\"locale\"]\n",
    )
    .unwrap();
    slopvac(dir.path())
        .args(["genre", "a.md"])
        .assert()
        .code(2)
        .stdout(predicate::str::starts_with("a.md: consumer (default)\n"))
        .stderr(predicate::str::contains(
            "error[config-frontmatter-field-denied]",
        ))
        .stderr(
            predicate::str::contains("a.md:")
                .and(predicate::str::contains("PRIVATE_SENTINEL").not()),
        );
}

/// A document whose front matter, setext heading and admonition the engine reads differently
/// from a line-by-line reader: the engine finds the `How to` heading.
const SETEXT_HOW_TO: &str = "---\ntitle: Notes\n---\n\nHow to deploy\n=============\n\n!!! note\n    Run the script first.\n\nRun the deploy script.\n";

/// `genre` chooses the genre that `lint` chooses for the same file.
#[test]
fn genre_and_lint_choose_the_same_genre() {
    let dir = tempfile::tempdir().unwrap();
    fs::write(dir.path().join("a.md"), SETEXT_HOW_TO).unwrap();
    let genre = slopvac(dir.path())
        .args(["genre", "a.md"])
        .output()
        .unwrap();
    assert_eq!(genre.status.code(), Some(0), "{genre:?}");
    let stdout = String::from_utf8(genre.stdout).unwrap();
    let first = stdout.lines().next().unwrap_or_default().to_owned();
    let lint = slopvac(dir.path())
        .args(["lint", "a.md", "--format", "json"])
        .output()
        .unwrap();
    let report: serde_json::Value = serde_json::from_slice(&lint.stdout).unwrap();
    let chosen = &report["documents"][0]["genre"];
    let expected = format!(
        "a.md: {} ({})",
        chosen["id"].as_str().unwrap(),
        chosen["source"].as_str().unwrap()
    );
    assert_eq!(first, expected, "{stdout}");
}

/// An unregistered genre in front matter is refused at the `genre` key, as `lint` refuses it,
/// and the value never reaches the output (policies.md, section 1.7).
#[test]
fn genre_refuses_an_unknown_front_matter_genre_without_its_value() {
    let dir = tempfile::tempdir().unwrap();
    fs::write(
        dir.path().join("a.md"),
        "---\nslopvac:\n  v: 3\n  genre: zz-secret-value\n---\n# Title\n",
    )
    .unwrap();
    let out = slopvac(dir.path())
        .args(["genre", "a.md"])
        .output()
        .unwrap();
    let stdout = String::from_utf8_lossy(&out.stdout);
    let stderr = String::from_utf8_lossy(&out.stderr);
    assert_eq!(out.status.code(), Some(2), "{stdout}{stderr}");
    assert!(
        stderr.starts_with("error[config-invalid-value]: a.md:4:3: `genre` "),
        "{stderr}"
    );
    assert!(!stdout.contains("zz-secret-value"), "{stdout}");
    assert!(!stderr.contains("zz-secret-value"), "{stderr}");
}

/// A link resolves to the file that the config search starts from, as `lint` resolves it, and
/// is shown as `lint` shows it: by the file it resolves to.
#[rstest::rstest]
#[case::nested_target("sub/real.md", "sub", "sub/real.md")]
#[case::external_target("../outside/real.md", "../outside", "<external>/real.md")]
fn genre_finds_the_config_of_the_resolved_file(
    #[case] target: &str,
    #[case] config_dir: &str,
    #[case] shown: &str,
) {
    let root = tempfile::tempdir().unwrap();
    let project = root.path().join("project");
    for dir in ["project/sub", "outside"] {
        fs::create_dir_all(root.path().join(dir)).unwrap();
    }
    let real = project.join(target);
    fs::write(&real, TUTORIAL_BLOCK).unwrap();
    // The config next to the real file turns front matter off. The link's own directory has none.
    fs::write(
        project.join(config_dir).join("slopvac.toml"),
        "schema_version = 3\n\n[frontmatter]\nenabled = false\n",
    )
    .unwrap();
    std::os::unix::fs::symlink(&real, project.join("link.md")).unwrap();
    slopvac(&project)
        .args(["genre", "link.md"])
        .assert()
        .code(0)
        .stdout(predicate::str::starts_with(format!(
            "{shown}: consumer (default)\n"
        )));
}

#[test]
fn genre_refuses_an_unreadable_project_config() {
    let dir = tempfile::tempdir().unwrap();
    fs::write(dir.path().join("a.md"), TUTORIAL_BLOCK).unwrap();
    fs::write(
        dir.path().join("slopvac.toml"),
        "schema_version = 3\nnonsense = 1\n",
    )
    .unwrap();
    slopvac(dir.path())
        .args(["genre", "a.md"])
        .assert()
        .code(2)
        .stdout("")
        .stderr(predicate::str::contains("error[config-unknown-key]"));
}

#[test]
fn genre_assign_makes_the_choice_explicit() {
    let dir = tempfile::tempdir().unwrap();
    fs::write(dir.path().join("a.md"), "# Title\n").unwrap();
    slopvac(dir.path())
        .args(["genre", "a.md", "--assign", "*.md=tutorial"])
        .assert()
        .code(0)
        .stdout(predicate::str::starts_with("a.md: tutorial (explicit)\n"));
}

/// A front matter block that `lint` refuses is refused by `genre` with the same code, before
/// any genre is chosen.
#[test]
fn genre_refuses_a_block_that_lint_refuses() {
    let dir = tempfile::tempdir().unwrap();
    fs::write(
        dir.path().join("slopvac.toml"),
        "schema_version = 3\n\n[frontmatter]\nallow = [\"genre\", \"categories\"]\n",
    )
    .unwrap();
    fs::write(
        dir.path().join("a.md"),
        "---\nslopvac:\n  v: 3\n  genre: tutorial\n  categories:\n    nope-cat: \"off\"\n---\n# Title\n",
    )
    .unwrap();
    slopvac(dir.path())
        .args(["genre", "a.md"])
        .assert()
        .code(2)
        .stdout("")
        .stderr(predicate::str::starts_with(
            "error[config-unknown-category]: front-matter a.md:6:5: ",
        ));
}

/// A config below the working directory matches its `[[genres]]` blocks against the path
/// relative to its root, and `--assign` still matches the path as the command line gives it:
/// for a named link, the link's own path, while the report names the file it resolves to.
#[rstest::rstest]
#[case::assign_matches_the_command_line_path(
    "sub/a.md", &["--assign", "/sub/a.md=informal"][..], "sub/a.md: informal (explicit)"
)]
#[case::config_block_matches_its_own_root("sub/a.md", &[][..], "sub/a.md: internal (explicit)")]
#[case::assign_matches_a_link_by_its_own_name(
    "alias.md", &["--assign", "/alias.md=tutorial"][..], "actual.md: tutorial (explicit)"
)]
fn genre_matches_assign_and_config_blocks_against_their_own_paths(
    #[case] operand: &str,
    #[case] args: &[&str],
    #[case] first: &str,
) {
    let dir = tempfile::tempdir().unwrap();
    fs::create_dir_all(dir.path().join("sub")).unwrap();
    fs::write(
        dir.path().join("sub/slopvac.toml"),
        "schema_version = 3\n\n[[genres]]\nfiles = [\"/a.md\"]\ngenre = \"internal\"\n",
    )
    .unwrap();
    fs::write(dir.path().join("sub/a.md"), "# Title\n").unwrap();
    fs::write(dir.path().join("actual.md"), "# Title\n").unwrap();
    #[cfg(unix)]
    std::os::unix::fs::symlink("actual.md", dir.path().join("alias.md")).unwrap();
    #[cfg(not(unix))]
    if operand == "alias.md" {
        return;
    }
    let out = slopvac(dir.path())
        .args(["genre", operand])
        .args(args)
        .output()
        .unwrap();
    let stdout = String::from_utf8(out.stdout).unwrap();
    assert_eq!(
        (out.status.code(), stdout.lines().next()),
        (Some(0), Some(first)),
        "{stdout}"
    );
}

/// A link takes its kind from the name given, as `lint` does: a `.md` link to an `.html` file
/// is read as Markdown, so `lint` and `genre` choose the same genre.
#[cfg(unix)]
#[test]
fn genre_reads_a_link_as_the_kind_of_its_name() {
    let dir = tempfile::tempdir().unwrap();
    fs::write(dir.path().join("real.html"), "# How to deploy\n\nRun it.\n").unwrap();
    std::os::unix::fs::symlink("real.html", dir.path().join("a.md")).unwrap();
    let genre = slopvac(dir.path())
        .args(["genre", "a.md"])
        .output()
        .unwrap();
    let stdout = String::from_utf8(genre.stdout).unwrap();
    let lint = slopvac(dir.path())
        .args(["lint", "a.md", "--format", "json"])
        .output()
        .unwrap();
    let report: serde_json::Value = serde_json::from_slice(&lint.stdout).unwrap();
    assert_eq!(report["documents"][0]["genre"]["id"], "how-to", "{report}");
    let first = stdout.lines().next().unwrap_or_default();
    assert!(first.ends_with(": how-to (detected)"), "{stdout}");
}

/// A refused block refuses only its own file: the other files keep their results and their
/// block errors, and the run exits 2, as `lint` does.
#[test]
fn genre_refuses_one_file_and_reports_the_others() {
    let dir = tempfile::tempdir().unwrap();
    fs::write(
        dir.path().join("slopvac.toml"),
        "schema_version = 3\n\n[frontmatter]\nallow = [\"genre\", \"categories\", \"locale\"]\n",
    )
    .unwrap();
    fs::write(
        dir.path().join("a.md"),
        "---\nslopvac:\n  v: 3\n  genre: tutorial\n  locale: PRIVATE_SENTINEL\n---\n# Title\n",
    )
    .unwrap();
    fs::write(
        dir.path().join("b.md"),
        "---\nslopvac:\n  v: 3\n  categories:\n    nope-cat: \"off\"\n---\n# Title\n",
    )
    .unwrap();
    fs::write(dir.path().join("c.md"), "# Title\n").unwrap();
    let out = slopvac(dir.path())
        .args(["genre", "a.md", "b.md", "c.md"])
        .output()
        .unwrap();
    let stdout = String::from_utf8_lossy(&out.stdout);
    let stderr = String::from_utf8_lossy(&out.stderr);
    assert_eq!(out.status.code(), Some(2), "{stdout}{stderr}");
    assert!(stdout.starts_with("a.md: consumer (default)\n"), "{stdout}");
    assert!(stdout.contains("\nc.md: consumer (default)\n"), "{stdout}");
    assert!(!stdout.contains("b.md"), "{stdout}");
    assert!(
        stderr.contains("error[config-unknown-category]: front-matter b.md:5:5: "),
        "{stderr}"
    );
    assert!(
        stderr.contains("error[config-invalid-value]: a.md:5:11: "),
        "{stderr}"
    );
    assert!(!stderr.contains("PRIVATE_SENTINEL"), "{stderr}");
}

/// Without a config, `--assign` matches an absolute file outside the working directory by its
/// file name, so a root-anchored pattern still matches it.
#[test]
fn genre_assign_matches_an_external_file_by_its_name() {
    let work = tempfile::tempdir().unwrap();
    let outside = external();
    let file = outside.path().join("abs.md");
    fs::write(&file, "# Title\n").unwrap();
    slopvac(work.path())
        .arg("genre")
        .arg(&file)
        .args(["--assign", "/abs.md=informal"])
        .assert()
        .code(0)
        .stdout(predicate::str::contains("abs.md: informal (explicit)\n"));
}

/// Without a config, each `--assign` option keeps its own index in the reason, even when an
/// earlier option does not select the file.
#[test]
fn genre_assign_reason_keeps_the_option_index() {
    let dir = tempfile::tempdir().unwrap();
    fs::write(dir.path().join("a.md"), "# Title\n").unwrap();
    slopvac(dir.path())
        .args([
            "genre",
            "--assign",
            "b.md=internal",
            "--assign",
            "a.md=informal",
            "a.md",
        ])
        .assert()
        .code(0)
        .stdout(predicate::str::contains(
            "`[[genres]]` block 1 matches `a.md`",
        ));
}

/// A file the engine refuses is reported and exits 2, while the files around it are still
/// reported, as `lint` marks one file unchecked and goes on.
#[test]
fn nightly_genre_reports_the_files_around_one_the_engine_refuses() {
    let dir = tempfile::tempdir().unwrap();
    fs::write(dir.path().join("a.md"), "# First\n").unwrap();
    fs::write(dir.path().join("c.md"), "# Third\n").unwrap();
    // 300000 one-character cells: over the cell budget of the engine.
    let row = format!("{}|\n", "|a".repeat(100));
    let rule = format!("{}|\n", "|-".repeat(100));
    fs::write(
        dir.path().join("b.md"),
        format!("{row}{rule}{}", row.repeat(3_000)),
    )
    .unwrap();
    let assert = slopvac(dir.path())
        .args(["genre", "a.md", "b.md", "c.md"])
        .assert()
        .code(2);
    let stdout = String::from_utf8_lossy(&assert.get_output().stdout).into_owned();
    let stderr = String::from_utf8_lossy(&assert.get_output().stderr).into_owned();
    assert!(stdout.contains("a.md: "), "{stdout}");
    assert!(stdout.contains("c.md: "), "{stdout}");
    assert!(!stdout.contains("b.md: "), "{stdout}");
    assert!(stderr.contains("b.md"), "{stderr}");
}

/// The refusal names the file by its shown path, escaped, so a file name holding a newline
/// or a terminal control character cannot split or alter the stderr diagnostic.
#[test]
fn nightly_genre_escapes_the_name_of_a_file_the_engine_refuses() {
    let dir = tempfile::tempdir().unwrap();
    let row = format!("{}|\n", "|a".repeat(100));
    let rule = format!("{}|\n", "|-".repeat(100));
    fs::write(
        dir.path().join("b\u{1b}[31mx\ny.md"),
        format!("{row}{rule}{}", row.repeat(3_000)),
    )
    .unwrap();
    let assert = slopvac(dir.path())
        .args(["genre", "b\u{1b}[31mx\ny.md"])
        .assert()
        .code(2);
    let stderr = String::from_utf8_lossy(&assert.get_output().stderr).into_owned();
    assert!(!stderr.contains('\u{1b}'), "{stderr:?}");
    let named: Vec<&str> = stderr.lines().filter(|l| l.contains("y.md")).collect();
    assert_eq!(named.len(), 1, "{stderr:?}");
    assert!(named[0].contains("b\\u{1b}[31mx\\u{a}y.md"), "{stderr:?}");
}

#[test]
fn validate_passes_a_good_config_and_names_the_count() {
    let dir = tempfile::tempdir().unwrap();
    fs::write(dir.path().join("slopvac.toml"), "schema_version = 3\n").unwrap();
    slopvac(dir.path())
        .arg("validate")
        .assert()
        .code(0)
        .stdout("checked 1 file(s): 0 problem(s)\n");
}

#[test]
fn validate_exits_2_with_a_stable_code_for_a_bad_config() {
    let dir = tempfile::tempdir().unwrap();
    fs::write(
        dir.path().join("slopvac.toml"),
        "schema_version = 3\nlocale = \"klingon\"\n",
    )
    .unwrap();
    slopvac(dir.path())
        .arg("validate")
        .assert()
        .code(2)
        .stdout(predicate::str::starts_with("error[config-invalid-value]: "))
        .stdout(predicate::str::contains("1 problem(s)"));
}

#[test]
fn validate_prints_a_schema_for_editors() {
    let dir = tempfile::tempdir().unwrap();
    let out = slopvac(dir.path())
        .args(["validate", "--schema", "config"])
        .assert()
        .code(0)
        .get_output()
        .stdout
        .clone();
    let value: serde_json::Value = serde_json::from_slice(&out).unwrap();
    assert!(
        value["$id"]
            .as_str()
            .unwrap()
            .ends_with("config.schema.json")
    );
}

#[test]
fn setup_list_names_every_harness() {
    let dir = tempfile::tempdir().unwrap();
    slopvac(dir.path())
        .args(["setup", "--list"])
        .assert()
        .code(0)
        .stdout(predicate::str::contains("agents ").and(predicate::str::contains("claude ")));
}

#[test]
fn setup_writes_steering_and_check_then_passes() {
    let dir = tempfile::tempdir().unwrap();
    slopvac(dir.path())
        .args(["setup", "agents"])
        .assert()
        .code(0);
    assert!(dir.path().join("AGENTS.md").is_file());
    slopvac(dir.path())
        .args(["setup", "agents", "--check"])
        .assert()
        .code(0);
}

#[test]
fn setup_check_exits_1_when_steering_is_missing() {
    let dir = tempfile::tempdir().unwrap();
    slopvac(dir.path())
        .args(["setup", "agents", "--check"])
        .assert()
        .code(1);
}

/// `--diff` previews a plugin recipe's plan. A built-in harness refuses it, as it refuses
/// `--apply`, so a reader who asked for a preview gets no steering file written.
#[test]
fn setup_diff_for_a_built_in_harness_is_refused_and_writes_nothing() {
    let dir = tempfile::tempdir().unwrap();
    slopvac(dir.path())
        .args(["setup", "agents", "--diff", "--no-skill"])
        .assert()
        .code(2)
        .stderr(predicate::str::contains("error[setup-recipe-only]"));
    assert!(!dir.path().join("AGENTS.md").exists());
}

#[test]
fn setup_under_an_external_root_prints_no_absolute_path() {
    let work = tempfile::tempdir().unwrap();
    let outside = tempfile::Builder::new()
        .prefix("SENTINEL ext")
        .tempdir()
        .unwrap();
    let out = slopvac(work.path())
        .args(["setup", "agents", "--root"])
        .arg(outside.path())
        .output()
        .unwrap();
    let text = String::from_utf8_lossy(&out.stdout);
    assert_eq!(out.status.code(), Some(0));
    assert!(text.contains("<external>/AGENTS.md"), "{text}");
    assert!(!text.contains("SENTINEL"), "{text}");
}

#[test]
fn prime_refuses_an_unknown_topic_as_a_usage_error() {
    let dir = tempfile::tempdir().unwrap();
    slopvac(dir.path())
        .args(["prime", "nonsense"])
        .assert()
        .code(2)
        .stderr(predicate::str::starts_with("error[usage]: "));
}

/// A directory whose absolute path holds a space and a sentinel.
fn external() -> tempfile::TempDir {
    tempfile::Builder::new()
        .prefix("SENTINEL ext")
        .tempdir()
        .unwrap()
}

fn assert_clean(text: &str, outside: &tempfile::TempDir) {
    for leaked in ["SENTINEL", &outside.path().display().to_string()] {
        assert!(!text.contains(leaked), "{leaked} leaked: {text}");
    }
}

#[test]
fn setup_error_under_an_external_root_names_the_file_without_its_directories() {
    let work = tempfile::tempdir().unwrap();
    let outside = external();
    // A lone begin marker makes the steering file malformed.
    fs::write(outside.path().join("AGENTS.md"), "<!-- slopvac:begin -->\n").unwrap();
    let out = slopvac(work.path())
        .args(["setup", "agents", "--root"])
        .arg(outside.path())
        .output()
        .unwrap();
    let err = String::from_utf8_lossy(&out.stderr);
    assert_eq!(out.status.code(), Some(2));
    assert!(
        err.starts_with("error[steering-malformed]: malformed or ambiguous slopvac markers in <external>/AGENTS.md;"),
        "{err}"
    );
    assert_clean(&err, &outside);
}

#[test]
fn setup_error_under_a_relative_external_root_hides_the_parent_directories() {
    let base = tempfile::tempdir().unwrap();
    let work = base.path().join("work");
    fs::create_dir(&work).unwrap();
    let private = base.path().join("private-project");
    fs::create_dir(&private).unwrap();
    fs::write(private.join("AGENTS.md"), "<!-- slopvac:begin -->\n").unwrap();
    let out = slopvac(&work)
        .args(["setup", "agents", "--root", "../private-project"])
        .output()
        .unwrap();
    let err = String::from_utf8_lossy(&out.stderr);
    assert_eq!(out.status.code(), Some(2));
    assert!(
        err.starts_with("error[steering-malformed]: malformed or ambiguous slopvac markers in <external>/AGENTS.md;"),
        "{err}"
    );
    assert!(!err.contains("private-project"), "{err}");
}

#[test]
fn setup_with_a_missing_relative_root_shows_the_root_once() {
    let work = tempfile::tempdir().unwrap();
    let out = slopvac(work.path())
        .args(["setup", "agents", "--root", "missing"])
        .output()
        .unwrap();
    let err = String::from_utf8_lossy(&out.stderr);
    assert_eq!(out.status.code(), Some(2));
    assert!(!err.contains("missing/missing"), "{err}");
}

/// A run directory whose project root is a directory named `AGENTS.md`, so the root and the
/// project-relative steering path share their leading component.
fn root_named_like_the_steering_file(content: &[u8]) -> tempfile::TempDir {
    let work = tempfile::tempdir().unwrap();
    let root = work.path().join("AGENTS.md");
    fs::create_dir(&root).unwrap();
    fs::write(root.join("AGENTS.md"), content).unwrap();
    work
}

#[test]
fn setup_error_for_a_root_named_like_the_steering_file_keeps_both_components() {
    let work = root_named_like_the_steering_file(b"\xff\xfe");
    let out = slopvac(work.path())
        .args(["setup", "agents", "--root", "AGENTS.md"])
        .output()
        .unwrap();
    let err = String::from_utf8_lossy(&out.stderr);
    assert_eq!(out.status.code(), Some(2));
    assert!(
        err.starts_with("error[steering-not-utf8]: steering must be UTF-8: AGENTS.md/AGENTS.md"),
        "{err}"
    );
}

#[test]
fn setup_unclosed_fence_for_a_root_named_like_the_steering_file_keeps_both_components() {
    let work = root_named_like_the_steering_file(b"```sh\nno closing fence\n");
    let out = slopvac(work.path())
        .args(["setup", "agents", "--root", "AGENTS.md"])
        .output()
        .unwrap();
    let err = String::from_utf8_lossy(&out.stderr);
    assert_eq!(out.status.code(), Some(2));
    assert!(
        err.starts_with(
            "error[steering-malformed]: AGENTS.md/AGENTS.md has an unterminated code fence"
        ),
        "{err}"
    );
}

#[test]
fn setup_malformed_markers_for_a_root_named_like_the_steering_file_keep_both_components() {
    let work = root_named_like_the_steering_file(b"<!-- slopvac:begin -->\n");
    let out = slopvac(work.path())
        .args(["setup", "agents", "--root", "AGENTS.md"])
        .output()
        .unwrap();
    let err = String::from_utf8_lossy(&out.stderr);
    assert_eq!(out.status.code(), Some(2));
    assert!(err.contains("markers in AGENTS.md/AGENTS.md;"), "{err}");
}

#[cfg(unix)]
#[test]
fn setup_error_under_a_symlinked_root_that_points_outside_is_external() {
    let work = tempfile::tempdir().unwrap();
    let outside = external();
    fs::write(outside.path().join("AGENTS.md"), "<!-- slopvac:begin -->\n").unwrap();
    std::os::unix::fs::symlink(outside.path(), work.path().join("link")).unwrap();
    let out = slopvac(work.path())
        .args(["setup", "agents", "--root", "link"])
        .output()
        .unwrap();
    let err = String::from_utf8_lossy(&out.stderr);
    assert_eq!(out.status.code(), Some(2));
    assert!(err.contains("markers in <external>/AGENTS.md;"), "{err}");
    assert_clean(&err, &outside);
    assert!(!err.contains("link"), "{err}");
}

#[test]
fn genre_error_for_an_unreadable_external_file_hides_its_directories() {
    let work = tempfile::tempdir().unwrap();
    let outside = external();
    let missing = outside.path().join("gone.md");
    let out = slopvac(work.path())
        .arg("genre")
        .arg(&missing)
        .output()
        .unwrap();
    let err = String::from_utf8_lossy(&out.stderr);
    assert_eq!(out.status.code(), Some(2));
    assert!(
        err.starts_with("error[input-unreadable]: <external>/gone.md: not found"),
        "{err}"
    );
    assert_clean(&err, &outside);
}

/// The document size cap, 64 MiB (policies 1.9).
const DOCUMENT_CAP: u64 = 64 * 1024 * 1024;

fn sparse(path: &Path, len: u64) {
    fs::File::create(path)
        .and_then(|f| f.set_len(len))
        .expect("sparse file");
}

#[test]
fn genre_refuses_a_file_one_byte_over_the_document_cap() {
    let work = tempfile::tempdir().unwrap();
    sparse(&work.path().join("big.md"), DOCUMENT_CAP + 1);
    slopvac(work.path())
        .args(["genre", "big.md"])
        .assert()
        .code(2)
        .stderr(predicate::str::starts_with(
            "error[document-too-large]: big.md: larger than the 64 MiB document limit",
        ));
}

#[test]
fn nightly_genre_reads_a_file_exactly_at_the_document_cap() {
    let work = tempfile::tempdir().unwrap();
    sparse(&work.path().join("edge.md"), DOCUMENT_CAP);
    slopvac(work.path())
        .args(["genre", "edge.md"])
        .assert()
        .code(0)
        .stdout(predicate::str::starts_with("edge.md: "));
}

#[cfg(unix)]
#[test]
fn genre_refuses_a_fifo_without_blocking() {
    let work = tempfile::tempdir().unwrap();
    let made = std::process::Command::new("mkfifo")
        .arg(work.path().join("trap.md"))
        .status_fenced()
        .expect("mkfifo runs");
    assert!(made.success());
    slopvac(work.path())
        .timeout(std::time::Duration::from_secs(20))
        .args(["genre", "trap.md"])
        .assert()
        .code(2)
        .stderr(predicate::str::starts_with(
            "error[input-unreadable]: trap.md: not found",
        ));
}

/// Hostile file names and how a diagnostic must show them: each control or bidi character as
/// a `\u{..}` escape, so the name cannot move the cursor, start a line or reorder text.
const HOSTILE_NAMES: [(&str, &str); 3] = [
    ("x\u{1b}[2Jy.md", "x\\u{1b}[2Jy.md"),
    ("x\ny.md", "x\\u{a}y.md"),
    ("x\u{202e}y.md", "x\\u{202e}y.md"),
];

fn assert_one_clean_line(err: &str) {
    assert_eq!(err.lines().count(), 1, "{err:?}");
    assert!(
        !err.chars().any(|c| c.is_control() && c != '\n') && !err.contains('\u{202e}'),
        "{err:?}"
    );
}

/// The refusal of a container that `genre` does not read names the file escaped once, on one
/// line, as `lint` escapes the names it refuses.
#[cfg(unix)]
#[rstest::rstest]
#[case::newline(1)]
#[case::bidi(2)]
fn genre_escapes_a_hostile_name_in_the_container_refusal(#[case] which: usize) {
    let (name, shown) = HOSTILE_NAMES[which];
    let (name, shown) = (name.replace(".md", ".docx"), shown.replace(".md", ".docx"));
    let work = tempfile::tempdir().unwrap();
    let docx = Path::new(env!("CARGO_MANIFEST_DIR"))
        .join("../slopvac-engine/tests/fixtures/deflated-paragraphs.docx");
    fs::copy(docx, work.path().join(&name)).unwrap();
    let out = slopvac(work.path())
        .args(["genre", name.as_str()])
        .output()
        .unwrap();
    let err = String::from_utf8_lossy(&out.stderr);
    assert_eq!(
        (out.status.code(), err.as_ref()),
        (
            Some(2),
            format!("error[input-unsupported]: {shown}: {TEXT_ONLY}\n").as_str()
        )
    );
    assert_one_clean_line(&err);
}

/// Why `genre` refuses an input that `lint` reads through an extractor.
const TEXT_ONLY: &str =
    "genre classifies plain-text files only, and lint reads this one through an extractor";

/// `lint` reads a DOCX through its extractor; `genre` classifies plain text only, so it refuses
/// the file with `input-unsupported` and names why, rather than guess from no text.
#[test]
fn heavy_genre_refuses_a_docx_that_lint_reads_through_its_extractor() {
    let work = tempfile::tempdir().unwrap();
    let docx = Path::new(env!("CARGO_MANIFEST_DIR"))
        .join("../slopvac-engine/tests/fixtures/deflated-paragraphs.docx");
    fs::copy(docx, work.path().join("synthetic.docx")).unwrap();
    let lint = slopvac(work.path())
        .args(["lint", "synthetic.docx", "--format", "json"])
        .output()
        .unwrap();
    let report: serde_json::Value = serde_json::from_slice(&lint.stdout).unwrap();
    assert_eq!(report["documents"][0]["path"], "synthetic.docx", "{report}");
    assert!(
        report["documents"][0]["genre"]["id"].is_string(),
        "{report}"
    );
    let genre = slopvac(work.path())
        .args(["genre", "synthetic.docx"])
        .output()
        .unwrap();
    assert_eq!(
        (
            genre.status.code(),
            String::from_utf8_lossy(&genre.stdout).as_ref(),
            String::from_utf8_lossy(&genre.stderr).as_ref()
        ),
        (
            Some(2),
            "",
            format!("error[input-unsupported]: synthetic.docx: {TEXT_ONLY}\n").as_str()
        )
    );
}

#[rstest::rstest]
#[case::escape(0)]
#[case::newline(1)]
#[case::bidi(2)]
fn genre_escapes_a_hostile_name_in_the_too_large_refusal(#[case] which: usize) {
    let (name, shown) = HOSTILE_NAMES[which];
    let work = tempfile::tempdir().unwrap();
    sparse(&work.path().join(name), DOCUMENT_CAP + 1);
    let out = slopvac(work.path()).args(["genre", name]).output().unwrap();
    let err = String::from_utf8_lossy(&out.stderr);
    assert_eq!(out.status.code(), Some(2));
    assert_eq!(
        err,
        format!("error[document-too-large]: {shown}: larger than the 64 MiB document limit\n")
    );
    assert_one_clean_line(&err);
}

#[cfg(unix)]
#[rstest::rstest]
#[case::escape(0)]
#[case::newline(1)]
#[case::bidi(2)]
fn genre_escapes_a_hostile_name_in_the_unreadable_refusal(#[case] which: usize) {
    let (name, shown) = HOSTILE_NAMES[which];
    let work = tempfile::tempdir().unwrap();
    let made = std::process::Command::new("mkfifo")
        .arg(work.path().join(name))
        .status_fenced()
        .expect("mkfifo runs");
    assert!(made.success());
    let out = slopvac(work.path())
        .timeout(std::time::Duration::from_secs(20))
        .args(["genre", name])
        .output()
        .unwrap();
    let err = String::from_utf8_lossy(&out.stderr);
    assert_eq!(out.status.code(), Some(2));
    assert_eq!(
        err,
        // `lint` reads a name with `[` as a glob, and finds no file at a FIFO.
        if which == 0 {
            format!("error[input-unreadable]: invalid glob {shown}\n")
        } else {
            format!("error[input-unreadable]: {shown}: not found\n")
        }
    );
    assert_one_clean_line(&err);
}

#[test]
fn validate_names_a_missing_external_document_without_its_directories() {
    let work = tempfile::tempdir().unwrap();
    fs::write(work.path().join("slopvac.toml"), "schema_version = 3\n").unwrap();
    let outside = external();
    let out = slopvac(work.path())
        .arg("validate")
        .arg(outside.path().join("gone.md"))
        .output()
        .unwrap();
    let text = String::from_utf8_lossy(&out.stdout);
    assert_eq!(out.status.code(), Some(2));
    assert!(
        text.contains("error[config-io]: cannot read <external>/gone.md: no such file"),
        "{text}"
    );
    assert_clean(&text, &outside);
}

#[test]
fn validate_names_an_external_directory_entry_without_its_directories() {
    let work = tempfile::tempdir().unwrap();
    fs::write(work.path().join("slopvac.toml"), "schema_version = 3\n").unwrap();
    let outside = external();
    fs::write(
        outside.path().join("doc.md"),
        "---\nslopvac:\n  locale: klingon\n---\n\nText.\n",
    )
    .unwrap();
    let out = slopvac(work.path())
        .arg("validate")
        .arg(outside.path())
        .output()
        .unwrap();
    let text = String::from_utf8_lossy(&out.stdout);
    assert_eq!(out.status.code(), Some(1), "{text}");
    assert!(text.contains(" --> <external>/doc.md:3:3"), "{text}");
    assert_clean(&text, &outside);
}

#[test]
fn prime_with_a_missing_absolute_config_hides_its_directories_and_prefix_repeat() {
    let work = tempfile::tempdir().unwrap();
    let outside = external();
    let out = slopvac(work.path())
        .args(["prime", "--config"])
        .arg(outside.path().join("nope.toml"))
        .output()
        .unwrap();
    let err = String::from_utf8_lossy(&out.stderr);
    assert_eq!(out.status.code(), Some(2));
    assert!(
        err.starts_with("error[config-io]: cannot read <external>/nope.toml: no such file"),
        "{err}"
    );
    assert_clean(&err, &outside);
}

#[test]
fn prime_with_a_missing_config_under_the_working_directory_shows_it_relative() {
    let work = tempfile::Builder::new()
        .prefix("SENTINEL cwd")
        .tempdir()
        .unwrap();
    let out = slopvac(work.path())
        .args(["prime", "--config"])
        .arg(
            work.path()
                .canonicalize()
                .unwrap()
                .join("sub dir")
                .join("nope.toml"),
        )
        .output()
        .unwrap();
    let err = String::from_utf8_lossy(&out.stderr);
    assert_eq!(out.status.code(), Some(2));
    assert!(
        err.contains("cannot read sub dir/nope.toml: no such file"),
        "{err}"
    );
    assert_clean(&err, &work);
}

#[test]
fn setup_with_a_nonexistent_absolute_root_hides_its_directories() {
    let work = tempfile::Builder::new()
        .prefix("SENTINEL cwd")
        .tempdir()
        .unwrap();
    // The working directory as the process reports it, so the root sits under it.
    let root = work
        .path()
        .canonicalize()
        .unwrap()
        .join("no dir")
        .join("deeper");
    let out = slopvac(work.path())
        .args(["setup", "agents", "--root"])
        .arg(&root)
        .output()
        .unwrap();
    let err = String::from_utf8_lossy(&out.stderr);
    assert_eq!(out.status.code(), Some(2));
    assert!(err.contains("no dir/deeper"), "{err}");
    assert_clean(&err, &work);
}

#[test]
fn prime_with_a_bad_guidance_level_never_prints_url_credentials() {
    let dir = tempfile::tempdir().unwrap();
    let config = dir.path().join("slopvac.toml");
    fs::write(
        &config,
        "schema_version = 3\n\n[guidance]\nlevel = \"https://user:secret@example.com\"\n",
    )
    .unwrap();
    let out = slopvac(dir.path())
        .args(["prime", "--config"])
        .arg(&config)
        .output()
        .unwrap();
    let err = String::from_utf8_lossy(&out.stderr);
    assert_eq!(out.status.code(), Some(2));
    assert!(err.starts_with("error[config-invalid-value]: "), "{err}");
    assert!(!err.contains("secret"), "credentials leaked: {err}");
    assert!(err.contains("https://example.com"), "the host stays: {err}");
}

#[test]
fn a_quote_inside_an_unquoted_path_does_not_end_it() {
    let work = tempfile::tempdir().unwrap();
    let outside = external();
    let missing = outside
        .path()
        .join("a\"b")
        .join("private dir")
        .join("nope.toml");
    let out = slopvac(work.path())
        .args(["prime", "--config"])
        .arg(&missing)
        .output()
        .unwrap();
    let err = String::from_utf8_lossy(&out.stderr);
    assert_eq!(out.status.code(), Some(2));
    assert!(
        err.starts_with("error[config-io]: cannot read <external>/nope.toml: no such file"),
        "{err}"
    );
    for leaked in ["private", "a\"b", "SENTINEL"] {
        assert!(!err.contains(leaked), "{leaked} leaked: {err}");
    }
}

#[test]
fn a_config_path_that_contains_a_colon_and_space_is_redacted_whole() {
    let work = tempfile::tempdir().unwrap();
    let outside = external();
    let missing = outside
        .path()
        .join("a: b")
        .join("private dir")
        .join("nope.toml");
    let out = slopvac(work.path())
        .args(["prime", "--config"])
        .arg(&missing)
        .output()
        .unwrap();
    let err = String::from_utf8_lossy(&out.stderr);
    assert_eq!(out.status.code(), Some(2));
    assert!(
        err.starts_with("error[config-io]: cannot read <external>/nope.toml: no such file"),
        "{err}"
    );
    for leaked in ["private", "a: b", "SENTINEL"] {
        assert!(!err.contains(leaked), "{leaked} leaked: {err}");
    }
}

#[test]
fn prime_with_an_oversize_config_names_the_file_and_the_cap_without_its_directories() {
    let work = tempfile::tempdir().unwrap();
    let outside = external();
    let big = outside.path().join("big dir").join("slopvac.toml");
    fs::create_dir_all(big.parent().unwrap()).unwrap();
    fs::write(
        &big,
        format!("schema_version = 3\n# {}\n", "x".repeat(1024 * 1024 + 1)),
    )
    .unwrap();
    let out = slopvac(work.path())
        .args(["prime", "--config"])
        .arg(&big)
        .output()
        .unwrap();
    let err = String::from_utf8_lossy(&out.stderr);
    assert_eq!(out.status.code(), Some(2));
    assert!(
        err.starts_with(
            "error[config-too-large]: <external>/slopvac.toml is larger than 1048576 bytes"
        ),
        "{err}"
    );
    assert_clean(&err, &outside);
    assert!(!err.contains("big dir"), "{err}");
}

#[test]
fn terms_with_an_oversize_file_names_it_without_its_directories() {
    let work = tempfile::tempdir().unwrap();
    let outside = external();
    let big = outside.path().join("big dir").join("terms.toml");
    fs::create_dir_all(big.parent().unwrap()).unwrap();
    fs::write(
        &big,
        format!("schema_version = 3\n# {}\n", "x".repeat(1024 * 1024 + 1)),
    )
    .unwrap();
    let out = slopvac(work.path())
        .args(["terms", "list", "--files"])
        .arg(&big)
        .output()
        .unwrap();
    let err = String::from_utf8_lossy(&out.stderr);
    assert_eq!(out.status.code(), Some(2));
    // The code appears once, in the `error[...]` prefix.
    assert_eq!(
        err,
        "error[terms-file-too-large]: <external>/terms.toml is larger than 1048576 bytes\n"
    );
    assert_clean(&err, &outside);
    assert!(!err.contains("big dir"), "{err}");
}

mod compat {
    mod preserve {
        use super::super::*;

        /// The exit code and stdout of `slopvac prime <args>` in `dir`.
        fn prime(dir: &Path, args: &[&str]) -> (Option<i32>, Vec<u8>) {
            let out = slopvac(dir).arg("prime").args(args).output().unwrap();
            (out.status.code(), out.stdout)
        }

        /// write, review and report still print their guide, each a Markdown document under
        /// its own title with a body section of its own; the new topics join them, and an
        /// unknown topic is a usage error.
        /// PR-justified: six `prime` runs: the three 2.x topics, two new ones and an unknown one.
        /// Each topic is a separate guide, so each needs its own run.
        /// Compat: opt:prime:topic, behavior:prime-topics
        #[test]
        fn the_2x_topics_print_their_guide_and_new_topics_join() {
            let dir = tempfile::tempdir().unwrap();
            let mut guides = Vec::new();
            for (topic, section) in [
                ("write", Some("\n## Documentation contract\n")),
                ("review", Some("\n## Scope\n")),
                ("report", Some("\n1. Pick the category: ")),
                ("configure", None),
            ] {
                let (code, stdout) = prime(dir.path(), &[topic]);
                assert_eq!(code, Some(0), "{topic}");
                let title = format!("# Prime: {topic}\n");
                assert!(stdout.starts_with(title.as_bytes()), "{topic}");
                if let Some(section) = section {
                    let text = String::from_utf8(stdout.clone()).unwrap();
                    assert!(text.contains(section), "{topic} has no {section:?}: {text}");
                }
                guides.push(stdout);
            }
            let (code, migrate) = prime(dir.path(), &["migrate"]);
            assert_eq!(code, Some(0));
            assert!(migrate.starts_with(b"# "));
            guides.push(migrate);
            let printed = guides.len();
            guides.sort();
            guides.dedup();
            assert_eq!(guides.len(), printed, "each topic prints its own guide");
            assert_eq!(prime(dir.path(), &["no-such-topic"]).0, Some(2));
        }

        /// The `[guidance]` table of the `--config` file sets the level that `--level` would,
        /// `--level` overrides it, and `write = "off"` turns the write topic off.
        /// PR-justified: six `prime` runs, one per config and level setting. The row compares the
        /// `--config` table with the `--level` flags, so each setting needs its run.
        /// Compat: opt:prime:--config
        #[test]
        fn config_names_the_file_whose_guidance_table_applies() {
            let dir = tempfile::tempdir().unwrap();
            let write = |name: &str, table: &str| {
                let text = format!("schema_version = 3\n\n[guidance]\n{table}\n");
                fs::write(dir.path().join(name), text).unwrap();
            };
            write("brief.toml", "level = \"brief\"");
            write("off.toml", "write = \"off\"");
            let (_, default) = prime(dir.path(), &["write"]);
            let (code, brief) = prime(dir.path(), &["write", "--config", "brief.toml"]);
            assert_eq!(code, Some(0));
            assert_ne!(brief, default);
            assert_eq!(brief, prime(dir.path(), &["write", "--level", "minimal"]).1);
            let (_, full) = prime(dir.path(), &["write", "--level", "full"]);
            let overridden = prime(
                dir.path(),
                &["write", "--config", "brief.toml", "--level", "full"],
            );
            assert_eq!(overridden.1, full);
            let (code, off) = prime(dir.path(), &["write", "--config", "off.toml"]);
            assert_eq!(code, Some(0));
            assert!(!off.starts_with(b"# Prime: write"), "the topic is off");
        }

        /// Compat: cmd:prime
        #[test]
        fn prime_prints_the_base_guide_and_topics() {
            let dir = tempfile::tempdir().unwrap();
            slopvac(dir.path())
                .arg("prime")
                .assert()
                .code(0)
                .stdout(predicate::str::starts_with("# Slopvac agent guidance"));
            slopvac(dir.path())
                .args(["prime", "write"])
                .assert()
                .code(0)
                .stdout(predicate::str::starts_with("# Prime: write"));
        }
    }
}

/// A reviewer agent with no model of its own leaves the harness to pick one. `setup` says so
/// with the `setup-reviewer-model-unset` notice, on a write, on `--check` and with
/// `--reviewer-model inherit`. A named model raises none (the next test). The notice never changes the exit status: a fresh `--check` finds
/// the setup missing and exits 1, with the notice printed.
#[rstest::rstest]
#[case::write(&["setup", "claude", "--agent"], 0, true)]
#[case::check_on_a_fresh_directory(&["setup", "claude", "--agent", "--check"], 1, true)]
#[case::inherit(&["setup", "opencode", "--agent", "--reviewer-model", "inherit"], 0, true)]
fn setup_agent_reviewer_model_notice(
    #[case] args: &[&str],
    #[case] code: i32,
    #[case] notice: bool,
) {
    let dir = tempfile::tempdir().unwrap();
    let out = slopvac(dir.path()).args(args).output().unwrap();
    let text = String::from_utf8_lossy(&out.stdout);
    assert_eq!(out.status.code(), Some(code), "{args:?}: {text}");
    assert_eq!(
        text.contains("notice[setup-reviewer-model-unset]: "),
        notice,
        "{args:?}: {text}"
    );
}

/// `setup` prints each notice on standard output as the report's text format shows it,
/// `notice[<code>]: <message>`, and exits 0.
#[test]
fn setup_agent_prints_the_exact_reviewer_model_notice_line() {
    let dir = tempfile::tempdir().unwrap();
    let out = slopvac(dir.path())
        .args(["setup", "claude", "--agent"])
        .output()
        .unwrap();
    let text = String::from_utf8_lossy(&out.stdout);
    assert_eq!(out.status.code(), Some(0), "{text}");
    let notices: Vec<&str> = text.lines().filter(|l| l.starts_with("notice[")).collect();
    assert_eq!(
        notices,
        [
            "notice[setup-reviewer-model-unset]: no reviewer model is set, so the harness picks it: Claude Code uses CLAUDE_CODE_SUBAGENT_MODEL when it is set and the main conversation's model otherwise. That can be the author's model. Pass --reviewer-model with a model from a different family than the author's."
        ],
        "{text}"
    );
}

#[test]
fn setup_agent_with_a_reviewer_model_prints_no_notice() {
    let dir = tempfile::tempdir().unwrap();
    let out = slopvac(dir.path())
        .args(["setup", "claude", "--agent", "--reviewer-model", "opus"])
        .output()
        .unwrap();
    let text = String::from_utf8_lossy(&out.stdout);
    assert_eq!(out.status.code(), Some(0), "{text}");
    assert!(!text.contains("notice["), "{text}");
}

/// An `OpenCode` model with an empty `#variant` is not of the form `provider/model[#variant]`:
/// `setup` exits 2 with `setup-reviewer-model-format` and writes no file.
#[test]
fn setup_opencode_refuses_a_model_with_an_empty_variant() {
    let dir = tempfile::tempdir().unwrap();
    let out = slopvac(dir.path())
        .args([
            "setup",
            "opencode",
            "--agent",
            "--reviewer-model",
            "anthropic/model#",
        ])
        .output()
        .unwrap();
    let stderr = String::from_utf8_lossy(&out.stderr);
    assert_eq!(out.status.code(), Some(2), "{stderr}");
    assert!(
        stderr.starts_with("error[setup-reviewer-model-format]: "),
        "{stderr}"
    );
    assert!(!dir.path().join(".opencode").exists());
}
