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
fn genre_of_a_missing_file_reports_lints_refusal() {
    let project = Project::new();
    let dir = project.case("genre", &[]);
    let (code, stdout, stderr) = run(&dir, &["genre", "gone.md"]);
    assert_eq!(
        (code, stdout.as_str(), stderr.as_str()),
        (2, "", "error[input-unreadable]: gone.md: not found\n")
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

/// What a command did with its inputs: the exit code, the inputs it reported a result for,
/// sorted, and the codes of its notices and refusals, sorted.
#[derive(Debug, PartialEq, Eq)]
struct Outcome {
    code: i32,
    inputs: Vec<String>,
    codes: Vec<String>,
}

/// `lint --format json` over `args` in `dir`.
fn lint_outcome(dir: &Path, args: &[&str]) -> Outcome {
    let mut all = vec!["lint", "--format", "json"];
    all.extend_from_slice(args);
    let (code, stdout, _) = run(dir, &all);
    let report: serde_json::Value = serde_json::from_str(&stdout).expect("a JSON report");
    let strings = |key: &str, field: &str| -> Vec<String> {
        let mut out: Vec<String> = report[key]
            .as_array()
            .expect("an array")
            .iter()
            .map(|v| v[field].as_str().expect("a string").to_owned())
            .collect();
        out.sort();
        out
    };
    Outcome {
        code,
        inputs: strings("documents", "path"),
        codes: strings("notices", "code"),
    }
}

/// `genre` over `args` in `dir`: a result line is `<path>: <genre> ...`, and each line of
/// standard error carries its code in brackets.
fn genre_outcome(dir: &Path, args: &[&str]) -> Outcome {
    let mut all = vec!["genre"];
    all.extend_from_slice(args);
    let (code, stdout, stderr) = run(dir, &all);
    let mut inputs: Vec<String> = stdout
        .lines()
        .filter(|l| !l.starts_with(' '))
        .filter_map(|l| l.split_once(": ").map(|(path, _)| path.to_owned()))
        .collect();
    inputs.sort();
    let mut codes: Vec<String> = stderr
        .lines()
        .filter_map(|l| Some(l.split_once('[')?.1.split_once(']')?.0.to_owned()))
        .collect();
    codes.sort();
    Outcome {
        code,
        inputs,
        codes,
    }
}

const CLEAN: &str = "# B\n\nText here.\n";

const COMMENTED: &str = "# A comment here.\nx = 1\n";

/// `genre` selects its inputs as `lint` does in prose mode, through lint's own selection: on
/// identical inputs both give the same exit code, report on the same inputs and give the same
/// notice and refusal codes. Each case also pins what `lint` does, so a change to both is seen.
#[rstest::rstest]
#[case::invalid_utf8_unknown_suffix_then_markdown(
    &[("b.md", CLEAN)], &[("a.nonesuch", b"\xff".as_slice())], &[], &["a.nonesuch", "b.md"],
    Outcome { code: 2, inputs: vec!["b.md".into()], codes: vec!["input-unsupported".into()] },
)]
#[case::source_file(
    &[("b.rs", "fn main() {}\n/// Title\n")], &[], &[], &["b.rs"],
    Outcome { code: 2, inputs: vec![], codes: vec!["input-unsupported".into()] },
)]
#[case::toml_file(
    &[("b.toml", "# a note\n")], &[], &[], &["b.toml"],
    Outcome { code: 2, inputs: vec![], codes: vec!["input-unsupported".into()] },
)]
#[case::invalid_utf8_markdown(
    &[("b.md", CLEAN)], &[("a.md", b"# A\n\xff\n".as_slice())], &[], &["a.md", "b.md"],
    Outcome { code: 2, inputs: vec!["b.md".into()], codes: vec!["input-not-utf8".into()] },
)]
#[case::directory(
    &[("d/a.md", CLEAN), ("d/e/c.md", CLEAN), ("d/x.nonesuch", "x\n")], &[], &[], &["d"],
    Outcome { code: 0, inputs: vec!["d/a.md".into(), "d/e/c.md".into()], codes: vec![] },
)]
#[case::prose_directory_with_source(
    &[("d/README.md", CLEAN), ("d/source.py", COMMENTED)], &[], &[], &["d"],
    Outcome { code: 0, inputs: vec!["d/README.md".into()], codes: vec![] },
)]
#[case::configured_exclusion(
    &[("slopvac.toml", "schema_version = 3\nexclude = [\"x.md\"]\n"), ("x.md", CLEAN), ("b.md", CLEAN)],
    &[], &[], &["x.md", "b.md"],
    Outcome { code: 0, inputs: vec!["b.md".into()], codes: vec!["input-excluded".into()] },
)]
#[case::symlink(
    &[("b.md", CLEAN)], &[], &[("l.md", "b.md")], &["l.md"],
    Outcome { code: 0, inputs: vec!["b.md".into()], codes: vec![] },
)]
fn heavy_genre_selects_its_inputs_as_lint_does(
    #[case] files: &[(&str, &str)],
    #[case] bytes: &[(&str, &[u8])],
    #[case] links: &[(&str, &str)],
    #[case] args: &[&str],
    #[case] lint: Outcome,
) {
    let project = Project::new();
    let dir = project.case("parity", files);
    for (name, data) in bytes {
        std::fs::write(dir.join(name), data).expect("file");
    }
    for (link, target) in links {
        std::os::unix::fs::symlink(target, dir.join(link)).expect("symlink");
    }
    assert_eq!(lint_outcome(&dir, args), lint, "lint");
    assert_eq!(genre_outcome(&dir, args), lint, "genre");
}

/// `genre` has no code-comments mode: an input whose own config sets `mode = "code-comments"`,
/// which `lint` reads for its comments, is refused and the other inputs are still classified.
/// The config of each input decides, not the root config, as in `lint`.
#[rstest::rstest]
#[case::nested_code_comments_under_prose_root(
    "prose", "code-comments", "README.md", ["d/slopvac.toml", "d/source.py"]
)]
#[case::nested_prose_under_code_comments_root(
    "code-comments", "prose", "d/README.md", ["slopvac.toml", "source.py"]
)]
fn heavy_genre_refuses_each_input_whose_own_config_sets_code_comments(
    #[case] root_mode: &str,
    #[case] nested_mode: &str,
    #[case] prose: &str,
    #[case] commented: [&str; 2],
) {
    let project = Project::new();
    let root_config = format!("schema_version = 3\nmode = \"{root_mode}\"\n");
    let nested_config = format!("schema_version = 3\nmode = \"{nested_mode}\"\n");
    // Prose mode selects the markdown of a directory; code-comments mode selects its source
    // file and its `slopvac.toml`, which have comments.
    let dir = project.case(
        "comments",
        &[
            ("slopvac.toml", root_config.as_str()),
            ("README.md", CLEAN),
            ("source.py", COMMENTED),
            ("d/slopvac.toml", nested_config.as_str()),
            ("d/README.md", CLEAN),
            ("d/source.py", COMMENTED),
        ],
    );
    let mut inputs: Vec<String> = commented.iter().map(ToString::to_string).collect();
    inputs.push(prose.to_owned());
    inputs.sort();
    assert_eq!(
        lint_outcome(&dir, &["."]),
        Outcome {
            code: 0,
            inputs,
            codes: vec![]
        },
        "lint"
    );
    let (code, stdout, stderr) = run(&dir, &["genre", "."]);
    let refusals = commented
        .iter()
        .map(|path| {
            format!(
                "error[genre-code-comments-mode]: {path}: genre classifies prose only, and the \
                 config of this file sets mode = \"code-comments\"\n"
            )
        })
        .collect::<Vec<_>>()
        .concat();
    assert_eq!((code, stderr), (2, refusals), "{stdout}");
    let classified: Vec<&str> = stdout
        .lines()
        .filter_map(|line| line.split_once(": ").map(|(path, _)| path))
        .filter(|path| !path.starts_with(' '))
        .collect();
    assert_eq!(classified, [prose], "{stdout}");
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
