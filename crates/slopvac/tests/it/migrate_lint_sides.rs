//! `slopvac migrate` lints both sides as `slopvac lint` does: with the terms and blocklists of
//! each config, without the documents its `exclude` list leaves out, and with the 2.x `normal`
//! profile on the before side wherever no config covered a document.
#![allow(clippy::expect_used, reason = "test code: a panic is a failed test")]

#[cfg(unix)]
use slopvac_fs::fork_fence::FencedCommand as _;
use std::error::Error;
use std::fs;
use std::path::Path;

use crate::isolated_home;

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
fn heavy_a_document_under_no_config_reads_as_the_2x_normal_profile_before()
-> Result<(), Box<dyn Error>> {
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

/// An `exclude` of an enclosing config drops a document under a nested config on both sides
/// before it is read, as lint drops it (config.md, section 2, rule 8): a front-matter error in
/// it does not stop the comparison, and the 2.x config beside it still migrates and lints.
#[test]
fn heavy_a_root_exclude_drops_a_document_under_a_nested_config_before_it_is_read()
-> Result<(), Box<dyn Error>> {
    let dir = tempfile::tempdir()?;
    let root = dir.path();
    write(
        root,
        "slopvac.toml",
        "schema_version = 3\nexclude = [\"sub/**\"]\n",
    )?;
    write(root, "sub/slopvac.toml", "schema_version = 3\n")?;
    write(
        root,
        "sub/a.md",
        &format!("---\nslopvac:\n  v: 3\n  genre: no-such-genre\n---\n{HYPHEN}"),
    )?;
    write(root, "other/slopvac.toml", "profile = \"relaxed\"\n")?;
    write(root, "other/doc.md", HYPHEN)?;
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
fn heavy_a_document_under_a_parent_config_keeps_it_on_both_sides() -> Result<(), Box<dyn Error>> {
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

/// A document that no config covers takes the core defaults on both sides, as `slopvac lint`
/// does: the comparison reads no `.slopvac/terms.toml` from its directory (config.md, section
/// 2, rule 4). A valid file there would add a casing finding to the side that read it, and a
/// malformed file would abort that side.
#[rstest::rstest]
#[case::valid(TERMS)]
#[case::malformed("this is [not valid toml\n")]
fn heavy_a_configless_migrate_comparison_reads_no_terms_file(
    #[case] terms: &str,
) -> Result<(), Box<dyn Error>> {
    let dir = tempfile::tempdir()?;
    let root = dir.path();
    fs::create_dir(root.join(".git"))?;
    write(root, ".slopvac/terms.toml", terms)?;
    write(root, "doc.md", "We ship zorbfrob here.\n")?;
    assert_eq!(sides(root, CASING)?, (0, 0));
    Ok(())
}

/// Engines that share a terms file read it once: two settings groups over one file fit a
/// limit that two reads would pass, also when one of them names it through a symlink.
#[test]
fn a_terms_file_that_two_engines_share_is_charged_once() -> Result<(), Box<dyn Error>> {
    let dir = tempfile::tempdir()?;
    let root = dir.path();
    write(
        root,
        "terms.toml",
        &format!("{TERMS}# {}\n", "x".repeat(3000)),
    )?;
    // The second group names the file through an alias, where the platform has symlinks.
    #[cfg(unix)]
    let alias = {
        std::os::unix::fs::symlink("terms.toml", root.join("alias.toml"))?;
        "alias.toml"
    };
    #[cfg(not(unix))]
    let alias = "terms.toml";
    for (name, profile, file) in [("a", "relaxed", "terms.toml"), ("b", "normal", alias)] {
        write(
            root,
            &format!("{name}/slopvac.toml"),
            &format!(
                "schema_version = 3\nprofile = \"{profile}\"\n\n[terms]\nfiles = [\"../{file}\"]\n"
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

/// A FIFO named as a terms file is refused as lint refuses it, without opening it: an open
/// that blocked would hang the comparison before any limit applied.
#[cfg(unix)]
#[test]
fn a_fifo_terms_file_is_refused_without_blocking() -> Result<(), Box<dyn Error>> {
    let dir = tempfile::tempdir()?;
    let root = dir.path().to_path_buf();
    write(
        &root,
        "slopvac.toml",
        "schema_version = 3\n\n[terms]\nfiles = [\"pipe.toml\"]\n",
    )?;
    let made = std::process::Command::new("mkfifo")
        .arg(root.join("pipe.toml"))
        .status_fenced()?;
    assert!(made.success(), "mkfifo failed");
    write(&root, "doc.md", HYPHEN)?;
    let (send, receive) = std::sync::mpsc::channel();
    std::thread::spawn(move || {
        let outcome = EngineLinter::new(
            vec![rule_catalog::core(rule_catalog::Purpose::Match).expect("core rules")],
            Box::new(MigrateConfigure::load().expect("configure")),
        )
        .lint(&root, Phase::After, &[])
        .map_err(|e| e.to_string());
        let _ = send.send(outcome);
    });
    let outcome = receive
        .recv_timeout(std::time::Duration::from_secs(30))
        .expect("the lint returns instead of blocking on the FIFO");
    let err = outcome.expect_err("the FIFO is refused");
    assert!(err.contains("pipe.toml"), "{err}");
    Ok(())
}

/// A URL with credentials that a config names as a terms file fails to read, and the failure
/// shows the URL redacted: the credentials never reach stderr.
#[test]
fn a_terms_url_with_credentials_is_redacted_when_it_fails_to_read() -> Result<(), Box<dyn Error>> {
    let dir = tempfile::tempdir()?;
    let root = dir.path();
    // The 2.x root config gives the plan a change, so migrate compares both sides.
    write(root, "slopvac.toml", "profile = \"normal\"\n")?;
    write(
        root,
        "sub/slopvac.toml",
        "schema_version = 3\n\n[terms]\nfiles = [\"https://ann:hunter2@example.com/terms.toml\"]\n",
    )?;
    write(root, "sub/doc.md", HYPHEN)?;
    let home = isolated_home::TestHome::new().expect("create the private home");
    let out = home
        .snapbox(snapbox::cmd::Command::new(snapbox::cmd::cargo_bin!(
            "slopvac"
        )))
        .env("NO_COLOR", "1")
        .env("SLOPVAC_NO_UPDATE_CHECK", "1")
        .env_remove("SLOPVAC_LOG")
        .arg("migrate")
        .arg(root)
        .output()?;
    let stderr = String::from_utf8_lossy(&out.stderr);
    assert!(!out.status.success(), "{stderr}");
    assert!(stderr.contains("https://example.com/"), "{stderr}");
    assert!(!stderr.contains("hunter2"), "{stderr}");
    assert!(!stderr.contains("ann:"), "{stderr}");
    Ok(())
}

/// A malformed terms file that a config above the migration root names fails as a read failure
/// of it does: named `<external>/<file name>`, so its directory never shows.
#[test]
fn a_malformed_terms_file_of_a_parent_config_shows_as_external() -> Result<(), Box<dyn Error>> {
    let dir = tempfile::tempdir()?;
    let parent = dir.path().canonicalize()?;
    write(
        &parent,
        "slopvac.toml",
        "schema_version = 3\n\n[terms]\nfiles = [\"terms.toml\"]\n",
    )?;
    write(
        &parent,
        "terms.toml",
        "schema_version = 3\nterms = [{ term = ",
    )?;
    let root = parent.join("proj");
    write(&root, "doc.md", HYPHEN)?;
    let linter = EngineLinter::new(
        vec![rule_catalog::core(rule_catalog::Purpose::Match)?],
        Box::new(MigrateConfigure::load()?),
    );
    let err = linter
        .lint(&root, Phase::After, &[])
        .expect_err("the malformed terms file stops the lint")
        .to_string();
    assert!(err.contains("<external>/terms.toml"), "{err}");
    assert!(!err.contains(&*parent.to_string_lossy()), "{err}");
    Ok(())
}

/// One config that names a terms file through two names, the file and a link to it, reads it
/// once: the two names fit a limit that two reads would pass.
#[cfg(unix)]
#[test]
fn a_terms_file_that_one_config_names_twice_is_charged_once() -> Result<(), Box<dyn Error>> {
    let dir = tempfile::tempdir()?;
    let root = dir.path();
    write(
        root,
        "terms.toml",
        &format!("{TERMS}# {}\n", "x".repeat(3000)),
    )?;
    std::os::unix::fs::symlink("terms.toml", root.join("alias.toml"))?;
    write(
        root,
        "slopvac.toml",
        "schema_version = 3\n\n[terms]\nfiles = [\"terms.toml\", \"alias.toml\"]\n",
    )?;
    write(root, "doc.md", HYPHEN)?;
    let linter = EngineLinter::new(
        vec![rule_catalog::core(rule_catalog::Purpose::Match)?],
        Box::new(MigrateConfigure::load()?),
    )
    .with_limits(Limits::new(100, 5000));
    linter.lint(root, Phase::After, &[])?;
    Ok(())
}
