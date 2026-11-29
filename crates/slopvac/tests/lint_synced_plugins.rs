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
use rstest::rstest;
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

    fn home(&self) -> PathBuf {
        self.dir.path().join("home")
    }

    fn slopvac(&self) -> Command {
        self.slopvac_with_data(&self.home().join("data"))
    }

    /// As [`Sandbox::slopvac`], with `data` as the data directory, which holds the plugin store.
    fn slopvac_with_data(&self, data: &std::path::Path) -> Command {
        let home = self.home();
        let mut cmd = Command::cargo_bin("slopvac").expect("binary builds");
        cmd.current_dir(self.project())
            .env("SLOPVAC_NO_UPDATE_CHECK", "1")
            .env("HOME", &home)
            .env("XDG_CACHE_HOME", home.join("cache"))
            .env("XDG_CONFIG_HOME", home.join("config"))
            .env("XDG_DATA_HOME", data)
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

    /// Put plugin `acme` 1.0.0 of `kind` with `files` in the project as `dist/acme.tar.gz`, list
    /// it in the config and the lock, sync it into the store, and write `doc.md`, which holds
    /// [`WORD`]. A code plugin declares no hooks.
    fn install(&self, kind: &str, provides: &str, files: &[(&str, String)]) {
        self.install_with(kind, "1.0.0", provides, "[]", files);
    }

    /// As [`Sandbox::install`], at `version`, and for a code plugin with the hooks `hooks`.
    fn install_with(
        &self,
        kind: &str,
        version: &str,
        provides: &str,
        hooks: &str,
        files: &[(&str, String)],
    ) {
        let plugin = if kind == "code" {
            format!(
                "\n[plugin]\ncommand = \"bin/acme\"\nnetwork = false\nhooks = {hooks}\n\
                 features = {{ required = [], optional = [] }}\n"
            )
        } else {
            String::new()
        };
        let manifest = format!(
            "schema_version = 3\nid = \"acme\"\nversion = \"{version}\"\nslopvac_api = 1\n\
             kind = \"{kind}\"\n\n[provides]\n{provides}\n{plugin}"
        );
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
                 version = \"{version}\"\nslopvac_api = 1\nsource = \"dist/acme.tar.gz\"\n\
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

    /// Put data plugin `acme` with `files` in the project as the directory `plugins/acme`, lock
    /// it by its tree hash, list it in the config, sync it (which uses it in place), and write
    /// `doc.md`, which holds [`WORD`].
    fn install_dir(&self, files: &[(&str, String)]) {
        let dir = self.project().join("plugins/acme");
        let manifest = "schema_version = 3\nid = \"acme\"\nversion = \"1.0.0\"\nslopvac_api = 1\n\
             kind = \"data\"\n\n[provides]\ncategories = [\"categories/c.json\"]\n"
            .to_owned();
        for (name, text) in std::iter::once(&("slopvac-plugin.toml", manifest)).chain(files) {
            let path = dir.join(name);
            fs::create_dir_all(path.parent().unwrap()).unwrap();
            fs::write(path, text).unwrap();
        }
        let digest = slopvac_plugins::extract::tree_hash(&dir).unwrap();
        fs::write(
            self.project().join("slopvac.toml"),
            "schema_version = 3\n\n[[plugins]]\nid = \"acme\"\nsource = \"plugins/acme\"\n",
        )
        .unwrap();
        fs::write(
            self.project().join(".slopvac/plugins.lock"),
            format!(
                "schema_version = 3\n\n[[plugins]]\nid = \"acme\"\nkind = \"data\"\n\
                 version = \"1.0.0\"\nslopvac_api = 1\nsource = \"plugins/acme\"\n\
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

    /// `slopvac lint --format json doc.md`: the exit code, the report and stderr.
    fn lint(&self) -> (Option<i32>, Value, String) {
        self.lint_with_data(&self.home().join("data"))
    }

    /// As [`Sandbox::lint`], with `data` as the data directory.
    fn lint_with_data(&self, data: &std::path::Path) -> (Option<i32>, Value, String) {
        let out = self
            .slopvac_with_data(data)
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

/// Assert that `out` names no absolute path (policies.md, section 1.7): neither the plugin
/// store, nor the test's temporary directory, nor any word that starts with `/` at the start
/// of a line or after a space and is not under the project root.
fn assert_no_absolute_path(sandbox: &Sandbox, out: &str) {
    let store = sandbox.home().join("data/slopvac");
    let temp = sandbox.dir.path().to_path_buf();
    for root in [store, temp] {
        let canonical = fs::canonicalize(&root).unwrap_or_else(|_| root.clone());
        for path in [root, canonical] {
            let text = path.to_str().unwrap();
            assert!(!out.contains(text), "names {text}: {out}");
        }
    }
    let project = fs::canonicalize(sandbox.project()).unwrap();
    let project = [sandbox.project(), project];
    for line in out.lines() {
        for word in line.split(' ') {
            let word = word.trim_start_matches(['`', '\'', '"', '(']);
            if word.starts_with('/') {
                assert!(
                    project
                        .iter()
                        .any(|root| word.starts_with(root.to_str().unwrap())),
                    "names the absolute path {word}: {out}"
                );
            }
        }
    }
}

/// A category file `id` with one rule `rule` that matches [`WORD`].
fn category_with(id: &str, rule: &str) -> String {
    format!(
        r#"{{"schema_version":3,"id":"{id}","title":"T","description":"D","rules":[{{"id":"{rule}","name":"N","message":"Found {{match}}.","severity":"warning","match":{{"kind":"tokens","tokens":["{WORD}"]}},"citation":{{"source":"s"}}}}]}}"#
    )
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

/// A directory plugin that `plugins sync` uses in place loads from that directory: its rule
/// reports (plugins.md, section 3).
#[test]
fn an_in_place_directory_plugin_rule_reports_its_finding() {
    let sandbox = Sandbox::new();
    sandbox.install_dir(&[("categories/c.json", category())]);

    let (_, report, stderr) = sandbox.lint();

    assert!(
        rule_ids(&report).iter().any(|id| id == "acme:c.hit"),
        "no acme:c.hit finding: {report}\n{stderr}"
    );
}

/// The load hashes an in-place directory again, so a file edited after the lock makes the run
/// exit 2 with `plugin-tampered`, and the plugin adds no rule.
#[test]
fn an_in_place_directory_plugin_changed_after_the_lock_is_tampered() {
    let sandbox = Sandbox::new();
    sandbox.install_dir(&[("categories/c.json", category())]);
    fs::write(
        sandbox.project().join("plugins/acme/categories/c.json"),
        category_with("c", "edited"),
    )
    .unwrap();

    let (code, report, stderr) = sandbox.lint();

    assert_eq!(code, Some(2), "{stderr}");
    assert!(stderr.starts_with("error[plugin-tampered]: "), "{stderr}");
    assert!(
        !rule_ids(&report).iter().any(|id| id.starts_with("acme:")),
        "{report}"
    );
    assert_no_absolute_path(&sandbox, &stderr);
    assert_no_absolute_path(&sandbox, &report.to_string());
}

/// A plugin that the lock pins but whose tree the store no longer holds is not installed: the
/// run exits 2 with `plugin-not-installed`, and the refusal names no absolute path, though the
/// store sits outside the project (policies.md, section 1.7).
#[test]
fn a_locked_plugin_without_its_store_tree_is_not_installed_and_names_no_absolute_path() {
    let sandbox = Sandbox::new();
    sandbox.install(
        "data",
        "categories = [\"categories/c.json\"]",
        &[("categories/c.json", category())],
    );
    // The store's trees are read-only, so they are moved aside rather than removed.
    let store = sandbox.home().join("data/slopvac");
    fs::rename(store.join("trees"), store.join("trees-aside")).unwrap();

    let (code, report, stderr) = sandbox.lint();

    assert_eq!(code, Some(2), "{stderr}");
    assert!(
        stderr.starts_with("error[plugin-not-installed]: "),
        "{stderr}"
    );
    assert_no_absolute_path(&sandbox, &stderr);
    assert_no_absolute_path(&sandbox, &report.to_string());
}

/// An untrusted code plugin that provides no data file, only a provider hook, is not used by
/// lint: the run reports nothing about it, and its exit code and stderr are those of the same
/// run with no plugin listed (plugin-protocol.md, section 1; plugins.md, section 3).
#[test]
fn an_untrusted_provider_only_code_plugin_leaves_the_lint_result_unchanged() {
    let sandbox = Sandbox::new();
    sandbox.install_with(
        "code",
        "1.0.0",
        "",
        "[{ kind = \"provider\", id = \"review\" }]",
        &[("bin/acme", String::new())],
    );
    let (listed_code, _, listed_stderr) = sandbox.lint();
    fs::write(
        sandbox.project().join("slopvac.toml"),
        "schema_version = 3\n",
    )
    .unwrap();

    let (unlisted_code, _, unlisted_stderr) = sandbox.lint();

    assert_eq!(
        (listed_code, listed_stderr),
        (unlisted_code, unlisted_stderr)
    );
}

/// A plugin rule whose local id is a core rule's, here the term-casing rule `terms.casing`, is
/// refused: the run exits 2 with `plugin-rule-id-collision`, and nothing from the plugin loads.
#[test]
fn a_plugin_rule_with_the_core_term_casing_id_is_refused() {
    let sandbox = Sandbox::new();
    sandbox.install(
        "data",
        "categories = [\"categories/terms.json\"]",
        &[("categories/terms.json", category_with("terms", "casing"))],
    );

    let (code, report, stderr) = sandbox.lint();

    assert_eq!(code, Some(2), "{stderr}");
    assert!(
        stderr.starts_with("error[plugin-rule-id-collision]: "),
        "{stderr}"
    );
    assert!(
        !rule_ids(&report).iter().any(|id| id.starts_with("acme:")),
        "{report}"
    );
}

/// A plugin category may share the bare id `terms` with the core's, and a rule in it whose id
/// no core rule has loads and reports.
#[test]
fn a_plugin_rule_in_a_terms_category_with_its_own_id_reports_its_finding() {
    let sandbox = Sandbox::new();
    sandbox.install(
        "data",
        "categories = [\"categories/terms.json\"]",
        &[("categories/terms.json", category_with("terms", "spelling"))],
    );

    let (_, report, stderr) = sandbox.lint();

    assert!(
        rule_ids(&report)
            .iter()
            .any(|id| id == "acme:terms.spelling"),
        "no acme:terms.spelling finding: {report}\n{stderr}"
    );
}

/// An update needs new trust: a code plugin trusted at 1.0.0 and then updated to 1.1.0 has a
/// new tree, which the content-addressed store keeps at another root, so no record covers it.
/// The run exits 2 with `plugin-untrusted`, and the plugin adds no rule. A record holds no
/// path, so slopvac cannot tell a moved tree from a new one (threat-model.md:190). Packs' ruling
/// (2026-11-29T08:03:37Z) and contract's confirmation on `slopvac-8l4.9.100` settle that an
/// updated plugin reports `plugin-untrusted` at load, not `plugin-hash-mismatch`.
#[test]
fn a_code_plugin_updated_after_trust_needs_new_trust_and_exits_2_with_plugin_untrusted() {
    let sandbox = Sandbox::new();
    let files = [
        ("categories/c.json", category()),
        ("bin/acme", String::new()),
    ];
    let provides = "categories = [\"categories/c.json\"]";
    sandbox.install_with("code", "1.0.0", provides, "[]", &files);
    sandbox
        .slopvac()
        .args(["--offline", "plugins", "trust", "acme"])
        .assert()
        .success();
    sandbox.install_with("code", "1.1.0", provides, "[]", &files);

    let (code, report, stderr) = sandbox.lint();

    assert_eq!(code, Some(2), "{stderr}");
    assert!(stderr.starts_with("error[plugin-untrusted]: "), "{stderr}");
    assert!(
        !rule_ids(&report).iter().any(|id| id.starts_with("acme:")),
        "{report}"
    );
}

/// Trust covers one installation: the same trusted tree with the plugin store moved to another
/// data directory is a tree that no record covers, so the run exits 2 with `plugin-untrusted`,
/// never `plugin-hash-mismatch` (threat model, section 5.4, TM-82).
#[test]
fn a_trusted_code_plugin_in_a_moved_plugin_store_exits_2_with_plugin_untrusted() {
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
    let moved = sandbox.home().join("moved-data");
    fs::rename(sandbox.home().join("data"), &moved).unwrap();

    let (code, report, stderr) = sandbox.lint_with_data(&moved);

    assert_eq!(code, Some(2), "{stderr}");
    assert!(stderr.starts_with("error[plugin-untrusted]: "), "{stderr}");
    assert!(
        !rule_ids(&report).iter().any(|id| id.starts_with("acme:")),
        "{report}"
    );
}

/// An untrusted code plugin that provides only `prime` snippets gives lint nothing to read, so
/// the run's exit code and stderr are those of the same run with no plugin listed, and nothing
/// from the plugin is reported.
#[test]
fn an_untrusted_prime_only_code_plugin_leaves_the_lint_result_unchanged() {
    let sandbox = Sandbox::new();
    sandbox.install_with(
        "code",
        "1.0.0",
        "prime = [\"prime/write.md\"]",
        "[]",
        &[
            ("prime/write.md", "A note.\n".to_owned()),
            ("bin/acme", String::new()),
        ],
    );
    let (listed_code, report, listed_stderr) = sandbox.lint();
    fs::write(
        sandbox.project().join("slopvac.toml"),
        "schema_version = 3\n",
    )
    .unwrap();

    let (unlisted_code, _, unlisted_stderr) = sandbox.lint();

    assert_eq!(
        (listed_code, listed_stderr),
        (unlisted_code, unlisted_stderr)
    );
    assert!(
        !rule_ids(&report).iter().any(|id| id.starts_with("acme:")),
        "{report}"
    );
}

/// An untrusted code plugin that provides one file of any kind lint reads, which is every kind
/// but `prime`, is refused: the run exits 2 with `plugin-untrusted`, and nothing from the
/// plugin is reported. The trust check runs before any of those files is parsed, so each
/// file holds only a placeholder.
#[rstest]
#[case::categories("categories", "categories/c.json")]
#[case::styles("styles", "styles/s.toml")]
#[case::genres("genres", "genres/g.yaml")]
#[case::terms("terms", "terms/t.toml")]
#[case::taggers("taggers", "taggers/t.yaml")]
#[case::configs("configs", "configs/c.toml")]
#[case::blocklists("blocklists", "blocklists/b.yml")]
fn an_untrusted_code_plugin_that_provides_a_file_lint_reads_exits_2_with_plugin_untrusted(
    #[case] kind: &str,
    #[case] file: &str,
) {
    let sandbox = Sandbox::new();
    sandbox.install_with(
        "code",
        "1.0.0",
        &format!("{kind} = [\"{file}\"]"),
        "[]",
        &[
            (file, "placeholder\n".to_owned()),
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
