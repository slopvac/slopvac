//! `slopvac migrate` ends the config lookup of each document at `$HOME`, as `slopvac lint`
//! does, in the planner and in both sides of the comparison (config.md, section 2): a config
//! above the home directory neither excludes nor covers a document below it, and the home
//! directory's own config does.
#![cfg(unix)]

use std::error::Error;
use std::fs;
use std::path::{Path, PathBuf};

use rstest::rstest;
use slopvac_cli::MigrateConfigure;
use slopvac_cli::rule_catalog;
use slopvac_migrate::{EngineLinter, Limits, Linter, Options, Phase, RenameTable, plan_in_home};
use snapbox::cmd::{Command, cargo_bin};

type Result<T = ()> = std::result::Result<T, Box<dyn Error>>;

const DOC: &str = "# Title\n\nIt is robust.\n";
const SLOP: &str = "core:prose-inflation.slop-lexicon";
/// Set in the child process of the end-to-end case, which has `HOME` set.
const CHILD: &str = "SLOPVAC_TEST_MIGRATE_CEILING_ROOT";
const EXCLUDE_HOME: &str = "schema_version = 3\nexclude = [\"home/**\"]\n";
const EXCLUDE_PROJECT: &str = "schema_version = 3\nexclude = [\"project/**\"]\n";

/// The tree `<t>/home/project/doc.md`, with one `SLOP` finding and no config of its own, and
/// the canonical home directory `<t>/home`.
fn tree(t: &Path) -> Result<PathBuf> {
    let home = t.join("home");
    fs::create_dir_all(home.join("project"))?;
    fs::write(home.join("project/doc.md"), DOC)?;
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
    let read = planned
        .documents
        .iter()
        .any(|d| d.file_name().is_some_and(|n| n == "doc.md"));
    let linter = linter()?.with_home(home);
    Ok((
        read,
        slop(&linter, root, Phase::Before)?,
        slop(&linter, root, Phase::After)?,
    ))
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

/// The planner and both comparison sides, for the project `root`, under the process `HOME`.
#[expect(
    clippy::print_stdout,
    reason = "the parent test reads this line to prove the child ran the case"
)]
fn child(root: &Path) -> Result {
    println!("ceiling child ran");
    let (read, before, after) = observe(root, slopvac_config::discover::home_ceiling())?;
    assert_eq!((read, before, after), (true, 1, 1), "plan, before, after");
    Ok(())
}

/// The same case end to end: `lint` and the migrate code run as real processes whose `HOME`
/// is the project's home directory.
/// Nightly: about 2 s, and left out of the pull-request profile in `.config/nextest.toml`.
/// The fast case above covers both migrate paths on pull requests; this one proves that the
/// ceiling comes from the process `HOME`, which no test may set in its own process.
#[test]
fn an_excluding_config_above_home_does_not_hide_a_document_from_migrate_end_to_end() -> Result {
    let name = "an_excluding_config_above_home_does_not_hide_a_document_from_migrate_end_to_end";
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
        .output()?;
    let out = String::from_utf8_lossy(&child.stdout);
    let err = String::from_utf8_lossy(&child.stderr);
    assert!(child.status.success(), "{out}{err}");
    // A libtest run that matched no test also exits 0, so the child must say that it ran.
    assert!(out.contains("ceiling child ran"), "{out}{err}");
    Ok(())
}
