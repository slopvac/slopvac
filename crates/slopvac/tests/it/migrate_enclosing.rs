//! `slopvac migrate` reads the configs that enclose a document's nearest config as
//! `slopvac lint` reads them (config.md, section 2, rule 8): an enclosing config that fails to
//! load adds no `exclude` and does not stop either command, and the enclosing walk ends where
//! lint's discovery ends, at a directory that holds a 2.x config source.
#![cfg(unix)]

use std::error::Error;
use std::fs;
use std::path::{Path, PathBuf};

use rstest::rstest;
use serde_json::Value;
use slopvac_cli::MigrateConfigure;
use slopvac_cli::rule_catalog;
use slopvac_fs::fork_fence::FencedCommand as _;
use slopvac_migrate::{EngineLinter, Limits, Linter, Options, Phase, RenameTable, plan_in_home};
use snapbox::cmd::cargo_bin;

type Result<T = ()> = std::result::Result<T, Box<dyn Error>>;

const DOC: &str = "# Title\n\nIt is robust.\n";
const SLOP: &str = "core:prose-inflation.slop-lexicon";
const V3: &str = "schema_version = 3\n";
const MALFORMED: &str = "schema_version = 3\nexclude = [\n";

/// A config one byte over the per-file cap, valid TOML apart from its size.
fn oversized() -> String {
    let cap = usize::try_from(slopvac_config::MAX_CONFIG_BYTES).unwrap_or(usize::MAX);
    let mut text = String::from(V3);
    text.push_str(&"#".repeat(cap + 1 - text.len()));
    text
}

fn write(top: &Path, rel: &str, text: &str) -> Result {
    let path = top.join(rel);
    fs::create_dir_all(path.parent().ok_or("a parent")?)?;
    fs::write(path, text)?;
    Ok(())
}

/// A repository at `<t>/repo` and a home directory `<t>/home` outside it, both canonical.
fn repository(t: &Path) -> Result<(PathBuf, PathBuf)> {
    let repo = t.join("repo");
    fs::create_dir_all(repo.join(".git"))?;
    fs::create_dir_all(t.join("home"))?;
    Ok((fs::canonicalize(repo)?, fs::canonicalize(t.join("home"))?))
}

fn slopvac(home: &Path) -> std::process::Command {
    let mut cmd = std::process::Command::new(cargo_bin!("slopvac"));
    cmd.env("NO_COLOR", "1")
        .env("SLOPVAC_NO_UPDATE_CHECK", "1")
        .env("HOME", home)
        .env("SLOPVAC_CACHE_DIR", home.join(".cache"));
    cmd
}

/// `slopvac lint` on `doc`: its exit code and whether it reports `SLOP` for the document.
fn lint(doc: &Path, home: &Path) -> Result<(Option<i32>, bool)> {
    let out = slopvac(home)
        .args(["lint", "--format", "json"])
        .arg(doc)
        .output_fenced()?;
    let slop = serde_json::from_slice::<Value>(&out.stdout)
        .ok()
        .and_then(|report| {
            report["documents"][0]["findings"]
                .as_array()
                .map(|found| found.iter().any(|f| f["rule_id"] == SLOP))
        })
        .unwrap_or(false);
    Ok((out.status.code(), slop))
}

/// The `SLOP` count of the comparison of `root` on one side, with no overlay.
fn slop(root: &Path, phase: Phase) -> std::result::Result<usize, slopvac_migrate::Error> {
    let core = rule_catalog::core(rule_catalog::Purpose::Match)
        .map_err(|e| slopvac_migrate::Error::Lint(e.message))?;
    let configure =
        MigrateConfigure::load().map_err(|e| slopvac_migrate::Error::Lint(e.message))?;
    let linter = EngineLinter::new(vec![core], Box::new(configure)).with_home(None);
    let found = linter.lint(root, phase, &[])?;
    Ok(found
        .iter()
        .filter(|f| f.rule == SLOP)
        .map(|f| f.count)
        .sum())
}

/// The documents the planner selects under `root`.
fn planned(root: &Path, home: &Path) -> std::result::Result<Vec<PathBuf>, slopvac_migrate::Error> {
    plan_in_home(
        root,
        &RenameTable::bundled(),
        Options::default(),
        "",
        Limits::default(),
        Some(home),
    )
    .map(|p| p.documents)
}

/// An enclosing config that fails to load, one byte over the cap or malformed, is skipped by
/// lint and by every migrate path when a valid nearer config covers the document: the plan
/// reads the document, both sides lint it, and `slopvac migrate` completes.
#[rstest]
#[case::oversized(oversized())]
#[case::malformed(MALFORMED.to_owned())]
fn an_enclosing_config_that_fails_to_load_is_skipped_by_lint_and_migrate(
    #[case] enclosing: String,
) -> Result {
    let guard = tempfile::tempdir()?;
    let (repo, home) = repository(guard.path())?;
    write(&repo, "slopvac.toml", &enclosing)?;
    write(&repo, "pkg/slopvac.toml", V3)?;
    write(&repo, "pkg/doc.md", DOC)?;
    let root = repo.join("pkg");
    assert_eq!(lint(&root.join("doc.md"), &home)?, (Some(1), true));
    assert_eq!(planned(&root, &home)?, [PathBuf::from("doc.md")]);
    assert_eq!(
        (slop(&root, Phase::Before)?, slop(&root, Phase::After)?),
        (1, 1)
    );
    // The real command, on a 2.x nearer config it migrates.
    fs::remove_file(root.join("slopvac.toml"))?;
    write(&repo, "pkg/.slopvac.toml", "profile = \"strict\"\n")?;
    let out = slopvac(&home).arg("migrate").arg(&root).output_fenced()?;
    assert_eq!(
        out.status.code(),
        Some(0),
        "{}",
        String::from_utf8_lossy(&out.stderr)
    );
    Ok(())
}

/// The same file in the nearest slot still fails: lint exits 2 and the comparison stops.
#[rstest]
#[case::oversized(oversized())]
#[case::malformed(MALFORMED.to_owned())]
fn a_nearest_config_that_fails_to_load_still_fails_lint_and_migrate(
    #[case] nearest: String,
) -> Result {
    let guard = tempfile::tempdir()?;
    let (repo, home) = repository(guard.path())?;
    write(&repo, "slopvac.toml", &nearest)?;
    write(&repo, "pkg/doc.md", DOC)?;
    let root = repo.join("pkg");
    assert_eq!(lint(&root.join("doc.md"), &home)?.0, Some(2));
    for phase in [Phase::Before, Phase::After] {
        let failed = slop(&root, phase);
        assert!(
            matches!(
                failed,
                Err(slopvac_migrate::Error::Lint(_) | slopvac_migrate::Error::ConfigTooLarge { .. })
            ),
            "{phase:?}: {failed:?}"
        );
    }
    Ok(())
}

/// A 2.x config source between the nearer config and an enclosing one ends lint's enclosing
/// walk, so the farther `exclude` does not reach the document: lint reads it, the plan selects
/// it and both sides of the comparison lint it.
#[rstest]
#[case::dotfile("a/.slopvac.toml", "profile = \"strict\"\n")]
#[case::pyproject("a/pyproject.toml", "[tool.slopvac]\nprofile = \"strict\"\n")]
fn a_legacy_source_ends_the_enclosing_walk_of_migrate_as_it_ends_lints(
    #[case] legacy: &str,
    #[case] text: &str,
) -> Result {
    let guard = tempfile::tempdir()?;
    let (repo, home) = repository(guard.path())?;
    write(
        &repo,
        "slopvac.toml",
        "schema_version = 3\nexclude = [\"a/b/**\"]\n",
    )?;
    write(&repo, legacy, text)?;
    write(&repo, "a/b/slopvac.toml", V3)?;
    write(&repo, "a/b/doc.md", DOC)?;
    let root = repo.join("a/b");
    assert_eq!(lint(&root.join("doc.md"), &home)?, (Some(1), true));
    assert_eq!(planned(&root, &home)?, [PathBuf::from("doc.md")]);
    assert_eq!(
        (slop(&root, Phase::Before)?, slop(&root, Phase::After)?),
        (1, 1)
    );
    Ok(())
}

/// The `exclude` of a config above the migration root reaches a document that a nearer config
/// covers: lint leaves it out, and both sides of the real comparison leave it out too, while
/// they still lint the document that it does not exclude.
#[test]
fn an_exclude_above_the_root_keeps_a_document_out_of_the_comparison() -> Result {
    let guard = tempfile::tempdir()?;
    let (repo, home) = repository(guard.path())?;
    write(
        &repo,
        "slopvac.toml",
        "schema_version = 3\nexclude = [\"pkg/sub/**\"]\n",
    )?;
    write(&repo, "pkg/slopvac.toml", V3)?;
    write(&repo, "pkg/sub/a.md", DOC)?;
    write(&repo, "pkg/b.md", DOC)?;
    let root = repo.join("pkg");
    assert_eq!(lint(&root.join("b.md"), &home)?, (Some(1), true));
    assert_eq!(planned(&root, &home)?, [PathBuf::from("b.md")]);
    assert_eq!(
        (slop(&root, Phase::Before)?, slop(&root, Phase::After)?),
        (1, 1)
    );
    Ok(())
}
