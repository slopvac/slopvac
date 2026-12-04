//! `slopvac migrate` does not load synced plugins, so a comparison that a listed plugin would
//! change stops as incomplete instead of reading each document with the core genres alone
//! (config.md, sections 1.3.1 and 3).
#![allow(
    clippy::expect_used,
    clippy::unwrap_used,
    reason = "test code: a panic is a failed test"
)]

use std::fs;
use std::path::{Path, PathBuf};
use std::process::Output;

use snapbox::cmd::{Command, cargo_bin};

/// A 2.x config that gives the migration something to plan.
const CONFIG_2X: &str = "schema_version = 2\nprofile = \"normal\"\n";

/// The 3.0 root config: it lists data plugin `acme` and assigns `doc.md` the bare genre
/// `security`, which both the core and `acme` define.
const ROOT_CONFIG: &str = "schema_version = 3\n\n[[plugins]]\nid = \"acme\"\n\
                           source = \"plugins/acme\"\n\n[[genres]]\nfiles = [\"doc.md\"]\n\
                           genre = \"security\"\n";

/// A document whose front matter picks another genre, `core:consumer`. The `[[genres]]` block
/// still matches it, so its bare `security` decides the run.
const DOC: &str = "---\nslopvac:\n  v: 3\n  genre: core:consumer\n---\n# Title\n\nPlain text.\n";

/// A project and the per-user directories of one test.
struct Sandbox {
    dir: tempfile::TempDir,
}

impl Sandbox {
    /// The root config and `doc.md`, data plugin `acme` with the genre `security` locked and
    /// synced, and a 2.x config in `legacy/`.
    fn new() -> Self {
        let sandbox = Self {
            dir: tempfile::tempdir().unwrap(),
        };
        let project = sandbox.project();
        write(&project.join("slopvac.toml"), ROOT_CONFIG);
        write(&project.join("doc.md"), DOC);
        write(&project.join("legacy/slopvac.toml"), CONFIG_2X);
        write(&project.join("legacy/notes.md"), "# Notes\n\nPlain text.\n");
        let plugin = project.join("plugins/acme");
        write(
            &plugin.join("slopvac-plugin.toml"),
            "schema_version = 3\nid = \"acme\"\nversion = \"1.0.0\"\nslopvac_api = 1\n\
             kind = \"data\"\n\n[provides]\ngenres = [\"genres/g.yaml\"]\n",
        );
        write(
            &plugin.join("genres/g.yaml"),
            "schema_version: 3\nid: security\n",
        );
        let digest = slopvac_plugins::extract::tree_hash(&plugin).unwrap();
        write(
            &project.join(".slopvac/plugins.lock"),
            &format!(
                "schema_version = 3\n\n[[plugins]]\nid = \"acme\"\nkind = \"data\"\n\
                 version = \"1.0.0\"\nslopvac_api = 1\nsource = \"plugins/acme\"\n\
                 digest = \"{digest}\"\n"
            ),
        );
        sandbox
            .slopvac()
            .args(["--offline", "plugins", "sync"])
            .assert()
            .success();
        sandbox
    }

    fn project(&self) -> PathBuf {
        self.dir.path().join("project")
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

    fn run(&self, args: &[&str]) -> Output {
        self.slopvac().args(args).output().unwrap()
    }
}

fn write(path: &Path, text: &str) {
    fs::create_dir_all(path.parent().unwrap()).unwrap();
    fs::write(path, text).unwrap();
}

fn text(out: &Output) -> String {
    format!(
        "{}{}",
        String::from_utf8_lossy(&out.stdout),
        String::from_utf8_lossy(&out.stderr)
    )
}

/// The control: `slopvac lint` refuses the document, because the block's bare `security`
/// names a genre of the core and one of `acme`.
#[test]
fn lint_refuses_the_bare_genre_that_the_core_and_the_plugin_define() {
    let sandbox = Sandbox::new();

    let out = sandbox.run(&["lint", "--format", "json", "doc.md"]);

    assert_eq!(out.status.code(), Some(2), "{}", text(&out));
    assert!(text(&out).contains("pack-name-ambiguous"), "{}", text(&out));
}

/// The migration comparison does not read `doc.md` with the core's `security` genre: it does
/// not load the plugin that the root config lists, so it stops as incomplete, exits 2 and
/// names the config. With `--write` it writes nothing.
#[test]
fn migrate_stops_as_incomplete_instead_of_using_the_core_genre() {
    let sandbox = Sandbox::new();

    for args in [&["migrate", "."][..], &["migrate", "--write", "."]] {
        let out = sandbox.run(args);

        let shown = text(&out);
        assert_eq!(out.status.code(), Some(2), "{shown}");
        assert!(shown.contains("error[migrate-lint-failed]"), "{shown}");
        assert!(
            shown.contains("slopvac.toml: the comparison does not load the synced plugins"),
            "{shown}"
        );
        assert!(!shown.contains("Findings:"), "{shown}");
    }
    assert_eq!(
        fs::read_to_string(sandbox.project().join("legacy/slopvac.toml")).unwrap(),
        CONFIG_2X
    );
}

/// A run over `legacy/` alone reads no config that lists a plugin, so its comparison
/// completes.
#[test]
fn migrate_of_a_directory_whose_configs_list_no_plugin_completes() {
    let sandbox = Sandbox::new();

    let out = sandbox.run(&["migrate", "legacy"]);

    assert_eq!(out.status.code(), Some(0), "{}", text(&out));
}
