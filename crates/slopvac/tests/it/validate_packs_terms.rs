//! `slopvac validate` checks the contents of the files the config names: the terms files and
//! blocklists of `[terms]`, and the manifest of each `[[plugins]]` entry with a path source
//! (bead slopvac-8l4.4.12). An invalid file is a problem and exits 1; a file that cannot be
//! read makes the check incomplete and exits 2.
#![allow(
    clippy::expect_used,
    clippy::unwrap_used,
    reason = "test code: a panic is a failed test"
)]

use assert_cmd::Command;
#[cfg(unix)]
use slopvac_fs::fork_fence::FencedCommand as _;
use std::fmt::Write as _;
use std::fs;
use std::path::Path;

const TERMS_FILE: &str =
    "schema_version = 3\n\n[[terms]]\nterm = \"Zorblax\"\nkind = \"product\"\n";
const BLOCKLIST: &str = "schema_version = 3\n\n[[entries]]\nword = \"synergize\"\npos = \"verb\"\nreason = \"Business jargon.\"\n";
const MANIFEST: &str = include_str!("../../templates/plugin/slopvac-plugin.toml");
const CATEGORY: &str = include_str!("../../templates/plugin/category.json");
const CONFIG: &str = "schema_version = 3\n\n[terms]\nfiles = [\"terms.toml\"]\nblocklists = [\"block.toml\"]\n\n[[plugins]]\nid = \"acme\"\nsource = \"plugins/acme\"\n";

/// A project whose config names `terms.toml`, `block.toml` and the path-source plugin
/// `plugins/acme`, all valid.
fn project() -> tempfile::TempDir {
    let dir = tempfile::tempdir().expect("tempdir");
    let root = dir.path();
    fs::write(root.join("slopvac.toml"), CONFIG).expect("config");
    fs::write(root.join("terms.toml"), TERMS_FILE).expect("terms");
    fs::write(root.join("block.toml"), BLOCKLIST).expect("blocklist");
    let plugin = root.join("plugins/acme");
    fs::create_dir_all(plugin.join("categories")).expect("plugin dirs");
    fs::write(
        plugin.join("slopvac-plugin.toml"),
        MANIFEST.replace("{id}", "acme"),
    )
    .expect("manifest");
    fs::write(plugin.join("categories/words.json"), CATEGORY).expect("category");
    dir
}

/// Run `slopvac validate` in `root`; the exit code and stdout.
fn validate(root: &Path) -> (i32, String) {
    let out = Command::cargo_bin("slopvac")
        .expect("binary builds")
        .env("SLOPVAC_NO_UPDATE_CHECK", "1")
        .env("NO_COLOR", "1")
        .env_remove("SLOPVAC_OFFLINE")
        .current_dir(root)
        .arg("validate")
        .output()
        .expect("run");
    let stdout = String::from_utf8_lossy(&out.stdout).into_owned();
    (out.status.code().expect("exit code"), stdout)
}

/// No line of `out` names the directory the project lives in (policies.md, 1.7).
fn assert_no_project_dir(dir: &tempfile::TempDir, out: &str) {
    let name = dir.path().file_name().unwrap().to_string_lossy();
    assert!(!out.contains(name.as_ref()), "{out}");
}

#[test]
fn validate_passes_a_project_whose_named_files_are_valid() {
    let dir = project();
    let (code, out) = validate(dir.path());
    assert_eq!(code, 0, "{out}");
    // Only the config file counts as checked: the files it names are part of its check.
    assert!(out.contains("checked 1 file(s): 0 problem(s)"), "{out}");
}

#[test]
fn validate_reports_a_blocklist_with_invalid_content_and_exits_1() {
    let dir = project();
    fs::write(
        dir.path().join("block.toml"),
        "schema_version = 3\n\n[[entries]]\nword = \"x\"\npos = \"Noun\"\n",
    )
    .unwrap();
    let (code, out) = validate(dir.path());
    assert_eq!(code, 1, "{out}");
    assert!(out.contains("error[terms-invalid]"), "{out}");
    assert!(out.contains("block.toml"), "{out}");
    assert!(out.contains("1 problem(s)"), "{out}");
    assert_no_project_dir(&dir, &out);
}

#[test]
fn validate_reports_a_terms_file_with_invalid_content_and_exits_1() {
    let dir = project();
    fs::write(
        dir.path().join("terms.toml"),
        "schema_version = 3\n\n[[terms]]\nkind = \"product\"\n",
    )
    .unwrap();
    let (code, out) = validate(dir.path());
    assert_eq!(code, 1, "{out}");
    assert!(out.contains("error[terms-invalid]"), "{out}");
    assert!(out.contains("terms.toml"), "{out}");
    assert!(out.contains("1 problem(s)"), "{out}");
    assert_no_project_dir(&dir, &out);
}

/// The terms files of one `terms.files` list share the cap of 256 patterns that a lint applies
/// to a settings group: four full files pass, and a fifth with one pattern is the problem.
#[rstest::rstest]
#[case::at_the_cap(4, 0)]
#[case::one_past_it(5, 1)]
fn validate_sums_the_patterns_of_a_terms_files_list(#[case] files: usize, #[case] problems: usize) {
    let dir = project();
    let mut names = Vec::new();
    for f in 0..files {
        let count = if f < 4 { 64 } else { 1 };
        let mut body = String::from("schema_version = 3\nterms = []\n");
        for i in 0..count {
            writeln!(body, "\n[[patterns]]\npattern = '\\bACME-{f}-{i}-\\d+\\b'")
                .expect("a string takes the line");
        }
        let name = format!("patterns-{f}.toml");
        fs::write(dir.path().join(&name), body).unwrap();
        names.push(format!("\"{name}\""));
    }
    let config = CONFIG.replace("\"terms.toml\"", &names.join(", "));
    fs::write(dir.path().join("slopvac.toml"), config).unwrap();
    let (code, out) = validate(dir.path());
    if problems == 0 {
        assert_eq!(code, 0, "{out}");
    } else {
        assert_eq!(code, 1, "{out}");
        assert!(out.contains("error[engine-unavailable]"), "{out}");
        assert!(out.contains("cap of 256 patterns at pattern 257"), "{out}");
        assert!(out.contains("1 problem(s)"), "{out}");
    }
}

/// A project whose config lists no `terms.files` and whose default `.slopvac/terms.toml` holds
/// one pattern, `pattern`.
fn default_terms_project(pattern: &str) -> tempfile::TempDir {
    let dir = tempfile::tempdir().expect("tempdir");
    fs::write(dir.path().join("slopvac.toml"), "schema_version = 3\n").unwrap();
    fs::create_dir_all(dir.path().join(".slopvac")).unwrap();
    fs::write(
        dir.path().join(".slopvac/terms.toml"),
        format!("schema_version = 3\nterms = []\n\n[[patterns]]\npattern = '{pattern}'\n"),
    )
    .unwrap();
    dir
}

/// `validate` checks the default `.slopvac/terms.toml` that a lint reads when no layer sets
/// `terms.files`: a pattern that does not compile there is the `terms-invalid` problem that a
/// lint refuses it with, and the run exits 1 for invalid content.
#[test]
fn validate_checks_the_patterns_of_the_default_terms_file() {
    let dir = default_terms_project("(");
    let (code, out) = validate(dir.path());
    assert_eq!(code, 1, "{out}");
    assert!(out.contains("error[terms-invalid]"), "{out}");
    assert!(out.contains(".slopvac/terms.toml"), "{out}");
    assert!(out.contains("1 problem(s)"), "{out}");
    assert_no_project_dir(&dir, &out);
}

/// A slow pattern is a warning, not a problem: `validate` passes and names the pattern and its
/// terms file under the `term-pattern-slow` code that a lint gives it.
#[test]
fn validate_warns_of_a_slow_pattern_and_passes() {
    let dir = default_terms_project(r"\b(?:ACME-\d+)+\b");
    let (code, out) = validate(dir.path());
    assert_eq!(code, 0, "{out}");
    assert!(
        out.contains(
            "warning[term-pattern-slow]: terms pattern 1 of .slopvac/terms.toml has a nested repeat"
        ),
        "{out}"
    );
    assert!(out.contains("0 problem(s)"), "{out}");
}

#[test]
fn validate_reports_a_path_source_plugin_with_an_invalid_manifest_and_exits_1() {
    let dir = project();
    let manifest = dir.path().join("plugins/acme/slopvac-plugin.toml");
    let text = fs::read_to_string(&manifest).unwrap();
    fs::write(&manifest, text.replace("version = \"0.1.0\"\n", "")).unwrap();
    let (code, out) = validate(dir.path());
    assert_eq!(code, 1, "{out}");
    assert!(
        out.contains("error[plugin-invalid]: plugins/acme: "),
        "{out}"
    );
    assert!(out.contains("plugins/acme"), "{out}");
    assert!(out.contains("1 problem(s)"), "{out}");
    assert_no_project_dir(&dir, &out);
}

#[test]
fn a_missing_terms_file_is_reported_once() {
    let dir = project();
    fs::remove_file(dir.path().join("terms.toml")).unwrap();
    let (code, out) = validate(dir.path());
    assert_eq!(code, 1, "{out}");
    assert_eq!(out.matches("terms.toml").count(), 1, "{out}");
    assert!(out.contains("1 problem(s)"), "{out}");
}

#[cfg(unix)]
#[test]
fn an_unreadable_terms_file_makes_the_check_incomplete() {
    use std::os::unix::fs::PermissionsExt as _;
    let dir = project();
    let path = dir.path().join("terms.toml");
    fs::set_permissions(&path, fs::Permissions::from_mode(0o000)).unwrap();
    // A user who reads every file, such as root, cannot make it unreadable.
    if fs::read(&path).is_ok() {
        return;
    }
    let (code, out) = validate(dir.path());
    fs::set_permissions(&path, fs::Permissions::from_mode(0o644)).unwrap();
    assert_eq!(code, 2, "{out}");
    assert!(out.contains("error[terms-io]"), "{out}");
    assert!(out.contains("terms.toml"), "{out}");
    assert_no_project_dir(&dir, &out);
}

/// Run `slopvac <args>` in `root` with a fresh home, data, state and cache directory; the
/// exit code, stdout and stderr.
fn run_isolated(root: &Path, args: &[&str]) -> (i32, String, String) {
    let home = tempfile::tempdir().unwrap();
    let h = home.path();
    let out = Command::cargo_bin("slopvac")
        .expect("binary builds")
        .env("SLOPVAC_NO_UPDATE_CHECK", "1")
        .env("NO_COLOR", "1")
        .env("HOME", h)
        .env("XDG_CACHE_HOME", h.join("cache"))
        .env("XDG_CONFIG_HOME", h.join("config"))
        .env("XDG_DATA_HOME", h.join("data"))
        .env("XDG_STATE_HOME", h.join("state"))
        .env_remove("SLOPVAC_OFFLINE")
        .env_remove("SLOPVAC_TRUST")
        .env_remove("CI")
        .current_dir(root)
        .args(args)
        .output()
        .expect("run");
    (
        out.status.code().expect("exit code"),
        String::from_utf8_lossy(&out.stdout).into_owned(),
        String::from_utf8_lossy(&out.stderr).into_owned(),
    )
}

/// A terms file whose bytes are not UTF-8 is a read refusal of kind `not-utf8`, which exits 2
/// (policies.md, section 1.9, the refusal table): the check is incomplete, as for a document.
#[test]
fn a_terms_file_that_is_not_utf8_makes_the_check_incomplete() {
    let dir = project();
    fs::write(
        dir.path().join("terms.toml"),
        b"schema_version = 3\n\xff\xfe\n",
    )
    .unwrap();
    let (code, out) = validate(dir.path());
    assert_eq!(code, 2, "{out}");
    assert!(out.contains("error[terms-io]"), "{out}");
    assert!(out.contains("terms.toml"), "{out}");
    assert_eq!(terms_cli_code(dir.path(), "terms.toml"), "terms-io");
}

/// A terms file over the cap is refused whole with `terms-file-too-large` and exits 2
/// (policies.md, section 1.9), as `slopvac terms` refuses it.
#[test]
fn a_terms_file_over_the_cap_makes_the_check_incomplete() {
    let dir = project();
    let cap = usize::try_from(slopvac_terms::MAX_TERMS_FILE_BYTES).unwrap();
    let mut text = TERMS_FILE.to_owned();
    text.push_str(&"#".repeat(cap + 1 - text.len()));
    fs::write(dir.path().join("terms.toml"), text).unwrap();
    let (code, out) = validate(dir.path());
    assert_eq!(code, 2, "{out}");
    assert!(out.contains("error[terms-file-too-large]"), "{out}");
    assert_eq!(
        terms_cli_code(dir.path(), "terms.toml"),
        "terms-file-too-large"
    );
}

/// A blocklist over the terms file cap is refused whole and exits 2 (policies.md, section 1.9).
#[test]
fn a_blocklist_over_the_cap_makes_the_check_incomplete() {
    let dir = project();
    let cap = usize::try_from(slopvac_terms::MAX_TERMS_FILE_BYTES).unwrap();
    let mut text = BLOCKLIST.to_owned();
    text.push_str(&"#".repeat(cap + 1 - text.len()));
    fs::write(dir.path().join("block.toml"), text).unwrap();
    let (code, out) = validate(dir.path());
    assert_eq!(code, 2, "{out}");
    assert!(out.contains("error[terms-file-too-large]"), "{out}");
    assert!(out.contains("block.toml"), "{out}");
}

/// A path source that goes through a link is refused as lint refuses it: the same code, and
/// exit 2, because a link is a read refusal (policies.md, section 1.9, the refusal kinds).
#[cfg(unix)]
#[test]
fn a_path_source_through_a_link_is_refused_as_lint_refuses_it() {
    let dir = project();
    let root = dir.path();
    fs::rename(root.join("plugins/acme"), root.join("vendor-acme")).unwrap();
    std::os::unix::fs::symlink("../vendor-acme", root.join("plugins/acme")).unwrap();
    let digest = slopvac_plugins::extract::tree_hash_as(
        &root.join("vendor-acme"),
        slopvac_plugins::extract::ExecSource::Modes,
    )
    .unwrap();
    fs::create_dir_all(root.join(".slopvac")).unwrap();
    fs::write(
        root.join(".slopvac/plugins.lock"),
        format!(
            "schema_version = 3\n\n[[plugins]]\nid = \"acme\"\nkind = \"data\"\n\
             version = \"0.1.0\"\nslopvac_api = 1\nsource = \"plugins/acme\"\n\
             digest = \"{digest}\"\n"
        ),
    )
    .unwrap();
    fs::write(root.join("doc.md"), "# Title\n\nText.\n").unwrap();
    let (lint, _, lint_err) = run_isolated(root, &["--offline", "lint", "doc.md"]);
    assert_eq!(lint, 2, "{lint_err}");
    assert!(
        lint_err.contains("error[plugin-store-unreadable]"),
        "{lint_err}"
    );
    let (code, out, _) = run_isolated(root, &["validate"]);
    assert_eq!(code, 2, "{out}");
    assert!(out.contains("error[plugin-store-unreadable]"), "{out}");
    assert!(out.contains("1 problem(s)"), "{out}");
    assert_no_project_dir(&dir, &out);
}

/// A terms path whose `..` follows a link names the file that lint reads, not the file that a
/// lexical fold of the path would name.
#[cfg(unix)]
#[test]
fn a_terms_path_with_dot_dot_through_a_link_checks_the_file_lint_reads() {
    let dir = project();
    let root = dir.path();
    fs::create_dir_all(root.join("sub/deep")).unwrap();
    std::os::unix::fs::symlink("sub/deep", root.join("link")).unwrap();
    // `link/../terms.toml` is `sub/terms.toml` on disk, and `terms.toml` when folded.
    fs::write(
        root.join("sub/terms.toml"),
        "schema_version = 3\n\n[[terms]]\nkind = \"product\"\n",
    )
    .unwrap();
    let config = CONFIG.replace("[\"terms.toml\"]", "[\"link/../terms.toml\"]");
    fs::write(root.join("slopvac.toml"), config).unwrap();
    fs::write(root.join("doc.md"), "# Title\n\nText.\n").unwrap();
    // Lint reads `sub/terms.toml` and refuses it.
    let lint_config = "schema_version = 3\n\n[terms]\nfiles = [\"link/../terms.toml\"]\n";
    let lint_root = tempfile::tempdir().unwrap();
    let lr = lint_root.path();
    fs::create_dir_all(lr.join("sub/deep")).unwrap();
    std::os::unix::fs::symlink("sub/deep", lr.join("link")).unwrap();
    fs::copy(root.join("sub/terms.toml"), lr.join("sub/terms.toml")).unwrap();
    fs::write(lr.join("terms.toml"), TERMS_FILE).unwrap();
    fs::write(lr.join("slopvac.toml"), lint_config).unwrap();
    fs::write(lr.join("doc.md"), "# Title\n\nText.\n").unwrap();
    let (lint, _, lint_err) = run_isolated(lr, &["lint", "doc.md"]);
    assert_eq!(lint, 2, "{lint_err}");
    assert!(lint_err.contains("error[terms-invalid]"), "{lint_err}");
    assert!(lint_err.contains("sub/terms.toml"), "{lint_err}");
    // Validate checks that same file, and reports it as invalid content.
    let (code, out) = validate(root);
    assert_eq!(code, 1, "{out}");
    assert!(out.contains("error[terms-invalid]"), "{out}");
    // Both name the file by where it resolves.
    assert!(out.contains("sub/terms.toml"), "{out}");
    assert!(out.contains("1 problem(s)"), "{out}");
}

/// A missing terms file named by an absolute path outside the project is shown as
/// `<external>/<name>`, never with the directories above it (policies.md, 1.7).
#[test]
fn a_missing_absolute_terms_path_outside_the_project_is_not_printed() {
    let dir = project();
    let elsewhere = tempfile::tempdir().unwrap();
    let missing = elsewhere.path().join("nope.toml");
    let config = CONFIG.replace(
        "[\"terms.toml\"]",
        &format!("[{}]", toml_string(&missing.to_string_lossy())),
    );
    fs::write(dir.path().join("slopvac.toml"), config).unwrap();
    let (code, out) = validate(dir.path());
    assert_eq!(code, 1, "{out}");
    assert!(out.contains("<external>/nope.toml"), "{out}");
    let parent = elsewhere.path().file_name().unwrap().to_string_lossy();
    assert!(!out.contains(parent.as_ref()), "{out}");
}

/// `s` as a TOML basic string.
fn toml_string(s: &str) -> String {
    format!("\"{}\"", s.replace('\\', "\\\\").replace('"', "\\\""))
}

/// The code that `slopvac terms list --files <file>`, run in `root`, refuses `file` with.
fn terms_cli_code(root: &Path, file: &str) -> String {
    let (code, _, err) = run_isolated(root, &["terms", "list", "--files", file]);
    assert_eq!(code, 2, "{err}");
    let start = err.find("error[").expect("an error line") + "error[".len();
    let end = start + err[start..].find(']').expect("a closing bracket");
    err[start..end].to_owned()
}

/// A terms path behind a directory that cannot be searched is a read refusal, not a missing
/// file: exit 2 with `terms-io`.
#[cfg(unix)]
#[test]
fn a_terms_file_behind_an_unsearchable_directory_makes_the_check_incomplete() {
    use std::os::unix::fs::PermissionsExt as _;
    let dir = project();
    let root = dir.path();
    fs::create_dir(root.join("locked")).unwrap();
    fs::rename(root.join("terms.toml"), root.join("locked/terms.toml")).unwrap();
    let config = CONFIG.replace("[\"terms.toml\"]", "[\"locked/terms.toml\"]");
    fs::write(root.join("slopvac.toml"), config).unwrap();
    fs::set_permissions(root.join("locked"), fs::Permissions::from_mode(0o000)).unwrap();
    // A user who reads every file, such as root, can still search the directory.
    let searchable = fs::metadata(root.join("locked/terms.toml")).is_ok();
    let (code, out) = validate(root);
    fs::set_permissions(root.join("locked"), fs::Permissions::from_mode(0o755)).unwrap();
    if searchable {
        return;
    }
    assert_eq!(code, 2, "{out}");
    assert!(out.contains("error[terms-io]"), "{out}");
    assert!(!out.contains("which is not a file"), "{out}");
}

/// A FIFO at a terms path is refused at once as not a regular file: exit 2 with `terms-io`,
/// the code `slopvac terms` gives it.
#[cfg(unix)]
#[test]
fn a_fifo_at_a_terms_path_makes_the_check_incomplete() {
    let dir = project();
    let root = dir.path();
    fs::remove_file(root.join("terms.toml")).unwrap();
    let made = std::process::Command::new("mkfifo")
        .arg(root.join("terms.toml"))
        .status_fenced()
        .unwrap();
    assert!(made.success());
    let (code, out) = validate(root);
    assert_eq!(code, 2, "{out}");
    assert!(out.contains("error[terms-io]"), "{out}");
    assert!(!out.contains("which is not a file"), "{out}");
    assert_eq!(terms_cli_code(root, "terms.toml"), "terms-io");
}

/// A missing terms path that leaves the project through `..` is shown as
/// `<external>/<name>`, written absolute or relative, never with the directories outside it.
#[test]
fn a_missing_terms_path_that_leaves_the_project_through_dot_dot_is_not_printed() {
    let dir = project();
    let root = dir.path();
    let absolute = format!("{}/../private-outside/missing.toml", root.display());
    for name in [absolute.as_str(), "../private-outside/missing.toml"] {
        let config = CONFIG.replace("[\"terms.toml\"]", &format!("[{}]", toml_string(name)));
        fs::write(root.join("slopvac.toml"), config).unwrap();
        let (code, out) = validate(root);
        assert_eq!(code, 1, "{out}");
        assert!(out.contains("<external>/missing.toml"), "{out}");
        assert!(!out.contains("private-outside"), "{out}");
    }
}

#[test]
fn validate_refuses_a_plugin_category_file_over_the_size_cap_and_exits_2() {
    let dir = project();
    let category = dir.path().join("plugins/acme/categories/words.json");
    fs::write(category, " ".repeat(2 * 1024 * 1024 + 1)).unwrap();
    let (code, out) = validate(dir.path());
    assert_eq!(code, 2, "{out}");
    assert!(out.contains("rules-file-too-large"), "{out}");
}

/// A plugin file of a kind with its own cap, refused before it reaches a parser: the run is
/// incomplete and exits 2 with the code of that cap (policies.md, 1.9), even when the file is not valid UTF-8.
#[rstest::rstest]
#[case::style("styles", "styles/house", 1024 * 1024 + 1, b' ', "style-too-large")]
#[case::style_not_utf8("styles", "styles/house", 3 * 512 * 1024, 0xff, "style-too-large")]
#[case::config("configs", "configs/big.toml", 1024 * 1024 + 1, b' ', "config-too-large")]
#[case::config_not_utf8("configs", "configs/big.toml", 3 * 512 * 1024, 0xff, "config-too-large")]
#[case::config_over_file_cap("configs", "configs/big.toml", 2 * 1024 * 1024 + 1, b' ', "config-too-large")]
fn validate_refuses_a_plugin_file_over_its_cap_and_exits_2(
    #[case] kind: &str,
    #[case] rel: &str,
    #[case] len: usize,
    #[case] byte: u8,
    #[case] code: &str,
) {
    let dir = project();
    let plugin = dir.path().join("plugins/acme");
    let manifest = plugin.join("slopvac-plugin.toml");
    let text = fs::read_to_string(&manifest).unwrap();
    fs::write(
        &manifest,
        text.replace(
            "[provides]\n",
            &format!("[provides]\n{kind} = [\"{rel}\"]\n"),
        ),
    )
    .unwrap();
    fs::create_dir_all(plugin.join(rel).parent().unwrap()).unwrap();
    fs::write(plugin.join(rel), vec![byte; len]).unwrap();
    let (exit, out) = validate(dir.path());
    assert_eq!(exit, 2, "{out}");
    assert!(out.contains(&format!("error[{code}]")), "{out}");
}

/// The `style-too-large` line names its code once: the registry text holds no code of its own.
#[test]
fn the_style_too_large_line_names_its_code_once() {
    let dir = project();
    let plugin = dir.path().join("plugins/acme");
    let manifest = plugin.join("slopvac-plugin.toml");
    let text = fs::read_to_string(&manifest).unwrap();
    fs::write(
        &manifest,
        text.replace("[provides]\n", "[provides]\nstyles = [\"styles/house\"]\n"),
    )
    .unwrap();
    fs::create_dir_all(plugin.join("styles")).unwrap();
    fs::write(plugin.join("styles/house"), vec![b' '; 1024 * 1024 + 1]).unwrap();
    let (exit, out) = validate(dir.path());
    assert_eq!(exit, 2, "{out}");
    let line = out
        .lines()
        .find(|l| l.starts_with("error[style-too-large]"))
        .unwrap_or_else(|| panic!("no style-too-large line: {out}"));
    assert_eq!(
        line,
        "error[style-too-large]: plugins/acme: style `house` is larger than 1048576 bytes"
    );
}

/// Run `slopvac validate` with `args` in `root`; the exit code and stdout.
fn validate_args(root: &Path, args: &[&str]) -> (i32, String) {
    let out = Command::cargo_bin("slopvac")
        .expect("binary builds")
        .env("SLOPVAC_NO_UPDATE_CHECK", "1")
        .env("NO_COLOR", "1")
        .env_remove("SLOPVAC_OFFLINE")
        .current_dir(root)
        .arg("validate")
        .args(args)
        .output()
        .expect("run");
    let stdout = String::from_utf8_lossy(&out.stdout).into_owned();
    (out.status.code().expect("exit code"), stdout)
}

/// A terms file of `count` valid patterns, each unique to `file`.
fn patterns_file(file: usize, count: usize) -> String {
    let mut body = String::from("schema_version = 3\nterms = []\n");
    for i in 0..count {
        writeln!(
            body,
            "\n[[patterns]]\npattern = '\\bACME-{file}-{i}-\\d+\\b'"
        )
        .expect("a string takes the line");
    }
    body
}

/// A project whose base `terms.files` is one valid file and whose override for `b.md` lists
/// `files` instead, with `a.md` and `b.md`.
fn override_project(files: &[(&str, String)]) -> tempfile::TempDir {
    let dir = tempfile::tempdir().expect("tempdir");
    let names: Vec<String> = files
        .iter()
        .map(|(name, _)| format!("\"{name}\""))
        .collect();
    fs::write(
        dir.path().join("slopvac.toml"),
        format!(
            "schema_version = 3\n\n[terms]\nfiles = [\"a-terms.toml\"]\n\n[[overrides]]\nfiles = [\"b.md\"]\n\n[overrides.terms]\nfiles = [{}]\n",
            names.join(", ")
        ),
    )
    .unwrap();
    fs::write(dir.path().join("a-terms.toml"), patterns_file(0, 1)).unwrap();
    for (name, body) in files {
        fs::write(dir.path().join(name), body).unwrap();
    }
    for doc in ["a.md", "b.md"] {
        fs::write(dir.path().join(doc), "# Notes\n").unwrap();
    }
    dir
}

/// `validate` checks the terms files of an override, which a lint reads for the documents the
/// override matches: a pattern that does not compile there, one that calls a group, one that
/// holds a script run or one that holds `\X` is the `terms-invalid` problem that a lint of
/// `b.md` refuses, and the run exits 1.
#[rstest::rstest]
#[case::invalid("(", "is not a valid PCRE2 pattern")]
#[case::subroutine("(ACME)-(?1)", "calls a group by recursion or as a subroutine")]
#[case::script_run("ACME-(*sr:\\d+)", "holds a script run")]
#[case::grapheme_cluster("ACME\\X", "matches an extended grapheme cluster")]
fn validate_checks_the_patterns_of_an_override_terms_file(
    #[case] pattern: &str,
    #[case] problem: &str,
) {
    let body = format!("schema_version = 3\nterms = []\n\n[[patterns]]\npattern = '{pattern}'\n");
    let dir = override_project(&[("b-terms.toml", body)]);
    let (code, out) = validate_args(dir.path(), &["b.md"]);
    assert_eq!(code, 1, "{out}");
    assert!(out.contains("error[terms-invalid]"), "{out}");
    assert!(out.contains("b-terms.toml"), "{out}");
    assert!(out.contains(problem), "{out}");
    assert!(out.contains("1 problem(s)"), "{out}");
}

/// The cap of 256 patterns holds for the `terms.files` list of an override as a lint applies it
/// to the settings group of `b.md`: five files of 257 valid patterns are the problem.
#[test]
fn validate_sums_the_patterns_of_an_override_terms_files_list() {
    let files: Vec<(String, String)> = (1..=5)
        .map(|f| {
            (
                format!("b-{f}.toml"),
                patterns_file(f, if f < 5 { 64 } else { 1 }),
            )
        })
        .collect();
    let borrowed: Vec<(&str, String)> =
        files.iter().map(|(n, b)| (n.as_str(), b.clone())).collect();
    let dir = override_project(&borrowed);
    let (code, out) = validate_args(dir.path(), &["b.md"]);
    assert_eq!(code, 1, "{out}");
    assert!(out.contains("error[engine-unavailable]"), "{out}");
    assert!(out.contains("cap of 256 patterns at pattern 257"), "{out}");
    assert!(out.contains("1 problem(s)"), "{out}");
}

/// Two configs of one run that read the same terms file warn of its slow pattern once.
#[test]
fn validate_warns_of_a_slow_pattern_once_per_run() {
    let dir = tempfile::tempdir().expect("tempdir");
    let root = dir.path();
    fs::write(
        root.join("shared.toml"),
        "schema_version = 3\nterms = []\n\n[[patterns]]\npattern = '\\b(?:ACME-\\d+)+\\b'\n",
    )
    .unwrap();
    fs::write(
        root.join("slopvac.toml"),
        "schema_version = 3\n\n[terms]\nfiles = [\"shared.toml\"]\n",
    )
    .unwrap();
    fs::create_dir_all(root.join("sub")).unwrap();
    fs::write(
        root.join("sub/slopvac.toml"),
        "schema_version = 3\n\n[terms]\nfiles = [\"../shared.toml\"]\n",
    )
    .unwrap();
    fs::write(root.join("a.md"), "# Notes\n").unwrap();
    fs::write(root.join("sub/b.md"), "# Notes\n").unwrap();
    let (code, out) = validate_args(root, &["a.md", "sub/b.md"]);
    assert_eq!(code, 0, "{out}");
    assert_eq!(
        out.matches("warning[term-pattern-slow]").count(),
        1,
        "{out}"
    );
}
