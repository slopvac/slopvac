//! The messages of the lint backend and of the owner commands: the text that reaches the user
//! keeps the bytes that main printed.
//!
//! The expected bytes of the behaviour tests were taken from the `slopvac` binary built on
//! main, run with a cleared environment, `NO_COLOR=1` and fixed `USER`, `LOGNAME`, `USERNAME`,
//! `HOSTNAME` and `HOME`. A file name in a message is shown relative to the working directory.
#![allow(
    clippy::expect_used,
    clippy::panic,
    reason = "test code: a panic is a failed test"
)]

use std::path::Path;
use std::time::Duration;

use snapbox::cmd::{Command, cargo_bin};

/// A project directory as the scenarios on main had it: `slopvac.toml` with `schema_version = 3`
/// at the top, and one directory below it for each case.
struct Project {
    root: tempfile::TempDir,
}

impl Project {
    fn new() -> Self {
        let root = tempfile::tempdir().expect("temp dir");
        std::fs::write(root.path().join("slopvac.toml"), "schema_version = 3\n").expect("config");
        Self { root }
    }

    /// A case directory with `files` in it.
    fn case(&self, name: &str, files: &[(&str, &str)]) -> std::path::PathBuf {
        let dir = self.root.path().join(name);
        std::fs::create_dir_all(&dir).expect("case dir");
        for (file, text) in files {
            let path = dir.join(file);
            std::fs::create_dir_all(path.parent().expect("parent")).expect("parent dir");
            std::fs::write(path, text).expect("file");
        }
        dir
    }
}

/// Run `slopvac` in `dir` with the environment of the scenarios, and return the exit code,
/// standard output and standard error.
fn run(dir: &Path, args: &[&str]) -> (i32, String, String) {
    run_with(dir, args, &[])
}

/// `run` with extra environment variables.
fn run_with(dir: &Path, args: &[&str], env: &[(&str, &str)]) -> (i32, String, String) {
    let home = dir.join("home");
    let out = Command::new(cargo_bin!("slopvac"))
        .env_clear()
        .env("PATH", std::env::var_os("PATH").unwrap_or_default())
        .env("HOME", home)
        .env("USER", "u")
        .env("LOGNAME", "u")
        .env("USERNAME", "u")
        .env("HOSTNAME", "h")
        .env("NO_COLOR", "1")
        .env("SLOPVAC_NO_UPDATE_CHECK", "1")
        .envs(env.iter().copied())
        .current_dir(dir)
        .args(args)
        .timeout(Duration::from_secs(60))
        .output()
        .expect("slopvac runs");
    (
        out.status.code().expect("exit code"),
        String::from_utf8(out.stdout).expect("utf8 stdout"),
        String::from_utf8(out.stderr).expect("utf8 stderr"),
    )
}

const SUMMARY: &str =
    "FAIL: 0 documents, 0 errors, 0 warnings, 0 suggestions, 1 notice, 0 words\nscore 100.0, -\n";
const BODY_PASS: &str =
    "a.md: PASS, 0 errors, 0 warnings, 0 suggestions, 0 notices, 4 words\na.md: score 100.0, -\n";
const SUMMARY_ONE: &str =
    "FAIL: 1 document, 0 errors, 0 warnings, 0 suggestions, 1 notice, 4 words\nscore 100.0, -\n";

#[test]
fn a_2x_config_is_refused_with_the_migrate_help_once() {
    let project = Project::new();
    let dir = project.case(
        "legacy",
        &[
            ("slopvac.toml", "mode = \"prose\"\n"),
            ("a.md", "# T\n\nSome words here.\n"),
        ],
    );
    let (code, stdout, stderr) = run(&dir, &["lint", "a.md"]);
    assert_eq!(code, 2);
    assert_eq!(
        stdout,
        format!(
            "{SUMMARY}notice[config-legacy-version]: this file has no `schema_version`, so it is a 2.x config --> slopvac.toml:1:1; help: run `slopvac migrate` to convert it\n"
        )
    );
    assert_eq!(
        stderr,
        "error[config-legacy-version]: this file has no `schema_version`, so it is a 2.x config\n --> slopvac.toml:1:1\nhelp: run `slopvac migrate` to convert it\n"
    );
}

#[test]
fn a_denied_front_matter_field_is_reported_by_place_and_key_path_only() {
    let project = Project::new();
    let dir = project.case(
        "block",
        &[
            (
                "a.md",
                "---\nslopvac:\n  v: 3\n  locale: PRIVATE_SENTINEL\n---\n# Title\n\nSome words here.\n",
            ),
            (
                "slopvac.toml",
                "schema_version = 3\n\n[frontmatter]\nallow = [\"locale\"]\n",
            ),
        ],
    );
    let (code, stdout, stderr) = run(&dir, &["lint", "a.md"]);
    assert_eq!(code, 2);
    assert_eq!(
        stdout,
        format!(
            "{SUMMARY_ONE}{BODY_PASS}notice[config-invalid-value]: a.md:4:11: /slopvac/locale\n"
        )
    );
    assert_eq!(
        stderr,
        "error[config-invalid-value]: a.md:4:11: /slopvac/locale\n"
    );
}

#[test]
fn directives_over_the_cap_are_refused_with_the_limit_after_the_key_path() {
    let project = Project::new();
    let text = format!(
        "# T\n\nSome words here.\n\n{}",
        "<!-- slopvac: locale=en-GB -->\n".repeat(1_100)
    );
    let dir = project.case("cap", &[("a.md", &text)]);
    let (code, stdout, stderr) = run(&dir, &["lint", "a.md"]);
    assert_eq!(code, 2);
    assert_eq!(
        stdout,
        format!(
            "{SUMMARY_ONE}{BODY_PASS}notice[config-invalid-value]: a.md:995:14: /directive: the list holds more than 2090 entries\n"
        )
    );
    assert_eq!(
        stderr,
        "error[config-invalid-value]: a.md:995:14: /directive: the list holds more than 2090 entries\n"
    );
}

#[test]
fn a_file_kind_the_run_does_not_lint_is_skipped_with_its_reason() {
    let project = Project::new();
    let dir = project.case("src", &[("a.xyz", "x\n")]);
    let (code, stdout, stderr) = run(&dir, &["lint", "a.xyz"]);
    assert_eq!(code, 2);
    assert_eq!(
        stdout,
        format!("{SUMMARY}notice[input-unsupported]: a.xyz: not a file kind this run lints\n")
    );
    assert_eq!(
        stderr,
        "error[input-unsupported]: a.xyz: not a file kind this run lints\n"
    );
}

const UNSUPPORTED_SOURCE: &str = "a.xyz: unsupported source language for '.xyz'; supported extensions: .bash, .c, .cc, .cjs, .clj, .cljs, .cpp, .cs, .css, .cxx, .dart, .ex, .exs, .fs, .fsx, .go, .h, .hh, .hpp, .hs, .hxx, .java, .jl, .js, .jsx, .kt, .kts, .less, .lua, .mjs, .php, .pl, .pm, .proto, .ps1, .psm1, .py, .pyi, .pyw, .r, .rb, .rs, .scala, .scss, .sh, .swift, .ts, .tsx, .zsh";

#[test]
fn an_unsupported_source_file_is_refused_with_the_supported_extensions() {
    let project = Project::new();
    let dir = project.case("src", &[("a.xyz", "x\n")]);
    let (code, stdout, stderr) = run(&dir, &["lint", "--mode", "code-comments", "a.xyz"]);
    assert_eq!(code, 2);
    assert_eq!(
        stdout,
        format!("{SUMMARY}notice[input-unreadable]: {UNSUPPORTED_SOURCE}\n")
    );
    assert_eq!(
        stderr,
        format!("error[input-unreadable]: {UNSUPPORTED_SOURCE}\n")
    );
}

#[test]
fn an_incomplete_check_names_the_document_and_the_notice_code_before_the_notice_text() {
    let project = Project::new();
    let dir = project.case("rst", &[("a.rst", "Title\n=====\n\ntext\n")]);
    // A directory is never an executable file, so the converter is reported missing. The
    // message does not name the path.
    let converter = project.root.path().to_str().expect("utf-8 temp dir");
    let (code, stdout, stderr) = run_with(
        &dir,
        &["lint", "a.rst"],
        &[("SLOPVAC_RST_CONVERTER", converter)],
    );
    assert_eq!(code, 2);
    assert_eq!(
        stderr,
        format!("error[check-incomplete]: a.rst: rst-converter-missing: {RST_MISSING}\n")
    );
    assert_eq!(
        stdout,
        format!(
            "{SUMMARY_ONE_FAIL}a.rst: FAIL, 0 errors, 0 warnings, 0 suggestions, 1 notice, 0 words\na.rst: score 100.0, -\na.rst: UNCHECKED [rst-converter-missing] {RST_MISSING}\na.rst: incomplete check: {RST_MISSING}\n"
        )
    );
}

const RST_MISSING: &str = "RST target(s) skipped: rst2html or rst2html.py not found on PATH (a.rst); install with `pip install docutils`. slopvac 3.0 reads RST through a Python interpreter that can import docutils 0.21 or later (SLOPVAC_RST_CONVERTER is unusable: it is not an executable file). Set SLOPVAC_RST_CONVERTER to an absolute interpreter path to choose one.";
const SUMMARY_ONE_FAIL: &str =
    "FAIL: 1 document, 0 errors, 0 warnings, 0 suggestions, 1 notice, 0 words\nscore 100.0, -\n";

#[rstest::rstest]
#[case::unreadable(
    &[],
    &["terms", "list", "--files", "adir"],
    "error[terms-io]: cannot read adir: input refused: not a regular file\n"
)]
#[case::empty_entry(
    &[("entry.toml", "schema_version = 3\n\n[[terms]]\nterm = \"\"\n")],
    &["terms", "list", "--files", "entry.toml"],
    "error[terms-entry]: entry.toml: entry 1 has an empty `term`\n"
)]
#[case::duplicate_entry(
    &[("dup.toml", "schema_version = 3\n\n[[terms]]\nterm = \"Foo\"\n\n[[terms]]\nterm = \"Foo\"\n")],
    &["terms", "list", "--files", "dup.toml"],
    "error[terms-entry]: dup.toml: entry 2 is a duplicate\n"
)]
#[case::schema_version(
    &[("v.toml", "schema_version = 2\n")],
    &["terms", "list", "--files", "v.toml"],
    "error[terms-schema-version]: v.toml: `schema_version` is not supported, expected the integer 3. Run `slopvac migrate` to move an older file to 3.0\n"
)]
#[case::newer_schema_version(
    &[("v.toml", "schema_version = 9\n")],
    &["terms", "list", "--files", "v.toml"],
    "error[terms-schema-version]: v.toml: `schema_version` is newer than this slopvac reads; this build reads 3\nhelp: download the latest slopvac release from https://github.com/slopvac/slopvac/releases\n"
)]
#[case::unknown_key(
    &[("k.toml", "schema_version = 3\nfoo = 1\n")],
    &["terms", "list", "--files", "k.toml"],
    "error[terms-unknown-key]: k.toml: unknown top-level key; only the schema's keys and keys that start with `x-` are allowed\n"
)]
#[case::missing_terms_array(
    &[("m.toml", "schema_version = 3\n")],
    &["terms", "list", "--files", "m.toml"],
    "error[terms-parse]: cannot parse m.toml: missing `terms` array; use `terms = []` for an empty list\n"
)]
fn a_terms_file_that_is_refused_reports_the_code_of_its_failure(
    #[case] files: &[(&str, &str)],
    #[case] args: &[&str],
    #[case] expected: &str,
) {
    let project = Project::new();
    let dir = project.case("terms", files);
    std::fs::create_dir_all(dir.join("adir")).expect("directory");
    let (code, stdout, stderr) = run(&dir, args);
    assert_eq!((code, stdout.as_str(), stderr.as_str()), (2, "", expected));
}

#[test]
fn genre_of_a_missing_file_reports_genre_failed_with_the_file_as_typed() {
    let project = Project::new();
    let dir = project.case("genre", &[]);
    let (code, stdout, stderr) = run(&dir, &["genre", "gone.md"]);
    assert_eq!(
        (code, stdout.as_str(), stderr.as_str()),
        (2, "", "error[genre-failed]: gone.md: entity not found\n")
    );
}

/// An HTML file has no front matter, so a block that opens it does not assign a genre.
#[test]
fn genre_ignores_a_front_matter_shaped_block_in_an_html_file() {
    let project = Project::new();
    let block = "---\nslopvac:\n  v: 3\n  genre: internal\n---\n<p>x</p>\n";
    let dir = project.case("genre-html", &[("a.html", block), ("b.md", block)]);
    let (code, stdout, stderr) = run(&dir, &["genre", "a.html"]);
    assert_eq!((code, stderr.as_str()), (0, ""), "{stdout}");
    assert!(stdout.starts_with("a.html: consumer (default)"), "{stdout}");
    let (code, stdout, _) = run(&dir, &["genre", "b.md"]);
    assert_eq!(code, 0, "{stdout}");
    assert!(stdout.starts_with("b.md: internal (explicit)"), "{stdout}");
}

/// `genre` classifies an input as `lint` does: a source file, a TOML file and a file of no
/// known kind are refused with `input-unsupported`, where they were once read as Markdown.
#[rstest::rstest]
#[case::rust("b.rs", "fn main() {}\n/// Title\n/// =====\n")]
#[case::toml("b.toml", "# a note\n")]
#[case::unknown("b.nonesuch", "Title\n=====\n")]
fn genre_refuses_an_input_that_lint_refuses(#[case] name: &str, #[case] text: &str) {
    let project = Project::new();
    let dir = project.case("genre-kind", &[(name, text)]);
    let (code, stdout, stderr) = run(&dir, &["genre", name]);
    let expected = format!("error[input-unsupported]: {name}: not a file kind this run lints\n");
    assert_eq!(
        (code, stdout.as_str(), stderr.as_str()),
        (2, "", expected.as_str())
    );
}

#[test]
fn setup_refuses_a_skill_file_that_slopvac_does_not_manage() {
    let project = Project::new();
    let dir = project.case("s1", &[(".claude/skills/slopvac-prose/SKILL.md", "mine\n")]);
    let (code, stdout, stderr) = run(&dir, &["setup", "claude"]);
    assert_eq!(
        (code, stdout.as_str(), stderr.as_str()),
        (
            2,
            "",
            "error[steering-not-managed]: .claude/skills/slopvac-prose/SKILL.md is not a slopvac-managed file; move it aside to install it\n"
        )
    );
}

#[cfg(unix)]
#[test]
fn setup_refuses_a_steering_directory_that_links_outside_the_project() {
    let project = Project::new();
    std::fs::create_dir_all(project.root.path().join("outside")).expect("outside");
    let dir = project.case("p2", &[]);
    std::os::unix::fs::symlink("../outside", dir.join(".claude")).expect("link");
    let (code, stdout, stderr) = run(&dir, &["setup", "claude"]);
    assert_eq!(
        (code, stdout.as_str(), stderr.as_str()),
        (
            2,
            "",
            "error[steering-unsafe-target]: unsafe steering target: <external>/SKILL.md\n"
        )
    );
}
