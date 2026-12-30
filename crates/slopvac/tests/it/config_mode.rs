//! The `mode` key of a `slopvac.toml` sets the mode of the inputs under it, and `--mode` on the
//! command line wins over it (`docs/contract/config.md`, section 1.3). An input under the key
//! behaves as the same input under the matching `--mode`, so each test compares the two
//! reports.
#![allow(
    clippy::expect_used,
    clippy::panic,
    reason = "test code: a panic is a failed test"
)]

use std::fs;
use std::path::Path;

use assert_cmd::Command;
use rstest::rstest;
use serde_json::Value;

use crate::support;

const BARE: &str = "schema_version = 3\n";
const COMMENTS: &str = "schema_version = 3\nmode = \"code-comments\"\n";
const PROSE: &str = "schema_version = 3\nmode = \"prose\"\n";

fn slopvac() -> Command {
    let mut cmd = Command::cargo_bin("slopvac").expect("binary builds");
    cmd.env("SLOPVAC_NO_UPDATE_CHECK", "1");
    cmd.current_dir(support::neutral_dir());
    for var in [
        "SLOPVAC_OFFLINE",
        "SLOPVAC_LOG",
        "FORCE_COLOR",
        "CLICOLOR_FORCE",
    ] {
        cmd.env_remove(var);
    }
    cmd.env("NO_COLOR", "1");
    cmd
}

/// A directory holding one source file and one Markdown file, under `config`.
fn project(config: &str) -> tempfile::TempDir {
    let dir = tempfile::tempdir().expect("tempdir");
    write(dir.path(), "a.py", "# A comment.\nx = 1\n");
    write(dir.path(), "b.md", "# Title\n\nA sentence.\n");
    write(dir.path(), "slopvac.toml", config);
    dir
}

fn write(dir: &Path, rel: &str, text: &str) {
    let path = dir.join(rel);
    fs::create_dir_all(path.parent().expect("parent")).expect("mkdir");
    fs::write(path, text).expect("write");
}

/// What a run printed: its exit code, the JSON report and standard error.
struct Run {
    code: Option<i32>,
    report: Value,
    stderr: String,
}

impl Run {
    /// The paths of the linted documents, in report order.
    fn paths(&self) -> Vec<String> {
        self.report["documents"]
            .as_array()
            .expect("documents")
            .iter()
            .map(|d| d["path"].as_str().expect("path").to_owned())
            .collect()
    }

    /// The run finished: exit 2 is an incomplete run.
    fn assert_complete(&self) {
        assert_ne!(self.code, Some(2), "incomplete run: {}", self.stderr);
    }
}

fn run(root: &Path, args: &[&str], stdin: Option<&str>) -> Run {
    let mut cmd = slopvac();
    cmd.current_dir(root)
        .args(["lint", "--format", "json"])
        .args(args);
    if let Some(text) = stdin {
        cmd.write_stdin(text);
    }
    let out = cmd.output().expect("run");
    Run {
        code: out.status.code(),
        report: serde_json::from_slice(&out.stdout).unwrap_or(Value::Null),
        stderr: String::from_utf8_lossy(&out.stderr).into_owned(),
    }
}

fn mode_line(mode: &str) -> String {
    format!("{BARE}mode = \"{mode}\"\n")
}

/// The run with the key and no flag, then the run with the flag and no key: the same report.
fn assert_key_matches_flag(mode: &str, args: &[&str], stdin: Option<&str>) -> Run {
    let keyed = project(&mode_line(mode));
    let flagged = project(BARE);
    let mut with_flag = vec!["--mode", mode];
    with_flag.extend_from_slice(args);
    let by_key = run(keyed.path(), args, stdin);
    let by_flag = run(flagged.path(), &with_flag, stdin);
    by_key.assert_complete();
    by_flag.assert_complete();
    assert_eq!(by_key.code, by_flag.code);
    assert_eq!(by_key.report, by_flag.report);
    assert_eq!(by_key.stderr, by_flag.stderr);
    by_key
}

#[test]
fn no_mode_reads_prose() {
    let dir = project(BARE);
    let got = run(dir.path(), &["."], None);
    got.assert_complete();
    assert_eq!(got.paths(), ["b.md"]);
}

#[rstest]
#[case::prose("prose", "b.md")]
#[case::code_comments("code-comments", "a.py,slopvac.toml")]
fn the_root_config_mode_behaves_as_the_flag(#[case] mode: &str, #[case] read: &str) {
    let got = assert_key_matches_flag(mode, &["."], None);
    assert_eq!(got.paths().join(","), read);
}

#[rstest]
#[case::comments_key_prose_flag(COMMENTS, "prose", "b.md")]
#[case::prose_key_comments_flag(PROSE, "code-comments", "a.py,slopvac.toml")]
fn the_flag_overrides_the_config_mode(
    #[case] config: &str,
    #[case] flag: &str,
    #[case] read: &str,
) {
    let dir = project(config);
    let got = run(dir.path(), &["--mode", flag, "."], None);
    got.assert_complete();
    assert_eq!(got.paths().join(","), read);
    // The same run over a project that sets the flag's mode, with no flag.
    let plain = project(&mode_line(flag));
    let expected = run(plain.path(), &["."], None);
    assert_eq!(got.report, expected.report);
}

/// A prose project with a nested code-comments config over `sub/`, which holds a Rust file
/// whose comment has findings and a Markdown file.
fn nested_project() -> tempfile::TempDir {
    let dir = project(BARE);
    write(dir.path(), "sub/slopvac.toml", COMMENTS);
    write(
        dir.path(),
        "sub/c.rs",
        "// This game-changer will delve into the rich tapestry of our code.\nfn main() {}\n",
    );
    write(dir.path(), "sub/d.md", "# Title\n\nA sentence.\n");
    dir
}

/// The document of `path` in the report of `run`.
fn document<'a>(run: &'a Run, path: &str) -> &'a Value {
    run.report["documents"]
        .as_array()
        .expect("documents")
        .iter()
        .find(|d| d["path"] == path)
        .unwrap_or_else(|| panic!("no document {path}: {:?}", run.paths()))
}

/// In one run, the nested config's code-comments mode reads the comments of its own files, its
/// own config file included, and the root config's prose mode reads the rest. Each document of
/// the nested config is the one that the run of its files under `--mode code-comments` reports.
///
/// PR-justified: two binary runs, about 1.2 s on a debug build. It is the regression this
/// change fixes, a nested config's `mode` read per file in a walk (config.md, section 1.3), and
/// only the binary's walk shows which files each config selects.
#[test]
fn a_nested_config_mode_applies_to_its_own_files() {
    let dir = nested_project();
    let got = run(dir.path(), &["."], None);
    got.assert_complete();
    let mut paths = got.paths();
    paths.sort();
    assert_eq!(paths, ["b.md", "sub/c.rs", "sub/slopvac.toml"]);
    let comments = run(
        dir.path(),
        &["--mode", "code-comments", "sub/c.rs", "sub/slopvac.toml"],
        None,
    );
    let findings = document(&comments, "sub/c.rs")["findings"]
        .as_array()
        .expect("findings");
    assert!(!findings.is_empty(), "{:?}", comments.report);
    for path in ["sub/c.rs", "sub/slopvac.toml"] {
        assert_eq!(document(&got, path), document(&comments, path), "{path}");
    }
}

/// Two names of one file take the mode of the config of the file they resolve to, in either
/// order: a link from the prose root to a file under the code-comments config, and a link from
/// under that config to a prose file. The run matches the one with that config's `--mode`.
///
/// PR-justified: each case runs the binary twice, about 1.1 s on a debug build. It is the
/// regression this change fixes, two names of one file selected under different modes, and the
/// run with the flag is the oracle for the whole report, which no single-run assertion matches.
#[rstest]
#[case::into_comments_link_first(["alias.rs", "sub/c.rs"], "code-comments")]
#[case::into_comments_link_last(["sub/c.rs", "alias.rs"], "code-comments")]
#[case::into_prose_link_first(["sub/alias.py", "b.md"], "prose")]
fn names_of_one_file_take_the_mode_of_its_config(#[case] operands: [&str; 2], #[case] mode: &str) {
    let dir = nested_project();
    std::os::unix::fs::symlink("sub/c.rs", dir.path().join("alias.rs")).expect("symlink");
    std::os::unix::fs::symlink("../b.md", dir.path().join("sub/alias.py")).expect("symlink");
    let by_key = run(dir.path(), &operands, None);
    let by_flag = run(
        dir.path(),
        &["--mode", mode, operands[0], operands[1]],
        None,
    );
    assert_eq!(by_key.code, by_flag.code);
    assert_eq!(by_key.report, by_flag.report);
    assert_eq!(by_key.stderr, by_flag.stderr);
}

#[rstest]
#[case::prose("prose", None, "# Title\n\nA sentence.\n")]
#[case::code_comments("code-comments", Some("python"), "# A comment.\nx = 1\n")]
fn heavy_stdin_takes_the_root_config_mode(
    #[case] mode: &str,
    #[case] language: Option<&str>,
    #[case] text: &str,
) {
    let mut args = vec!["--stdin"];
    if let Some(language) = language {
        args.extend(["--language", language]);
    }
    let got = assert_key_matches_flag(mode, &args, Some(text));
    assert_eq!(got.paths().len(), 1, "{:?}", got.report);
}

#[test]
fn stdin_under_a_comments_config_needs_a_language_as_the_flag_does() {
    let keyed = project(COMMENTS);
    let flagged = project(BARE);
    let by_key = run(keyed.path(), &["--stdin"], Some("# Title\n"));
    let by_flag = run(
        flagged.path(),
        &["--mode", "code-comments", "--stdin"],
        Some("# Title\n"),
    );
    assert_eq!(by_key.code, Some(2));
    assert_eq!(by_key.code, by_flag.code);
    // The message names the mode and what set it: the key, or the flag that was given.
    assert!(
        by_key
            .stderr
            .contains("in code-comments mode, set by the mode key of the config"),
        "{}",
        by_key.stderr
    );
    assert!(
        by_flag
            .stderr
            .contains("in code-comments mode, set by --mode"),
        "{}",
        by_flag.stderr
    );
}

#[test]
fn a_language_the_config_mode_refuses_names_the_key_not_the_flag() {
    let dir = project(COMMENTS);
    let got = run(
        dir.path(),
        &["--stdin", "--language", "markdown"],
        Some("# Title\n"),
    );
    assert_eq!(got.code, Some(2));
    assert!(
        got.stderr
            .contains("is not valid for mode code-comments, set by the mode key of the config"),
        "{}",
        got.stderr
    );
    assert!(!got.stderr.contains("--mode"), "{}", got.stderr);
}

/// A language that fits no mode is refused before a report is delivered, even when the config
/// does not load: the sentinel report stays as it was, and nothing reaches standard output.
#[test]
fn a_language_of_no_mode_is_a_usage_error_that_writes_no_report() {
    let dir = project("this is = not [valid toml\n");
    let sentinel = b"sentinel report\n";
    fs::write(dir.path().join("report.json"), sentinel).expect("sentinel");
    let out = slopvac()
        .current_dir(dir.path())
        .args([
            "lint",
            "--stdin",
            "--language",
            "not-a-language",
            "--format",
            "json",
            "--out",
            "report.json",
        ])
        .write_stdin("text\n")
        .output()
        .expect("run");
    let stderr = String::from_utf8_lossy(&out.stderr);
    assert_eq!(out.status.code(), Some(2), "{stderr}");
    assert!(stderr.contains("error[usage]"), "{stderr}");
    assert!(
        out.stdout.is_empty(),
        "{}",
        String::from_utf8_lossy(&out.stdout)
    );
    assert_eq!(
        fs::read(dir.path().join("report.json")).expect("read"),
        sentinel
    );
}

#[test]
fn the_flag_sets_the_stdin_mode_over_the_config() {
    let dir = project(COMMENTS);
    let got = run(
        dir.path(),
        &["--mode", "prose", "--stdin"],
        Some("# Title\n\nA sentence.\n"),
    );
    got.assert_complete();
    assert_eq!(got.paths().len(), 1, "{:?}", got.report);
}

/// The `mode` setting of standard input in `lint --explain-config --format json` with `args`:
/// `(value, source layer, config root)`.
fn explained_stdin_mode(root: &Path, args: &[&str], text: &str) -> (String, String, String) {
    let out = slopvac()
        .current_dir(root)
        .args(["lint", "--explain-config", "--format", "json"])
        .args(args)
        .write_stdin(text)
        .output()
        .expect("run");
    let stderr = String::from_utf8_lossy(&out.stderr);
    assert_eq!(out.status.code(), Some(0), "{stderr}");
    let doc: Value = serde_json::from_slice(&out.stdout).expect("json");
    let inputs = doc["inputs"].as_array().expect("inputs");
    assert_eq!(inputs.len(), 1, "{doc}");
    let input = &inputs[0];
    assert_eq!(input["path"], "<stdin>", "{doc}");
    let entry = input["settings"]
        .as_array()
        .expect("settings")
        .iter()
        .find(|s| s["key"] == "mode")
        .expect("mode setting");
    (
        entry["value"].as_str().expect("value").to_owned(),
        entry["source"]["layer"].as_str().expect("layer").to_owned(),
        input["config_root"]
            .as_str()
            .expect("config root")
            .to_owned(),
    )
}

/// Standard input named `sub/x.rs` takes the `mode` of `sub/slopvac.toml`, not of the working
/// directory's config, whichever of the two sets `code-comments` (config.md, section 1.3). Under a
/// `code-comments` sub config the Rust comment is linted and a run without `--language` is
/// refused; under a `prose` sub config the text is Markdown, which the working directory's
/// `code-comments` mode would refuse without `--language`.
/// PR-justified: two or three runs of the binary per case: the explanation, the run and, in the
/// code-comments case, the run without `--language`.
#[rstest]
#[case::comments_below_prose(PROSE, COMMENTS, "code-comments")]
#[case::prose_below_comments(COMMENTS, PROSE, "prose")]
fn stdin_takes_the_mode_of_its_stdin_filename_config_against_the_working_directory(
    #[case] root: &str,
    #[case] sub: &str,
    #[case] mode: &str,
) {
    let dir = tempfile::tempdir().expect("tempdir");
    write(dir.path(), "slopvac.toml", root);
    write(dir.path(), "sub/slopvac.toml", sub);
    let text =
        "// This game-changer will delve into the rich tapestry of our code.\nfn main() {}\n";
    let named = ["--stdin", "--stdin-filename", "sub/x.rs"];
    let mut args = named.to_vec();
    if mode == "code-comments" {
        args.extend(["--language", "rust"]);
    }
    let (value, layer, config_root) = explained_stdin_mode(dir.path(), &args, text);
    assert_eq!(
        (value.as_str(), layer.as_str(), config_root.as_str()),
        (mode, "project", "sub")
    );
    let got = run(dir.path(), &args, Some(text));
    got.assert_complete();
    assert_eq!(got.paths(), ["<stdin>"], "{:?}", got.report);
    let findings = document(&got, "<stdin>")["findings"]
        .as_array()
        .expect("findings")
        .len();
    assert!(findings > 0, "{:?}", got.report);
    // In the prose case `args` is `named`, so only the code-comments case has a bare run.
    if mode == "code-comments" {
        let bare = run(dir.path(), &named, Some(text));
        assert_eq!(bare.code, Some(2), "{}", bare.stderr);
        assert_eq!(bare.report, Value::Null);
        assert!(
            bare.stderr
                .contains("--language is required with --stdin in code-comments mode"),
            "{}",
            bare.stderr
        );
    }
}

/// A Python file that is a symlink to a Markdown file, and the Markdown file itself.
fn alias_project(config: &str) -> tempfile::TempDir {
    let dir = project(config);
    write(dir.path(), "real.md", "# Title\n\nA sentence.\n");
    std::os::unix::fs::symlink("real.md", dir.path().join("alias.py")).expect("symlink");
    dir
}

#[rstest]
#[case::prose_alias_first("prose", ["alias.py", "real.md"])]
#[case::prose_alias_last("prose", ["real.md", "alias.py"])]
#[case::comments_alias_first("code-comments", ["alias.py", "real.md"])]
#[case::comments_alias_last("code-comments", ["real.md", "alias.py"])]
fn heavy_named_operands_that_share_a_file_behave_as_with_the_flag(
    #[case] mode: &str,
    #[case] operands: [&str; 2],
) {
    let keyed = alias_project(&mode_line(mode));
    let flagged = alias_project(BARE);
    let by_key = run(keyed.path(), &operands, None);
    let by_flag = run(
        flagged.path(),
        &["--mode", mode, operands[0], operands[1]],
        None,
    );
    assert_eq!(by_key.code, by_flag.code);
    assert_eq!(by_key.report, by_flag.report);
    assert_eq!(by_key.stderr, by_flag.stderr);
}

/// `.` names `report.toml` as an input in code-comments mode, so the guard refuses the run and
/// leaves the file as it was. In prose mode the file is no input and the report replaces it.
#[rstest]
#[case::key("code-comments", false)]
#[case::prose_key("prose", true)]
fn the_out_guard_sees_the_inputs_of_the_mode_key(#[case] mode: &str, #[case] delivered: bool) {
    let dir = project(&mode_line(mode));
    let sentinel = b"schema_version = 3\n# sentinel\n";
    fs::write(dir.path().join("report.toml"), sentinel).expect("sentinel");
    let got = run(dir.path(), &[".", "--out", "report.toml"], None);
    let after = fs::read(dir.path().join("report.toml")).expect("read");
    if delivered {
        got.assert_complete();
        assert_ne!(after, sentinel);
    } else {
        assert_eq!(got.code, Some(2), "{}", got.stderr);
        assert!(got.stderr.contains("out-names-input"), "{}", got.stderr);
        assert_eq!(after, sentinel);
    }
}

/// The guard sees the inputs that each file's own config selects: a TOML file under the nested
/// code-comments config is an input, so the guard refuses the run and leaves it as it was; the
/// same file under the prose root is no input, and the report replaces it.
#[rstest]
#[case::under_the_comments_config("sub/report.toml", false)]
#[case::under_the_prose_root("report.toml", true)]
fn the_out_guard_sees_the_inputs_of_each_config(#[case] out: &str, #[case] delivered: bool) {
    let dir = nested_project();
    let sentinel = b"schema_version = 3\n# sentinel\n";
    fs::write(dir.path().join(out), sentinel).expect("sentinel");
    let got = run(dir.path(), &[".", "--out", out], None);
    let after = fs::read(dir.path().join(out)).expect("read");
    if delivered {
        got.assert_complete();
        assert_ne!(after, sentinel);
    } else {
        assert_eq!(got.code, Some(2), "{}", got.stderr);
        let codes: Vec<&Value> = got.report["notices"]
            .as_array()
            .expect("notices")
            .iter()
            .map(|n| &n["code"])
            .collect();
        assert_eq!(codes, ["out-names-input"], "{}", got.report);
        assert_eq!(after, sentinel);
    }
}

/// With `--mode` the guard sees the same inputs as with the key.
#[test]
fn the_out_guard_sees_the_inputs_of_the_flag() {
    let dir = project(BARE);
    let sentinel = b"schema_version = 3\n# sentinel\n";
    fs::write(dir.path().join("report.toml"), sentinel).expect("sentinel");
    let got = run(
        dir.path(),
        &["--mode", "code-comments", ".", "--out", "report.toml"],
        None,
    );
    assert_eq!(got.code, Some(2), "{}", got.stderr);
    assert!(got.stderr.contains("out-names-input"), "{}", got.stderr);
    assert_eq!(
        fs::read(dir.path().join("report.toml")).expect("read"),
        sentinel
    );
}

/// The codes of the notices of `run`, in report order.
fn notice_codes(run: &Run) -> Vec<&str> {
    run.report["notices"]
        .as_array()
        .expect("notices")
        .iter()
        .map(|n| n["code"].as_str().expect("code"))
        .collect()
}

/// A glob that matches a Markdown file under a code-comments config fails its operand, as
/// under `--mode code-comments`, but the guard still sees the inputs that the glob selected
/// under the other configs. An `--out` that names one of them refuses the run and leaves the
/// file as it was, as it did when only the root config set the mode. The prose directory sorts
/// before and after the code-comments one, so the refused match comes first or last. The
/// refused match itself stays guarded too: an `--out` that names it leaves it as it was.
#[rstest]
#[case::refused_match_last("prose", "prose/report.md")]
#[case::refused_match_first("zprose", "zprose/report.md")]
#[case::out_names_the_refused_match("prose", "sub/notes.md")]
fn a_failed_glob_still_guards_the_inputs_it_reached(#[case] prose: &str, #[case] out: &str) {
    let dir = project(BARE);
    write(dir.path(), &format!("{prose}/slopvac.toml"), PROSE);
    write(dir.path(), "sub/slopvac.toml", COMMENTS);
    write(dir.path(), "sub/notes.md", "# Notes\n\nA sentence.\n");
    if out != "sub/notes.md" {
        write(dir.path(), out, "# Report\n\nA sentinel.\n");
    }
    let before = fs::read(dir.path().join(out)).expect("read");
    let got = run(dir.path(), &["*/*.md", "--out", out], None);
    assert_eq!(got.code, Some(2), "{}", got.stderr);
    assert_eq!(fs::read(dir.path().join(out)).expect("read"), before);
    assert_eq!(notice_codes(&got), ["out-names-input"], "{}", got.report);
}

/// A walk of a code-comments root reports a nested config that does not load once, whichever
/// mode that config would set: with a Rust file beside it, and with the config file alone,
/// which a code-comments config reads. The root's files are still linted, and the `--out`
/// guard still sees the Rust file under the config that does not load.
/// PR-justified: the Rust case runs the binary twice: the walk and the guarded walk.
#[rstest]
#[case::with_rust(true)]
#[case::config_only(false)]
fn a_walk_reports_a_nested_config_that_does_not_load(#[case] rust: bool) {
    let dir = tempfile::tempdir().expect("tempdir");
    write(dir.path(), "slopvac.toml", COMMENTS);
    write(dir.path(), "a.rs", "// A comment.\nfn main() {}\n");
    if rust {
        write(dir.path(), "child/x.rs", "// A comment.\nfn main() {}\n");
    }
    write(
        dir.path(),
        "child/slopvac.toml",
        "this is = not [valid toml\n",
    );
    let got = run(dir.path(), &["."], None);
    assert_eq!(got.code, Some(2), "{}", got.stderr);
    let notices: Vec<(&str, &str)> = got.report["notices"]
        .as_array()
        .expect("notices")
        .iter()
        .map(|n| {
            (
                n["code"].as_str().expect("code"),
                n["path"].as_str().expect("path"),
            )
        })
        .collect();
    assert_eq!(
        notices,
        [("config-parse", "child/slopvac.toml")],
        "{}",
        got.report
    );
    let mut paths = got.paths();
    paths.sort();
    assert_eq!(paths, ["a.rs", "slopvac.toml"], "{}", got.report);
    if rust {
        // The walk still reaches the Rust file under the config that does not load, so the
        // guard refuses an `--out` that names it and leaves it as it was.
        let before = fs::read(dir.path().join("child/x.rs")).expect("read");
        let guarded = run(dir.path(), &[".", "--out", "child/x.rs"], None);
        assert_eq!(guarded.code, Some(2), "{}", guarded.stderr);
        assert!(
            notice_codes(&guarded).contains(&"out-names-input"),
            "{}",
            guarded.report
        );
        assert_eq!(
            fs::read(dir.path().join("child/x.rs")).expect("read"),
            before
        );
    }
}

/// A named Markdown file under a code-comments config that excludes it is excluded, with the
/// `input-excluded` notice, before the mode refuses it. The same config refuses a Markdown
/// file that it does not exclude with `input-unreadable`, as `--mode code-comments` does.
#[rstest]
#[case::excluded("sub/skip.md", true)]
#[case::excluded_and_unmapped("sub/skip.json", true)]
#[case::not_excluded("sub/keep.md", false)]
fn a_named_file_that_its_config_excludes_is_excluded_before_its_mode_refuses_it(
    #[case] path: &str,
    #[case] excluded: bool,
) {
    let dir = project(BARE);
    write(
        dir.path(),
        "sub/slopvac.toml",
        &format!("{COMMENTS}exclude = [\"skip.md\", \"skip.json\"]\n"),
    );
    write(dir.path(), "sub/skip.md", "# Title\n\nA sentence.\n");
    write(dir.path(), "sub/skip.json", "{}\n");
    write(dir.path(), "sub/keep.md", "# Title\n\nA sentence.\n");
    let got = run(dir.path(), &[path], None);
    if excluded {
        got.assert_complete();
        assert_eq!(notice_codes(&got), ["input-excluded"], "{}", got.report);
        assert!(got.paths().is_empty(), "{}", got.report);
    } else {
        assert_eq!(got.code, Some(2), "{}", got.stderr);
        assert_eq!(notice_codes(&got), ["input-unreadable"], "{}", got.report);
        assert!(got.paths().is_empty(), "{}", got.report);
    }
}

/// The `mode` setting of one input: `(path, value, source layer, source file under the config
/// root, config root)`.
type ExplainedMode = (String, String, String, Option<String>, Option<String>);

/// The `mode` setting of every input of `lint --explain-config --format json .`.
fn explained_modes(root: &Path) -> Vec<ExplainedMode> {
    let out = slopvac()
        .current_dir(root)
        .args(["lint", "--explain-config", "--format", "json", "."])
        .output()
        .expect("run");
    assert_eq!(
        out.status.code(),
        Some(0),
        "{}",
        String::from_utf8_lossy(&out.stderr)
    );
    let doc: Value = serde_json::from_slice(&out.stdout).expect("json");
    doc["inputs"]
        .as_array()
        .expect("inputs")
        .iter()
        .map(|input| {
            let entry = input["settings"]
                .as_array()
                .expect("settings")
                .iter()
                .find(|s| s["key"] == "mode")
                .expect("mode setting");
            (
                input["path"].as_str().expect("path").to_owned(),
                entry["value"].as_str().expect("value").to_owned(),
                entry["source"]["layer"].as_str().expect("layer").to_owned(),
                entry["source"]["file"].as_str().map(str::to_owned),
                input["config_root"].as_str().map(str::to_owned),
            )
        })
        .collect()
}

/// `--explain-config` shows the mode of each input and the config that set it: the nested
/// config's own `mode` for its files, and the core default for the files of the prose root.
#[test]
fn explain_config_shows_the_mode_of_each_input_and_its_origin() {
    let dir = nested_project();
    let mut modes = explained_modes(dir.path());
    modes.sort();
    let comments = |path: &str| {
        (
            path.to_owned(),
            "code-comments".to_owned(),
            "project".to_owned(),
            Some("slopvac.toml".to_owned()),
            Some("sub".to_owned()),
        )
    };
    let prose = (
        "b.md".to_owned(),
        "prose".to_owned(),
        "core".to_owned(),
        None,
        Some(".".to_owned()),
    );
    let expected = vec![prose, comments("sub/c.rs"), comments("sub/slopvac.toml")];
    assert_eq!(modes, expected);
}

/// Under `--mode` every input shows the flag, whatever its config sets.
#[test]
fn explain_config_shows_the_flag_for_every_input() {
    let dir = nested_project();
    let out = slopvac()
        .current_dir(dir.path())
        .args(["lint", "--explain-config", "--format", "json"])
        .args(["--mode", "prose", "."])
        .output()
        .expect("run");
    assert_eq!(out.status.code(), Some(0));
    let doc: Value = serde_json::from_slice(&out.stdout).expect("json");
    let inputs = doc["inputs"].as_array().expect("inputs");
    assert!(inputs.iter().any(|i| i["path"] == "sub/d.md"), "{doc}");
    for input in inputs {
        let entry = input["settings"]
            .as_array()
            .expect("settings")
            .iter()
            .find(|s| s["key"] == "mode")
            .expect("mode setting");
        assert_eq!(entry["value"], "prose", "{input}");
        assert_eq!(entry["source"]["layer"], "cli", "{input}");
    }
}

/// A plugin rule that applies in code-comments mode only, as the `acme` data plugin.
const PLUGIN_RULE: &str = r#"{"schema_version":3,"id":"c","title":"T","description":"D","rules":[{"id":"hit","name":"N","message":"Found {match}.","severity":"warning","applies_to":{"modes":["code-comments"]},"match":{"kind":"tokens","tokens":["zorbleflux"]},"citation":{"source":"s"}}]}"#;

/// A project that lists the synced and trusted data plugin `acme`, under `config`, with the
/// plugin's word in a comment of `a.py` and in `b.md`.
fn plugin_project(config: &str) -> tempfile::TempDir {
    let dir = tempfile::tempdir().expect("tempdir");
    let root = dir.path();
    write(root, "a.py", "# A zorbleflux here.\nx = 1\n");
    write(root, "b.md", "# Title\n\nA zorbleflux here.\n");
    let manifest = "schema_version = 3\nid = \"acme\"\nversion = \"1.0.0\"\nslopvac_api = 1\n\
                    kind = \"data\"\n\n[provides]\ncategories = [\"categories/c.json\"]\n";
    let archive = support::archive::targz(&[
        ("slopvac-plugin.toml", manifest.as_bytes()),
        ("categories/c.json", PLUGIN_RULE.as_bytes()),
    ]);
    fs::create_dir_all(root.join("dist")).expect("mkdir");
    fs::write(root.join("dist/acme.tar.gz"), &archive).expect("archive");
    let digest = slopvac_plugins::oci::Digest::of(&archive);
    let listed = "\n[[plugins]]\nid = \"acme\"\nsource = \"dist/acme.tar.gz\"\n";
    write(root, "slopvac.toml", &format!("{config}{listed}"));
    write(
        root,
        ".slopvac/plugins.lock",
        &format!(
            "schema_version = 3\n\n[[plugins]]\nid = \"acme\"\nkind = \"data\"\nversion = \"1.0.0\"\n\
             slopvac_api = 1\nsource = \"dist/acme.tar.gz\"\ndigest = \"{digest}\"\n"
        ),
    );
    for args in [["plugins", "sync"], ["plugins", "trust"]] {
        let mut cmd = plugin_cmd(root);
        cmd.arg("--offline").args(args);
        if args[1] == "trust" {
            cmd.arg("acme");
        }
        cmd.assert().success();
    }
    dir
}

fn plugin_cmd(root: &Path) -> Command {
    let home = root.join("home");
    let mut cmd = slopvac();
    cmd.current_dir(root)
        .env("HOME", &home)
        .env("XDG_CACHE_HOME", home.join("cache"))
        .env("XDG_CONFIG_HOME", home.join("config"))
        .env("XDG_DATA_HOME", home.join("data"))
        .env("XDG_STATE_HOME", home.join("state"))
        .env_remove("SLOPVAC_TRUST")
        .env_remove("CI");
    cmd
}

/// The rule ids of the findings of a plugin run.
fn plugin_rules(root: &Path, args: &[&str], stdin: Option<&str>) -> Vec<String> {
    let mut cmd = plugin_cmd(root);
    cmd.args(["--offline", "lint", "--format", "json"])
        .args(args);
    if let Some(text) = stdin {
        cmd.write_stdin(text);
    }
    let out = cmd.output().expect("run");
    let report: Value = serde_json::from_slice(&out.stdout).expect("report");
    assert_ne!(
        out.status.code(),
        Some(2),
        "{}",
        String::from_utf8_lossy(&out.stderr)
    );
    report["documents"]
        .as_array()
        .into_iter()
        .flatten()
        .flat_map(|d| d["findings"].as_array().into_iter().flatten())
        .filter_map(|f| f["rule_id"].as_str().map(str::to_owned))
        .collect()
}

/// The rules of the settings, not only discovery, follow the mode: a rule that applies to
/// code-comments mode fires under the key and under the flag, and in prose under neither.
#[rstest]
#[case::key(COMMENTS, &["."], true)]
#[case::flag(BARE, &["--mode", "code-comments", "."], true)]
#[case::prose_key(PROSE, &["."], false)]
#[case::prose_flag(COMMENTS, &["--mode", "prose", "."], false)]
fn heavy_a_rule_restricted_to_comments_follows_the_mode(
    #[case] config: &str,
    #[case] args: &[&str],
    #[case] fires: bool,
) {
    let dir = plugin_project(config);
    let rules = plugin_rules(dir.path(), args, None);
    assert_eq!(rules.iter().any(|r| r == "acme:c.hit"), fires, "{rules:?}");
}

#[rstest]
#[case::key(COMMENTS, &["--stdin", "--language", "python"], true)]
#[case::flag(BARE, &["--mode", "code-comments", "--stdin", "--language", "python"], true)]
#[case::prose_key(PROSE, &["--stdin", "--language", "markdown"], false)]
fn heavy_a_stdin_rule_restricted_to_comments_follows_the_mode(
    #[case] config: &str,
    #[case] args: &[&str],
    #[case] fires: bool,
) {
    let dir = plugin_project(config);
    let text = if fires {
        "# A zorbleflux here.\nx = 1\n"
    } else {
        "# Title\n\nA zorbleflux here.\n"
    };
    let rules = plugin_rules(dir.path(), args, Some(text));
    assert_eq!(rules.iter().any(|r| r == "acme:c.hit"), fires, "{rules:?}");
}

/// The rules of standard input follow the `mode` of its `--stdin-filename` config: under a
/// prose root, a nested `code-comments` config that extends it fires the comments-only rule on
/// standard input named into it.
/// PR-justified: the plugin sync and trust runs before the lint.
#[test]
fn a_stdin_rule_restricted_to_comments_follows_its_stdin_filename_config() {
    let dir = plugin_project(PROSE);
    write(
        dir.path(),
        "sub/slopvac.toml",
        "schema_version = 3\nextends = [\"../slopvac.toml\"]\nmode = \"code-comments\"\n",
    );
    let args = [
        "--stdin",
        "--stdin-filename",
        "sub/x.py",
        "--language",
        "python",
    ];
    let rules = plugin_rules(dir.path(), &args, Some("# A zorbleflux here.\nx = 1\n"));
    assert!(rules.iter().any(|r| r == "acme:c.hit"), "{rules:?}");
}

#[test]
fn heavy_a_migrated_2x_config_keeps_its_mode() {
    let dir = tempfile::tempdir().expect("tempdir");
    write(dir.path(), "a.py", "# A comment.\nx = 1\n");
    write(dir.path(), "b.md", "# Title\n\nA sentence.\n");
    write(dir.path(), "slopvac.toml", "mode = \"code-comments\"\n");
    let out = slopvac()
        .arg("migrate")
        .arg(dir.path())
        .args(["--write"])
        .output()
        .expect("run");
    assert!(
        out.status.success(),
        "{}",
        String::from_utf8_lossy(&out.stderr)
    );
    let migrated = fs::read_to_string(dir.path().join("slopvac.toml")).expect("config");
    assert!(migrated.contains("schema_version"), "{migrated}");
    let got = run(dir.path(), &["."], None);
    got.assert_complete();
    assert_eq!(got.paths(), ["a.py", "slopvac.toml"]);
}
