//! `slopvac migrate` stops its search for a config above the migration root at `$HOME`, as
//! `slopvac lint` does, in the planner and in the comparison (config.md, section 2). A config
//! above the home directory that excludes the document therefore changes neither.
#![cfg(unix)]
#![allow(clippy::expect_used, reason = "test code: a panic is a failed test")]
#![allow(clippy::unwrap_used, reason = "test code: a panic is a failed test")]

use std::fs;
use std::path::Path;

use slopvac_cli::MigrateConfigure;
use slopvac_cli::rule_catalog;
use slopvac_migrate::{EngineLinter, Linter, Options, Phase, RenameTable, plan};
use snapbox::cmd::{Command, cargo_bin};

const DOC: &str = "# Title\n\nIt is robust.\n";
const SLOP: &str = "core:prose-inflation.slop-lexicon";
/// Set in the child process, which has `HOME` set to the project's home directory.
const CHILD: &str = "SLOPVAC_TEST_MIGRATE_CEILING_ROOT";

/// The tree: `<t>/slopvac.toml` excludes everything below the home directory `<t>/home`, and
/// `<t>/home/project/doc.md` has no config of its own and one `SLOP` finding.
fn tree(t: &Path) {
    fs::write(
        t.join("slopvac.toml"),
        "schema_version = 3\nexclude = [\"home/**\"]\n",
    )
    .unwrap();
    fs::create_dir_all(t.join("home/project")).unwrap();
    fs::write(t.join("home/project/doc.md"), DOC).unwrap();
}

/// The comparison's own count of `SLOP`, with no overlay, so the planner's list of selected
/// documents plays no part.
fn slop(root: &Path, phase: Phase) -> usize {
    let linter = EngineLinter::new(
        vec![rule_catalog::core(rule_catalog::Purpose::Match).expect("core rules")],
        Box::new(MigrateConfigure::load().expect("configure")),
    );
    linter
        .lint(root, phase, &[])
        .expect("lint")
        .iter()
        .filter(|f| f.rule == SLOP)
        .map(|f| f.count)
        .sum()
}

/// The planner and both comparison sides, for the project `root` under the process `HOME`.
fn child(root: &Path) {
    let planned = plan(root, &RenameTable::bundled(), Options::default(), "").expect("plan");
    let mut failed = Vec::new();
    if !planned
        .documents
        .iter()
        .any(|d| d.file_name().is_some_and(|n| n == "doc.md"))
    {
        failed.push(format!("the plan skips doc.md: {:?}", planned.documents));
    }
    for (side, phase) in [("before", Phase::Before), ("after", Phase::After)] {
        let found = slop(root, phase);
        if found != 1 {
            failed.push(format!("the {side} side reports {found} findings, not 1"));
        }
    }
    assert!(failed.is_empty(), "{failed:?}");
}

/// A document below `$HOME` that no config covers keeps its findings under migrate, as it
/// does under lint, when a config above `$HOME` excludes it.
/// PR-justified: `HOME` is process state and no test may set it in its own process, so the
/// case runs lint and the test binary itself as two subprocesses.
#[test]
fn an_excluding_config_above_home_does_not_hide_a_document_from_migrate() {
    // The child run of this test: the process has `HOME` set, which no test may set itself.
    if let Ok(root) = std::env::var(CHILD) {
        return child(Path::new(&root));
    }
    let guard = tempfile::tempdir().unwrap();
    let t = guard.path().canonicalize().unwrap();
    tree(&t);
    let home = t.join("home");
    let lint = Command::new(cargo_bin!("slopvac"))
        .env("NO_COLOR", "1")
        .env("SLOPVAC_NO_UPDATE_CHECK", "1")
        .env("HOME", &home)
        .current_dir(&home)
        .args(["lint", "--format", "json", "project/doc.md"])
        .output()
        .unwrap();
    let report = String::from_utf8_lossy(&lint.stdout);
    assert!(report.contains(SLOP), "lint reports the finding: {report}");
    let child = std::process::Command::new(std::env::current_exe().unwrap())
        .args([
            "--exact",
            "an_excluding_config_above_home_does_not_hide_a_document_from_migrate",
            "--nocapture",
        ])
        .env("HOME", &home)
        .env(CHILD, home.join("project"))
        .output()
        .unwrap();
    assert!(
        child.status.success(),
        "{}{}",
        String::from_utf8_lossy(&child.stdout),
        String::from_utf8_lossy(&child.stderr)
    );
}
