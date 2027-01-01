//! `slopvac migrate` reads the configs that enclose a document's nearest config as
//! `slopvac lint` reads them (config.md, section 2, rule 8): an enclosing config that fails to
//! load adds no `exclude` and does not stop either command, and the enclosing walk ends where
//! lint's discovery ends, at a directory that holds a 2.x config source.
//!
//! Each case takes over 1 s (it runs the CLI and loads the rule catalog), so the module runs
//! nightly. `slopvac-migrate`'s `extends_bounds` tests cover the planner's side in pull requests.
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

/// A config whose unknown key holds 33 nested arrays: one level more than `migrate` parses
/// (`nesting::MAX_DEPTH`), and a key the loader refuses.
fn too_deep() -> String {
    format!("{V3}foo = {}{}\n", "[".repeat(33), "]".repeat(33))
}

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
    let (code, slop, _) = lint_in(doc, None, home)?;
    Ok((code, slop))
}

/// The exit code of a lint run, whether it reports `SLOP`, and the code and path of each
/// notice of its report.
type Linted = (Option<i32>, bool, Vec<(String, String)>);

/// [`lint`] run from `cwd`, or from the test's own directory, with its notices.
fn lint_in(doc: &Path, cwd: Option<&Path>, home: &Path) -> Result<Linted> {
    let mut cmd = slopvac(home);
    cmd.args(["lint", "--format", "json"]).arg(doc);
    if let Some(cwd) = cwd {
        cmd.current_dir(cwd);
    }
    let out = cmd.output_fenced()?;
    let report = serde_json::from_slice::<Value>(&out.stdout).unwrap_or(Value::Null);
    let slop = report["documents"][0]["findings"]
        .as_array()
        .is_some_and(|found| found.iter().any(|f| f["rule_id"] == SLOP));
    let notices = report["notices"].as_array().map_or_else(Vec::new, |all| {
        all.iter()
            .map(|n| {
                let field = |k: &str| n[k].as_str().unwrap_or_default().to_owned();
                (field("code"), field("path"))
            })
            .collect()
    });
    Ok((out.status.code(), slop, notices))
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

/// An enclosing config that fails to load, one byte over the cap, malformed or nested deeper
/// than `migrate` parses, is skipped by lint and by every migrate path when a valid nearer
/// config covers the document: the plan reads the document, both sides lint it, and
/// `slopvac migrate` completes.
#[rstest]
#[case::oversized(oversized())]
#[case::malformed(MALFORMED.to_owned())]
#[case::too_deep(too_deep())]
fn nightly_an_enclosing_config_that_fails_to_load_is_skipped_by_lint_and_migrate(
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

/// The comparison's failure on a config that fails to load: the per-file cap, or the loader's
/// refusal.
fn is_failure(
    failed: &std::result::Result<usize, slopvac_migrate::Error>,
    oversized: bool,
) -> bool {
    if oversized {
        matches!(failed, Err(slopvac_migrate::Error::ConfigTooLarge { .. }))
    } else {
        matches!(failed, Err(slopvac_migrate::Error::Lint(_)))
    }
}

/// The same file in the nearest slot still fails: lint exits 2 and the comparison stops. The
/// plan refuses the config that nests too deep, which it cannot parse, and leaves the others
/// to the comparison.
#[rstest]
#[case::oversized(oversized(), true, false)]
#[case::malformed(MALFORMED.to_owned(), false, false)]
#[case::too_deep(too_deep(), false, true)]
fn heavy_a_nearest_config_that_fails_to_load_still_fails_lint_and_migrate(
    #[case] nearest: String,
    #[case] too_large: bool,
    #[case] plan_refuses: bool,
) -> Result {
    let guard = tempfile::tempdir()?;
    let (repo, home) = repository(guard.path())?;
    write(&repo, "slopvac.toml", &nearest)?;
    write(&repo, "pkg/doc.md", DOC)?;
    let root = repo.join("pkg");
    assert_eq!(lint(&root.join("doc.md"), &home)?.0, Some(2));
    let planned = planned(&root, &home);
    if plan_refuses {
        assert!(
            matches!(&planned, Err(slopvac_migrate::Error::Dropped(d)) if d.len() == 1),
            "{planned:?}"
        );
    } else {
        assert_eq!(planned?, [PathBuf::from("doc.md")]);
    }
    for phase in [Phase::Before, Phase::After] {
        let failed = slop(&root, phase);
        assert!(is_failure(&failed, too_large), "{phase:?}: {failed:?}");
    }
    Ok(())
}

/// A migration root with no config of its own takes the run's root config from above it, even
/// when a child directory's config covers every document, and a root config that fails to load
/// stops the comparison, while the plan, which needs no root config, still selects the
/// document. `slopvac lint` resolves the config of each input (config.md, section 2.2), so the
/// same config stops only the inputs it governs: a document beside the config fails when lint
/// runs from the package directory, and the document under the child config lints from the
/// package directory and from outside the repository.
#[rstest]
#[case::oversized(oversized(), "config-too-large", true)]
#[case::malformed(MALFORMED.to_owned(), "config-parse", false)]
#[case::too_deep(too_deep(), "config-unknown-key", false)]
fn nightly_a_run_root_config_above_a_configless_root_that_fails_to_load_stops_migrate_and_its_inputs(
    #[case] above: String,
    #[case] code: &str,
    #[case] too_large: bool,
) -> Result {
    let guard = tempfile::tempdir()?;
    let (repo, home) = repository(guard.path())?;
    write(&repo, "slopvac.toml", &above)?;
    write(&repo, "pkg/sub/slopvac.toml", V3)?;
    write(&repo, "pkg/sub/doc.md", DOC)?;
    write(&repo, "top.md", DOC)?;
    let root = repo.join("pkg");
    let doc = root.join("sub/doc.md");
    // The config is above the working directory in its repository: it shows with `..`
    // (config.md, section 1.4.1).
    assert_eq!(
        lint_in(&repo.join("top.md"), Some(&root), &home)?,
        (
            Some(2),
            false,
            vec![(code.to_owned(), "../slopvac.toml".to_owned())]
        )
    );
    for cwd in [&root, guard.path()] {
        assert_eq!(
            lint_in(&doc, Some(cwd), &home)?,
            (Some(1), true, Vec::new())
        );
    }
    assert_eq!(planned(&root, &home)?, [PathBuf::from("sub/doc.md")]);
    for phase in [Phase::Before, Phase::After] {
        let failed = slop(&root, phase);
        assert!(is_failure(&failed, too_large), "{phase:?}: {failed:?}");
    }
    Ok(())
}

/// A 2.x config source between the nearer config and an enclosing one ends lint's enclosing
/// walk, so the farther `exclude` does not reach the document: lint reads it, the plan selects
/// it and both sides of the comparison lint it. With no such source the `exclude` reaches it,
/// and lint, the plan and the comparison all leave it out.
#[rstest]
#[case::dotfile(Some(("a/.slopvac.toml", "profile = \"strict\"\n")))]
#[case::pyproject(Some(("a/pyproject.toml", "[tool.slopvac]\nprofile = \"strict\"\n")))]
#[case::no_source(None)]
fn heavy_a_legacy_source_ends_the_enclosing_walk_of_migrate_as_it_ends_lints(
    #[case] legacy: Option<(&str, &str)>,
) -> Result {
    let guard = tempfile::tempdir()?;
    let (repo, home) = repository(guard.path())?;
    write(
        &repo,
        "slopvac.toml",
        "schema_version = 3\nexclude = [\"a/b/**\"]\n",
    )?;
    if let Some((rel, text)) = legacy {
        write(&repo, rel, text)?;
    }
    write(&repo, "a/b/slopvac.toml", V3)?;
    write(&repo, "a/b/doc.md", DOC)?;
    let root = repo.join("a/b");
    let read = legacy.is_some();
    assert_eq!(lint(&root.join("doc.md"), &home)?.1, read);
    let expected: &[PathBuf] = if read {
        &[PathBuf::from("doc.md")]
    } else {
        &[]
    };
    assert_eq!(planned(&root, &home)?, expected);
    assert_eq!(
        (slop(&root, Phase::Before)?, slop(&root, Phase::After)?),
        (usize::from(read), usize::from(read))
    );
    Ok(())
}

/// The `exclude` of a config above the migration root reaches a document that a nearer config
/// covers: lint leaves it out, and both sides of the real comparison leave it out too, while
/// they still lint the document that it does not exclude.
#[test]
fn nightly_an_exclude_above_the_root_keeps_a_document_out_of_the_comparison() -> Result {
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
