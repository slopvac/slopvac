//! `slopvac migrate` lints both sides as `slopvac lint` does: with the terms and blocklists of
//! each config, without the documents its `exclude` list leaves out, and with the 2.x `normal`
//! profile on the before side wherever no config covered a document.

use std::error::Error;
use std::fs;
use std::path::Path;

use slopvac_cli::MigrateConfigure;
use slopvac_cli::rule_catalog;
use slopvac_migrate::{EngineLinter, Finding, Linter, Options, Phase, RenameTable, plan};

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
