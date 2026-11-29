//! `slopvac lint` with the plugins the project config lists, through the installed binary. Each
//! plugin is synced into the plugin store first, as a user would, and the lint run then loads it
//! from the lock and the store (config.md, section 1.3.1; plugins.md, section 2).
#![allow(
    clippy::expect_used,
    clippy::unwrap_used,
    reason = "test code: a panic is a failed test"
)]

use std::fs;
use std::io::Write as _;
use std::path::PathBuf;

use assert_cmd::Command;
use serde_json::Value;

/// A word no core rule matches, so a finding on it comes from the plugin.
const WORD: &str = "zorbleflux";

/// A category file with one rule that matches [`WORD`].
fn category() -> String {
    format!(
        r#"{{"schema_version":3,"id":"c","title":"T","description":"D","rules":[{{"id":"hit","name":"N","message":"Found {{match}}.","severity":"warning","match":{{"kind":"tokens","tokens":["{WORD}"]}},"citation":{{"source":"s"}}}}]}}"#
    )
}

/// A project directory and per-user directories that belong to one test.
struct Sandbox {
    dir: tempfile::TempDir,
}

impl Sandbox {
    fn new() -> Self {
        let dir = tempfile::tempdir().expect("tempdir");
        fs::create_dir_all(dir.path().join("project/.slopvac")).unwrap();
        fs::create_dir_all(dir.path().join("project/dist")).unwrap();
        Self { dir }
    }

    fn project(&self) -> PathBuf {
        self.dir.path().join("project")
    }

    fn slopvac(&self) -> Command {
        let home = self.dir.path().join("home");
        let mut cmd = Command::cargo_bin("slopvac").expect("binary builds");
        cmd.current_dir(self.project())
            .env("SLOPVAC_NO_UPDATE_CHECK", "1")
            .env("HOME", &home)
            .env("XDG_CACHE_HOME", home.join("cache"))
            .env("XDG_CONFIG_HOME", home.join("config"))
            .env("XDG_DATA_HOME", home.join("data"))
            .env("XDG_STATE_HOME", home.join("state"))
            .env("NO_COLOR", "1");
        for var in [
            "SLOPVAC_OFFLINE",
            "SLOPVAC_LOG",
            "SLOPVAC_CACHE_DIR",
            "SLOPVAC_TRUST",
            "CI",
            "FORCE_COLOR",
            "CLICOLOR_FORCE",
        ] {
            cmd.env_remove(var);
        }
        cmd
    }

    /// Put plugin `acme` of `kind` with `files` in the project as `dist/acme.tar.gz`, list it in
    /// the config and the lock, sync it into the store, and write `doc.md`, which holds [`WORD`].
    fn install(&self, kind: &str, provides: &str, files: &[(&str, String)]) {
        let mut manifest = format!(
            "schema_version = 3\nid = \"acme\"\nversion = \"1.0.0\"\nslopvac_api = 1\n\
             kind = \"{kind}\"\n\n[provides]\n{provides}\n"
        );
        if kind == "code" {
            manifest.push_str(
                "\n[plugin]\ncommand = \"bin/acme\"\nnetwork = false\nhooks = []\n\
                 features = { required = [], optional = [] }\n",
            );
        }
        let mut all = vec![("slopvac-plugin.toml", manifest)];
        all.extend(files.iter().cloned());
        let archive = targz(&all);
        fs::write(self.project().join("dist/acme.tar.gz"), &archive).unwrap();
        let digest = slopvac_plugins::oci::Digest::of(&archive);
        fs::write(
            self.project().join("slopvac.toml"),
            "schema_version = 3\n\n[[plugins]]\nid = \"acme\"\nsource = \"dist/acme.tar.gz\"\n",
        )
        .unwrap();
        fs::write(
            self.project().join(".slopvac/plugins.lock"),
            format!(
                "schema_version = 3\n\n[[plugins]]\nid = \"acme\"\nkind = \"{kind}\"\n\
                 version = \"1.0.0\"\nslopvac_api = 1\nsource = \"dist/acme.tar.gz\"\n\
                 digest = \"{digest}\"\n"
            ),
        )
        .unwrap();
        self.slopvac()
            .args(["--offline", "plugins", "sync"])
            .assert()
            .success();
        fs::write(
            self.project().join("doc.md"),
            format!("# Title\n\nA {WORD} here.\n"),
        )
        .unwrap();
    }

    /// The content hash that `plugins trust acme` records for the installed plugin, with the
    /// record removed again, so the plugin is untrusted and only the hash remains.
    fn trust_hash_of_acme(&self) -> String {
        let out = self
            .slopvac()
            .args(["--offline", "plugins", "trust", "acme"])
            .assert()
            .success()
            .get_output()
            .stdout
            .clone();
        let text = String::from_utf8(out).unwrap();
        let hash = text
            .split_whitespace()
            .find(|w| w.starts_with("sha256:"))
            .expect("`plugins trust` prints the content hash")
            .to_owned();
        self.slopvac()
            .args(["--offline", "plugins", "untrust", "acme"])
            .assert()
            .success();
        hash
    }

    /// Add a symbolic link to the installed tree of `acme` in the plugin store, which no walk of
    /// a plugin tree accepts. A command that reads the installed tree then fails with a code of
    /// its own, whatever else it checks.
    fn break_the_installed_tree(&self) {
        fn find(dir: &std::path::Path) -> Option<PathBuf> {
            for entry in fs::read_dir(dir).ok()? {
                let path = entry.ok()?.path();
                if path.is_dir() {
                    if let Some(found) = find(&path) {
                        return Some(found);
                    }
                } else if path.file_name().is_some_and(|n| n == "slopvac-plugin.toml") {
                    return path.parent().map(PathBuf::from);
                }
            }
            None
        }
        let tree = find(&self.dir.path().join("home/data")).expect("an installed tree");
        fs::set_permissions(&tree, std::os::unix::fs::PermissionsExt::from_mode(0o755)).unwrap();
        std::os::unix::fs::symlink("slopvac-plugin.toml", tree.join("link")).unwrap();
    }

    /// `slopvac lint --format json doc.md`: the exit code, the report and stderr.
    fn lint(&self) -> (Option<i32>, Value, String) {
        self.lint_with_trust(None)
    }

    /// [`Self::lint`] with `SLOPVAC_TRUST` set to `trust`, when given.
    fn lint_with_trust(&self, trust: Option<&str>) -> (Option<i32>, Value, String) {
        let mut cmd = self.slopvac();
        if let Some(trust) = trust {
            cmd.env("SLOPVAC_TRUST", trust);
        }
        let out = cmd
            .args(["lint", "--format", "json", "doc.md"])
            .output()
            .expect("run");
        let report = serde_json::from_slice(&out.stdout).unwrap_or(Value::Null);
        (
            out.status.code(),
            report,
            String::from_utf8(out.stderr).unwrap(),
        )
    }
}

/// A `.tar.gz` of `files`.
fn targz(files: &[(&str, String)]) -> Vec<u8> {
    let mut tar = tar::Builder::new(Vec::new());
    for (name, text) in files {
        let mut header = tar::Header::new_gnu();
        header.set_size(text.len() as u64);
        header.set_mode(0o644);
        tar.append_data(&mut header, name, text.as_bytes()).unwrap();
    }
    let mut gz = flate2::write::GzEncoder::new(Vec::new(), flate2::Compression::default());
    gz.write_all(&tar.into_inner().unwrap()).unwrap();
    gz.finish().unwrap()
}

/// The rule id of every finding in `report`.
fn rule_ids(report: &Value) -> Vec<String> {
    report["documents"]
        .as_array()
        .into_iter()
        .flatten()
        .flat_map(|d| d["findings"].as_array().into_iter().flatten())
        .filter_map(|f| f["rule_id"].as_str().map(str::to_owned))
        .collect()
}

/// A listed data plugin's rule takes part in the run: its finding carries the qualified id
/// `<plugin>:<category>.<rule>` (plugins.md, section 2).
#[test]
fn a_synced_data_plugin_rule_reports_its_finding() {
    let sandbox = Sandbox::new();
    sandbox.install(
        "data",
        "categories = [\"categories/c.json\"]",
        &[("categories/c.json", category())],
    );

    let (_, report, stderr) = sandbox.lint();

    assert!(
        rule_ids(&report).iter().any(|id| id == "acme:c.hit"),
        "no acme:c.hit finding: {report}\n{stderr}"
    );
}

/// A code plugin that `plugins trust` has not trusted loads none of its data files: its rule
/// file adds no rule, and the run exits 2 with `plugin-untrusted` (config.md, section 1.3.1).
#[test]
fn an_untrusted_code_plugin_contributes_no_rule_and_lint_exits_2_with_plugin_untrusted() {
    let sandbox = Sandbox::new();
    sandbox.install(
        "code",
        "categories = [\"categories/c.json\"]",
        &[
            ("categories/c.json", category()),
            ("bin/acme", String::new()),
        ],
    );

    let (code, report, stderr) = sandbox.lint();

    assert_eq!(code, Some(2), "{stderr}");
    assert!(stderr.starts_with("error[plugin-untrusted]: "), "{stderr}");
    assert!(
        !rule_ids(&report).iter().any(|id| id.starts_with("acme:")),
        "{report}"
    );
}

/// Once `plugins trust` records the installed code plugin, its rule file loads and its rule
/// reports, so the trust that a lint run reads is the trust that the command records.
#[test]
fn a_trusted_code_plugin_rule_reports_its_finding() {
    let sandbox = Sandbox::new();
    sandbox.install(
        "code",
        "categories = [\"categories/c.json\"]",
        &[
            ("categories/c.json", category()),
            ("bin/acme", String::new()),
        ],
    );
    sandbox
        .slopvac()
        .args(["--offline", "plugins", "trust", "acme"])
        .assert()
        .success();

    let (_, report, stderr) = sandbox.lint();

    assert!(
        rule_ids(&report).iter().any(|id| id == "acme:c.hit"),
        "no acme:c.hit finding: {report}\n{stderr}"
    );
}

/// A plugin tagger may not emit a context tag that a genre of the run declares, here the
/// `security` context of the built-in `security` genre. The plugin does not load, and the run
/// exits 2 with `plugin-not-loaded`.
#[test]
fn a_plugin_tagger_that_emits_a_declared_context_is_refused() {
    let sandbox = Sandbox::new();
    sandbox.install(
        "data",
        "taggers = [\"taggers/t.yaml\"]",
        &[(
            "taggers/t.yaml",
            "schema_version: 3\nid: acme-t\ntag: security\nmatch:\n  - pattern: 'a'\n".to_owned(),
        )],
    );

    let (code, _, stderr) = sandbox.lint();

    assert_eq!(code, Some(2), "{stderr}");
    assert!(stderr.starts_with("error[plugin-not-loaded]: "), "{stderr}");
}

/// An untrusted code plugin whose content hash `SLOPVAC_TRUST` names loads, and its rule
/// reports. `CI` is unset, so the variable applies outside CI too (policies.md, section 1.4).
#[test]
fn a_code_plugin_named_in_slopvac_trust_loads_and_its_rule_reports() {
    let sandbox = Sandbox::new();
    sandbox.install(
        "code",
        "categories = [\"categories/c.json\"]",
        &[
            ("categories/c.json", category()),
            ("bin/acme", String::new()),
        ],
    );
    let hash = sandbox.trust_hash_of_acme();

    let (code, report, stderr) = sandbox.lint_with_trust(Some(&hash));

    assert_eq!(code, Some(0), "{stderr}");
    assert!(
        rule_ids(&report).iter().any(|id| id == "acme:c.hit"),
        "no acme:c.hit finding: {report}\n{stderr}"
    );
}

/// `plugins status` reports a code plugin that `SLOPVAC_TRUST` names as trusted by it.
#[test]
fn plugins_status_reports_a_plugin_named_in_slopvac_trust_as_trusted_by_it() {
    let sandbox = Sandbox::new();
    sandbox.install(
        "code",
        "categories = [\"categories/c.json\"]",
        &[
            ("categories/c.json", category()),
            ("bin/acme", String::new()),
        ],
    );
    let hash = sandbox.trust_hash_of_acme();

    let out = sandbox
        .slopvac()
        .env("SLOPVAC_TRUST", &hash)
        .args(["--offline", "plugins", "status"])
        .assert()
        .success()
        .get_output()
        .stdout
        .clone();

    let text = String::from_utf8(out).unwrap();
    assert!(
        text.lines()
            .any(|l| l.starts_with("acme 1.0.0 (code): ")
                && l.ends_with("; trusted by SLOPVAC_TRUST")),
        "{text}"
    );
}

/// An entry that looks like a secret: `sha256:` and 63 hex digits, one short of a content hash.
const BAD_ENTRY_HEX: &str = "0123456789abcdef0123456789abcdef0123456789abcdef0123456789abcde";

/// A `SLOPVAC_TRUST` value with a valid hash first and the bad entry second.
fn trust_with_a_bad_second_entry() -> String {
    let valid = slopvac_plugins::oci::Digest::of(b"another plugin");
    format!("{valid}, sha256:{BAD_ENTRY_HEX}")
}

/// Fail when `text` holds the bad entry, its hex digits, or any 8 characters of them.
fn assert_no_byte_of_the_bad_entry(text: &str, stream: &str) {
    assert!(
        !text.contains(BAD_ENTRY_HEX),
        "{stream} shows the entry: {text}"
    );
    for window in BAD_ENTRY_HEX.as_bytes().windows(8) {
        let window = std::str::from_utf8(window).unwrap();
        assert!(
            !text.contains(window),
            "{stream} shows `{window}` of the entry: {text}"
        );
    }
}

/// One bad entry of `SLOPVAC_TRUST` voids the variable: `lint` with a listed code plugin exits 2
/// with `trust-env-invalid`, names the entry by its position and shows no byte of it.
#[test]
fn a_bad_slopvac_trust_entry_stops_lint_with_trust_env_invalid_and_shows_none_of_it() {
    let sandbox = Sandbox::new();
    sandbox.install(
        "code",
        "categories = [\"categories/c.json\"]",
        &[
            ("categories/c.json", category()),
            ("bin/acme", String::new()),
        ],
    );

    let out = sandbox
        .slopvac()
        .env("SLOPVAC_TRUST", trust_with_a_bad_second_entry())
        .args(["lint", "--format", "json", "doc.md"])
        .output()
        .unwrap();

    let stdout = String::from_utf8(out.stdout).unwrap();
    let stderr = String::from_utf8(out.stderr).unwrap();
    assert_eq!(out.status.code(), Some(2), "{stderr}");
    assert!(stderr.starts_with("error[trust-env-invalid]: "), "{stderr}");
    assert!(stderr.contains("entry 2 of SLOPVAC_TRUST"), "{stderr}");
    assert_no_byte_of_the_bad_entry(&stdout, "stdout");
    assert_no_byte_of_the_bad_entry(&stderr, "stderr");
}

/// The same value stops `plugins status` with exit 2 and the same code.
#[test]
fn a_bad_slopvac_trust_entry_stops_plugins_status_with_trust_env_invalid_and_shows_none_of_it() {
    let sandbox = Sandbox::new();
    sandbox.install(
        "code",
        "categories = [\"categories/c.json\"]",
        &[
            ("categories/c.json", category()),
            ("bin/acme", String::new()),
        ],
    );

    let out = sandbox
        .slopvac()
        .env("SLOPVAC_TRUST", trust_with_a_bad_second_entry())
        .args(["--offline", "plugins", "status"])
        .output()
        .unwrap();

    let stdout = String::from_utf8(out.stdout).unwrap();
    let stderr = String::from_utf8(out.stderr).unwrap();
    assert_eq!(out.status.code(), Some(2), "{stderr}");
    assert!(stderr.starts_with("error[trust-env-invalid]: "), "{stderr}");
    assert!(stderr.contains("entry 2 of SLOPVAC_TRUST"), "{stderr}");
    assert_no_byte_of_the_bad_entry(&stdout, "stdout");
    assert_no_byte_of_the_bad_entry(&stderr, "stderr");
}

/// A run that lists no plugin needs no trust answer, so a bad entry changes nothing: `lint`
/// exits as it does without the variable.
#[test]
fn a_bad_slopvac_trust_entry_leaves_lint_with_no_listed_plugin_unchanged() {
    let sandbox = Sandbox::new();
    fs::write(sandbox.project().join("doc.md"), "# Title\n\nPlain text.\n").unwrap();

    let (without, _, _) = sandbox.lint();
    let (with, _, stderr) = sandbox.lint_with_trust(Some("acme"));

    assert_eq!(without, Some(0));
    assert_eq!(with, without, "{stderr}");
}

/// A data plugin needs no trust answer, so a bad entry changes nothing for a run that lists only
/// data plugins: its rule still reports and the exit code is the one it has without the variable.
#[test]
fn a_bad_slopvac_trust_entry_leaves_lint_with_only_data_plugins_unchanged() {
    let sandbox = Sandbox::new();
    sandbox.install(
        "data",
        "categories = [\"categories/c.json\"]",
        &[("categories/c.json", category())],
    );

    let (without, _, _) = sandbox.lint();
    let (with, report, stderr) = sandbox.lint_with_trust(Some(&trust_with_a_bad_second_entry()));

    assert_eq!(with, without, "{stderr}");
    assert!(
        rule_ids(&report).iter().any(|id| id == "acme:c.hit"),
        "no acme:c.hit finding: {report}\n{stderr}"
    );
}

/// A `plugins` subcommand that loads and starts no code plugin needs no trust answer, so a bad
/// entry changes neither its exit code nor its output, even with a code plugin in the lock.
#[rstest::rstest]
#[case::list(&["--offline", "plugins", "list"])]
#[case::sync(&["--offline", "plugins", "sync"])]
fn a_bad_slopvac_trust_entry_leaves_a_plugins_command_that_needs_no_trust_unchanged(
    #[case] args: &[&str],
) {
    let sandbox = Sandbox::new();
    sandbox.install(
        "code",
        "categories = [\"categories/c.json\"]",
        &[
            ("categories/c.json", category()),
            ("bin/acme", String::new()),
        ],
    );

    let without = sandbox.slopvac().args(args).output().unwrap();
    let with = sandbox
        .slopvac()
        .env("SLOPVAC_TRUST", trust_with_a_bad_second_entry())
        .args(args)
        .output()
        .unwrap();

    let stderr = String::from_utf8(with.stderr.clone()).unwrap();
    assert_eq!(with.status.code(), without.status.code(), "{stderr}");
    assert_eq!(with.stdout, without.stdout, "{stderr}");
}

/// `plugins trust` loads a code plugin, so it needs the trust answer: a bad entry stops it with
/// `trust-env-invalid` before it records anything, and shows no byte of the entry.
#[test]
fn a_bad_slopvac_trust_entry_stops_plugins_trust_with_trust_env_invalid_and_shows_none_of_it() {
    let sandbox = Sandbox::new();
    sandbox.install(
        "code",
        "categories = [\"categories/c.json\"]",
        &[
            ("categories/c.json", category()),
            ("bin/acme", String::new()),
        ],
    );

    let out = sandbox
        .slopvac()
        .env("SLOPVAC_TRUST", trust_with_a_bad_second_entry())
        .args(["--offline", "plugins", "trust", "acme"])
        .output()
        .unwrap();

    let stdout = String::from_utf8(out.stdout).unwrap();
    let stderr = String::from_utf8(out.stderr).unwrap();
    assert_eq!(out.status.code(), Some(2), "{stderr}");
    assert!(stderr.starts_with("error[trust-env-invalid]: "), "{stderr}");
    assert_no_byte_of_the_bad_entry(&stdout, "stdout");
    assert_no_byte_of_the_bad_entry(&stderr, "stderr");
}

/// A `SLOPVAC_TRUST` value that is set and is not Unicode: a valid hash, then an entry whose
/// last byte is not UTF-8.
fn non_unicode_trust() -> std::ffi::OsString {
    use std::os::unix::ffi::OsStringExt;
    let valid = slopvac_plugins::oci::Digest::of(b"another plugin");
    let mut bytes = format!("{valid} sha256:{BAD_ENTRY_HEX}").into_bytes();
    bytes.push(0xFF);
    std::ffi::OsString::from_vec(bytes)
}

/// A value that is set but not Unicode is malformed, not unset: `plugins status` with a code
/// plugin locked exits 2 with `trust-env-invalid`, names the entry by its position and shows no
/// byte of it.
#[test]
fn a_slopvac_trust_value_that_is_not_unicode_stops_plugins_status_and_shows_none_of_it() {
    let sandbox = Sandbox::new();
    sandbox.install(
        "code",
        "categories = [\"categories/c.json\"]",
        &[
            ("categories/c.json", category()),
            ("bin/acme", String::new()),
        ],
    );

    let out = sandbox
        .slopvac()
        .env("SLOPVAC_TRUST", non_unicode_trust())
        .args(["--offline", "plugins", "status"])
        .output()
        .unwrap();

    let stdout = String::from_utf8_lossy(&out.stdout).into_owned();
    let stderr = String::from_utf8_lossy(&out.stderr).into_owned();
    assert_eq!(out.status.code(), Some(2), "{stderr}");
    assert!(stderr.starts_with("error[trust-env-invalid]: "), "{stderr}");
    assert!(stderr.contains("entry 2 of SLOPVAC_TRUST"), "{stderr}");
    assert_no_byte_of_the_bad_entry(&stdout, "stdout");
    assert_no_byte_of_the_bad_entry(&stderr, "stderr");
}

/// A command that needs a trust answer reports `trust-env-invalid` before it reads the install:
/// `plugins status` with a broken installed tree and a bad entry still gives that code.
#[test]
fn a_bad_slopvac_trust_entry_comes_before_the_install_check_of_plugins_status() {
    let sandbox = Sandbox::new();
    sandbox.install(
        "code",
        "categories = [\"categories/c.json\"]",
        &[
            ("categories/c.json", category()),
            ("bin/acme", String::new()),
        ],
    );
    sandbox.break_the_installed_tree();

    let out = sandbox
        .slopvac()
        .env("SLOPVAC_TRUST", trust_with_a_bad_second_entry())
        .args(["--offline", "plugins", "status"])
        .output()
        .unwrap();

    let stderr = String::from_utf8(out.stderr).unwrap();
    assert_eq!(out.status.code(), Some(2), "{stderr}");
    assert!(stderr.starts_with("error[trust-env-invalid]: "), "{stderr}");
}

/// The same order holds for `lint` with a listed code plugin.
#[test]
fn a_bad_slopvac_trust_entry_comes_before_the_install_check_of_lint() {
    let sandbox = Sandbox::new();
    sandbox.install(
        "code",
        "categories = [\"categories/c.json\"]",
        &[
            ("categories/c.json", category()),
            ("bin/acme", String::new()),
        ],
    );
    sandbox.break_the_installed_tree();

    let out = sandbox
        .slopvac()
        .env("SLOPVAC_TRUST", trust_with_a_bad_second_entry())
        .args(["lint", "--format", "json", "doc.md"])
        .output()
        .unwrap();

    let stderr = String::from_utf8(out.stderr).unwrap();
    assert_eq!(out.status.code(), Some(2), "{stderr}");
    assert!(stderr.starts_with("error[trust-env-invalid]: "), "{stderr}");
}
