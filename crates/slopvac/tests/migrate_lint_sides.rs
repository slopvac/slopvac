//! `slopvac migrate` lints both sides as `slopvac lint` does: with the terms and blocklists of
//! each config, without the documents its `exclude` list leaves out, and with the 2.x `normal`
//! profile on the before side wherever no config covered a document.

use std::error::Error;
use std::fs;
use std::path::Path;

use slopvac_cli::MigrateConfigure;
use slopvac_cli::rule_catalog;
use slopvac_migrate::{EngineLinter, Finding, Limits, Linter, Options, Phase, RenameTable, plan};

/// One `prose-craft.hyphens` finding: an -ly adverb with a hyphen.
const HYPHEN: &str = "We ship a newly-added flag.\n";
/// Two `ste-words.approved-word-substitution` findings under the 2.x `normal` profile, and
/// none under the 3.0 core defaults.
const SUBSTITUTION: &str = "We utilize the tool to utilize things.\n";
const WORD_OUTSIDE: &str = "core:ste-words.word-outside-controlled-vocabulary";
const SUBSTITUTION_RULE: &str = "core:ste-words.approved-word-substitution";
const HYPHENS: &str = "core:prose-craft.hyphens";

/// A 2.x blocklist that lists `utilize`.
const BLOCKLIST: &str = "[[entries]]\nword = \"utilize\"\npos = \"verb\"\nreason = \"Use use.\"\nreplacement = \"use\"\n";

fn write(root: &Path, name: &str, text: &str) -> std::io::Result<()> {
    let path = root.join(name);
    if let Some(dir) = path.parent() {
        fs::create_dir_all(dir)?;
    }
    fs::write(path, text)
}

fn count(findings: &[Finding], rule: &str) -> usize {
    findings
        .iter()
        .filter(|f| f.rule == rule)
        .map(|f| f.count)
        .sum()
}

/// The findings of `rule` before and after the migration of `root`.
fn sides(root: &Path, rule: &str) -> Result<(usize, usize), Box<dyn Error>> {
    let plan = plan(root, &RenameTable::bundled(), Options::default(), "")?;
    let linter = EngineLinter::new(
        vec![rule_catalog::core(rule_catalog::Purpose::Match)?],
        Box::new(MigrateConfigure::load()?),
    );
    let before = linter.lint(root, Phase::Before, &plan.before_overlay(root))?;
    let after = linter.lint(root, Phase::After, &plan.overlay(root))?;
    Ok((count(&before, rule), count(&after, rule)))
}

/// The blocklist of a config is loaded on both sides. Under the 2.x relaxed profile the
/// vocabulary rule is off before; the migrated config leaves it on, so its two findings show.
#[test]
fn a_word_blocklist_is_loaded_on_both_sides() -> Result<(), Box<dyn Error>> {
    let dir = tempfile::tempdir()?;
    let root = dir.path();
    write(
        root,
        "slopvac.toml",
        "profile = \"relaxed\"\n\n[vocabulary]\npath = \"words.toml\"\n",
    )?;
    write(root, "words.toml", BLOCKLIST)?;
    write(root, "doc.md", SUBSTITUTION)?;
    assert_eq!(sides(root, WORD_OUTSIDE)?, (0, 2));
    Ok(())
}

/// A document that no 2.x config covered ran under the `normal` profile, which reports the
/// substitution that the 3.0 core defaults leave out.
#[test]
fn a_document_under_no_config_reads_as_the_2x_normal_profile_before() -> Result<(), Box<dyn Error>>
{
    let dir = tempfile::tempdir()?;
    let root = dir.path();
    write(root, "sub/slopvac.toml", "profile = \"normal\"\n")?;
    write(root, "sub/doc.md", SUBSTITUTION)?;
    write(root, "top.md", SUBSTITUTION)?;
    assert_eq!(sides(root, SUBSTITUTION_RULE)?, (4, 0));
    Ok(())
}

/// A document that the `exclude` list leaves out is linted on neither side.
#[test]
fn an_excluded_document_is_linted_on_neither_side() -> Result<(), Box<dyn Error>> {
    let dir = tempfile::tempdir()?;
    let root = dir.path();
    write(
        root,
        "slopvac.toml",
        "profile = \"relaxed\"\nexclude = [\"drafts/**\"]\n",
    )?;
    write(root, "drafts/x.md", HYPHEN)?;
    write(root, "ok.md", HYPHEN)?;
    assert_eq!(sides(root, HYPHENS)?, (0, 1));
    Ok(())
}

/// The findings of each of `rules` before and after the migration of `root`.
fn count_both(root: &Path, rules: &[&str]) -> Result<Vec<(usize, usize)>, Box<dyn Error>> {
    let plan = plan(root, &RenameTable::bundled(), Options::default(), "")?;
    let linter = EngineLinter::new(
        vec![rule_catalog::core(rule_catalog::Purpose::Match)?],
        Box::new(MigrateConfigure::load()?),
    );
    let before = linter.lint(root, Phase::Before, &plan.before_overlay(root))?;
    let after = linter.lint(root, Phase::After, &plan.overlay(root))?;
    Ok(rules
        .iter()
        .map(|rule| (count(&before, rule), count(&after, rule)))
        .collect())
}

/// A 3.0 terms file that spells `Zorbfrob` one way, so `zorbfrob` is a casing finding.
const TERMS: &str = "schema_version = 3\nterms = [{ term = \"Zorbfrob\" }]\n";
const CASING: &str = "core:terms.casing";

/// Both inputs reach each side's engine and report findings there: the blocklist, which the
/// before side reads from the 3.0 form that the overlay gives the 2.x file, and a `terms.files`
/// entry of a 3.0 config that the migration leaves as it is.
#[test]
fn a_terms_file_and_a_rewritten_blocklist_report_findings_on_both_sides()
-> Result<(), Box<dyn Error>> {
    let dir = tempfile::tempdir()?;
    let root = dir.path();
    write(
        root,
        "slopvac.toml",
        "profile = \"normal\"\n\n[vocabulary]\npath = \"words.toml\"\n",
    )?;
    write(root, "words.toml", BLOCKLIST)?;
    write(root, "doc.md", SUBSTITUTION)?;
    write(
        root,
        "sub/slopvac.toml",
        "schema_version = 3\n\n[terms]\nfiles = [\"terms.toml\"]\n",
    )?;
    write(root, "sub/terms.toml", TERMS)?;
    write(root, "sub/doc.md", "We ship zorbfrob now.\n")?;
    let found = count_both(root, &[WORD_OUTSIDE, CASING])?;
    assert_eq!(found, vec![(2, 2), (1, 1)]);
    Ok(())
}

/// A document that its config excludes is not read, so one that is not UTF-8 does not stop
/// the comparison.
#[test]
fn an_excluded_document_that_cannot_be_read_does_not_stop_the_comparison()
-> Result<(), Box<dyn Error>> {
    let dir = tempfile::tempdir()?;
    let root = dir.path();
    write(
        root,
        "slopvac.toml",
        "profile = \"relaxed\"\nexclude = [\"drafts/**\"]\n",
    )?;
    fs::create_dir_all(root.join("drafts"))?;
    fs::write(root.join("drafts/x.md"), [0xff_u8, 0xfe, b'\n'])?;
    write(root, "ok.md", HYPHEN)?;
    assert_eq!(sides(root, HYPHENS)?, (0, 1));
    Ok(())
}

/// A document under a config above the migration root reads that config on both sides. The
/// 2.x `normal` fallback is for a document that no config covers.
#[test]
fn a_document_under_a_parent_config_keeps_it_on_both_sides() -> Result<(), Box<dyn Error>> {
    let dir = tempfile::tempdir()?;
    let parent = dir.path();
    write(
        parent,
        "slopvac.toml",
        "schema_version = 3\nprofile = \"relaxed\"\n",
    )?;
    let root = parent.join("proj");
    write(&root, "sub/slopvac.toml", "profile = \"normal\"\n")?;
    write(&root, "sub/doc.md", SUBSTITUTION)?;
    write(&root, "top.md", SUBSTITUTION)?;
    assert_eq!(sides(&root, SUBSTITUTION_RULE)?, (2, 0));
    Ok(())
}

/// A terms file over the run's byte limit stops the lint instead of being read without one.
#[test]
fn a_terms_file_counts_against_the_byte_limit() -> Result<(), Box<dyn Error>> {
    let dir = tempfile::tempdir()?;
    let root = dir.path();
    write(
        root,
        "slopvac.toml",
        "schema_version = 3\n\n[terms]\nfiles = [\"terms.toml\"]\n",
    )?;
    write(
        root,
        "terms.toml",
        &format!("{TERMS}# {}\n", "x".repeat(3000)),
    )?;
    write(root, "doc.md", HYPHEN)?;
    let linter = EngineLinter::new(
        vec![rule_catalog::core(rule_catalog::Purpose::Match)?],
        Box::new(MigrateConfigure::load()?),
    )
    .with_limits(Limits::new(100, 2500));
    let err = linter
        .lint(root, Phase::After, &[])
        .expect_err("the terms file passes the limit");
    assert!(err.to_string().contains("bytes"), "{err}");
    Ok(())
}

/// Engines that share a terms file read it once: two settings groups over one file fit a
/// limit that two reads would pass.
#[test]
fn a_terms_file_that_two_engines_share_is_charged_once() -> Result<(), Box<dyn Error>> {
    let dir = tempfile::tempdir()?;
    let root = dir.path();
    write(
        root,
        "terms.toml",
        &format!("{TERMS}# {}\n", "x".repeat(3000)),
    )?;
    for (name, profile) in [("a", "relaxed"), ("b", "normal")] {
        write(
            root,
            &format!("{name}/slopvac.toml"),
            &format!(
                "schema_version = 3\nprofile = \"{profile}\"\n\n[terms]\nfiles = [\"../terms.toml\"]\n"
            ),
        )?;
        write(root, &format!("{name}/doc.md"), HYPHEN)?;
    }
    let linter = EngineLinter::new(
        vec![rule_catalog::core(rule_catalog::Purpose::Match)?],
        Box::new(MigrateConfigure::load()?),
    )
    .with_limits(Limits::new(100, 5000));
    linter.lint(root, Phase::After, &[])?;
    Ok(())
}
