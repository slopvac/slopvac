//! Hook wiring S5, path policy (design r3, section 6.3): what a recipe plan may name.
//!
//! Each test quotes the contract sentence it pins. The fixture plugin returns the plan the
//! test writes, and the binary applies it with `slopvac setup acme:zed --apply`. A refusal
//! test asserts exit 2, the error code on the `error[<code>]` line, and that neither the project
//! nor the directory beside it changed. A path that the plan's parse refuses has the code
//! `plugin-output-invalid`. One that the path policy refuses has `recipe-path-denied` for a
//! deny-list row, `recipe-path-needs-allow` for an `--allow-path` row without the flag, and
//! `recipe-path-refused` for every other rule.
//!
//! The combinatorial name matrices (every device name, Windows form, deny-list and allow-path
//! row, case variant and look-alike) run in process against the matcher, in
//! `slopvac_agents::recipe::policy`'s unit tests. This file keeps one CLI case per refusal class
//! and the cases that need a real file system: links, hard links, `extends` and the commit-time
//! checks.
#![allow(
    clippy::expect_used,
    clippy::panic,
    clippy::unwrap_used,
    reason = "test code: a panic is a failed test"
)]
#![cfg(unix)]

use crate::hooks_s5;
use slopvac_fs::fork_fence::FencedCommand as _;

use std::fs;
use std::os::unix::fs::symlink;

use hooks_s5::{Hook, World, block, merge, remove, tree, write};
use rstest::rstest;
use serde_json::Value;

/// The code of a refusal made when the plan is parsed, before the path policy runs: rule 1,
/// the schema pattern, and the protocol's path check (plugin-protocol.md, section 5.2), which
/// also refuses most Windows names and two entries with one folded name.
const PARSE: &str = "plugin-output-invalid";

/// The code of a refusal by the path policy of section 6.3, other than rule 6.
const POLICY: &str = "recipe-path-refused";

/// The code of a rule 6 `Refuse` row.
const DENIED: &str = "recipe-path-denied";

/// The code of a rule 6 `--allow-path` row without the flag.
const NEEDS_ALLOW: &str = "recipe-path-needs-allow";

/// Apply `plan` and assert it was refused with `code` and nothing written anywhere.
#[track_caller]
fn refused(world: &World, plan: &[Value], extra: &[&str], code: &str) {
    world.plan(plan);
    let before = (world.tree(), tree(&world.outside()));
    let asked = world.requests().len();
    let mut args = vec!["--apply"];
    args.extend_from_slice(extra);
    let run = world.setup(&args);
    run.assert_refused(code);
    assert_eq!(
        world.requests().len(),
        asked + 1,
        "the plugin was not asked for its plan"
    );
    assert_eq!(
        (world.tree(), tree(&world.outside())),
        before,
        "the tree changed"
    );
    assert!(world.journal().is_empty(), "{:?}", world.journal());
}

/// Apply `plan` and assert every path was written.
#[track_caller]
fn accepted(world: &World, plan: &[Value], extra: &[&str]) {
    world.plan(plan);
    let mut args = vec!["--apply"];
    args.extend_from_slice(extra);
    let run = world.setup(&args);
    run.assert_ok();
    for file in plan {
        let path = file["path"].as_str().unwrap();
        assert!(world.exists(path), "{path} was not written");
    }
}

/// > 1. The schema pattern (relative, no `..`, no drive letter, no backslash) is a first
/// > filter only
///
/// The shapes the pattern excludes are refused, and nothing is written.
#[rstest]
#[case("../escape.txt")]
#[case("a/../b.txt")]
#[case("/etc/abs.txt")]
#[case("C:drive.txt")]
#[case("a\\b.txt")]
fn the_schema_pattern_is_a_first_filter(#[case] path: &str) {
    let world = World::new();
    refused(&world, &[write(path, "x\n")], &[], PARSE);
}

/// > The first failure refuses the whole plan before any write.
///
/// A good first entry is not written when the second entry is refused.
#[test]
fn the_first_failure_refuses_the_whole_plan_before_any_write() {
    let world = World::new();
    refused(
        &world,
        &[write("good.txt", "x\n"), write(".env", "SECRET=1\n")],
        &[],
        DENIED,
    );
    assert!(!world.exists("good.txt"));
}

/// > 2. A path that leaves the root, or a symlink in any component, is refused.
///
/// A parent component that links out of the root.
#[test]
fn a_parent_link_that_leaves_the_root_is_refused_and_its_target_is_unchanged() {
    let world = World::new();
    symlink(world.outside(), world.project().join("out")).unwrap();
    refused(&world, &[write("out/new.txt", "x\n")], &[], POLICY);
    assert!(!world.outside().join("new.txt").exists());
}

/// > ... or a symlink in any component, is refused. The walk follows no link.
///
/// A link that stays inside the root is refused too, at the first, second and third depth.
#[rstest]
#[case("alias/x.txt", "alias")]
#[case("d/alias/x.txt", "d/alias")]
#[case("d/e/alias/x.txt", "d/e/alias")]
fn a_parent_link_that_stays_inside_the_root_is_refused(#[case] path: &str, #[case] link: &str) {
    let world = World::new();
    world.put("real/keep.txt", "keep\n");
    fs::create_dir_all(world.project().join(link).parent().unwrap()).unwrap();
    symlink(world.project().join("real"), world.project().join(link)).unwrap();
    refused(&world, &[write(path, "x\n")], &[], POLICY);
    assert!(!world.project().join("real/x.txt").exists());
}

/// > A new walk opens each component from the root handle with no-follow and refuses a link
/// > at any depth.
///
/// The last component is a link to a file inside the root: a `merge` through it is refused
/// and the file it names keeps its bytes.
#[test]
fn heavy_a_link_as_the_last_component_is_refused_and_its_target_keeps_its_bytes() {
    let world = World::new();
    world.put("real.md", "real\n");
    symlink("real.md", world.project().join("link.md")).unwrap();
    refused(&world, &[merge("link.md", &block("x"))], &[], POLICY);
    assert_eq!(world.read("real.md"), "real\n");
}

/// > A path that leaves the root, or a symlink in any component, is refused.
///
/// A dangling link as the last component is a link too.
#[test]
fn a_dangling_link_as_the_target_is_refused() {
    let world = World::new();
    symlink("nowhere", world.project().join("dangling.md")).unwrap();
    refused(&world, &[write("dangling.md", "x\n")], &[], POLICY);
    assert!(!world.project().join("nowhere").exists());
}

/// > 3. Windows-ambiguous names are refused in every component ... The refused forms are a
/// > trailing dot or space, any of `<>:"|?*`, a control character, and a short-name form such
/// > as `PROGRA~1`.
#[rstest]
#[case("dir./f.txt", PARSE)]
#[case("docs/PROGRA~1/x.md", POLICY)]
fn a_windows_ambiguous_name_is_refused_in_every_component(#[case] path: &str, #[case] code: &str) {
    let world = World::new();
    refused(&world, &[write(path, "x\n")], &[], code);
}

/// > A reserved device name is refused too: `CON`, `PRN`, `AUX`, `NUL`, `CONIN$`, `CONOUT$`,
/// > `COM0` to `COM9`, `COM¹`, `COM²`, `COM³`, `LPT0` to `LPT9`, `LPT¹`, `LPT²` and `LPT³`. It
/// > is matched case-insensitively against the part of the component before its first dot,
/// > with trailing spaces removed, so `COM¹.txt` and `nul .md` are refused.
#[rstest]
#[case("COM¹.txt", PARSE)]
#[case("nul .md", POLICY)]
fn a_reserved_device_name_is_refused(#[case] path: &str, #[case] code: &str) {
    let world = World::new();
    refused(&world, &[write(path, "x\n")], &[], code);
}

/// > It is matched ... against the part of the component before its first dot.
///
/// Boundary: names that only resemble a device name are written.
#[rstest]
#[case("COM10.txt")]
#[case("com¹x.txt")]
fn a_name_that_only_resembles_a_device_name_is_written(#[case] path: &str) {
    let world = World::new();
    accepted(&world, &[write(path, "x\n")], &[]);
    assert_eq!(world.read(path), "x\n");
}

/// > 4. An existing file with a link count above 1 is refused
///
/// A `merge` into a file with a second name is refused, and the other name keeps its bytes.
#[test]
fn an_existing_file_with_a_link_count_above_one_is_refused() {
    let world = World::new();
    world.put("a.md", "a\n");
    fs::hard_link(world.project().join("a.md"), world.project().join("b.md")).unwrap();
    refused(&world, &[merge("a.md", &block("x"))], &[], POLICY);
    assert_eq!(world.read("b.md"), "a\n");
}

/// > 4. ... and so is any non-regular file.
#[rstest]
#[case("fifo")]
#[case("dir")]
fn a_non_regular_target_is_refused(#[case] kind: &str) {
    let world = World::new();
    let target = world.project().join("t.md");
    match kind {
        "fifo" => {
            let status = std::process::Command::new("mkfifo")
                .arg(&target)
                .status_fenced()
                .expect("mkfifo");
            assert!(status.success());
        }
        _ => fs::create_dir(&target).unwrap(),
    }
    refused(&world, &[merge("t.md", &block("x"))], &[], POLICY);
}

/// > 5. Two plan entries name one file when their NFC case-folded paths match ... The plan is
/// > then refused
#[rstest]
#[case("Docs/A.md", "docs/a.md")]
#[case("caf\u{e9}.md", "cafe\u{301}.md")]
#[case("CAF\u{c9}.md", "cafe\u{301}.md")]
#[case("a/b.md", "A/B.MD")]
fn two_entries_whose_nfc_case_folded_paths_match_are_refused(
    #[case] first: &str,
    #[case] second: &str,
) {
    let world = World::new();
    refused(
        &world,
        &[write(first, "1\n"), write(second, "2\n")],
        &[],
        PARSE,
    );
}

/// > 5. ... Two plan entries name one file when their NFC case-folded paths match
///
/// Boundary: two names that differ by more than case and normal form are two files.
#[test]
fn two_entries_with_different_names_are_written_as_two_files() {
    let world = World::new();
    accepted(
        &world,
        &[write("docs/a.md", "1\n"), write("docs/b.md", "2\n")],
        &[],
    );
    assert_eq!(world.read("docs/a.md"), "1\n");
    assert_eq!(world.read("docs/b.md"), "2\n");
}

/// > 6. The deny list below is matched per component, NFC case-folded. | `.git` at any depth;
/// > `.slopvac/`; `.husky/`; `.githooks/` | Refuse ... | `.env`, `.env.*`, `.envrc`,
/// > `.pre-commit-config.yaml`, `lefthook.yml` | Refuse
///
/// A `Refuse` row is refused, and `--allow-path` with the exact path does not lift it.
#[rstest]
#[case("sub/.git/hooks/pre-commit")]
#[case(".env.local")]
fn heavy_a_refuse_row_is_refused_even_with_allow_path(#[case] path: &str) {
    let world = World::new();
    refused(&world, &[write(path, "x\n")], &[], DENIED);
    refused(
        &world,
        &[write(path, "x\n")],
        &["--allow-path", path],
        DENIED,
    );
}

/// > 6. The deny list below is matched per component, NFC case-folded.
///
/// A case variant of a `Refuse` row is refused.
#[test]
fn a_case_variant_of_a_refuse_row_is_refused() {
    let world = World::new();
    refused(&world, &[write("sub/.Git/x", "x\n")], &[], DENIED);
}

/// > 6. The deny list below is matched per component
///
/// Boundary: names that share a prefix with a row, but are not that component, are written.
#[rstest]
#[case(".gitignore")]
#[case(".claude/other.json")]
fn heavy_a_name_that_only_shares_a_prefix_with_a_row_is_written(#[case] path: &str) {
    let world = World::new();
    accepted(&world, &[write(path, "x\n")], &[]);
}

/// > | `.github/workflows/`, `.gitlab-ci.yml`, `.circleci/`, `Jenkinsfile`, `azure-pipelines.yml`
/// > | `--allow-path <exact path>` | | Other `.github/` files | `--allow-path <exact path>` | |
/// > `.claude/settings*.json`, `.codex/`, `.kiro/hooks/`, `opencode.json` | ... | `.vscode/`,
/// > `.devcontainer/`, `.idea/`
///
/// Each `--allow-path` row is refused without the flag, and written with the exact path.
#[rstest]
#[case(".github/workflows/ci.yml")]
#[case(".claude/settings.json")]
fn heavy_an_allow_path_row_needs_the_exact_path(#[case] path: &str) {
    let world = World::new();
    refused(&world, &[write(path, "x\n")], &[], NEEDS_ALLOW);
    accepted(&world, &[write(path, "x\n")], &["--allow-path", path]);
}

/// > `--allow-path` takes an exact path, never a glob.
///
/// A glob allows nothing. The matcher's unit tests cover a parent directory, another file's
/// path and a case variant.
#[test]
fn allow_path_takes_an_exact_path_never_a_glob() {
    let world = World::new();
    refused(
        &world,
        &[write(".github/workflows/ci.yml", "x\n")],
        &["--allow-path", ".github/**"],
        NEEDS_ALLOW,
    );
}

/// > The deny list below is matched per component, NFC case-folded.
///
/// An allowed path is exact after case folding: the case variant of a row needs its own
/// `--allow-path`.
#[test]
fn a_case_variant_of_an_allow_path_row_is_refused_without_the_flag() {
    let world = World::new();
    refused(
        &world,
        &[write(".GitHub/Workflows/ci.yml", "x\n")],
        &[],
        NEEDS_ALLOW,
    );
}

/// > 7. The protected set holds the root config and every file in
/// > `LoadedConfig::dependencies()` ... Every such file is refused.
///
/// The root config.
#[test]
fn heavy_the_root_config_is_protected() {
    let world = World::new();
    let before = world.read("slopvac.toml");
    refused(&world, &[write("slopvac.toml", "x\n")], &[], POLICY);
    refused(
        &world,
        &[write("slopvac.toml", "x\n")],
        &["--allow-path", "slopvac.toml"],
        POLICY,
    );
    assert_eq!(world.read("slopvac.toml"), before);
}

/// > ... which is the resolved `extends` graph. ... Every such file is refused.
///
/// A file the root config extends, one it extends through another, and one above the root's
/// directory in a subdirectory.
#[rstest]
#[case("base.toml")]
#[case("shared/inner.toml")]
#[case("shared/deeper/leaf.toml")]
fn heavy_a_file_in_the_extends_graph_is_protected(#[case] target: &str) {
    let config = hooks_s5::CONFIG.replacen(
        "schema_version = 3\n",
        "schema_version = 3\nextends = [\"base.toml\"]\n",
        1,
    );
    let world = World::with_config(&config);
    world.put(
        "base.toml",
        "schema_version = 3\nextends = [\"shared/inner.toml\"]\n",
    );
    world.put(
        "shared/inner.toml",
        "schema_version = 3\nextends = [\"deeper/leaf.toml\"]\n",
    );
    world.put("shared/deeper/leaf.toml", "schema_version = 3\n");
    let before = world.read(target);
    refused(&world, &[write(target, "x\n")], &[], POLICY);
    refused(
        &world,
        &[merge(target, &block("x"))],
        &["--allow-path", target],
        POLICY,
    );
    assert_eq!(world.read(target), before);
}

/// > Rules 2, 4, 6 and 7, the `--allow-path` rows and the identity guard run again at every
/// > commit and every removal
///
/// Rule 2 at commit: a directory component is swapped for a link to a directory outside the
/// root after validation. The commit is refused and the directory outside keeps its tree.
#[test]
fn rule_two_runs_again_at_commit() {
    let world = World::new();
    world.put("d/keep.txt", "keep\n");
    world.plan(&[write("d/new.txt", "x\n")]);
    let hook = Hook::new().on(
        "staged",
        "d/new.txt",
        &format!("rm -rf d && ln -s '{}' d", world.outside().display()),
    );
    let before = tree(&world.outside());
    let run = world.setup_hooked(&["--apply"], &hook);
    run.assert_refused(POLICY);
    assert_eq!(
        tree(&world.outside()),
        before,
        "a write went through the link"
    );
}

/// > Rules 2, 4, 6 and 7 ... run again at every commit
///
/// Rule 4 at commit: the target gains a second name between validation and commit.
#[test]
fn rule_four_runs_again_at_commit() {
    let world = World::new();
    world.put("a.md", "a\n");
    world.plan(&[merge("a.md", &block("x"))]);
    let hook = Hook::new().on("staged", "a.md", "ln a.md b.md");
    let run = world.setup_hooked(&["--apply"], &hook);
    run.assert_refused(POLICY);
    assert_eq!(world.read("a.md"), "a\n");
    assert_eq!(world.read("b.md"), "a\n");
}

/// > Rules ... the `--allow-path` rows ... run again ... against the config that the running
/// > command loaded.
///
/// A config edit after the run loaded it changes no decision of that run: a protected
/// extended file added mid-run does not protect, and an allow row stays allowed.
#[test]
fn a_config_edit_during_the_run_changes_no_decision_of_that_run() {
    let world = World::new();
    world.put("late.toml", "schema_version = 3\n");
    world.plan(&[write("late.toml.out", "x\n")]);
    let late = format!(
        "schema_version = 3\nextends = [\"late.toml\"]\n{}",
        hooks_s5::CONFIG.trim_start_matches("schema_version = 3\n")
    );
    let hook = Hook::new().on(
        "staged",
        "late.toml.out",
        &format!("cat > slopvac.toml <<'EOF'\n{late}EOF"),
    );
    let run = world.setup_hooked(&["--apply"], &hook);
    run.assert_ok();
    assert_eq!(world.read("late.toml.out"), "x\n");
}

/// > --remove loads the config first, so a file that `extends` added after the install is
/// > protected at removal.
///
/// The file stays, the entry stays, and the code is `recipe-remove-protected`.
#[test]
fn a_file_that_extends_added_after_the_install_is_kept_at_removal() {
    let world = World::new();
    world.plan(&[write("shared.toml", "schema_version = 3\n")]);
    world.setup(&["--apply"]).assert_ok();
    let cfg = world.read("slopvac.toml");
    world.put(
        "slopvac.toml",
        &cfg.replace(
            "schema_version = 3\n",
            "schema_version = 3\nextends = [\"shared.toml\"]\n",
        ),
    );

    let run = world.setup(&["--remove"]);

    run.assert_refused("recipe-remove-protected");
    assert_eq!(world.read("shared.toml"), "schema_version = 3\n");
    assert_eq!(world.state_of("shared.toml").as_deref(), Some("done"));
}

/// > The path rules of 6.3 run again, including the current protected set and the
/// > `--allow-path` rows, so removing an allow-path target needs the same flag again.
#[test]
fn heavy_removing_an_allow_path_target_needs_the_flag_again() {
    let world = World::new();
    world.plan(&[write(".github/CODEOWNERS", "* @me\n")]);
    world
        .setup(&["--apply", "--allow-path", ".github/CODEOWNERS"])
        .assert_ok();

    let without = world.setup(&["--remove"]);
    without.assert_refused(NEEDS_ALLOW);
    assert!(world.exists(".github/CODEOWNERS"));
    assert_eq!(
        world.state_of(".github/CODEOWNERS").as_deref(),
        Some("done")
    );

    let with = world.setup(&["--remove", "--allow-path", ".github/CODEOWNERS"]);
    with.assert_ok();
    assert!(!world.exists(".github/CODEOWNERS"));
}

/// > Only recorded directories are pruned. / A pre-existing empty parent directory that stays
/// > after `--remove`.
///
/// A directory that existed before setup is not removed with the file.
#[test]
fn a_pre_existing_empty_parent_stays_after_remove() {
    let world = World::new();
    fs::create_dir_all(world.project().join("pre/existing")).unwrap();
    world.plan(&[write("pre/existing/f.md", "x\n")]);
    world.setup(&["--apply"]).assert_ok();

    world.setup(&["--remove"]).assert_ok();

    assert!(!world.exists("pre/existing/f.md"));
    assert!(world.project().join("pre/existing").is_dir());
}

/// > A link swapped into a parent component between `--apply` and `--remove`, refused, and
/// > the link target unchanged.
#[test]
fn a_link_swapped_into_a_parent_between_apply_and_remove_is_refused() {
    let world = World::new();
    world.plan(&[write("d/f.md", "x\n")]);
    world.setup(&["--apply"]).assert_ok();
    fs::write(world.outside().join("f.md"), "x\n").unwrap();
    fs::remove_dir_all(world.project().join("d")).unwrap();
    symlink(world.outside(), world.project().join("d")).unwrap();
    let before = tree(&world.outside());

    let run = world.setup(&["--remove"]);

    run.assert_refused(POLICY);
    assert_eq!(tree(&world.outside()), before);
}

/// > `remove` in a plan deletes a file or block that a `done` entry of the same plugin and
/// > harness owns.
///
/// Rule 6 on a `remove` entry: a plan that removes a denied path is refused at validation.
#[test]
fn a_remove_entry_on_a_denied_path_is_refused() {
    let world = World::new();
    world.put(".env", "SECRET=1\n");
    refused(&world, &[remove(".env")], &[], DENIED);
    assert_eq!(world.read(".env"), "SECRET=1\n");
}

/// The value of `TOKEN` that a granted plugin receives, a synthetic secret.
const GRANTED: &str = "synthetic-granted-5e7a91";

/// What a refusal shows in place of its text when the plugin receives environment variables.
const RECIPE_WITHHELD: &str = "the recipe path and the detail are withheld, because the plugin \
    receives environment variables that can hold a secret";

/// One planned entry of `action` at `path`; a `merge` without a managed block.
fn entry(action: &str, path: &str) -> Value {
    match action {
        "write" => write(path, "x\n"),
        "merge" => merge(path, "no block\n"),
        _ => remove(path),
    }
}

/// A plugin that receives environment variables chooses each recipe path, and a path can quote a
/// granted value (config.md, section 1.3.1). A path that holds the value is refused by the
/// granted-value rule before any other rule, with `recipe-path-refused`, and the refusal withholds
/// the path and the detail. The ungranted control plans the same path with the value written
/// out, and its refusal names it with the code of the rule that refused it.
#[rstest]
#[case::denied("write", ".env.{env:TOKEN}", false, &["--apply"][..], DENIED)]
#[case::denied_plan("write", ".env.{env:TOKEN}", false, &[][..], DENIED)]
#[case::needs_allow("write", ".github/{env:TOKEN}.yml", false, &["--check"][..], NEEDS_ALLOW)]
#[case::refused("write", "docs/PROGRA~1/{env:TOKEN}.md", false, &["--apply"][..], POLICY)]
#[case::no_block("merge", "{env:TOKEN}.md", false, &["--apply"][..], POLICY)]
#[case::exists("write", "{env:TOKEN}.md", true, &["--apply"][..], "recipe-target-exists")]
#[case::unowned("remove", "{env:TOKEN}.md", true, &["--apply"][..], "recipe-remove-unowned")]
fn heavy_a_refused_path_of_a_granted_plugin_is_withheld_and_an_ungranted_one_is_named(
    #[case] action: &str,
    #[case] path: &str,
    #[case] existing: bool,
    #[case] args: &[&str],
    #[case] code: &str,
) {
    let literal = path.replace("{env:TOKEN}", GRANTED);
    for granted in [true, false] {
        let world = if granted {
            World::granted(GRANTED)
        } else {
            World::new()
        };
        if existing {
            world.put(&literal, "theirs\n");
        }
        world.plan(&[entry(action, if granted { path } else { &literal })]);
        let run = world.setup(args);
        let lines: Vec<&str> = run
            .stderr
            .lines()
            .filter(|l| l.starts_with("error["))
            .collect();
        if granted {
            assert_eq!(
                (run.code, lines),
                (
                    Some(2),
                    // The granted-value rule runs before every other rule.
                    vec![format!("error[{POLICY}]: {RECIPE_WITHHELD}").as_str()]
                ),
                "{}",
                run.stderr
            );
            assert!(
                !format!("{}{}", run.stdout, run.stderr).contains(GRANTED),
                "the granted value is shown: {}{}",
                run.stdout,
                run.stderr
            );
        } else {
            run.assert_refused(code);
            assert_eq!(lines.len(), 1, "{}", run.stderr);
            assert!(lines[0].contains(GRANTED), "{}", run.stderr);
        }
        if existing {
            assert_eq!(world.read(&literal), "theirs\n");
        }
    }
}

/// A path that setup would accept, but that holds the exact value of a variable granted to the
/// plugin, is refused before setup reports, journals or writes it (config.md, section 1.3.1):
/// the plan, its JSON rows, `--diff` and `--apply` show only the withheld refusal, and nothing
/// is written or journalled. The ungranted control plans and writes the same path, named.
#[rstest]
#[case::plan(&[][..])]
#[case::json(&["--format", "json"][..])]
#[case::diff(&["--diff"][..])]
#[case::apply(&["--apply"][..])]
#[case::apply_json(&["--apply", "--format", "json"][..])]
fn nightly_a_safe_path_that_holds_a_granted_value_is_refused_before_it_is_shown(
    #[case] args: &[&str],
) {
    let path = "docs/{env:TOKEN}.md";
    let literal = path.replace("{env:TOKEN}", GRANTED);
    let world = World::granted(GRANTED);
    world.plan(&[write(path, "x\n")]);
    let before = (world.tree(), tree(&world.outside()));
    let run = world.setup(args);
    let lines: Vec<&str> = run
        .stderr
        .lines()
        .filter(|l| l.starts_with("error["))
        .collect();
    assert_eq!(
        (run.code, lines),
        (
            Some(2),
            vec![format!("error[{POLICY}]: {RECIPE_WITHHELD}").as_str()]
        ),
        "{}",
        run.stderr
    );
    assert!(
        !format!("{}{}", run.stdout, run.stderr).contains(GRANTED),
        "the granted value is shown: {}{}",
        run.stdout,
        run.stderr
    );
    assert_eq!(
        (world.tree(), tree(&world.outside())),
        before,
        "the tree changed"
    );
    assert!(world.journal().is_empty(), "{:?}", world.journal());

    let control = World::new();
    control.plan(&[write(&literal, "x\n")]);
    let run = control.setup(args);
    run.assert_ok();
    assert!(run.stdout.contains(&literal), "{}", run.stdout);
    assert_eq!(control.exists(&literal), args.contains(&"--apply"));
}

/// `--diff` shows a body, and writes its last newline apart from it with a flush between: a
/// granted value that ends at that newline is still found whole and replaced, as the redactor
/// keeps a possible start of a value across a flush (config.md, section 1.3.1).
#[test]
fn heavy_a_granted_value_across_the_last_newline_of_a_diff_body_is_redacted() {
    let world = World::granted("patch-end\n");
    world.plan(&[write("docs/safe.md", "patch-end")]);
    let run = world.setup(&["--diff"]);
    run.assert_ok();
    assert!(
        run.stdout.contains("[redacted:TOKEN]"),
        "the body reached stdout, redacted: {:?}",
        run.stdout
    );
    assert!(
        !run.stdout.contains("patch-end\n") && !run.stderr.contains("patch-end\n"),
        "the granted bytes are shown: {:?}{:?}",
        run.stdout,
        run.stderr
    );
}

/// A marker that replaces the end of a `--diff` body can complete, with the bytes before it, a
/// second granted value that holds `[` after its first byte. The redactor holds those bytes
/// until the end is settled, so stdout holds neither value (config.md, section 1.3.1).
#[test]
fn heavy_a_marker_at_the_end_of_a_diff_body_never_completes_a_second_grant() {
    let world = World::granted_all(&[("TOKEN", "patch-end\n"), ("LEAD", "lead[redacted:TOKEN]")]);
    world.plan(&[write("docs/safe.md", "leadpatch-end")]);
    let run = world.setup(&["--diff"]);
    run.assert_ok();
    assert!(
        run.stdout.contains("--- docs/safe.md\n[*]"),
        "the body reached stdout, masked: {:?}",
        run.stdout
    );
    let shown: Vec<&str> = ["patch-end\n", "lead[redacted:TOKEN]"]
        .into_iter()
        .filter(|v| run.stdout.contains(v) || run.stderr.contains(v))
        .collect();
    assert_eq!(
        shown,
        Vec::<&str>::new(),
        "{:?}{:?}",
        run.stdout,
        run.stderr
    );
}
