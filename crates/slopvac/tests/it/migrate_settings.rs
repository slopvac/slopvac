//! `slopvac migrate` lints each side under its own config: the before side under what the
//! 2.x config meant, the after side under the migrated `slopvac.toml`.

use std::error::Error;
use std::fs;
use std::path::Path;

use rstest::rstest;
use slopvac_cli::MigrateConfigure;
use slopvac_cli::rule_catalog;
use slopvac_migrate::{EngineLinter, Finding, Linter, Options, Phase, RenameTable, plan};
use snapbox::cmd::{Command, cargo_bin};

use crate::isolated_home;
use isolated_home::TestHome;

/// One `prose-craft.hyphens` finding: an -ly adverb with a hyphen.
const HYPHEN: &str = "We ship a newly-added flag.\n";
/// One `prose-craft.command-prompt` finding: a shell prompt in a fence.
const PROMPT: &str = "Install it.\n\n```sh\n$ npm install\n```\n";
const HYPHENS: &str = "core:prose-craft.hyphens";
const COMMAND_PROMPT: &str = "core:prose-craft.command-prompt";
/// One `docs-discipline.history-internal-reference` finding under the `reference` genre.
/// The `change-comms` genre turns the rule off.
const HISTORY: &str = "# Title\n\nThe retry loop landed in commit 3f9a2c1 after the outage.\n";
const HISTORY_RULE: &str = "core:docs-discipline.history-internal-reference";

/// A project with the 2.x `config` as `slopvac.toml` and `doc` as `doc.md`.
fn project(config: &str, doc: &str) -> std::io::Result<tempfile::TempDir> {
    let dir = tempfile::tempdir()?;
    fs::write(dir.path().join("slopvac.toml"), config)?;
    fs::write(dir.path().join("doc.md"), doc)?;
    Ok(dir)
}

fn count(findings: &[Finding], rule: &str) -> usize {
    findings
        .iter()
        .filter(|f| f.rule == rule)
        .map(|f| f.count)
        .sum()
}

/// The findings of `rule` before and after the migration of `root`.
fn sides(
    root: &Path,
    preserve_behavior: bool,
    rule: &str,
) -> Result<(usize, usize), Box<dyn Error>> {
    let options = Options { preserve_behavior };
    let plan = plan(root, &RenameTable::bundled(), options, "")?;
    let linter = EngineLinter::new(
        vec![rule_catalog::core(rule_catalog::Purpose::Match)?],
        Box::new(MigrateConfigure::load()?),
    );
    let before = linter.lint(root, Phase::Before, &plan.before_overlay(root))?;
    let after = linter.lint(root, Phase::After, &plan.overlay(root))?;
    Ok((count(&before, rule), count(&after, rule)))
}

#[rstest]
// A `[rules]` level holds on both sides, with or without the 2.x gates.
#[case::rule_off("schema_version = 2\n\n[rules]\n\"prose-craft.hyphens\" = \"off\"\n", false, (0, 0))]
#[case::rule_off_preserved(
    "schema_version = 2\n\n[rules]\n\"prose-craft.hyphens\" = \"off\"\n",
    true,
    (0, 0)
)]
#[case::rule_on("schema_version = 2\n\n[rules]\n\"prose-craft.hyphens\" = \"warning\"\n", false, (1, 1))]
// The 2.x relaxed profile turns `prose-craft` off. Before, that applies. After, the plain
// migration keeps only the profile name, so the rule reports at its definition level; with
// `--preserve-behavior` the migrated `core:legacy-relaxed` style turns it off again.
#[case::profile("schema_version = 2\nprofile = \"relaxed\"\n", false, (0, 1))]
#[case::profile_preserved("schema_version = 2\nprofile = \"relaxed\"\n", true, (0, 0))]
fn each_side_lints_under_its_own_config(
    #[case] config: &str,
    #[case] preserve_behavior: bool,
    #[case] expected: (usize, usize),
) -> Result<(), Box<dyn Error>> {
    let dir = project(config, HYPHEN)?;
    assert_eq!(sides(dir.path(), preserve_behavior, HYPHENS)?, expected);
    Ok(())
}

fn slopvac(home: &TestHome) -> Command {
    let mut cmd = Command::new(cargo_bin!("slopvac"));
    for var in [
        "SLOPVAC_OFFLINE",
        "SLOPVAC_LOG",
        "FORCE_COLOR",
        "CLICOLOR_FORCE",
    ] {
        cmd = cmd.env_remove(var);
    }
    home.snapbox(cmd.env("NO_COLOR", "1"))
}

#[rstest]
// The 2.x normal profile turns `prose-craft.command-prompt` off. Without
// `--preserve-behavior` the migration drops that gate, and the report says so.
#[case::dropped(&[], true)]
#[case::kept(&["--preserve-behavior"], false)]
fn the_report_shows_a_gate_the_migration_drops(
    #[case] flags: &[&str],
    #[case] shown: bool,
) -> std::io::Result<()> {
    let dir = project("schema_version = 2\nprofile = \"normal\"\n", PROMPT)?;
    let home = TestHome::new().expect("create the private home");
    let assert = slopvac(&home)
        .arg("migrate")
        .arg(dir.path())
        .args(flags)
        .assert()
        .code(0);
    let stdout = String::from_utf8_lossy(&assert.get_output().stdout).into_owned();
    assert_eq!(
        stdout.contains(&format!("  {COMMAND_PROMPT}: 0 -> 1\n")),
        shown,
        "{stdout}"
    );
    assert_eq!(stdout.contains(COMMAND_PROMPT), shown, "{stdout}");
    Ok(())
}

/// A relaxed 2.x config with an override glob that `--preserve-behavior` cannot place, so its
/// 2.x settings cannot be reproduced for the before side. The block starts on line 4.
const UNREPRODUCIBLE: &str = "schema_version = 2\nprofile = \"relaxed\"\n\n[[overrides]]\n\
                              files = [\"docs/*.md\"]\n\n[overrides.thresholds]\nmax_errors = 0\n";

/// A relaxed 2.x config whose override switches profile and sets a category level, which
/// `--preserve-behavior` refuses, so its 2.x settings cannot be reproduced for the before side
/// either. The block starts on line 4.
const CATEGORY_UNDER_SWITCH: &str = "schema_version = 2\nprofile = \"relaxed\"\n\n\
                                     [[overrides]]\nfiles = [\"docs/**\"]\nprofile = \"normal\"\n\
                                     categories = { ai-tells-agentic = \"warning\" }\n";

/// A relaxed 2.x config with a top-level category level and an override that switches
/// profile, which `--preserve-behavior` refuses. The top-level `categories` table starts on
/// line 4.
const TOP_LEVEL_UNDER_SWITCH: &str = "schema_version = 2\nprofile = \"relaxed\"\n\n\
                                      [categories]\nai-tells-formatting = \"warning\"\n\n\
                                      [[overrides]]\nfiles = [\"docs/**\"]\nprofile = \"normal\"\n";

/// The same with only a `weight` in the top-level category, which 2.x also credits as
/// authored.
const TOP_LEVEL_WEIGHT_UNDER_SWITCH: &str = "schema_version = 2\nprofile = \"relaxed\"\n\n\
                                             [categories]\nai-tells-formatting = { weight = 2.0 }\n\n\
                                             [[overrides]]\nfiles = [\"docs/**\"]\nprofile = \"normal\"\n";

/// The same with only a budget in the top-level category.
const TOP_LEVEL_BUDGET_UNDER_SWITCH: &str = "schema_version = 2\nprofile = \"relaxed\"\n\n\
                                             [categories]\nai-tells-formatting = { max_per_100_words = 2.0 }\n\n\
                                             [[overrides]]\nfiles = [\"docs/**\"]\nprofile = \"normal\"\n";

#[rstest]
#[case::glob_outside_the_grammar(
    UNREPRODUCIBLE,
    "could not be reproduced: unsupported pattern \"docs/*.md\""
)]
#[case::category_under_a_switch(
    CATEGORY_UNDER_SWITCH,
    "could not be reproduced: `overrides[0].categories` on line 4 sets a category that applies above the profile switch in `overrides[0]`"
)]
#[case::top_level_level_under_a_switch(
    TOP_LEVEL_UNDER_SWITCH,
    "could not be reproduced: `categories` on line 4 sets a category that applies above the profile switch in `overrides[0]`"
)]
#[case::top_level_weight_under_a_switch(
    TOP_LEVEL_WEIGHT_UNDER_SWITCH,
    "could not be reproduced: `categories` on line 4 sets a category that applies above the profile switch in `overrides[0]`"
)]
#[case::top_level_budget_under_a_switch(
    TOP_LEVEL_BUDGET_UNDER_SWITCH,
    "could not be reproduced: `categories` on line 4 sets a category that applies above the profile switch in `overrides[0]`"
)]
fn a_config_whose_2x_settings_cannot_be_reproduced_makes_the_comparison_incomplete(
    #[case] config: &str,
    #[case] reason: &str,
) -> std::io::Result<()> {
    let dir = project(config, HYPHEN)?;
    let home = TestHome::new().expect("create the private home");
    let assert = slopvac(&home)
        .arg("migrate")
        .arg(dir.path())
        .assert()
        .code(0);
    let stdout = String::from_utf8_lossy(&assert.get_output().stdout).into_owned();
    let notice = stdout
        .lines()
        .find(|l| l.contains("before side for this config is approximate"));
    assert!(
        notice.is_some_and(|l| l.starts_with("warning: slopvac.toml:4: ") && l.contains(reason)),
        "{stdout}"
    );
    assert!(!stdout.contains("same count per rule"), "{stdout}");
    assert!(
        stdout.contains("Findings: the comparison is incomplete for slopvac.toml"),
        "{stdout}"
    );
    Ok(())
}

#[test]
fn heavy_a_nested_config_assigns_genres_by_paths_relative_to_its_own_directory()
-> Result<(), Box<dyn Error>> {
    // The 2.x root config gives the migration something to plan. `sub` already holds a 3.0
    // config, which both sides read from disk.
    let dir = project("schema_version = 2\nprofile = \"normal\"\n", "Plain.\n")?;
    fs::create_dir_all(dir.path().join("sub/log"))?;
    fs::create_dir_all(dir.path().join("sub/notes"))?;
    fs::write(
        dir.path().join("sub/slopvac.toml"),
        "schema_version = 3\n\n[[genres]]\nfiles = [\"log/**\"]\ngenre = \"change-comms\"\n",
    )?;
    fs::write(dir.path().join("sub/log/a.md"), HISTORY)?;
    fs::write(dir.path().join("sub/notes/b.md"), HISTORY)?;
    // `sub/log/a.md` is `change-comms`, so only `sub/notes/b.md` reports, on each side.
    assert_eq!(sides(dir.path(), false, HISTORY_RULE)?, (1, 1));
    Ok(())
}

/// The history rule findings that `slopvac lint` itself reports for `path`.
fn linted_history_count(home: &TestHome, path: &Path) -> Result<usize, Box<dyn Error>> {
    // The run starts beside the document, so it discovers the config of the test project and
    // not the repository's own `slopvac.toml`, whose plugin the private home does not trust.
    let assert = slopvac(home)
        .current_dir(path.parent().ok_or("the document has no directory")?)
        .arg("lint")
        .args(["--format", "json"])
        .arg(path)
        .assert();
    let report: serde_json::Value = serde_json::from_slice(&assert.get_output().stdout)?;
    let findings = report["documents"][0]["findings"]
        .as_array()
        .ok_or("the report has no findings array")?;
    Ok(findings
        .iter()
        .filter(|f| f["rule_id"] == HISTORY_RULE)
        .count())
}

/// A document reaches the settings of the after side as it reaches a lint run
/// (`docs/contract/config.md`, section 1.1): the genre of its `slopvac:` block, or the one that
/// its content gives, picks the profile. The genre `change-comms` turns the history rule off,
/// so the comparison counts what `slopvac lint` reports.
///
/// The detected case is MDX: an indented `# Release notes` is a heading in MDX, which has no
/// indented code, and code in Markdown. It scores the `change-comms` heading signal (3, the
/// minimum) only when the document is read as MDX.
#[rstest]
#[case::explicit_genre(
    "doc.md",
    "---\nslopvac:\n  v: 3\n  genre: change-comms\n---\n# Title\n\n\
     The retry loop landed in commit 3f9a2c1 after the outage.\n",
    0
)]
#[case::detected_in_mdx(
    "doc.mdx",
    "    # Release notes\n\nThe retry loop landed in commit 3f9a2c1 after the outage.\n",
    0
)]
#[case::detected_in_upper_case_mdx(
    "doc.MDX",
    "    # Release notes\n\nThe retry loop landed in commit 3f9a2c1 after the outage.\n",
    0
)]
#[case::no_block("doc.md", HISTORY, 1)]
fn nightly_the_after_side_lints_a_document_as_slopvac_lint_does(
    #[case] name: &str,
    #[case] doc: &str,
    #[case] expected: usize,
) -> Result<(), Box<dyn Error>> {
    // The 2.x root config gives the migration something to plan. `sub` holds a 3.0 config.
    let dir = project("schema_version = 2\nprofile = \"normal\"\n", "Plain.\n")?;
    fs::create_dir_all(dir.path().join("sub"))?;
    fs::write(dir.path().join("sub/slopvac.toml"), "schema_version = 3\n")?;
    let path = dir.path().join("sub").join(name);
    fs::write(&path, doc)?;
    let (_, after) = sides(dir.path(), false, HISTORY_RULE)?;
    let home = TestHome::new().expect("create the private home");
    assert_eq!(after, linted_history_count(&home, &path)?);
    assert_eq!(after, expected);
    Ok(())
}

/// One `prose-craft.negative-requirement` finding. 2.x reports it at `warning` under the
/// normal profile. The `agent-instructions` genre, which `AGENTS.md` takes, turns it off.
const NEGATIVE_REQUIREMENT: &str = "You cannot deploy without a token.\n";
const NEGATIVE_REQUIREMENT_RULE: &str = "core:prose-craft.negative-requirement";

/// 2.x had no genres, so `--preserve-behavior` keeps a 2.x level that a genre file changes
/// (config.md, section 1.1). Without the flag, the migrated config lists no legacy style and the
/// genre's level applies.
#[rstest]
#[case::preserved(true, (1, 1))]
#[case::plain(false, (1, 0))]
fn a_legacy_style_keeps_the_2x_level_against_a_genre_rule(
    #[case] preserve_behavior: bool,
    #[case] expected: (usize, usize),
) -> Result<(), Box<dyn Error>> {
    let dir = tempfile::tempdir()?;
    fs::write(
        dir.path().join("slopvac.toml"),
        "schema_version = 2\nprofile = \"normal\"\n",
    )?;
    fs::write(dir.path().join("AGENTS.md"), NEGATIVE_REQUIREMENT)?;
    assert_eq!(
        sides(dir.path(), preserve_behavior, NEGATIVE_REQUIREMENT_RULE)?,
        expected
    );
    Ok(())
}

/// A front matter category that no plugin defines stops the comparison as it stops a lint.
#[test]
fn an_unknown_front_matter_category_stops_the_comparison_as_it_stops_a_lint()
-> Result<(), Box<dyn Error>> {
    let dir = project(
        "schema_version = 3\n\n[frontmatter]\nallow = [\"categories\"]\n",
        &format!(
            "---\nslopvac:\n  v: 3\n  categories:\n    no-such-category:\n      severity: error\n---\n{HYPHEN}"
        ),
    )?;
    let result = sides(dir.path(), false, HYPHENS);
    let text = result.err().map_or_default(|e| e.to_string());
    assert!(text.contains("config-unknown-category"), "{text}");
    Ok(())
}

/// A directive that `slopvac lint` reports as an error is an error of the comparison too: the
/// document was not checked as written. `network.offline` is no setting, so the directive is a
/// `config-unknown-key` at its key, which starts at column 15 of line 1.
#[test]
fn a_bad_directive_stops_the_comparison_as_it_stops_a_lint() -> Result<(), Box<dyn Error>> {
    let dir = project(
        "schema_version = 2\nprofile = \"normal\"\n",
        &format!("<!-- slopvac: network.offline=true -->\n{HYPHEN}"),
    )?;
    let result = sides(dir.path(), false, HYPHENS);
    assert!(result.is_err(), "the comparison went on: {result:?}");
    let text = result.err().map_or_default(|e| e.to_string());
    assert!(text.contains("config-unknown-key"), "{text}");
    assert!(text.contains("doc.md:1:15:"), "{text}");
    Ok(())
}

/// A config that the comparison refuses keeps the layout of its stderr diagnostics in the
/// migrate error, each pointer and help after a line break that migrate escapes once, and not
/// the `; ` joins of a report notice.
#[test]
fn a_refused_nested_config_stops_the_comparison_with_its_diagnostics_on_their_own_lines()
-> std::io::Result<()> {
    let dir = project("schema_version = 2\nprofile = \"normal\"\n", "Plain.\n")?;
    fs::create_dir(dir.path().join("sub"))?;
    fs::write(
        dir.path().join("sub/slopvac.toml"),
        "schema_version = 3\nprofile = \"nope\"\nlocale = \"nope\"\n",
    )?;
    fs::write(dir.path().join("sub/doc.md"), "Plain.\n")?;
    let home = TestHome::new().expect("create the private home");
    let mut cmd = slopvac(&home);
    for var in crate::stderr_mode::TERMINAL_STDERR {
        cmd = cmd.env_remove(var);
    }
    let assert = cmd
        .current_dir(dir.path())
        .args(["migrate", "."])
        .assert()
        .code(2);
    let stderr = String::from_utf8_lossy(&assert.get_output().stderr).into_owned();
    let break_ = "\\u{a}";
    assert_eq!(
        stderr,
        format!(
            "error[migrate-lint-failed]: lint: `nope` is not an accepted value{break_} \
             --> slopvac.toml:2:11{break_}help: use one of `strict`, `normal`, `relaxed`{break_}\
             error[config-invalid-value]: `nope` is not an accepted value{break_} \
             --> slopvac.toml:3:10{break_}help: use one of `en-US`, `en-GB`, `und`\n"
        ),
    );
    Ok(())
}

/// The restore record of a write lands under the test's own cache, so no test shares the
/// runner's `migrate-backups` directory.
#[test]
fn heavy_a_write_records_its_backup_under_the_private_cache() -> std::io::Result<()> {
    let dir = project("schema_version = 2\nprofile = \"normal\"\n", HYPHEN)?;
    let home = TestHome::new().expect("create the private home");
    slopvac(&home)
        .arg("migrate")
        .arg(dir.path())
        .arg("--write")
        .assert()
        .code(0);
    let records = fs::read_dir(home.path().join("cache").join("migrate-backups"))?.count();
    assert_eq!(records, 1);
    Ok(())
}
