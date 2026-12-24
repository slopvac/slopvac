//! A refusal names its code once, through the typed path, and its text does not repeat it
//! (bead slopvac-8l4.23.141).
#![allow(
    clippy::expect_used,
    clippy::unwrap_used,
    reason = "test code: a panic is a failed test"
)]

use std::fs;
use std::path::Path;
use std::time::Duration;

use snapbox::cmd::{Command, cargo_bin};

const MANIFEST: &str = include_str!("../../templates/plugin/slopvac-plugin.toml");
/// More than the 2 MiB cap of a rule or category file.
const OVER_CAP: usize = 2 * 1024 * 1024 + 1;

/// What one run of the binary gave.
struct Ran {
    code: Option<i32>,
    out: String,
    err: String,
}

impl Ran {
    /// Assert the exit status, and return the run for its streams.
    fn code(self, want: i32) -> Self {
        assert_eq!(self.code, Some(want), "{}\n{}", self.out, self.err);
        self
    }

    /// Assert that `code` appears exactly once in the output, and that the first line of
    /// stdout is `error[code]: <line>`.
    fn names_once(&self, code: &str, line: &str) {
        let all = format!("{}{}", self.out, self.err);
        assert_eq!(all.matches(code).count(), 1, "{all}");
        let want = format!("error[{code}]: {line}");
        assert_eq!(self.out.lines().next(), Some(want.as_str()), "{all}");
    }
}

/// Run the binary in `root` with a clean environment.
fn slopvac(root: &Path, args: &[&str]) -> Ran {
    let home = root.join("home");
    let mut cmd = Command::new(cargo_bin!("slopvac"))
        .current_dir(root)
        .env("SLOPVAC_NO_UPDATE_CHECK", "1")
        .env("HOME", &home)
        .env("XDG_CACHE_HOME", home.join("cache"))
        .env("XDG_CONFIG_HOME", home.join("config"))
        .env("XDG_DATA_HOME", home.join("data"))
        .env("XDG_STATE_HOME", home.join("state"))
        .env("NO_COLOR", "1")
        .timeout(Duration::from_secs(60));
    for var in [
        "SLOPVAC_OFFLINE",
        "SLOPVAC_LOG",
        "SLOPVAC_TRUST",
        "CI",
        "GITHUB_ACTIONS",
    ] {
        cmd = cmd.env_remove(var);
    }
    let assert = cmd.args(args).assert();
    let output = assert.get_output();
    Ran {
        code: output.status.code(),
        out: String::from_utf8_lossy(&output.stdout).into_owned(),
        err: String::from_utf8_lossy(&output.stderr).into_owned(),
    }
}

#[test]
fn an_oversized_file_names_its_code_once() {
    let dir = tempfile::tempdir().expect("tempdir");
    let root = dir.path();
    fs::write(
        root.join("slopvac.toml"),
        "schema_version = 3\n\n[[plugins]]\nid = \"acme\"\nsource = \"plugins/acme\"\n",
    )
    .unwrap();
    let plugin = root.join("plugins/acme");
    fs::create_dir_all(plugin.join("categories")).unwrap();
    fs::write(
        plugin.join("slopvac-plugin.toml"),
        MANIFEST.replace("{id}", "acme"),
    )
    .unwrap();
    fs::write(plugin.join("categories/words.json"), " ".repeat(OVER_CAP)).unwrap();

    slopvac(root, &["validate"]).code(2).names_once(
        "rules-file-too-large",
        "plugins/acme: file is larger than 2097152 bytes",
    );
}

/// `plugins validate acme` over a new plugin whose one rule matches `pattern`.
fn validate_pattern(pattern: &str) -> Ran {
    let dir = tempfile::tempdir().expect("tempdir");
    let root = dir.path();
    fs::create_dir_all(root.join("work")).unwrap();
    let work = root.join("work");
    slopvac(&work, &["plugins", "new", "acme"]).code(0);
    let file = work.join("acme/categories/words.json");
    let text = fs::read_to_string(&file).unwrap();
    let tokens = "\"kind\": \"tokens\",\n        \"tokens\": [\"utilize\"]";
    assert!(text.contains(tokens), "{text}");
    let pattern = format!("\"kind\": \"pattern\", \"pattern\": \"{pattern}\"");
    fs::write(&file, text.replacen(tokens, &pattern, 1)).unwrap();
    slopvac(&work, &["plugins", "validate", "acme"])
}

#[test]
fn an_unbounded_scan_names_its_code_once() {
    validate_pattern("(?=[a-z]*)").code(1).names_once(
        "rules-pattern-unbounded-scan",
        "acme: the rules do not load: categories/words.json:8: a pattern repeats one item without a bound of 255 inside a lookaround at byte 0, so one match could take time quadratic in the text; bound the repeat or move it out",
    );
}

#[test]
fn unchecked_syntax_names_its_code_once() {
    validate_pattern("(?x)a").code(1).names_once(
        "rules-pattern-unchecked-syntax",
        "acme: the rules do not load: categories/words.json:8: a pattern uses the x option at byte 0, which the check for repeats that could take time quadratic in the text does not read; rewrite the pattern without it",
    );
}

#[test]
fn a_pattern_over_the_cap_names_its_code_once() {
    validate_pattern(&"a".repeat(8193)).code(1).names_once(
        "rules-pattern-too-long",
        "acme: the rules do not load: categories/words.json:8: a pattern is 8193 bytes, over the 8192-byte limit",
    );
}

/// The headline takes the code of the first problem, or `plugin-invalid` when that problem has
/// none, and never the code of a later problem.
#[test]
fn the_headline_names_the_first_problem_not_a_later_coded_one() {
    let dir = tempfile::tempdir().expect("tempdir");
    let root = dir.path();
    fs::create_dir_all(root.join("work")).unwrap();
    let work = root.join("work");
    slopvac(&work, &["plugins", "new", "acme"]).code(0);
    let file = work.join("acme/categories/words.json");
    let text = fs::read_to_string(&file).unwrap();
    let start = text
        .find("    {\n      \"id\": \"utilize\"")
        .expect("the rule");
    let end = text.rfind("\n  ]").expect("the end of the rules");
    let rule = &text[start..end];
    let tokens = "\"kind\": \"tokens\",\n        \"tokens\": [\"utilize\"]";
    let long = rule
        .replace("\"id\": \"utilize\"", "\"id\": \"long\"")
        .replacen(
            tokens,
            &format!(
                "\"kind\": \"pattern\", \"pattern\": \"{}\"",
                "a".repeat(8193)
            ),
            1,
        );
    let rules = format!("{rule},\n{rule},\n{long}");
    fs::write(&file, format!("{}{rules}{}", &text[..start], &text[end..])).unwrap();

    let ran = slopvac(&work, &["plugins", "validate", "acme"]).code(1);
    let all = format!("{}{}", ran.out, ran.err);
    assert_eq!(
        ran.out.lines().next(),
        Some(
            "error[plugin-invalid]: acme: the rules do not load: categories/words.json:8: duplicate rule id; categories/words.json:48: a pattern is 8193 bytes, over the 8192-byte limit"
        ),
        "{all}"
    );
    assert!(!all.contains("rules-pattern-too-long"), "{all}");
}
