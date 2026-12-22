//! `migrate --preserve-behavior` writes the categories that 3.0 added under their qualified
//! core names, so the migrated config still loads when a plugin ships a category of the same
//! bare id (config.md, section 1.3.1).
#![allow(
    clippy::expect_used,
    clippy::unwrap_used,
    reason = "test code: a panic is a failed test"
)]

use std::fs;
use std::path::{Path, PathBuf};
use std::process::Output;

use snapbox::cmd::{Command, cargo_bin};

/// A relaxed 2.x config whose override switches to the strict profile. The preserved override
/// turns off the `diagram` and `terms` categories, which 2.x did not have.
const CONFIG_2X: &str = "schema_version = 2\nprofile = \"relaxed\"\n\n[[overrides]]\n\
                         files = [\"docs/**\"]\nprofile = \"strict\"\n";

/// The categories that 3.0 added and the strict 2.x profile did not run.
const ADDED: [&str; 2] = ["diagram", "terms"];

/// A project and the per-user directories of one test.
struct Sandbox {
    dir: tempfile::TempDir,
}

impl Sandbox {
    fn new() -> Self {
        let dir = tempfile::tempdir().unwrap();
        let project = dir.path().join("project");
        fs::create_dir_all(project.join("docs")).unwrap();
        fs::write(project.join("slopvac.toml"), CONFIG_2X).unwrap();
        fs::write(project.join("docs/guide.md"), "# Guide\n\nStart here.\n").unwrap();
        Self { dir }
    }

    fn project(&self) -> PathBuf {
        self.dir.path().join("project")
    }

    fn config(&self) -> PathBuf {
        self.project().join("slopvac.toml")
    }

    fn slopvac(&self) -> Command {
        let home = self.dir.path().join("home");
        let mut cmd = Command::new(cargo_bin!("slopvac"));
        for var in [
            "SLOPVAC_OFFLINE",
            "SLOPVAC_LOG",
            "SLOPVAC_TRUST",
            "CI",
            "FORCE_COLOR",
            "CLICOLOR_FORCE",
        ] {
            cmd = cmd.env_remove(var);
        }
        cmd.current_dir(self.project())
            .env("NO_COLOR", "1")
            .env("SLOPVAC_NO_UPDATE_CHECK", "1")
            .env("HOME", &home)
            .env("SLOPVAC_CACHE_DIR", home.join("cache"))
            .env("XDG_CACHE_HOME", home.join("cache"))
            .env("XDG_CONFIG_HOME", home.join("config"))
            .env("XDG_DATA_HOME", home.join("data"))
            .env("XDG_STATE_HOME", home.join("state"))
    }

    /// `migrate --write --preserve-behavior` on the project.
    fn migrate(&self) {
        self.slopvac()
            .args(["migrate", "--write", "--preserve-behavior", "."])
            .assert()
            .success();
    }

    /// Put data plugin `acme`, which ships a category for each name in [`ADDED`], in the
    /// project as `plugins/acme`, list it in the migrated config, lock it by its tree hash and
    /// sync it.
    fn install_plugin(&self) {
        let dir = self.project().join("plugins/acme");
        let files: Vec<String> = ADDED
            .iter()
            .map(|id| format!("categories/{id}.json"))
            .collect();
        let provides = files
            .iter()
            .map(|f| format!("\"{f}\""))
            .collect::<Vec<_>>()
            .join(", ");
        let manifest = format!(
            "schema_version = 3\nid = \"acme\"\nversion = \"1.0.0\"\nslopvac_api = 1\n\
             kind = \"data\"\n\n[provides]\ncategories = [{provides}]\n"
        );
        write(&dir.join("slopvac-plugin.toml"), &manifest);
        for (id, file) in ADDED.iter().zip(&files) {
            write(&dir.join(file), &category(id));
        }
        let digest = slopvac_plugins::extract::tree_hash_as(
            &dir,
            slopvac_plugins::extract::ExecSource::Modes,
        )
        .unwrap();
        let mut config = fs::read_to_string(self.config()).unwrap();
        config.push_str("\n[[plugins]]\nid = \"acme\"\nsource = \"plugins/acme\"\n");
        fs::write(self.config(), config).unwrap();
        write(
            &self.project().join(".slopvac/plugins.lock"),
            &format!(
                "schema_version = 3\n\n[[plugins]]\nid = \"acme\"\nkind = \"data\"\n\
                 version = \"1.0.0\"\nslopvac_api = 1\nsource = \"plugins/acme\"\n\
                 digest = \"{digest}\"\n"
            ),
        );
        self.slopvac()
            .args(["--offline", "plugins", "sync"])
            .assert()
            .success();
        // A data plugin's content changes lint results, so the user trusts it, as for code.
        self.slopvac()
            .args(["--offline", "plugins", "trust", "acme"])
            .assert()
            .success();
    }

    /// `lint --format json docs/guide.md`, which the migrated override covers.
    fn lint(&self) -> Output {
        self.slopvac()
            .args(["lint", "--format", "json", "docs/guide.md"])
            .output()
            .unwrap()
    }
}

fn write(path: &Path, text: &str) {
    fs::create_dir_all(path.parent().unwrap()).unwrap();
    fs::write(path, text).unwrap();
}

/// A category file `id` with one rule that matches a word no document here holds.
fn category(id: &str) -> String {
    format!(
        r#"{{"schema_version":3,"id":"{id}","title":"T","description":"D","rules":[{{"id":"hit","name":"N","message":"Found {{match}}.","severity":"warning","match":{{"kind":"tokens","tokens":["zorbleflux"]}},"citation":{{"source":"s"}}}}]}}"#
    )
}

fn stderr(out: &Output) -> String {
    String::from_utf8_lossy(&out.stderr).into_owned()
}

#[test]
fn the_migrated_override_loads_beside_a_plugin_that_ships_a_diagram_and_a_terms_category() {
    let sandbox = Sandbox::new();
    sandbox.migrate();
    sandbox.install_plugin();

    let out = sandbox.lint();

    let stderr = stderr(&out);
    assert!(
        !stderr.contains("ambiguous-category"),
        "the migrated config is refused: {stderr}"
    );
    assert!(
        matches!(out.status.code(), Some(0 | 1)),
        "lint did not complete ({:?}): {stderr}",
        out.status.code()
    );
}

#[test]
fn a_bare_added_category_key_beside_such_a_plugin_is_ambiguous() {
    // The control for the test above: the plugin makes each bare key name two categories.
    let sandbox = Sandbox::new();
    sandbox.migrate();
    sandbox.install_plugin();
    let mut config = fs::read_to_string(sandbox.config()).unwrap();
    for id in ADDED {
        config = config.replace(
            &format!("\"core:{id}\" = \"off\""),
            &format!("{id} = \"off\""),
        );
        assert!(config.contains(&format!("\n{id} = \"off\"\n")), "{config}");
    }
    fs::write(sandbox.config(), config).unwrap();

    let out = sandbox.lint();

    assert_eq!(out.status.code(), Some(2), "{}", stderr(&out));
    assert!(
        stderr(&out).contains("ambiguous-category"),
        "{}",
        stderr(&out)
    );
}
