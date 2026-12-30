//! Installed-binary tests for `slopvac migrate`.
#![allow(clippy::expect_used, reason = "test code: a panic is a failed test")]

use assert_cmd::Command;
use predicates::prelude::*;
use rstest::rstest;
use std::fs;

/// The pointer that each removal notice ends with: the table at the tag of this release.
fn removed_pointer() -> String {
    let tag = slopvac_migrate::release_tag();
    format!(
        "see removed-rules.toml at https://github.com/slopvac/slopvac/blob/{tag}/docs/contract/compat/removed-rules.toml"
    )
}

fn slopvac() -> Command {
    let mut cmd = Command::cargo_bin("slopvac").expect("binary builds");
    // Tests stay off the network: the update notice may refresh its cache after lint, doctor and prime.
    cmd.env("SLOPVAC_NO_UPDATE_CHECK", "1");
    for var in [
        "SLOPVAC_OFFLINE",
        "SLOPVAC_LOG",
        "NO_COLOR",
        "FORCE_COLOR",
        "CLICOLOR_FORCE",
    ] {
        cmd.env_remove(var);
    }
    cmd
}

fn project(config: &str) -> tempfile::TempDir {
    let dir = tempfile::tempdir().expect("tempdir");
    fs::write(dir.path().join(".slopvac.toml"), config).expect("write");
    dir
}

#[test]
fn preview_prints_the_diff_and_writes_nothing() {
    let dir = project("profile = \"strict\"\n");
    slopvac()
        .arg("migrate")
        .arg(dir.path())
        .assert()
        .code(0)
        .stdout(predicate::str::contains("+++ b/slopvac.toml"))
        .stdout(predicate::str::contains("Preview only"));
    assert!(dir.path().join(".slopvac.toml").exists());
    assert!(!dir.path().join("slopvac.toml").exists());
}

#[test]
fn write_migrates_and_restore_undoes_it() {
    let dir = project("profile = \"strict\"\n");
    let cache = tempfile::tempdir().expect("tempdir");
    slopvac()
        .env("SLOPVAC_CACHE_DIR", cache.path())
        .arg("migrate")
        .arg(dir.path())
        .arg("--write")
        .assert()
        .code(0);
    assert_eq!(
        fs::read_to_string(dir.path().join("slopvac.toml")).expect("migrated"),
        "profile = \"strict\"\nschema_version = 3\n"
    );
    assert!(!dir.path().join(".slopvac.toml").exists());
    slopvac()
        .env("SLOPVAC_CACHE_DIR", cache.path())
        .arg("migrate")
        .arg(dir.path())
        .arg("--restore")
        .assert()
        .code(0);
    assert_eq!(
        fs::read_to_string(dir.path().join(".slopvac.toml")).expect("restored"),
        "profile = \"strict\"\n"
    );
    assert!(!dir.path().join("slopvac.toml").exists());
}

#[test]
fn a_2x_bare_id_suppression_is_not_a_new_finding_before_migration() {
    let dir = project("profile = \"normal\"\n");
    fs::write(
        dir.path().join("doc.md"),
        "<!-- slopvac-allow: rule=orwell.stale-figure reason=dead-metaphor -->\nPick the low-hanging fruit.\n",
    )
    .expect("write");
    // 2.x accepts the bare id, and `core:orwell.stale-figure` lists `dead-metaphor`, so
    // the directive holds on both sides and no rule changes its count.
    slopvac()
        .arg("migrate")
        .arg(dir.path())
        .assert()
        .code(0)
        .stdout(predicate::str::contains(
            "Findings: the 3.0 engine finds the same count per rule on your files before and after migration.\n",
        ))
        .stdout(predicate::str::contains("invalid-suppression").not());
}

#[test]
fn a_document_the_engine_cannot_lint_exits_2_and_writes_nothing() {
    let dir = project("profile = \"strict\"\n");
    fs::write(dir.path().join("doc.mdx"), "Unclosed {expression\n").expect("write");
    slopvac()
        .arg("migrate")
        .arg(dir.path())
        .arg("--write")
        .assert()
        .code(2)
        .stderr(predicate::str::starts_with("error[migrate-lint-failed]: "))
        .stderr(predicate::str::contains("doc.mdx"));
    assert!(dir.path().join(".slopvac.toml").exists());
    assert!(!dir.path().join("slopvac.toml").exists());
    assert!(!dir.path().join(".slopvac").exists());
}

#[test]
fn unrepresentable_setting_exits_2_and_writes_nothing() {
    let dir = project("[vale]\nenabled = true\n");
    slopvac()
        .arg("migrate")
        .arg(dir.path())
        .arg("--write")
        .assert()
        .code(2)
        .stderr(predicate::str::contains(
            "error[config-legacy-dropped]: .slopvac.toml:2: `vale.enabled`",
        ));
    assert!(dir.path().join(".slopvac.toml").exists());
    assert!(!dir.path().join("slopvac.toml").exists());
}

#[test]
fn restore_rejects_a_manifest_that_escapes_the_project() {
    let dir = tempfile::tempdir().expect("tempdir");
    let backup = dir.path().join(".slopvac/migrate-backup/20261120T064000Z");
    fs::create_dir_all(&backup).expect("mkdir");
    fs::write(backup.join("manifest.txt"), "C ../x\n").expect("write");
    slopvac()
        .arg("migrate")
        .arg(dir.path())
        .arg("--restore")
        .assert()
        .code(2)
        .stderr(predicate::str::starts_with("error[migrate-unsafe-path]: "));
}

#[test]
fn a_guard_that_repeats_a_block_scope_stops_the_write_and_changes_nothing() {
    // 2.x ignored the later rule entry under docs/api, where orwell is off. The guard
    // that turns it off there must follow the later block, so it cannot fold into the
    // block with its files, and 3.0 refuses the repeated scope.
    let config = "profile = \"strict\"\n\n[[overrides]]\nfiles = [\"docs/api/**\"]\n\
                  categories = { orwell = \"off\" }\n\n[[overrides]]\nfiles = [\"docs/**\"]\n\
                  rules = { \"orwell.not-un\" = \"warning\" }\n";
    let dir = project(config);
    let cache = tempfile::tempdir().expect("tempdir");
    slopvac()
        .env("SLOPVAC_CACHE_DIR", cache.path())
        .arg("migrate")
        .arg(dir.path())
        .arg("--preserve-behavior")
        .arg("--write")
        .assert()
        .code(2)
        .stderr(predicate::str::starts_with(
            "error[migrate-output-invalid]: ",
        ))
        .stderr(predicate::str::contains("config-duplicate-scope"));
    assert_eq!(
        fs::read_to_string(dir.path().join(".slopvac.toml")).expect("source kept"),
        config
    );
    assert!(!dir.path().join("slopvac.toml").exists());
    assert!(!dir.path().join(".slopvac").exists());
    assert_eq!(fs::read_dir(cache.path()).expect("cache").count(), 0);
}

#[rstest]
// The switch to normal leaves the rule at the `off` of the relaxed style, where 2.x
// applied the block's category level.
#[case::stuck_off(
    "profile = \"relaxed\"\n\n[[overrides]]\nfiles = [\"docs/**\"]\nprofile = \"normal\"\n\
     categories = { ai-tells-agentic = \"warning\" }\n"
)]
// A rule entry would lose the category's floor.
#[case::floor(
    "profile = \"relaxed\"\n\n[[overrides]]\nfiles = [\"docs/**\"]\nprofile = \"normal\"\n\
     categories = { \"ai-tells-agentic\" = { severity = \"warning\", minimum_severity = \"error\" } }\n"
)]
// A later block without a profile sets a category level inside the switched files.
#[case::later_plain_block(
    "profile = \"strict\"\n\n[[overrides]]\nfiles = [\"docs/api/**\"]\n\
     categories = { prose-craft = \"warning\" }\n\n[[overrides]]\nfiles = [\"docs/**\"]\n\
     profile = \"relaxed\"\n\n[[overrides]]\nfiles = [\"docs/manual/**\"]\n\
     categories = { prose-craft = \"error\" }\n"
)]
// An earlier block inside the switched files moves after the switch.
#[case::moved_block(
    "profile = \"relaxed\"\n\n[[overrides]]\nfiles = [\"docs/api/**\"]\n\
     categories = { ai-tells-agentic = \"warning\" }\n\n[[overrides]]\nfiles = [\"docs/**\"]\n\
     profile = \"normal\"\n"
)]
// A category with no level still takes one from the profile in force.
#[case::category_without_level(
    "profile = \"relaxed\"\n\n[[overrides]]\nfiles = [\"docs/**\"]\nprofile = \"normal\"\n\
     categories = { ai-tells-agentic = { weight = 2.0 } }\n"
)]
// Every file under the switch inherits the top-level floor.
#[case::top_level_floor(
    "profile = \"relaxed\"\n\n[categories]\nai-tells-agentic = { minimum_severity = \"error\" }\n\n\
     [[overrides]]\nfiles = [\"docs/**\"]\nprofile = \"normal\"\n"
)]
// The switched block inherits the floor of an earlier block that holds its files.
#[case::container_floor(
    "profile = \"relaxed\"\n\n[[overrides]]\nfiles = [\"docs/**\"]\n\
     categories = { ai-tells-agentic = { minimum_severity = \"error\" } }\n\n\
     [[overrides]]\nfiles = [\"docs/api/**\"]\nprofile = \"normal\"\n"
)]
// A top-level category level with any switch: the switch leaves an advisory rule at the
// `off` of the relaxed style, where 2.x applied the top-level level.
#[case::top_level_level(
    "profile = \"relaxed\"\n\n[categories]\nai-tells-formatting = \"warning\"\n\n\
     [[overrides]]\nfiles = [\"docs/**\"]\nprofile = \"normal\"\n"
)]
// An entry with no field still names the category, which 2.x credits as authored.
#[case::top_level_empty_entry(
    "profile = \"relaxed\"\n\n[categories]\nai-tells-formatting = {}\n\n\
     [[overrides]]\nfiles = [\"docs/**\"]\nprofile = \"normal\"\n"
)]
// The top-level category is refused before the switch's 2.x glob, which the overlap
// grammar does not cover, is expanded.
#[case::top_level_level_with_a_glob_outside_the_grammar(
    "profile = \"relaxed\"\n\n[categories]\nai-tells-formatting = \"warning\"\n\n\
     [[overrides]]\nfiles = [\"*.md\"]\nprofile = \"normal\"\n"
)]
fn a_category_level_above_a_profile_switch_stops_the_write_and_changes_nothing(
    #[case] config: &str,
) -> Result<(), Box<dyn std::error::Error>> {
    assert_refused_before_any_write(config)
}

#[test]
fn a_stray_scalar_in_an_inline_overrides_array_stops_the_write_and_changes_nothing()
-> Result<(), Box<dyn std::error::Error>> {
    // The second entry is not an override block. The rewrite must not drop it and write
    // the valid block alone.
    assert_refused_before_any_write(
        "overrides = [{ files = [\"docs/**\"], categories = { orwell = \"off\" } }, \"stray\"]\n",
    )
}

/// Run `migrate --preserve-behavior --write` on a project whose `.slopvac.toml` is
/// `config`, and check that it stops with `migrate-output-invalid` and exit 2, keeps the
/// source, and writes no `slopvac.toml`, backup or trusted record.
fn assert_refused_before_any_write(config: &str) -> Result<(), Box<dyn std::error::Error>> {
    let dir = project(config);
    let cache = tempfile::tempdir()?;
    slopvac()
        .env("SLOPVAC_CACHE_DIR", cache.path())
        .arg("migrate")
        .arg(dir.path())
        .arg("--preserve-behavior")
        .arg("--write")
        .assert()
        .code(2)
        .stderr(predicate::str::starts_with(
            "error[migrate-output-invalid]: ",
        ));
    assert_eq!(
        fs::read_to_string(dir.path().join(".slopvac.toml"))?,
        config,
        "{config}"
    );
    assert!(!dir.path().join("slopvac.toml").exists(), "{config}");
    assert!(!dir.path().join(".slopvac").exists(), "{config}");
    assert_eq!(fs::read_dir(cache.path())?.count(), 0, "{config}");
    Ok(())
}

/// A value 2.x accepts for each field of a `[categories.<name>]` table.
const CATEGORY_FIELD_VALUES: &[(&str, &str)] = &[
    ("max_per_100_words", "2.0"),
    ("minimum_severity", "\"error\""),
    ("severity", "\"warning\""),
    ("weight", "2.0"),
];

/// The fields of a 2.x category table, as `tests/fixtures/generate.py` reads them from the
/// 2.x config model into `vectors.json`.
fn category_fields_of_2x() -> Result<Vec<String>, Box<dyn std::error::Error>> {
    let path = std::path::Path::new(env!("CARGO_MANIFEST_DIR"))
        .join("../slopvac-migrate/tests/fixtures/preserve/vectors.json");
    let vectors: serde_json::Value = serde_json::from_str(&fs::read_to_string(path)?)?;
    vectors["category_fields"]
        .as_array()
        .ok_or("vectors.json has no category_fields list")?
        .iter()
        .map(|v| {
            v.as_str()
                .map(str::to_owned)
                .ok_or_else(|| "a category_fields entry is not a string".into())
        })
        .collect()
}

#[test]
fn each_2x_category_field_at_the_top_level_with_a_profile_switch_stops_the_write()
-> Result<(), Box<dyn std::error::Error>> {
    // 2.x credits a category as authored when a layer writes any of its fields, so each
    // one, alone at the top level, must stop the write when an override switches profile.
    let covered: Vec<&str> = CATEGORY_FIELD_VALUES.iter().map(|(f, _)| *f).collect();
    assert_eq!(
        category_fields_of_2x()?,
        covered,
        "a 2.x category field has no case here"
    );
    for (field, value) in CATEGORY_FIELD_VALUES {
        assert_refused_before_any_write(&format!(
            "profile = \"relaxed\"\n\n[categories]\nai-tells-formatting = {{ {field} = {value} }}\n\n\
             [[overrides]]\nfiles = [\"docs/**\"]\nprofile = \"normal\"\n"
        ))?;
    }
    Ok(())
}

#[test]
fn missing_project_reports_a_coded_error_without_the_absolute_path() {
    let dir = tempfile::tempdir().expect("tempdir");
    let missing = dir.path().join("no-such-project");
    slopvac()
        .arg("migrate")
        .arg(&missing)
        .assert()
        .code(2)
        .stderr(predicate::str::starts_with("error[migrate-io-failed]: "))
        .stderr(predicate::str::contains(dir.path().to_str().expect("utf-8")).not());
}

/// Restores the mode of a directory when dropped, so the test's `TempDir` can delete it even
/// when the test panics.
struct RestoreMode(std::path::PathBuf);

impl Drop for RestoreMode {
    fn drop(&mut self) {
        use std::os::unix::fs::PermissionsExt;
        let _ = fs::set_permissions(&self.0, fs::Permissions::from_mode(0o755));
    }
}

#[test]
fn a_backup_failure_names_the_backup_directory_not_an_external_path() {
    use std::os::unix::fs::PermissionsExt;
    // A read-only `.slopvac` makes creating `.slopvac/migrate-backup` fail. No portable
    // trigger fails for every user: a regular file at `.slopvac` is refused as unsafe, not an
    // I/O failure. A user who bypasses permissions, such as root, writes through the mode, so
    // the test stops there, after it proves that no failure can be provoked.
    let dir = project("profile = \"strict\"\n");
    let state = dir.path().join(".slopvac");
    fs::create_dir(&state).expect("mkdir");
    let _restore = RestoreMode(state.clone());
    fs::set_permissions(&state, fs::Permissions::from_mode(0o555)).expect("chmod");
    if fs::write(state.join("probe"), "").is_ok() {
        eprintln!("skipped: this user writes through a 0555 directory");
        return;
    }
    let cache = tempfile::tempdir().expect("tempdir");
    slopvac()
        .env("SLOPVAC_CACHE_DIR", cache.path())
        .arg("migrate")
        .arg("--write")
        .arg(dir.path())
        .assert()
        .code(2)
        .stderr(predicate::str::contains("migrate-io-failed"))
        .stderr(predicate::str::contains(".slopvac/migrate-backup"))
        .stderr(predicate::str::contains("<external>").not())
        .stderr(predicate::str::contains(dir.path().to_str().expect("utf-8")).not());
}

#[test]
fn a_relative_cache_dir_outside_the_project_shows_as_external() {
    // `SLOPVAC_CACHE_DIR` is relative to the working directory, not to the project.
    let dir = project("profile = \"strict\"\n");
    let cwd = tempfile::tempdir().expect("tempdir");
    fs::write(cwd.path().join("cache"), "").expect("write");
    slopvac()
        .current_dir(cwd.path())
        .env("SLOPVAC_CACHE_DIR", "cache")
        .arg("migrate")
        .arg("--write")
        .arg(dir.path())
        .assert()
        .code(2)
        .stderr(predicate::str::contains("migrate-io-failed"))
        .stderr(predicate::str::contains("<external>/"))
        .stderr(predicate::str::contains(dir.path().to_str().expect("utf-8")).not());
}

#[test]
fn conflicting_config_sources_report_a_coded_error() {
    let dir = project("profile = \"strict\"\n");
    fs::write(dir.path().join("slopvac.toml"), "profile = \"normal\"\n").expect("write");
    slopvac()
        .arg("migrate")
        .arg(dir.path())
        .assert()
        .code(2)
        .stderr(predicate::str::starts_with(
            "error[migrate-config-conflict]: ",
        ))
        .stderr(predicate::str::contains(dir.path().to_str().expect("utf-8")).not());
}

#[test]
fn write_rewrites_a_2x_steering_block_to_the_block_setup_writes() {
    use slopvac_agents::content::BlockKind;
    let text = "# Rules\n\nBe kind.\n\n<!-- slopvac:begin -->\n## Slopvac\n\nOld 2.x text.\n<!-- slopvac:end -->\n\nKeep this.\n";
    let migrated = tempfile::tempdir().expect("tempdir");
    let reference = tempfile::tempdir().expect("tempdir");
    for dir in [&migrated, &reference] {
        fs::write(dir.path().join("AGENTS.md"), text).expect("write");
    }
    let cache = tempfile::tempdir().expect("tempdir");
    slopvac()
        .env("SLOPVAC_CACHE_DIR", cache.path())
        .arg("migrate")
        .arg(migrated.path())
        .arg("--write")
        .assert()
        .code(0);
    slopvac_agents::setup::execute(&slopvac_agents::setup::Options {
        harness: Some("agents".into()),
        list: false,
        remove: false,
        check: false,
        root: reference.path().to_owned(),
        block: BlockKind::Standard,
        no_skill: true,
        agent: false,
        reviewer_model: None,
    })
    .expect("setup");
    assert_eq!(
        fs::read(migrated.path().join("AGENTS.md")).expect("read"),
        fs::read(reference.path().join("AGENTS.md")).expect("read"),
    );
}

#[test]
fn heavy_a_migrated_project_loads_its_blocklist() {
    let dir = project("[vocabulary]\npath = \"words.toml\"\n");
    fs::write(
        dir.path().join("words.toml"),
        "[[entries]]\nword = \"synergize\"\npos = \"Verb\"\nreason = \"Business jargon.\"\n",
    )
    .expect("blocklist");
    let doc = dir.path().join("doc.md");
    fs::write(&doc, "# Title\n\nManagers synergize the teams on Friday.\n").expect("doc");
    let cache = tempfile::tempdir().expect("cache");
    slopvac()
        .env("SLOPVAC_CACHE_DIR", cache.path())
        .arg("migrate")
        .arg(dir.path())
        .arg("--write")
        .assert()
        .code(0);
    assert_eq!(
        fs::read_to_string(dir.path().join("words.toml")).expect("blocklist"),
        "schema_version = 3\n\n[[entries]]\nword = \"synergize\"\npos = \"verb\"\nreason = \"Business jargon.\"\n"
    );
    // The project is the working directory, so the run reads its config and not the
    // repository's own `slopvac.toml`.
    slopvac()
        .current_dir(dir.path())
        .env("NO_COLOR", "1")
        .args(["lint", "--format", "json"])
        .arg(&doc)
        .assert()
        .stdout(predicate::str::contains("vocabulary"));
}
#[test]
fn a_blocklist_path_with_a_symlink_before_a_parent_step_is_refused() {
    // `a/link/../words.toml` is `a/words.toml` when read as text. The OS follows the link
    // first, so the project loads `other/words.toml`. Migrate cannot tell, so it refuses.
    let dir = project("[vocabulary]\npath = \"a/link/../words.toml\"\n");
    let old = "[[entries]]\nword = \"synergize\"\npos = \"verb\"\nreason = \"Jargon.\"\n";
    for name in ["a/words.toml", "other/words.toml"] {
        let path = dir.path().join(name);
        fs::create_dir_all(path.parent().expect("parent")).expect("dirs");
        fs::write(path, old).expect("blocklist");
    }
    fs::create_dir_all(dir.path().join("other/deep")).expect("dirs");
    std::os::unix::fs::symlink("../other/deep", dir.path().join("a/link")).expect("symlink");
    slopvac()
        .arg("migrate")
        .arg(dir.path())
        .arg("--write")
        .assert()
        .code(2)
        .stderr(predicate::str::starts_with("error[migrate-unsafe-path]: "))
        .stderr(predicate::str::contains("crosses a symbolic link"));
    for name in ["a/words.toml", "other/words.toml"] {
        assert_eq!(
            fs::read_to_string(dir.path().join(name)).expect("blocklist"),
            old
        );
    }
    assert!(dir.path().join(".slopvac.toml").exists());
    assert!(!dir.path().join("slopvac.toml").exists());
    assert!(!dir.path().join(".slopvac").exists());
}

#[test]
fn an_absolute_blocklist_path_inside_the_project_migrates_from_the_default_root() {
    let dir = tempfile::tempdir().expect("tempdir");
    let root = dir.path().canonicalize().expect("canonical");
    let words = root.join("words.toml");
    fs::write(
        root.join("slopvac.toml"),
        format!("[vocabulary]\npath = \"{}\"\n", words.display()),
    )
    .expect("config");
    fs::write(
        &words,
        "[[entries]]\nword = \"synergize\"\npos = \"Verb\"\nreason = \"Business jargon.\"\n",
    )
    .expect("blocklist");
    // No path argument: the project root is the default `.`.
    let cache = tempfile::tempdir().expect("cache");
    slopvac()
        .env("SLOPVAC_CACHE_DIR", cache.path())
        .current_dir(&root)
        .args(["migrate", "--write"])
        .assert()
        .code(0);
    assert_eq!(
        fs::read_to_string(&words).expect("blocklist"),
        "schema_version = 3\n\n[[entries]]\nword = \"synergize\"\npos = \"verb\"\nreason = \"Business jargon.\"\n"
    );
}

/// A 2.x config that names a removed category and a removed rule, at the top level.
const REMOVED_CONFIG: &str = "profile = \"normal\"\n[categories]\norwell-voice = \"off\"\n[rules]\n\"ste-words.inconsistent-term-for-same-thing\" = \"error\"\n";

#[test]
fn removed_names_print_their_codes_and_the_pointer_and_exit_0() {
    let dir = project(REMOVED_CONFIG);
    let pointer = removed_pointer();
    slopvac()
        .arg("migrate")
        .arg(dir.path())
        .assert()
        .code(0)
        .stdout(predicate::str::contains(
            format!("migrate-category-removed: .slopvac.toml:3: `categories.orwell-voice`: category no longer exists in 3.0; {pointer}"),
        ))
        .stdout(predicate::str::contains(
            format!("migrate-rule-removed: .slopvac.toml:5: `rules.ste-words.inconsistent-term-for-same-thing`: rule no longer exists in 3.0; {pointer}"),
        ));
}

#[test]
fn heavy_a_config_with_removed_names_loads_after_migration() {
    let dir = project(REMOVED_CONFIG);
    fs::write(dir.path().join("doc.md"), "Plain text.\n").expect("write");
    let cache = tempfile::tempdir().expect("tempdir");
    slopvac()
        .env("SLOPVAC_CACHE_DIR", cache.path())
        .arg("migrate")
        .arg(dir.path())
        .arg("--write")
        .assert()
        .code(0);
    slopvac()
        .current_dir(dir.path())
        .args(["lint", "doc.md"])
        .assert()
        .code(0);
}

/// `slopvac lint` selects exactly the documents that `migrate` selects for the same project
/// in its 3.0 form (`crates/slopvac-migrate/tests/it/extends_bounds.rs` pins the same list for
/// the comparison): the root config excludes `fixtures/`, and `sub/` has a nearer config that
/// excludes nothing. Lint, unlike `migrate`, enters a nested repository, so the project holds
/// none.
#[test]
fn lint_selects_exactly_the_documents_migrate_selects() {
    let dir = tempfile::tempdir().expect("tempdir");
    let write = |name: &str, text: &str| {
        let path = dir.path().join(name);
        fs::create_dir_all(path.parent().expect("a parent")).expect("mkdir");
        fs::write(path, text).expect("write");
    };
    write(
        "slopvac.toml",
        "schema_version = 3\nexclude = [\"fixtures/\"]\n",
    );
    write("a.md", "Text.\n");
    write("docs/b.md", "Text.\n");
    write("fixtures/c.md", "Text.\n");
    write(
        "sub/slopvac.toml",
        "schema_version = 3\nprofile = \"strict\"\n",
    );
    write("sub/e.md", "Text.\n");
    let output = slopvac()
        .current_dir(dir.path())
        .args(["lint", "--format", "json", "."])
        .output()
        .expect("lint runs");
    let report: serde_json::Value = serde_json::from_slice(&output.stdout).expect("a lint report");
    let mut paths: Vec<&str> = report["documents"]
        .as_array()
        .expect("documents")
        .iter()
        .filter_map(|d| d["path"].as_str())
        .collect();
    paths.sort_unstable();
    assert_eq!(paths, ["a.md", "docs/b.md", "sub/e.md"], "{report}");
}

/// The exit code, standard output and standard error of one run.
type Ran = (Option<i32>, Vec<u8>, String);

/// Run the built `slopvac` with `args`, the update check off and `SLOPVAC_CACHE_DIR` set to
/// `cache`. Returns the exit code and both outputs.
fn run_migrate(
    args: &[&std::ffi::OsStr],
    cache: &std::ffi::OsStr,
) -> Result<Ran, Box<dyn std::error::Error>> {
    use slopvac_fs::fork_fence::FencedCommand as _;
    let mut cmd = std::process::Command::new(snapbox::cmd::cargo_bin!("slopvac"));
    cmd.args(args)
        .current_dir(crate::support::neutral_dir())
        .env("SLOPVAC_NO_UPDATE_CHECK", "1")
        .env("SLOPVAC_CACHE_DIR", cache);
    for var in ["SLOPVAC_OFFLINE", "SLOPVAC_LOG", "XDG_CACHE_HOME"] {
        cmd.env_remove(var);
    }
    let out = cmd.output_fenced()?;
    Ok((
        out.status.code(),
        out.stdout,
        String::from_utf8(out.stderr)?,
    ))
}

/// A per-user cache directory that cannot be resolved stops `migrate` before it reads the
/// project. Under `--format json` standard output still holds one `migrate-output` document
/// with that failure (policies.md, section 3.2).
#[cfg(unix)]
#[test]
fn json_output_reports_a_setup_failure_as_one_document() -> Result<(), Box<dyn std::error::Error>> {
    use std::os::unix::ffi::OsStringExt as _;
    let dir = project("profile = \"strict\"\n");
    let cache = std::ffi::OsString::from_vec(b"/tmp/\xff".to_vec());
    let (code, stdout, stderr) = run_migrate(
        &[
            "migrate".as_ref(),
            "--format".as_ref(),
            "json".as_ref(),
            dir.path().as_os_str(),
        ],
        &cache,
    )?;
    assert_eq!(code, Some(2), "{stderr}");
    let doc: serde_json::Value = serde_json::from_slice(&stdout)?;
    let errors: Vec<String> = crate::support::published_validator("migrate-output.schema.json")
        .iter_errors(&doc)
        .map(|e| e.to_string())
        .collect();
    assert_eq!(errors, Vec::<String>::new(), "{doc}");
    assert_eq!(
        (&doc["exit"], &doc["mode"], &doc["error"]["code"]),
        (
            &serde_json::json!(2),
            &serde_json::json!("preview"),
            &serde_json::json!("migrate-io-failed")
        ),
        "{doc}"
    );
    assert!(stderr.starts_with("error[migrate-io-failed]: "), "{stderr}");
    assert!(!dir.path().join("slopvac.toml").exists());
    Ok(())
}

/// `--format text` is the default: both spellings print the same bytes and exit alike.
#[test]
fn the_default_format_is_the_text_report_byte_for_byte() -> Result<(), Box<dyn std::error::Error>> {
    let dir = project("profile = \"strict\"\n");
    let cache = tempfile::tempdir()?;
    let path = dir.path().as_os_str();
    let default = run_migrate(&["migrate".as_ref(), path], cache.path().as_os_str())?;
    let text = run_migrate(
        &[
            "migrate".as_ref(),
            "--format".as_ref(),
            "text".as_ref(),
            path,
        ],
        cache.path().as_os_str(),
    )?;
    assert_eq!(default.0, Some(0), "{}", default.2);
    // An independent marker: the text report ends with this sentence and is not a JSON
    // document, so two runs that both printed JSON would fail here.
    let printed = String::from_utf8(default.1.clone())?;
    assert!(
        printed.contains("Preview only. Run again with --write to apply."),
        "{printed}"
    );
    assert!(
        serde_json::from_str::<serde_json::Value>(&printed).is_err(),
        "{printed}"
    );
    assert_eq!(default, text);
    Ok(())
}
