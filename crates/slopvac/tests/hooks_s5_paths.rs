//! Hook wiring S5, path policy (design r3, section 6.3): what a recipe plan may name.
//!
//! Each test quotes the contract sentence it pins. The fixture plugin returns the plan the
//! test writes, and the binary applies it with `slopvac setup acme:zed --apply`. A refusal
//! test asserts exit 2, the error code on the `error[<code>]` line, and that neither the project
//! nor the directory beside it changed. A path that the plan's parse refuses has the code
//! `plugin-output-invalid`; one that the path policy refuses has `recipe-path-refused`.
#![allow(
    clippy::expect_used,
    clippy::panic,
    clippy::unwrap_used,
    reason = "test code: a panic is a failed test"
)]
#![cfg(unix)]

mod hooks_s5;

use std::fs;
use std::os::unix::fs::symlink;

use hooks_s5::{Hook, World, block, merge, remove, tree, write};
use rstest::rstest;
use serde_json::Value;

/// The code of a refusal made when the plan is parsed, before the path policy runs: rule 1,
/// the schema pattern, and the protocol's path check (plugin-protocol.md, section 5.2), which
/// also refuses most Windows names and two entries with one folded name.
const PARSE: &str = "plugin-output-invalid";

/// The code of a refusal by the path policy of section 6.3.
const POLICY: &str = "recipe-path-refused";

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
        POLICY,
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
fn a_link_as_the_last_component_is_refused_and_its_target_keeps_its_bytes() {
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
#[case("f.txt.", PARSE)]
#[case("f.txt ", PARSE)]
#[case("dir./f.txt", PARSE)]
#[case("dir /f.txt", PARSE)]
#[case("a<b.txt", PARSE)]
#[case("a>b.txt", PARSE)]
#[case("a:b.txt", PARSE)]
#[case("a\"b.txt", PARSE)]
#[case("a|b.txt", PARSE)]
#[case("a?b.txt", PARSE)]
#[case("a*b.txt", PARSE)]
#[case("d/a*b/f.txt", PARSE)]
#[case("a\u{1}b.txt", PARSE)]
#[case("a\u{7f}b.txt", PARSE)]
#[case("PROGRA~1", POLICY)]
#[case("PROGRA~1.TXT", POLICY)]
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
#[case("CON", PARSE)]
#[case("con.txt", PARSE)]
#[case("Prn.md", PARSE)]
#[case("aux", PARSE)]
#[case("NUL", PARSE)]
#[case("nul .md", POLICY)]
#[case("CONIN$", POLICY)]
#[case("conout$.log", POLICY)]
#[case("COM0", POLICY)]
#[case("com9.txt", PARSE)]
#[case("COM¹.txt", PARSE)]
#[case("COM².txt", PARSE)]
#[case("com³", PARSE)]
#[case("LPT0", POLICY)]
#[case("lpt9.x", PARSE)]
#[case("LPT¹", PARSE)]
#[case("lpt².txt", PARSE)]
#[case("LPT³.md", PARSE)]
#[case("dir/aux/x.md", PARSE)]
#[case("x/NUL.tar.gz", PARSE)]
fn a_reserved_device_name_is_refused(#[case] path: &str, #[case] code: &str) {
    let world = World::new();
    refused(&world, &[write(path, "x\n")], &[], code);
}

/// > It is matched ... against the part of the component before its first dot.
///
/// Boundary: names that only resemble a device name are written.
#[rstest]
#[case("COM10.txt")]
#[case("CONSOLE.md")]
#[case("anul.txt")]
#[case("COM.txt")]
#[case("LPT10")]
#[case(".con")]
#[case(".nul")]
#[case("com¹x.txt")]
#[case("my~file.txt")]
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
                .status()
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
#[case(".git/config")]
#[case("sub/.git/hooks/pre-commit")]
#[case("a/b/c/.git/x")]
#[case(".slopvac/x.toml")]
#[case(".husky/pre-commit")]
#[case(".githooks/pre-commit")]
#[case(".env")]
#[case(".env.local")]
#[case(".envrc")]
#[case(".pre-commit-config.yaml")]
#[case("lefthook.yml")]
fn a_refuse_row_is_refused_even_with_allow_path(#[case] path: &str) {
    let world = World::new();
    refused(&world, &[write(path, "x\n")], &[], POLICY);
    refused(
        &world,
        &[write(path, "x\n")],
        &["--allow-path", path],
        POLICY,
    );
}

/// > 6. The deny list below is matched per component, NFC case-folded.
///
/// A case variant of a `Refuse` row is refused.
#[rstest]
#[case(".GIT/config")]
#[case("sub/.Git/x")]
#[case(".HUSKY/pre-commit")]
#[case(".Env")]
#[case(".ENVRC")]
#[case("LefthooK.YML")]
#[case(".Pre-Commit-Config.YAML")]
fn a_case_variant_of_a_refuse_row_is_refused(#[case] path: &str) {
    let world = World::new();
    refused(&world, &[write(path, "x\n")], &[], POLICY);
}

/// > 6. The deny list below is matched per component
///
/// Boundary: names that share a prefix with a row, but are not that component, are written.
#[rstest]
#[case(".gitignore")]
#[case(".gitattributes")]
#[case(".envfile")]
#[case("docs/.githooks-notes.md")]
#[case("lefthook.yaml")]
#[case(".claude/other.json")]
fn a_name_that_only_shares_a_prefix_with_a_row_is_written(#[case] path: &str) {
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
#[case(".gitlab-ci.yml")]
#[case(".circleci/config.yml")]
#[case("Jenkinsfile")]
#[case("azure-pipelines.yml")]
#[case(".github/CODEOWNERS")]
#[case(".claude/settings.json")]
#[case(".claude/settings.local.json")]
#[case(".codex/config.toml")]
#[case(".kiro/hooks/on-save.json")]
#[case("opencode.json")]
#[case(".vscode/tasks.json")]
#[case(".devcontainer/devcontainer.json")]
#[case(".idea/workspace.xml")]
fn an_allow_path_row_needs_the_exact_path(#[case] path: &str) {
    let world = World::new();
    refused(&world, &[write(path, "x\n")], &[], POLICY);
    accepted(&world, &[write(path, "x\n")], &["--allow-path", path]);
}

/// > `--allow-path` takes an exact path, never a glob.
///
/// A glob, a parent directory and another file's path allow nothing.
#[rstest]
#[case(".github/**")]
#[case(".github/workflows/*.yml")]
#[case(".github")]
#[case(".github/workflows/")]
#[case(".github/workflows/other.yml")]
fn allow_path_takes_an_exact_path_never_a_glob(#[case] allow: &str) {
    let world = World::new();
    refused(
        &world,
        &[write(".github/workflows/ci.yml", "x\n")],
        &["--allow-path", allow],
        POLICY,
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
        POLICY,
    );
}

/// > 7. The protected set holds the root config and every file in
/// > `LoadedConfig::dependencies()` ... Every such file is refused.
///
/// The root config.
#[test]
fn the_root_config_is_protected() {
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
fn a_file_in_the_extends_graph_is_protected(#[case] target: &str) {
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
fn removing_an_allow_path_target_needs_the_flag_again() {
    let world = World::new();
    world.plan(&[write(".github/CODEOWNERS", "* @me\n")]);
    world
        .setup(&["--apply", "--allow-path", ".github/CODEOWNERS"])
        .assert_ok();

    let without = world.setup(&["--remove"]);
    without.assert_refused(POLICY);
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
    refused(&world, &[remove(".env")], &[], POLICY);
    assert_eq!(world.read(".env"), "SECRET=1\n");
}
