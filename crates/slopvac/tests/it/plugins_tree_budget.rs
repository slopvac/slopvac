//! The code a plugin command reports for an in-place directory code plugin whose tree is over
//! the extraction tree budget of 256 MiB (policies.md, section 1.9, the code-plugin manifest row).
//! A cached tree in the store over the budget is not yet mapped to a code, so no case covers it.
//!
//! `plugins sync`, `plugins status` and `plugins list` report `sync-failed`, and `plugins trust`
//! reports `plugin-store-unreadable`. The tree holds a sparse file one byte over the budget, so
//! the test costs no disk, and the hash walk refuses the file by its size before it reads it.
#![allow(
    clippy::unwrap_used,
    clippy::expect_used,
    reason = "test code: a panic is a failed test"
)]

use std::fs;
use std::path::PathBuf;

use assert_cmd::Command;
use rstest::rstest;

/// The extraction tree budget (`MAX_TREE_BYTES` in `slopvac-plugins`, threat-model.md E4).
const TREE_BUDGET: u64 = 256 << 20;

/// A project directory and per-user directories that belong to one test.
struct Sandbox {
    dir: tempfile::TempDir,
}

impl Sandbox {
    fn new() -> Self {
        let dir = tempfile::tempdir().unwrap();
        fs::create_dir_all(dir.path().join("project/.slopvac")).unwrap();
        Self { dir }
    }

    fn project(&self) -> PathBuf {
        self.dir.path().join("project")
    }

    fn slopvac(&self) -> Command {
        let home = self.dir.path().join("home");
        let mut cmd = Command::cargo_bin("slopvac").unwrap();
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

    /// A code plugin at `plugins/fmt`, locked by its tree hash and synced, which then gains a
    /// file that takes the tree one byte over the budget.
    fn code_plugin_over_the_tree_budget(&self) {
        let plugin = self.project().join("plugins/fmt");
        fs::create_dir_all(plugin.join("bin")).unwrap();
        fs::write(
            plugin.join("slopvac-plugin.toml"),
            "schema_version = 3\nid = \"fmt\"\nversion = \"1.0.0\"\nslopvac_api = 1\nkind = \"code\"\n\
             [provides]\n[plugin]\ncommand = \"bin/fmt\"\nnetwork = false\nhooks = []\n\
             features = { required = [], optional = [] }\n",
        )
        .unwrap();
        fs::write(plugin.join("bin/fmt"), "#!/bin/sh\nexit 0\n").unwrap();
        let digest = slopvac_plugins::extract::tree_hash_as(
            &plugin,
            slopvac_plugins::extract::ExecSource::Modes,
        )
        .unwrap();
        fs::write(
            self.project().join(".slopvac/plugins.lock"),
            format!(
                "schema_version = 3\n\n[[plugins]]\nid = \"fmt\"\nkind = \"code\"\n\
                 version = \"1.0.0\"\nslopvac_api = 1\nsource = \"plugins/fmt\"\n\
                 digest = \"{digest}\"\n"
            ),
        )
        .unwrap();
        self.slopvac()
            .args(["--offline", "plugins", "sync"])
            .assert()
            .success();
        let big = fs::File::create(plugin.join("big.bin")).unwrap();
        big.set_len(TREE_BUDGET + 1).unwrap();
    }
}

#[rstest]
#[case::sync(&["plugins", "sync"], "sync-failed")]
#[case::status(&["plugins", "status"], "sync-failed")]
#[case::list(&["plugins", "list"], "sync-failed")]
#[case::trust(&["plugins", "trust", "fmt"], "plugin-store-unreadable")]
fn a_code_plugin_tree_over_the_budget_exits_2_with_the_code_of_the_command(
    #[case] command: &[&str],
    #[case] code: &str,
) {
    let sandbox = Sandbox::new();
    sandbox.code_plugin_over_the_tree_budget();

    let out = sandbox
        .slopvac()
        .arg("--offline")
        .args(command)
        .assert()
        .code(2);

    let stderr = String::from_utf8(out.get_output().stderr.clone()).unwrap();
    let lines: Vec<&str> = stderr.lines().collect();
    assert_eq!(lines.len(), 1, "{stderr}");
    assert!(
        lines[0].starts_with(&format!("error[{code}]: ")),
        "{stderr}"
    );
}
