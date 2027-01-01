//! `slopvac plugins new`, `validate` and `test` through the installed binary: the files that
//! `new` writes, the exit codes of each command and the codes of their refusals
//! (plugins.md, section 8).
#![allow(
    clippy::expect_used,
    clippy::unwrap_used,
    reason = "test code: a panic is a failed test"
)]

#[cfg(target_os = "linux")]
use slopvac_fs::fork_fence::FencedCommand as _;
use std::fs;
use std::path::{Path, PathBuf};
use std::time::Duration;

use snapbox::cmd::{Command, cargo_bin};

/// A working directory and per-user directories that belong to one test.
struct Sandbox {
    dir: tempfile::TempDir,
}

/// What one run of the binary gave.
struct Ran {
    code: Option<i32>,
    out: String,
    err: String,
}

impl Ran {
    /// Assert the exit code, and return the run for its streams.
    fn code(self, want: i32) -> Self {
        assert_eq!(
            self.code,
            Some(want),
            "stdout:\n{}\nstderr:\n{}",
            self.out,
            self.err
        );
        self
    }
}

impl Sandbox {
    fn new() -> Self {
        let dir = tempfile::tempdir().expect("tempdir");
        fs::create_dir_all(dir.path().join("work")).unwrap();
        Self { dir }
    }

    fn work(&self) -> PathBuf {
        self.dir.path().join("work")
    }

    fn plugins(&self, args: &[&str]) -> Ran {
        let home = self.dir.path().join("home");
        let mut cmd = Command::new(cargo_bin!("slopvac"))
            .current_dir(self.work())
            .env("SLOPVAC_NO_UPDATE_CHECK", "1")
            .env("HOME", &home)
            .env("XDG_CACHE_HOME", home.join("cache"))
            .env("XDG_CONFIG_HOME", home.join("config"))
            .env("XDG_DATA_HOME", home.join("data"))
            .env("XDG_STATE_HOME", home.join("state"))
            .env("NO_COLOR", "1")
            .timeout(Duration::from_secs(60));
        // `GITHUB_ACTIONS` would escape stderr for the job log, so a CI runner keeps it out too.
        for var in [
            "SLOPVAC_OFFLINE",
            "SLOPVAC_LOG",
            "SLOPVAC_TRUST",
            "CI",
            "GITHUB_ACTIONS",
        ] {
            cmd = cmd.env_remove(var);
        }
        let assert = cmd.arg("plugins").args(args).assert();
        let output = assert.get_output();
        Ran {
            code: output.status.code(),
            out: String::from_utf8_lossy(&output.stdout).into_owned(),
            err: String::from_utf8_lossy(&output.stderr).into_owned(),
        }
    }

    /// A plugin `acme` at `work/acme` made by `plugins new`.
    fn new_plugin(&self) -> PathBuf {
        self.plugins(&["new", "acme"]).code(0);
        self.work().join("acme")
    }
}

/// The category file that `plugins new` writes.
fn category(plugin: &Path) -> PathBuf {
    plugin.join("categories/words.json")
}

/// Replace `from` with `to` in the file at `path`.
fn edit(path: &Path, from: &str, to: &str) {
    let text = fs::read_to_string(path).unwrap();
    assert!(text.contains(from), "{} lacks {from:?}", path.display());
    fs::write(path, text.replacen(from, to, 1)).unwrap();
}

/// Add `line` to the top-level table of the plugin's manifest.
fn manifest_line(plugin: &Path, line: &str) {
    edit(
        &plugin.join("slopvac-plugin.toml"),
        "kind = \"data\"\n",
        &format!("kind = \"data\"\n{line}\n"),
    );
}

/// Add one `provides` entry of `kind` to the manifest, naming `rel`, and write `text` there.
fn provide(plugin: &Path, kind: &str, rel: &str, text: &str) {
    edit(
        &plugin.join("slopvac-plugin.toml"),
        "[provides]\n",
        &format!("[provides]\n{kind} = [\"{rel}\"]\n"),
    );
    let path = plugin.join(rel);
    fs::create_dir_all(path.parent().unwrap()).unwrap();
    fs::write(path, text).unwrap();
}

#[test]
fn a_new_plugin_validates_and_its_tests_pass() {
    let sandbox = Sandbox::new();
    let ran = sandbox.plugins(&["new", "acme"]).code(0);
    assert!(
        ran.out.contains("wrote acme/slopvac-plugin.toml"),
        "{}",
        ran.out
    );
    assert!(
        ran.out.contains("next: slopvac plugins test acme"),
        "{}",
        ran.out
    );
    let plugin = sandbox.work().join("acme");
    let manifest = fs::read_to_string(plugin.join("slopvac-plugin.toml")).unwrap();
    assert!(manifest.contains("id = \"acme\""), "{manifest}");
    assert!(manifest.contains("kind = \"data\""), "{manifest}");
    assert!(plugin.join("CHANGELOG.md").is_file());
    let ran = sandbox.plugins(&["validate", "acme"]).code(0);
    assert_eq!(ran.out, "acme 0.1.0 (data) is valid; rules: 1.\n");
    sandbox.plugins(&["test", "acme"]).code(0);
}

#[test]
fn validate_and_test_default_to_the_working_directory() {
    let sandbox = Sandbox::new();
    sandbox.plugins(&["new", "here", "--dir", "."]).code(0);
    assert!(sandbox.work().join("slopvac-plugin.toml").is_file());
    sandbox.plugins(&["validate"]).code(0);
    sandbox.plugins(&["test"]).code(0);
}

#[test]
fn the_authoring_commands_ignore_a_malformed_config_around_the_plugin() {
    let sandbox = Sandbox::new();
    fs::write(
        sandbox.dir.path().join("slopvac.toml"),
        "schema_version = [\n",
    )
    .unwrap();
    fs::write(sandbox.work().join("slopvac.toml"), "not toml at all [\n").unwrap();
    sandbox.plugins(&["new", "acme"]).code(0);
    sandbox.plugins(&["validate", "acme"]).code(0);
    sandbox.plugins(&["test", "acme"]).code(0);
}

#[test]
fn new_refuses_a_directory_that_holds_files_and_writes_nothing() {
    let sandbox = Sandbox::new();
    let target = sandbox.work().join("acme");
    fs::create_dir_all(&target).unwrap();
    fs::write(target.join("notes.md"), "mine\n").unwrap();
    let ran = sandbox.plugins(&["new", "acme"]).code(2);
    assert!(
        ran.err.starts_with("error[plugin-dir-exists]: "),
        "{}",
        ran.err
    );
    let names: Vec<_> = fs::read_dir(&target)
        .unwrap()
        .map(|e| e.unwrap().file_name())
        .collect();
    assert_eq!(names, ["notes.md"]);
}

/// A destination that is a link is not an empty directory, even when its target is one, and
/// `new` writes nothing through it.
#[cfg(unix)]
#[test]
fn new_refuses_a_destination_that_is_a_link_and_leaves_its_target_alone() {
    let sandbox = Sandbox::new();
    let target = sandbox.dir.path().join("elsewhere");
    fs::create_dir(&target).unwrap();
    std::os::unix::fs::symlink(&target, sandbox.work().join("acme")).unwrap();
    let ran = sandbox.plugins(&["new", "acme"]).code(2);
    assert!(
        ran.err.starts_with("error[plugin-dir-exists]: "),
        "{}",
        ran.err
    );
    assert_eq!(fs::read_dir(&target).unwrap().count(), 0);
    assert!(
        fs::symlink_metadata(sandbox.work().join("acme"))
            .unwrap()
            .file_type()
            .is_symlink()
    );
}

/// Each kind that `plugins new --help` offers creates a plugin: a kind that `new` refuses is
/// hidden from the possible values that help lists, and the rendered help lists the same values.
#[test]
fn every_kind_that_help_offers_is_created() {
    let tree = slopvac_cli::cli::command();
    let new = tree
        .find_subcommand("plugins")
        .and_then(|p| p.find_subcommand("new"))
        .unwrap();
    let kind = new.get_arguments().find(|a| a.get_id() == "kind").unwrap();
    let offered: Vec<String> = kind
        .get_possible_values()
        .into_iter()
        .filter(|v| !v.is_hide_set())
        .map(|v| v.get_name().to_owned())
        .collect();
    assert_ne!(offered, Vec::<String>::new());
    let help = Sandbox::new().plugins(&["new", "--help"]).code(0).out;
    let listed = help
        .split_once("[possible values: ")
        .and_then(|(_, rest)| rest.split_once(']'))
        .map(|(values, _)| values.split(", ").collect::<Vec<_>>());
    assert_eq!(
        listed,
        Some(offered.iter().map(String::as_str).collect()),
        "{help}"
    );
    for name in offered {
        let sandbox = Sandbox::new();
        sandbox.plugins(&["new", "acme", "--kind", &name]).code(0);
    }
}

#[rstest::rstest]
#[case::reserved(&["new", "core"], "plugin-id-invalid")]
#[case::not_a_slug(&["new", "Acme"], "plugin-id-invalid")]
#[case::code_kind(&["new", "acme", "--kind", "code"], "plugin-kind-unsupported")]
fn new_refuses_what_it_cannot_create(#[case] args: &[&str], #[case] code: &str) {
    let sandbox = Sandbox::new();
    let ran = sandbox.plugins(args).code(2);
    assert!(
        ran.err.starts_with(&format!("error[{code}]: ")),
        "{}",
        ran.err
    );
    assert_eq!(fs::read_dir(sandbox.work()).unwrap().count(), 0);
}

#[rstest::rstest]
#[case::validate("validate")]
#[case::test("test")]
fn a_missing_directory_cannot_be_checked(#[case] command: &str) {
    let sandbox = Sandbox::new();
    let ran = sandbox.plugins(&[command, "absent"]).code(2);
    assert!(
        ran.err.starts_with("error[plugin-dir-unreadable]: "),
        "{}",
        ran.err
    );
}

#[test]
fn validate_exits_1_for_a_plugin_whose_manifest_breaks_the_contract() {
    let sandbox = Sandbox::new();
    let plugin = sandbox.new_plugin();
    // A code plugin needs a `[plugin]` table (K3).
    edit(
        &plugin.join("slopvac-plugin.toml"),
        "kind = \"data\"",
        "kind = \"code\"",
    );
    let ran = sandbox.plugins(&["validate", "acme"]).code(1);
    assert!(
        ran.out.starts_with("error[") && ran.out.contains("acme: "),
        "{}",
        ran.out
    );
}

/// A `pos` rule that does not load is refused with the code of its cause and where the file
/// writes the fault: the rule's `id` for a group the pattern lacks, the rule's `pos` key for an
/// entry that breaks the schema.
#[rstest::rstest]
#[case::group_the_pattern_lacks(
    r#"[{"group": "nope", "tags": ["VB"]}]"#,
    "rules-pos-group-unknown",
    "\"id\": \"utilize\""
)]
#[case::tags_and_not_tags(
    r#"[{"group": "w", "tags": ["VB"], "not_tags": ["NN"]}]"#,
    "plugin-invalid",
    "\"pos\""
)]
#[case::skip_without_token(
    r#"[{"group": "w", "skip": ["RB"], "tags": ["VB"]}]"#,
    "plugin-invalid",
    "\"pos\""
)]
#[case::unknown_tag(r#"[{"group": "w", "tags": ["XX"]}]"#, "plugin-invalid", "\"pos\"")]
fn validate_reports_a_pos_refusal_with_its_code_where_the_file_writes_it(
    #[case] pos: &str,
    #[case] code: &str,
    #[case] at: &str,
) {
    let sandbox = Sandbox::new();
    let plugin = sandbox.new_plugin();
    edit(
        &category(&plugin),
        "\"kind\": \"tokens\",\n        \"tokens\": [\"utilize\"]",
        &format!(
            "\"kind\": \"pattern\",\n        \"pattern\": \"\\\\b(?<w>utilize)\\\\b\",\n        \"pos\": {pos}"
        ),
    );
    let text = fs::read_to_string(category(&plugin)).unwrap();
    let (line, written) = text
        .lines()
        .enumerate()
        .find(|(_, l)| l.trim_start().starts_with(at))
        .unwrap();
    let place = if at == "\"pos\"" {
        let column = written.len() - written.trim_start().len() + 1;
        format!("categories/words.json:{}:{column}:", line + 1)
    } else {
        format!("categories/words.json:{}:", line + 1)
    };

    let ran = sandbox.plugins(&["validate", "acme"]).code(1);

    assert!(
        ran.out.starts_with(&format!("error[{code}]: ")) && ran.out.contains(&place),
        "want {code} at {place}:\n{}",
        ran.out
    );
}

/// Make `plugin` a code plugin whose `command` is `run`.
fn make_code(plugin: &Path) {
    let manifest = plugin.join("slopvac-plugin.toml");
    edit(&manifest, "kind = \"data\"", "kind = \"code\"");
    let text = fs::read_to_string(&manifest).unwrap();
    fs::write(
        &manifest,
        format!(
            "{text}\n[plugin]\nnetwork = false\nhooks = []\nfeatures = {{ required = [], optional = [] }}\ncommand = \"run\"\n"
        ),
    )
    .unwrap();
}

#[test]
fn validate_exits_1_for_a_command_that_the_plugin_does_not_hold() {
    let sandbox = Sandbox::new();
    let plugin = sandbox.new_plugin();
    make_code(&plugin);
    let ran = sandbox.plugins(&["validate", "acme"]).code(1);
    assert!(
        ran.out.starts_with("error[plugin-input-missing]: ") && ran.out.contains("run"),
        "{}",
        ran.out
    );
    fs::write(plugin.join("run"), "#!/bin/sh\n").unwrap();
    sandbox.plugins(&["validate", "acme"]).code(0);
}

#[test]
fn validate_refuses_an_unlistable_tree_for_a_code_plugin_without_its_command() {
    let sandbox = Sandbox::new();
    let plugin = sandbox.new_plugin();
    make_code(&plugin);
    // A literal path keeps the load from listing the plugin.
    edit(
        &plugin.join("slopvac-plugin.toml"),
        "categories/*.json",
        "categories/words.json",
    );
    // Past the entry limit the listing fails; the load never lists a plugin with no globs.
    let bulk = plugin.join("bulk");
    fs::create_dir(&bulk).unwrap();
    for i in 0..1100 {
        fs::write(bulk.join(format!("f{i}")), "").unwrap();
    }
    let ran = sandbox.plugins(&["validate", "acme"]).code(1);
    assert!(ran.out.contains("plugin-too-many-entries"), "{}", ran.out);
}

#[test]
fn validate_escapes_a_command_that_the_files_lack() {
    let sandbox = Sandbox::new();
    let plugin = sandbox.new_plugin();
    make_code(&plugin);
    edit(
        &plugin.join("slopvac-plugin.toml"),
        "command = \"run\"",
        "command = \"ru\\u001b[2Jn\"",
    );
    let ran = sandbox.plugins(&["validate", "acme"]).code(1);
    assert!(ran.out.contains("plugin-input-missing"), "{}", ran.out);
    assert!(ran.out.contains("ru\\u{1b}[2Jn"), "{}", ran.out);
    assert!(!ran.out.contains('\u{1b}') && !ran.err.contains('\u{1b}'));
}

#[test]
fn validate_escapes_the_directory_of_an_unlistable_tree() {
    let sandbox = Sandbox::new();
    let plugin = sandbox.new_plugin();
    make_code(&plugin);
    edit(
        &plugin.join("slopvac-plugin.toml"),
        "categories/*.json",
        "categories/words.json",
    );
    let bulk = plugin.join("bulk");
    fs::create_dir(&bulk).unwrap();
    for i in 0..1100 {
        fs::write(bulk.join(format!("f{i}")), "").unwrap();
    }
    let odd = sandbox.work().join("ac\u{1b}[2Jme");
    fs::rename(&plugin, &odd).unwrap();
    let ran = sandbox.plugins(&["validate", "ac\u{1b}[2Jme"]).code(1);
    assert!(ran.out.contains("plugin-too-many-entries"), "{}", ran.out);
    assert!(ran.out.contains("ac\\u{1b}[2Jme"), "{}", ran.out);
    assert!(!ran.out.contains('\u{1b}') && !ran.err.contains('\u{1b}'));
}

#[test]
fn validate_reports_a_symlink_in_an_unlistable_tree_as_invalid() {
    let sandbox = Sandbox::new();
    let plugin = sandbox.new_plugin();
    make_code(&plugin);
    edit(
        &plugin.join("slopvac-plugin.toml"),
        "categories/*.json",
        "categories/words.json",
    );
    fs::write(plugin.join("run"), "").unwrap();
    std::os::unix::fs::symlink("run", plugin.join("link")).unwrap();
    let ran = sandbox.plugins(&["validate", "acme"]).code(1);
    assert!(
        ran.out.starts_with("error[plugin-file-link]: "),
        "{}",
        ran.out
    );
}

#[test]
fn validate_accepts_the_manifest_as_the_command_as_build_does() {
    let sandbox = Sandbox::new();
    let plugin = sandbox.new_plugin();
    make_code(&plugin);
    edit(
        &plugin.join("slopvac-plugin.toml"),
        "command = \"run\"",
        "command = \"slopvac-plugin.toml\"",
    );
    sandbox.plugins(&["validate", "acme"]).code(0);
}

#[test]
fn validate_exits_1_for_a_manifest_that_is_not_utf8() {
    let sandbox = Sandbox::new();
    let plugin = sandbox.new_plugin();
    let mut bytes = fs::read(plugin.join("slopvac-plugin.toml")).unwrap();
    bytes.extend_from_slice(b"# \xff\n");
    fs::write(plugin.join("slopvac-plugin.toml"), bytes).unwrap();
    let ran = sandbox.plugins(&["validate", "acme"]).code(1);
    assert!(
        ran.out.starts_with("error[plugin-file-not-text]: "),
        "{}",
        ran.out
    );
}

#[test]
fn validate_exits_1_for_an_api_this_slopvac_does_not_implement() {
    let sandbox = Sandbox::new();
    let plugin = sandbox.new_plugin();
    edit(
        &plugin.join("slopvac-plugin.toml"),
        "slopvac_api = 2",
        "slopvac_api = 99",
    );
    let ran = sandbox.plugins(&["validate", "acme"]).code(1);
    assert!(
        ran.out.starts_with("error[plugin-api-unsupported]: "),
        "{}",
        ran.out
    );
}

#[test]
fn validate_exits_1_for_a_core_version_this_slopvac_does_not_meet() {
    let sandbox = Sandbox::new();
    let plugin = sandbox.new_plugin();
    manifest_line(
        &plugin,
        "requires = [{ id = \"core\", version = \">=999.0.0\" }]",
    );
    let ran = sandbox.plugins(&["validate", "acme"]).code(1);
    assert!(
        ran.out.starts_with("error[plugin-requirement-unmet]: "),
        "{}",
        ran.out
    );
}

#[rstest::rstest]
#[case::style("styles", "styles/house.toml", "schema_version = 3\nbogus = 1\n")]
#[case::terms("terms", "terms/words.toml", "schema_version = 1\nbogus = 1\n")]
#[case::blocklist("blocklists", "lists/words.toml", "schema_version = 1\nbogus = 1\n")]
#[case::config("configs", "configs/strict.toml", "schema_version = 3\nbogus = 1\n")]
fn validate_exits_1_for_a_provided_file_that_breaks_its_schema(
    #[case] kind: &str,
    #[case] rel: &str,
    #[case] text: &str,
) {
    let sandbox = Sandbox::new();
    let plugin = sandbox.new_plugin();
    provide(&plugin, kind, rel, text);
    let ran = sandbox.plugins(&["validate", "acme"]).code(1);
    assert!(ran.out.starts_with("error["), "{}", ran.out);
}

/// `validate` compiles a terms pattern as `lint` does, so it never passes a plugin whose pattern
/// a lint refuses.
#[rstest::rstest]
#[case::valid("\\bACME-STD-\\d+\\b", None)]
#[case::invalid("(", Some("entry 1 of `patterns` is not a valid PCRE2 pattern"))]
#[case::empty_match("(?:ACME)?", Some("entry 1 of `patterns`"))]
fn validate_compiles_the_patterns_of_a_provided_terms_file(
    #[case] pattern: &str,
    #[case] refusal: Option<&str>,
) {
    let sandbox = Sandbox::new();
    let plugin = sandbox.new_plugin();
    provide(
        &plugin,
        "terms",
        "terms/words.toml",
        &format!("schema_version = 3\nterms = []\n\n[[patterns]]\npattern = '{pattern}'\n"),
    );
    match refusal {
        None => {
            sandbox.plugins(&["validate", "acme"]).code(0);
        }
        Some(reason) => {
            let ran = sandbox.plugins(&["validate", "acme"]).code(1);
            assert!(ran.out.starts_with("error["), "{}", ran.out);
            assert!(ran.out.contains(reason), "{}", ran.out);
        }
    }
}

#[rstest::rstest]
#[case::extends("schema_version = 3\nextends = [\"other:base\"]\n")]
#[case::style("schema_version = 3\nstyles = [\"other:house\"]\n")]
fn validate_does_not_resolve_the_names_a_provided_config_refers_to(#[case] text: &str) {
    let sandbox = Sandbox::new();
    let plugin = sandbox.new_plugin();
    provide(&plugin, "configs", "configs/strict.toml", text);
    sandbox.plugins(&["validate", "acme"]).code(0);
}

#[test]
fn validate_checks_a_provided_config_that_shares_a_name_with_another_on_its_own() {
    let sandbox = Sandbox::new();
    let plugin = sandbox.new_plugin();
    edit(
        &plugin.join("slopvac-plugin.toml"),
        "[provides]\n",
        "[provides]\nconfigs = [\"a/strict.toml\", \"b/strict.toml\"]\n",
    );
    for (rel, text) in [
        ("a/strict.toml", "schema_version = 3\n"),
        ("b/strict.toml", "schema_version = 3\nbogus = 1\n"),
    ] {
        let path = plugin.join(rel);
        fs::create_dir_all(path.parent().unwrap()).unwrap();
        fs::write(path, text).unwrap();
    }
    let ran = sandbox.plugins(&["validate", "acme"]).code(1);
    assert!(ran.out.starts_with("error["), "{}", ran.out);
}

#[test]
fn validate_refuses_two_provided_configs_with_the_same_name() {
    let sandbox = Sandbox::new();
    let plugin = sandbox.new_plugin();
    edit(
        &plugin.join("slopvac-plugin.toml"),
        "[provides]\n",
        "[provides]\nconfigs = [\"a/strict.toml\", \"b/strict.toml\"]\n",
    );
    for rel in ["a/strict.toml", "b/strict.toml"] {
        let path = plugin.join(rel);
        fs::create_dir_all(path.parent().unwrap()).unwrap();
        fs::write(path, "schema_version = 3\n").unwrap();
    }
    let ran = sandbox.plugins(&["validate", "acme"]).code(1);
    assert!(
        ran.out.starts_with("error[plugin-invalid]: ") && ran.out.contains("acme:strict"),
        "{}",
        ran.out
    );
}

/// A dot-named config is left out of the artifact, so `validate` refuses it as `plugins build`
/// does, before the name check that would give `.first` and `.second` both the name `acme:`.
#[test]
fn validate_refuses_provided_dotfile_configs_that_the_artifact_leaves_out() {
    let sandbox = Sandbox::new();
    let plugin = sandbox.new_plugin();
    edit(
        &plugin.join("slopvac-plugin.toml"),
        "[provides]\n",
        "[provides]\nconfigs = [\"configs/.first\", \"configs/.second\"]\n",
    );
    for rel in ["configs/.first", "configs/.second"] {
        let path = plugin.join(rel);
        fs::create_dir_all(path.parent().unwrap()).unwrap();
        fs::write(path, "schema_version = 3\n").unwrap();
    }
    let ran = sandbox.plugins(&["validate", "acme"]).code(1);
    assert!(
        ran.out.starts_with("error[plugin-input-excluded]: ") && ran.out.contains("configs/.first"),
        "{}",
        ran.out
    );
}

/// A `prime` snippet is a file that `provides` lists, so `validate` reads it, though a lint run
/// does not.
#[rstest::rstest]
#[case::missing(None, "error[")]
#[case::not_text(Some(&b"# \xff\n"[..]), "error[plugin-file-not-text]: ")]
fn validate_exits_1_for_a_prime_snippet_that_does_not_load(
    #[case] bytes: Option<&[u8]>,
    #[case] start: &str,
) {
    let sandbox = Sandbox::new();
    let plugin = sandbox.new_plugin();
    edit(
        &plugin.join("slopvac-plugin.toml"),
        "[provides]\n",
        "[provides]\nprime = [\"prime/a.md\"]\n",
    );
    if let Some(bytes) = bytes {
        fs::create_dir_all(plugin.join("prime")).unwrap();
        fs::write(plugin.join("prime/a.md"), bytes).unwrap();
    }
    let ran = sandbox.plugins(&["validate", "acme"]).code(1);
    assert!(
        ran.out.starts_with(start) && ran.out.contains("prime/a.md"),
        "{}",
        ran.out
    );
}

/// Terms files count toward the plugin's byte budget like every file the load reads: each file
/// here is under the 2 MiB cap of one file, and together they pass the 32 MiB of a plugin.
#[test]
fn validate_exits_1_for_terms_files_over_the_plugin_byte_budget() {
    let sandbox = Sandbox::new();
    let plugin = sandbox.new_plugin();
    edit(
        &plugin.join("slopvac-plugin.toml"),
        "[provides]\n",
        "[provides]\nterms = [\"terms/*.toml\"]\n",
    );
    fs::create_dir_all(plugin.join("terms")).unwrap();
    let head = "schema_version = 3\n[[terms]]\nterm = \"xx\"\nvariants = [\"yy\"]\n# ";
    let size = 2 * 1024 * 1024 - 1024;
    let text = format!("{head}{}\n", "x".repeat(size - head.len() - 1));
    for n in 0..17 {
        fs::write(plugin.join(format!("terms/t{n:02}.toml")), &text).unwrap();
    }
    let ran = sandbox.plugins(&["validate", "acme"]).code(1);
    assert!(
        ran.out.starts_with("error[rules-budget-exceeded]: "),
        "{}",
        ran.out
    );
}

#[test]
fn validate_exits_1_for_a_rule_that_takes_the_id_of_a_core_rule() {
    let sandbox = Sandbox::new();
    let plugin = sandbox.new_plugin();
    let file = category(&plugin);
    edit(&file, "\"id\": \"words\"", "\"id\": \"ai-residue\"");
    edit(&file, "\"id\": \"utilize\"", "\"id\": \"chat-leakage\"");
    let ran = sandbox.plugins(&["validate", "acme"]).code(1);
    assert!(
        ran.out.starts_with("error[plugin-rule-id-collision]: "),
        "{}",
        ran.out
    );
}

#[test]
fn test_refuses_a_plugin_that_does_not_load_with_exit_2() {
    let sandbox = Sandbox::new();
    let plugin = sandbox.new_plugin();
    edit(
        &plugin.join("slopvac-plugin.toml"),
        "kind = \"data\"",
        "kind = \"code\"",
    );
    let ran = sandbox.plugins(&["test", "acme"]).code(2);
    assert!(ran.err.starts_with("error["), "{}", ran.err);
}

#[test]
fn test_exits_1_when_a_case_fails() {
    let sandbox = Sandbox::new();
    let plugin = sandbox.new_plugin();
    edit(&category(&plugin), "\"want\": 1", "\"want\": 2");
    sandbox.plugins(&["test", "acme"]).code(1);
}

/// The case of a rule that `applies_to` another genre than `reference` still runs, under the
/// first genre the rule lists, so its failure fails the run (rules.md, "Test cases"). It
/// starts the real binary, which is slower than an engine test, because the engine test
/// `cases::a_genre_limited_rule_runs_its_cases_under_a_genre_it_applies_to` checks only the
/// report: only a process proves that `plugins test` turns the failed case into exit 1.
#[test]
fn test_exits_1_when_a_case_of_a_genre_limited_rule_fails() {
    let sandbox = Sandbox::new();
    let plugin = sandbox.new_plugin();
    let file = category(&plugin);
    edit(&file, "\"want\": 1", "\"want\": 2");
    let mut value: serde_json::Value =
        serde_json::from_str(&fs::read_to_string(&file).unwrap()).unwrap();
    value["rules"][0]["applies_to"] = serde_json::json!({"genres": ["internal"]});
    fs::write(&file, serde_json::to_string(&value).unwrap()).unwrap();
    sandbox.plugins(&["test", "acme"]).code(1);
}

#[test]
fn test_exits_2_for_a_rule_with_nothing_to_check() {
    let sandbox = Sandbox::new();
    let plugin = sandbox.new_plugin();
    let file = category(&plugin);
    let text = fs::read_to_string(&file).unwrap();
    let mut value: serde_json::Value = serde_json::from_str(&text).unwrap();
    let rule = &mut value["rules"][0];
    rule.as_object_mut().unwrap().remove("cases");
    rule.as_object_mut().unwrap().remove("examples");
    fs::write(&file, serde_json::to_string(&value).unwrap()).unwrap();
    let ran = sandbox.plugins(&["test", "acme"]).code(2);
    assert!(ran.out.contains("cases-rule-unchecked"), "{}", ran.out);
}

/// A data plugin with no rule, here one that provides only a terms file, has no case to run.
/// `test` passes with a notice that says so, and exits 0.
#[test]
fn test_passes_with_a_notice_for_a_data_plugin_with_no_rule() {
    let sandbox = Sandbox::new();
    let plugin = sandbox.new_plugin();
    edit(
        &plugin.join("slopvac-plugin.toml"),
        "categories = [\"categories/*.json\"]",
        "terms = [\"terms/t.toml\"]",
    );
    fs::create_dir_all(plugin.join("terms")).unwrap();
    fs::write(
        plugin.join("terms/t.toml"),
        "schema_version = 3\n\n[[terms]]\nterm = \"ZorbleFlux\"\n",
    )
    .unwrap();
    let ran = sandbox.plugins(&["test", "acme"]).code(0);
    assert!(
        ran.out
            .lines()
            .any(|l| l.starts_with("notice[plugin-test-no-rules]: ")),
        "{}",
        ran.out
    );
}

/// A link in the plugin is a problem of its files, whether a glob finds it or the manifest
/// names it, so both give `plugin-file-link` and exit 1.
#[cfg(unix)]
#[rstest::rstest]
#[case::found_by_a_glob("categories/*.json", "categories/link.json")]
#[case::listed("categories/words.json\", \"linked.json", "linked.json")]
fn validate_exits_1_for_a_link_in_the_plugin(#[case] categories: &str, #[case] link: &str) {
    let sandbox = Sandbox::new();
    let plugin = sandbox.new_plugin();
    edit(
        &plugin.join("slopvac-plugin.toml"),
        "categories = [\"categories/*.json\"]",
        &format!("categories = [\"{categories}\"]"),
    );
    let outside = sandbox.work().join("outside.json");
    fs::copy(category(&plugin), &outside).unwrap();
    std::os::unix::fs::symlink(&outside, plugin.join(link)).unwrap();
    let ran = sandbox.plugins(&["validate", "acme"]).code(1);
    assert!(
        ran.out.starts_with("error[plugin-file-link]: "),
        "{}",
        ran.out
    );
}

/// A dot-named style is left out of the artifact, so `validate` refuses it
/// (`plugin-input-excluded`) before it names it.
#[test]
fn validate_rejects_a_dotfile_style() {
    let sandbox = Sandbox::new();
    let plugin = sandbox.new_plugin();
    provide(&plugin, "styles", "styles/.house", "schema_version = 3\n");
    let ran = sandbox.plugins(&["validate", "acme"]).code(1);
    assert!(
        ran.out.starts_with("error[plugin-input-excluded]: ") && ran.out.contains("styles/.house"),
        "{}",
        ran.out
    );
}

/// More than the 2 MiB cap of a rule or category file (policies.md, 1.9).
const OVER_CAP: usize = 2 * 1024 * 1024 + 1;

#[test]
fn validate_refuses_a_category_file_over_the_size_cap_and_exits_2() {
    let sandbox = Sandbox::new();
    let plugin = sandbox.new_plugin();
    fs::write(category(&plugin), " ".repeat(OVER_CAP)).unwrap();
    let ran = sandbox.plugins(&["validate", "acme"]).code(2);
    assert!(ran.err.contains("rules-file-too-large"), "{}", ran.err);
}

/// A style or config file over its cap makes the run incomplete, even when the file is not valid
/// UTF-8. The run exits 2 with the code of the cap, not exit 1 as a problem of the plugin.
#[rstest::rstest]
#[case::style("styles", "styles/house", 1024 * 1024 + 1, b' ', "style-too-large")]
#[case::style_not_utf8("styles", "styles/house", 3 * 512 * 1024, 0xff, "style-too-large")]
#[case::config("configs", "configs/big.toml", 1024 * 1024 + 1, b' ', "config-too-large")]
#[case::config_not_utf8("configs", "configs/big.toml", 3 * 512 * 1024, 0xff, "config-too-large")]
#[case::config_over_file_cap("configs", "configs/big.toml", OVER_CAP, b' ', "config-too-large")]
fn validate_refuses_a_plugin_file_over_its_cap_and_exits_2(
    #[case] kind: &str,
    #[case] rel: &str,
    #[case] len: usize,
    #[case] byte: u8,
    #[case] code: &str,
) {
    let sandbox = Sandbox::new();
    let plugin = sandbox.new_plugin();
    provide(&plugin, kind, rel, "");
    fs::write(plugin.join(rel), vec![byte; len]).unwrap();
    let ran = sandbox.plugins(&["validate", "acme"]).code(2);
    assert!(ran.err.contains(&format!("error[{code}]")), "{}", ran.err);
}

/// A tab in the name of a file that `validate` refuses reaches the terminal escaped once, as
/// `\u{9}`, not twice as `\\u{9}`: the loader escapes the name in its error text, and the
/// command must not escape that text again. The control character stays a visible escape in
/// every case.
#[rstest::rstest]
#[case::style_cap("styles", "styles/a\tb", 1024 * 1024 + 1, b' ', 2, "style-too-large", "a\\u{9}b")]
#[case::config_cap("configs", "configs/a\tb.toml", 1024 * 1024 + 1, b' ', 2, "config-too-large", "configs/a\\u{9}b.toml")]
#[case::not_text(
    "categories",
    "categories/a\tb.json",
    16,
    0xff,
    1,
    "plugin-file-not-text",
    "categories/a\\u{9}b.json"
)]
fn validate_escapes_a_tab_in_a_file_name_once(
    #[case] kind: &str,
    #[case] rel: &str,
    #[case] len: usize,
    #[case] byte: u8,
    #[case] exit: i32,
    #[case] code: &str,
    #[case] shown: &str,
) {
    let sandbox = Sandbox::new();
    let plugin = sandbox.new_plugin();
    if kind == "categories" {
        edit(
            &plugin.join("slopvac-plugin.toml"),
            "categories = [\"categories/*.json\"]",
            &format!("categories = [\"categories/words.json\", \"{rel}\"]"),
        );
        fs::write(plugin.join(rel), vec![byte; len]).unwrap();
    } else {
        provide(&plugin, kind, rel, "");
        fs::write(plugin.join(rel), vec![byte; len]).unwrap();
    }
    let ran = sandbox.plugins(&["validate", "acme"]).code(exit);
    let text = if exit == 2 { &ran.err } else { &ran.out };
    assert!(text.contains(&format!("error[{code}]")), "{text}");
    assert!(text.contains(shown), "{text}");
    assert!(!text.contains('\t'), "{text:?}");
    assert!(!text.contains("\\\\u{9}"), "{text}");
}

/// A tab in the name of a provided file that breaks its schema reaches the terminal escaped
/// once, as `\u{9}`: the parser's error text is raw, and the command escapes it. `validate`
/// prints the problem on stdout; `test` refuses the plugin on stderr.
#[rstest::rstest]
#[case::terms_validate("terms", "terms/a\tb.toml", "schema_version = 0\n", "validate")]
#[case::terms_test("terms", "terms/a\tb.toml", "schema_version = 0\n", "test")]
#[case::blocklist_validate("blocklists", "lists/a\tb.toml", "schema_version = 0\n", "validate")]
#[case::blocklist_test("blocklists", "lists/a\tb.toml", "schema_version = 0\n", "test")]
#[case::config_validate("configs", "configs/a\tb.toml", "schema_version = 0\n", "validate")]
#[case::config_test("configs", "configs/a\tb.toml", "schema_version = 0\n", "test")]
fn a_malformed_provided_file_shows_a_tab_in_its_name_escaped_once(
    #[case] kind: &str,
    #[case] rel: &str,
    #[case] text: &str,
    #[case] command: &str,
) {
    let sandbox = Sandbox::new();
    let plugin = sandbox.new_plugin();
    provide(&plugin, kind, rel, text);
    let (exit, stdout) = if command == "validate" {
        (1, true)
    } else {
        (2, false)
    };
    let ran = sandbox.plugins(&[command, "acme"]).code(exit);
    let text = if stdout { &ran.out } else { &ran.err };
    assert!(text.starts_with("error["), "{text}");
    assert!(text.contains("a\\u{9}b.toml"), "{text}");
    assert!(!text.contains('\t'), "{text:?}");
    assert!(!text.contains("\\\\u{9}"), "{text}");
}

/// The files that `plugins new acme` writes, under the plugin directory.
#[cfg(unix)]
const NEW_FILES: [&str; 3] = [
    "slopvac-plugin.toml",
    "categories/words.json",
    "CHANGELOG.md",
];

/// A `slopvac plugins new acme` run in `dir` under the given umask.
#[cfg(unix)]
fn new_with_umask(dir: &Path, umask: &str) -> Command {
    Command::new("sh")
        .args(["-c", &format!("umask {umask}; exec \"$0\" \"$@\"")])
        .arg(cargo_bin!("slopvac"))
        .args(["plugins", "new", "acme"])
        .current_dir(dir)
        .env("NO_COLOR", "1")
        .timeout(Duration::from_secs(60))
}

/// The permission bits of each scaffolded file under `dir`.
#[cfg(unix)]
fn new_modes(dir: &Path) -> Vec<u32> {
    use std::os::unix::fs::PermissionsExt;
    NEW_FILES
        .iter()
        .map(|rel| {
            fs::metadata(dir.join("acme").join(rel))
                .unwrap()
                .permissions()
                .mode()
                & 0o777
        })
        .collect()
}

#[cfg(unix)]
#[rstest::rstest]
#[case::umask_022("022", 0o644)]
#[case::umask_077("077", 0o600)]
#[case::umask_027("027", 0o640)]
#[case::umask_002("002", 0o644)]
fn new_files_get_at_most_the_mode_the_umask_allows(#[case] umask: &str, #[case] want: u32) {
    let dir = tempfile::tempdir().unwrap();
    new_with_umask(dir.path(), umask).assert().success();
    assert_eq!(new_modes(dir.path()), vec![want; NEW_FILES.len()]);
}

/// A default ACL on the parent makes the kernel ignore the umask when it creates a file there.
/// The mode of the scaffolded files must still follow the umask.
#[cfg(target_os = "linux")]
#[test]
fn new_files_follow_the_umask_in_a_directory_with_a_default_acl() {
    let dir = tempfile::tempdir().unwrap();
    let set = std::process::Command::new("setfacl")
        .args(["-d", "-m", "u::rwx,g::rwx,o::rwx"])
        .arg(dir.path())
        .output_fenced();
    if !set.is_ok_and(|out| out.status.success()) {
        eprintln!("skipped: setfacl is unavailable or the file system has no ACLs");
        return;
    }
    // The ACL is in force when a plain file made under umask 077 is not 0600.
    let witness = std::process::Command::new("sh")
        .args(["-c", "umask 077; : > witness"])
        .current_dir(dir.path())
        .status_fenced()
        .unwrap();
    assert!(witness.success());
    {
        use std::os::unix::fs::PermissionsExt;
        let mode = fs::metadata(dir.path().join("witness"))
            .unwrap()
            .permissions()
            .mode()
            & 0o777;
        assert_ne!(mode, 0o600, "the default ACL does not override the umask");
    }
    new_with_umask(dir.path(), "077").assert().success();
    assert_eq!(new_modes(dir.path()), vec![0o600; NEW_FILES.len()]);
}
