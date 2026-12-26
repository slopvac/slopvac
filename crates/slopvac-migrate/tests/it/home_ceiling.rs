//! The planner ends the config lookup of each document at the home directory, as `slopvac
//! lint` does (`docs/contract/config.md`, section 2). The comparison's half is in
//! `lint_tests.rs`, and the end-to-end cases are in the `slopvac` crate.

use std::error::Error;
use std::fs;
use std::path::Path;

use rstest::rstest;
use slopvac_migrate::{Limits, Options, RenameTable, plan_in_home};

type Result<T = ()> = std::result::Result<T, Box<dyn Error>>;

/// Whether the plan of `root` reads `home/project/doc.md`, with `ceiling` as the home.
fn reads_doc(root: &Path, ceiling: Option<&Path>) -> Result<bool> {
    let plan = plan_in_home(
        root,
        &RenameTable::bundled(),
        Options::default(),
        "",
        Limits::default(),
        ceiling,
    )?;
    Ok(plan.documents.iter().any(|d| d.ends_with("project/doc.md")))
}

/// A config above the home directory does not exclude a document below it. The home
/// directory's own config does, and so does the config above it when there is no ceiling.
#[rstest]
#[case::above_home_is_ignored("slopvac.toml", "home/**", true, true)]
#[case::the_home_config_is_honoured("home/slopvac.toml", "project/**", true, false)]
#[case::no_ceiling_applies_the_config_above("slopvac.toml", "home/**", false, false)]
fn the_plan_ends_the_config_lookup_at_home(
    #[case] config: &str,
    #[case] exclude: &str,
    #[case] ceiling: bool,
    #[case] read: bool,
) -> Result {
    let guard = tempfile::tempdir()?;
    let root = fs::canonicalize(guard.path())?;
    fs::create_dir_all(root.join("home/project"))?;
    fs::write(
        root.join("home/project/doc.md"),
        "# Title\n\nIt is robust.\n",
    )?;
    fs::write(
        root.join(config),
        format!("schema_version = 3\nexclude = [\"{exclude}\"]\n"),
    )?;
    let home = fs::canonicalize(root.join("home"))?;
    assert_eq!(reads_doc(&root, ceiling.then_some(home.as_path()))?, read);
    Ok(())
}
