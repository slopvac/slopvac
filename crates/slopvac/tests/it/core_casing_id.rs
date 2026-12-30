//! The built-in term-casing rule is a core rule, `core:terms.casing`, and no plugin `terms` is
//! built in, so the id `terms` is free for a user plugin (the contract reserves only `core` and
//! the `slopvac` namespace).
//!
//! `slopvac lint` loads the plugins that the config lists, so its test syncs a plugin `terms`
//! first. That plugin ships no rule, so no rule collision arises here.

use std::fs;

use snapbox::cmd::{Command, cargo_bin};

fn slopvac(dir: &std::path::Path) -> Command {
    let mut cmd = Command::new(cargo_bin!("slopvac"));
    for var in [
        "SLOPVAC_OFFLINE",
        "SLOPVAC_LOG",
        "FORCE_COLOR",
        "CLICOLOR_FORCE",
    ] {
        cmd = cmd.env_remove(var);
    }
    cmd.env("NO_COLOR", "1")
        .env("SLOPVAC_NO_UPDATE_CHECK", "1")
        .current_dir(dir)
}

fn stdout_of(assert: &snapbox::cmd::OutputAssert) -> String {
    String::from_utf8_lossy(&assert.get_output().stdout).into_owned()
}

#[expect(
    clippy::expect_used,
    reason = "a helper of the tests: a panic is a failed test"
)]
/// A project that declares a plugin with the id `terms`, plus a clean document.
fn project_with_plugins_entry_terms() -> tempfile::TempDir {
    let dir = tempfile::tempdir().expect("tempdir");
    fs::write(
        dir.path().join("slopvac.toml"),
        "schema_version = 3\n\n[[plugins]]\nid = \"terms\"\nsource = \"plugins/terms\"\n",
    )
    .expect("config");
    fs::write(dir.path().join("doc.md"), "# Title\n\nHello there.\n").expect("doc");
    dir
}

#[expect(
    clippy::expect_used,
    reason = "a helper of the tests: a panic is a failed test"
)]
/// [`project_with_plugins_entry_terms`] with the plugin `terms` locked and synced into a plugin
/// store of the test's own, so a lint run loads it. The plugin provides nothing.
fn project_with_synced_plugin_terms() -> (tempfile::TempDir, tempfile::TempDir) {
    use std::io::Write as _;
    let dir = project_with_plugins_entry_terms();
    let manifest = "schema_version = 3\nid = \"terms\"\nversion = \"1.0.0\"\nslopvac_api = 1\n\
                    kind = \"data\"\n\n[provides]\n";
    let mut tar = tar::Builder::new(Vec::new());
    let mut header = tar::Header::new_gnu();
    header.set_size(manifest.len() as u64);
    header.set_mode(0o644);
    tar.append_data(&mut header, "slopvac-plugin.toml", manifest.as_bytes())
        .expect("tar entry");
    let mut gz = flate2::write::GzEncoder::new(Vec::new(), flate2::Compression::default());
    gz.write_all(&tar.into_inner().expect("tar")).expect("gzip");
    let archive = gz.finish().expect("gzip");
    fs::create_dir_all(dir.path().join("plugins")).expect("plugins dir");
    fs::write(dir.path().join("plugins/terms.tar.gz"), &archive).expect("archive");
    fs::write(
        dir.path().join("slopvac.toml"),
        "schema_version = 3\n\n[[plugins]]\nid = \"terms\"\nsource = \"plugins/terms.tar.gz\"\n",
    )
    .expect("config");
    fs::create_dir_all(dir.path().join(".slopvac")).expect("lock dir");
    fs::write(
        dir.path().join(".slopvac/plugins.lock"),
        format!(
            "schema_version = 3\n\n[[plugins]]\nid = \"terms\"\nkind = \"data\"\nversion = \"1.0.0\"\n\
             slopvac_api = 1\nsource = \"plugins/terms.tar.gz\"\ndigest = \"{}\"\n",
            slopvac_plugins::oci::Digest::of(&archive)
        ),
    )
    .expect("lock");
    let home = tempfile::tempdir().expect("home");
    isolated(slopvac(dir.path()), home.path())
        .args(["--offline", "plugins", "sync"])
        .assert()
        .success();
    // A data plugin's content changes lint results, so the user trusts it, as for code.
    isolated(slopvac(dir.path()), home.path())
        .args(["--offline", "plugins", "trust", "terms"])
        .assert()
        .success();
    (dir, home)
}

/// `cmd` with the per-user directories under `home`.
fn isolated(cmd: Command, home: &std::path::Path) -> Command {
    cmd.env("HOME", home)
        .env("XDG_CACHE_HOME", home.join("cache"))
        .env("XDG_CONFIG_HOME", home.join("config"))
        .env("XDG_DATA_HOME", home.join("data"))
        .env("XDG_STATE_HOME", home.join("state"))
        .env_remove("CI")
}

#[test]
fn a_plugins_entry_named_terms_validates_and_lints_without_a_reserved_id_refusal() {
    let (dir, home) = project_with_synced_plugin_terms();
    let assert = isolated(slopvac(dir.path()), home.path())
        .args(["lint", "doc.md"])
        .assert()
        .code(0);
    let stderr = String::from_utf8_lossy(&assert.get_output().stderr).into_owned();
    assert!(!stderr.contains("reserved"), "stderr: {stderr}");
}

/// `rules` loads the plugins that the config lists, as `lint` does, so a synced plugin `terms`
/// may appear in the list beside `core`. The core is still listed, and no rule sits under
/// `terms`: the casing rule stays a core rule.
#[test]
fn heavy_the_catalogue_lists_core_and_no_rule_under_a_plugin_named_terms() {
    let (dir, home) = project_with_synced_plugin_terms();
    let assert = isolated(slopvac(dir.path()), home.path())
        .args(["rules", "--format", "json"])
        .assert()
        .code(0);
    let report: serde_json::Value = serde_json::from_str(&stdout_of(&assert)).expect("rules json");
    let plugins: Vec<&str> = report["plugins"]
        .as_array()
        .expect("plugins")
        .iter()
        .map(|p| p.as_str().expect("plugin id"))
        .collect();
    assert!(plugins.contains(&"core"), "{plugins:?}");
    let under_terms: Vec<&str> = report["rules"]
        .as_array()
        .expect("rules")
        .iter()
        .filter_map(|r| r["id"].as_str())
        .filter(|id| id.starts_with("terms:"))
        .collect();
    assert_eq!(under_terms, Vec::<&str>::new());
}

#[test]
fn the_catalogue_lists_the_casing_rule_under_core() {
    let (dir, home) = project_with_synced_plugin_terms();
    let assert = isolated(slopvac(dir.path()), home.path())
        .args(["rules", "--format", "json"])
        .assert()
        .code(0);
    let report: serde_json::Value = serde_json::from_str(&stdout_of(&assert)).expect("rules json");
    let ids: Vec<&str> = report["rules"]
        .as_array()
        .expect("rules")
        .iter()
        .filter_map(|r| r["id"].as_str())
        .filter(|id| id.ends_with("terms.casing"))
        .collect();
    assert_eq!(ids, ["core:terms.casing"]);
}

/// With the plugin `terms` listed but not locked, `rules` refuses the config the way `lint` does:
/// both exit 2 with `plugin-not-locked`.
#[test]
fn rules_refuses_an_unsynced_plugin_as_lint_does() {
    let dir = project_with_plugins_entry_terms();
    let home = tempfile::tempdir().expect("home");
    for args in [&["lint", "doc.md"][..], &["rules", "--format", "json"]] {
        let assert = isolated(slopvac(dir.path()), home.path())
            .args(args)
            .assert()
            .code(2);
        let stderr = String::from_utf8_lossy(&assert.get_output().stderr).into_owned();
        assert!(
            stderr.contains("error[plugin-not-locked]"),
            "{args:?}: {stderr}"
        );
    }
}
