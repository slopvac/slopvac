//! `slopvac migrate` ends the config lookup of each document at `$HOME`, as `slopvac lint`
//! does, in the planner and in both sides of the comparison (config.md, section 2): a config
//! above the home directory neither excludes nor covers a document below it, and the home
//! directory's own config does.
#![cfg(unix)]

use slopvac_fs::fork_fence::FencedCommand as _;
use std::error::Error;
use std::fs;
use std::path::{Path, PathBuf};

use rstest::rstest;
use slopvac_cli::MigrateConfigure;
use slopvac_cli::rule_catalog;
use slopvac_migrate::{
    EngineLinter, Limits, Linter, Options, Phase, RenameTable, plan, plan_in_home,
};
use snapbox::cmd::{Command, cargo_bin};

type Result<T = ()> = std::result::Result<T, Box<dyn Error>>;

const DOC: &str = "# Title\n\nIt is robust.\n";
const SLOP: &str = "core:prose-inflation.slop-lexicon";
/// Set in the child process of the end-to-end case, which has `HOME` set.
const CHILD: &str = "SLOPVAC_TEST_MIGRATE_CEILING_ROOT";
const EXCLUDE_HOME: &str = "schema_version = 3\nexclude = [\"home/**\"]\n";
const EXCLUDE_PROJECT: &str = "schema_version = 3\nexclude = [\"project/**\"]\n";

/// The tree `<t>/home/project/doc.md`, with one `SLOP` finding and no config of its own, a
/// malformed `<t>/home/.slopvac/terms.toml`, and the canonical home directory `<t>/home`.
fn tree(t: &Path) -> Result<PathBuf> {
    let home = t.join("home");
    fs::create_dir_all(home.join("project"))?;
    fs::write(home.join("project/doc.md"), DOC)?;
    // No config covers the document in the first case, so no side may parse this file.
    fs::create_dir_all(home.join(".slopvac"))?;
    fs::write(
        home.join(".slopvac/terms.toml"),
        "this is [not valid toml\n",
    )?;
    Ok(fs::canonicalize(home)?)
}

fn linter() -> Result<EngineLinter> {
    let core = rule_catalog::core(rule_catalog::Purpose::Match)?;
    Ok(EngineLinter::new(
        vec![core],
        Box::new(MigrateConfigure::load()?),
    ))
}

/// The comparison's own count of `SLOP` on one side, with no overlay, so the planner's list of
/// selected documents plays no part.
fn slop(linter: &EngineLinter, root: &Path, phase: Phase) -> Result<usize> {
    let found = linter.lint(root, phase, &[])?;
    Ok(found
        .iter()
        .filter(|f| f.rule == SLOP)
        .map(|f| f.count)
        .sum())
}

/// Whether the plan of `root` reads `doc.md`.
fn reads_doc(planned: &slopvac_migrate::Plan) -> bool {
    planned
        .documents
        .iter()
        .any(|d| d.file_name().is_some_and(|n| n == "doc.md"))
}

/// The `SLOP` count on each side of the comparison of `root`.
fn sides(linter: &EngineLinter, root: &Path) -> Result<(usize, usize)> {
    Ok((
        slop(linter, root, Phase::Before)?,
        slop(linter, root, Phase::After)?,
    ))
}

/// What the planner and both comparison sides do with `doc.md` under `home`: whether the
/// plan reads it, and the `SLOP` count on each side.
fn observe(root: &Path, home: Option<PathBuf>) -> Result<(bool, usize, usize)> {
    let planned = plan_in_home(
        root,
        &RenameTable::bundled(),
        Options::default(),
        "",
        Limits::default(),
        home.as_deref(),
    )?;
    let (before, after) = sides(&linter()?.with_home(home), root)?;
    Ok((reads_doc(&planned), before, after))
}

/// A config above the home directory does not hide a document below it, in the plan and on
/// both sides of the comparison, as for lint. The home directory's own config does, and so
/// does the config above it when there is no home ceiling.
#[rstest]
#[case::above_home_is_ignored("slopvac.toml", EXCLUDE_HOME, true, (true, 1, 1))]
#[case::the_home_config_is_honoured("home/slopvac.toml", EXCLUDE_PROJECT, true, (false, 0, 0))]
#[case::no_ceiling_applies_the_config_above("slopvac.toml", EXCLUDE_HOME, false, (false, 0, 0))]
fn the_home_ceiling_ends_the_per_document_config_lookup_of_migrate(
    #[case] config: &str,
    #[case] text: &str,
    #[case] ceiling: bool,
    #[case] expected: (bool, usize, usize),
) -> Result {
    let guard = tempfile::tempdir()?;
    let t = fs::canonicalize(guard.path())?;
    let home = tree(&t)?;
    fs::write(t.join(config), text)?;
    let observed = observe(&t, ceiling.then_some(home))?;
    assert_eq!(observed, expected, "(plan reads doc.md, before, after)");
    Ok(())
}

/// The planner and both comparison sides, for the project `root`, through the default entry
/// points that `slopvac migrate` uses: `plan` and the linters as built, with no injected
/// `HOME`, which both take from the process.
#[expect(
    clippy::print_stdout,
    reason = "the parent test reads this line to prove the child ran the case"
)]
fn child(root: &Path) -> Result {
    println!("ceiling child ran");
    let planned = plan(root, &RenameTable::bundled(), Options::default(), "")?;
    assert!(reads_doc(&planned), "the plan reads doc.md");
    assert_eq!(sides(&linter()?, root)?, (1, 1), "before, after");
    let deferred = EngineLinter::deferred(
        Box::new(|| {
            rule_catalog::core(rule_catalog::Purpose::Match)
                .map(|set| vec![set])
                .map_err(|e| slopvac_migrate::Error::Lint(e.message))
        }),
        Box::new(MigrateConfigure::load()?),
    );
    assert_eq!(sides(&deferred, root)?, (1, 1), "deferred before, after");
    Ok(())
}

/// The same case end to end: `lint` and the migrate code run as real processes whose `HOME`
/// is the project's home directory.
/// Nightly: about 2 s, and left out of the pull-request profile in `.config/nextest.toml`.
/// The fast case above covers both migrate paths on pull requests; this one proves that the
/// ceiling comes from the process `HOME`, which no test may set in its own process.
#[test]
fn nightly_an_excluding_config_above_home_does_not_hide_a_document_from_migrate_end_to_end()
-> Result {
    let name = "migrate_home_ceiling::nightly_an_excluding_config_above_home_does_not_hide_a_document_from_migrate_end_to_end";
    // The child run of this test: the process has `HOME` set.
    if let Ok(root) = std::env::var(CHILD) {
        return child(Path::new(&root));
    }
    let guard = tempfile::tempdir()?;
    let t = fs::canonicalize(guard.path())?;
    let home = tree(&t)?;
    fs::write(t.join("slopvac.toml"), EXCLUDE_HOME)?;
    let lint = Command::new(cargo_bin!("slopvac"))
        .env("NO_COLOR", "1")
        .env("SLOPVAC_NO_UPDATE_CHECK", "1")
        .env("HOME", &home)
        .current_dir(&home)
        .args(["lint", "--format", "json", "project/doc.md"])
        .output()?;
    let report = String::from_utf8_lossy(&lint.stdout);
    assert!(report.contains(SLOP), "lint reports the finding: {report}");
    let child = std::process::Command::new(std::env::current_exe()?)
        .args(["--exact", name, "--nocapture"])
        .env("HOME", &home)
        .env(CHILD, home.join("project"))
        .output_fenced()?;
    let out = String::from_utf8_lossy(&child.stdout);
    let err = String::from_utf8_lossy(&child.stderr);
    assert!(child.status.success(), "{out}{err}");
    // A libtest run that matched no test also exits 0, so the child must say that it ran.
    assert!(out.contains("ceiling child ran"), "{out}{err}");
    Ok(())
}
