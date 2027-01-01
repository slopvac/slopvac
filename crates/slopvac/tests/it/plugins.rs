//! The `slopvac plugins` group through the installed binary: the command tree, exit codes and
//! the codes a failure reports (policies.md, 3.5).
#![allow(
    clippy::expect_used,
    clippy::unwrap_used,
    reason = "test code: a panic is a failed test"
)]

use crate::signed_fixture;

use crate::plugins_output;

use assert_cmd::Command;
use predicates::prelude::*;
use std::fmt::Write as _;
use std::fs;
use std::net::TcpListener;
use std::sync::Arc;
use std::sync::atomic::{AtomicBool, AtomicUsize, Ordering};

/// A project directory and per-user directories that belong to one test.
struct Sandbox {
    dir: tempfile::TempDir,
}

impl Sandbox {
    fn new() -> Self {
        let dir = tempfile::tempdir().expect("tempdir");
        fs::create_dir_all(dir.path().join("project/.slopvac")).unwrap();
        Self { dir }
    }

    fn project(&self) -> std::path::PathBuf {
        self.dir.path().join("project")
    }

    fn write_lock(&self, entries: &str) {
        fs::write(
            self.project().join(".slopvac/plugins.lock"),
            format!("schema_version = 3\n{entries}"),
        )
        .unwrap();
    }

    /// The same binary and environment as [`Sandbox::slopvac`], as a snapbox command.
    fn snap(&self) -> snapbox::cmd::Command {
        let home = self.dir.path().join("home");
        let mut cmd = snapbox::cmd::Command::new(snapbox::cmd::cargo_bin!("slopvac"))
            .current_dir(self.project())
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
            cmd = cmd.env_remove(var);
        }
        cmd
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

    /// [`Sandbox::slopvac`] with `SLOPVAC_TRUST` naming the content hash of each data plugin the
    /// project's lock pins now, as for a user who trusted each data plugin they list.
    fn slopvac_trusting_data(&self) -> Command {
        let mut cmd = self.slopvac();
        let hashes: Vec<String> = slopvac_plugins::lock::read_project_lock(&self.project(), false)
            .map_or_default(|lock| {
                lock.plugins()
                    .iter()
                    .filter(|p| p.kind == slopvac_plugins::lock::PluginKind::Data)
                    .map(|p| {
                        // A directory read in place is named by its id and path text
                        // (policies.md, section 1.6), any other source by the lock's digest.
                        let tree = match p.source.kind() {
                            slopvac_plugins::lock::SourceKind::Path(rel)
                                if self.project().join(rel).is_dir() =>
                            {
                                slopvac_plugins::lock::Digest::of_path_source(rel).to_string()
                            }
                            _ => p.digest.to_string(),
                        };
                        slopvac_plugins::trust::data_trust_hash(p.id.as_str(), &tree).to_string()
                    })
                    .collect()
            });
        if !hashes.is_empty() {
            cmd.env("SLOPVAC_TRUST", hashes.join(","));
        }
        cmd
    }
}

/// A data plugin manifest that meets the manifest schema, for plugin `id` at `version`.
fn data_manifest(id: &str, version: &str) -> String {
    format!(
        "schema_version = 3\nid = \"{id}\"\nversion = \"{version}\"\nslopvac_api = 1\nkind = \"data\"\n"
    )
}

mod conformance {
    use super::*;
    /// `docs/contract/plugins.md` section 8: the help of `plugins trust` is exactly this
    /// paragraph: one statement of what it records and one general refusal.
    #[test]
    fn plugins_trust_help_states_its_validation_refusals() {
        let sandbox = Sandbox::new();
        let assert = sandbox
            .slopvac()
            .args(["plugins", "trust", "--help"])
            .assert()
            .success();
        let out = String::from_utf8(assert.get_output().stdout.clone()).unwrap();
        let paragraph = out.split("\n\n").next().unwrap();
        assert_eq!(
            paragraph,
            "Record trust for an installed plugin, after checking it against the lock and its \
             provenance: the trust hash of a code plugin, or, for a data plugin, the content hash \
             that the lock pins or the location of the project directory it reads in place. \
             Refuse an entry below its provenance floor \
             with `lock-provenance-downgrade` unless `--allow-provenance-downgrade` is passed. \
             Exit 2 and record no trust when the plugin, the lock or a check is not valid."
        );
    }

    #[test]
    fn plugins_help_lists_the_group_subcommands() {
        let sandbox = Sandbox::new();
        let assert = sandbox
            .slopvac()
            .args(["plugins", "--help"])
            .assert()
            .success();
        let out = String::from_utf8(assert.get_output().stdout.clone()).unwrap();
        for name in [
            "list", "add", "search", "sync", "status", "outdated", "update", "trust", "untrust",
            "pin", "rotate", "new", "validate", "test", "build", "publish",
        ] {
            assert!(
                out.lines().any(|l| l.trim_start().starts_with(name)),
                "{name} missing:\n{out}"
            );
        }
    }

    #[test]
    fn status_in_a_project_with_no_lockfile_passes() {
        let sandbox = Sandbox::new();
        sandbox
            .slopvac()
            .args(["plugins", "status"])
            .assert()
            .success();
    }

    /// `plugins list` reads no index cache, so it runs with the data and state directories set
    /// and no home or cache directory given.
    #[test]
    fn list_runs_without_a_home_or_cache_directory() {
        let sandbox = Sandbox::new();
        sandbox
            .slopvac()
            .env_remove("HOME")
            .env_remove("XDG_CACHE_HOME")
            .args(["--offline", "plugins", "list"])
            .assert()
            .success();
    }

    /// Conformance: N4
    #[test]
    fn sync_exits_0_when_the_lock_is_in_place() {
        let sandbox = Sandbox::new();
        let plugin = sandbox.project().join("plugins/style");
        fs::create_dir_all(&plugin).unwrap();
        fs::write(
            plugin.join("slopvac-plugin.toml"),
            data_manifest("style", "1.0.0"),
        )
        .unwrap();
        fs::write(plugin.join("rules.yml"), "a: b\n").unwrap();
        let digest = slopvac_plugins::extract::tree_hash_as(
            &plugin,
            slopvac_plugins::extract::ExecSource::Modes,
        )
        .unwrap();
        sandbox.write_lock(&format!(
            "\n[[plugins]]\nid = \"style\"\nkind = \"data\"\nversion = \"1.0.0\"\nslopvac_api = 1\n\
             source = \"plugins/style\"\ndigest = \"{digest}\"\n"
        ));
        sandbox
            .slopvac()
            .args(["--offline", "plugins", "sync"])
            .assert()
            .success()
            .stdout(predicate::str::starts_with("style 1.0.0: in place\n"));
    }

    /// `plugins list --format json` names the files that the loader finds for `provides`: the
    /// globs expanded once each, a file that no glob matches left out, and the core plugin too.
    #[test]
    fn list_json_gives_the_files_the_loader_expands_for_provides() {
        let sandbox = Sandbox::new();
        let plugin = sandbox.project().join("plugins/style");
        fs::create_dir_all(plugin.join("terms")).unwrap();
        fs::write(
            plugin.join("slopvac-plugin.toml"),
            "schema_version = 3\nid = \"style\"\nversion = \"1.0.0\"\nslopvac_api = 1\nkind = \"data\"\n\
             [provides]\nterms = [\"terms/b.toml\", \"terms/*.toml\", \"terms/none-*.toml\"]\n",
        )
        .unwrap();
        for name in ["a.toml", "b.toml", "c.txt"] {
            fs::write(plugin.join("terms").join(name), "x = 1\n").unwrap();
        }
        let digest = slopvac_plugins::extract::tree_hash_as(
            &plugin,
            slopvac_plugins::extract::ExecSource::Modes,
        )
        .unwrap();
        sandbox.write_lock(&format!(
            "\n[[plugins]]\nid = \"style\"\nkind = \"data\"\nversion = \"1.0.0\"\nslopvac_api = 1\n\
             source = \"plugins/style\"\ndigest = \"{digest}\"\n"
        ));
        fs::write(
            sandbox.project().join("slopvac.toml"),
            "schema_version = 3\n[[plugins]]\nid = \"style\"\nsource = \"plugins/style\"\n\
             [[plugins]]\nid = \"extra\"\nsource = \"plugins/extra\"\n",
        )
        .unwrap();
        let (exit, stdout, stderr) =
            ran(sandbox
                .slopvac()
                .args(["--offline", "plugins", "list", "--format", "json"]));
        assert_eq!(exit, Some(0), "{stderr}");
        let doc = plugins_output::document(&stdout);
        assert_eq!(doc["command"], "list");
        let result = &doc["result"];
        assert_eq!(result["not_locked"], serde_json::json!(["extra"]));
        let plugins = result["plugins"].as_array().unwrap();
        assert_eq!(plugins.len(), 1);
        assert_eq!(plugins[0]["id"], "style");
        assert_eq!(plugins[0]["state"], "installed");
        assert_eq!(
            plugins[0]["provides"]["terms"],
            serde_json::json!(["terms/b.toml", "terms/a.toml"])
        );
        let core = &result["core"]["provides"];
        assert!(
            core["styles"]
                .as_array()
                .unwrap()
                .contains(&"styles/ste.toml".into()),
            "{core}"
        );
    }

    /// `plugins list --format json` names the compat styles of the core. They are styles that
    /// `styles` accepts and that no file of the core plugin holds, so `provides.styles` omits them.
    #[test]
    fn list_json_names_the_compat_styles_of_the_core() {
        let sandbox = Sandbox::new();
        let (exit, stdout, stderr) =
            ran(sandbox
                .slopvac()
                .args(["--offline", "plugins", "list", "--format", "json"]));
        assert_eq!(exit, Some(0), "{stderr}");
        let doc = plugins_output::document(&stdout);
        let core = &doc["result"]["core"];
        assert_eq!(
            core["compat_styles"],
            serde_json::json!([
                "core:legacy-strict",
                "core:legacy-normal",
                "core:legacy-relaxed",
                "core:legacy-strict-vocabulary",
                "core:legacy-normal-vocabulary",
                "core:legacy-relaxed-vocabulary"
            ])
        );
        let styles = core["provides"]["styles"].as_array().unwrap();
        assert!(
            styles
                .iter()
                .all(|s| !s.as_str().unwrap().contains("legacy"))
        );
    }

    /// The text listing prints the compat styles of the core on their own line, in the order of
    /// the JSON listing.
    #[test]
    fn list_text_names_the_compat_styles_of_the_core() {
        let sandbox = Sandbox::new();
        let (exit, stdout, stderr) = ran(sandbox.slopvac().args(["--offline", "plugins", "list"]));
        assert_eq!(exit, Some(0), "{stderr}");
        let line = stdout
            .lines()
            .find(|l| l.starts_with("core compat styles:"))
            .unwrap_or_else(|| panic!("a `core compat styles:` line: {stdout}"));
        assert_eq!(
            line,
            "core compat styles: core:legacy-strict, core:legacy-normal, core:legacy-relaxed, \
             core:legacy-strict-vocabulary, core:legacy-normal-vocabulary, \
             core:legacy-relaxed-vocabulary"
        );
    }

    /// An empty inventory and an inventory that could not be produced differ in the document: a
    /// plugin that provides nothing has `provides` with empty lists and no failure, and one whose
    /// glob the loader refuses has no `provides` and a `provides_failure` with a registry code.
    #[test]
    fn list_json_tells_an_empty_inventory_from_one_that_failed() {
        let sandbox = Sandbox::new();
        let mut lock = String::new();
        let mut config = String::from("schema_version = 3\n");
        for (id, provides) in [
            ("empty", ""),
            ("broken", "[provides]\nterms = [\"terms/[\"]\n"),
        ] {
            let plugin = sandbox.project().join("plugins").join(id);
            fs::create_dir_all(&plugin).unwrap();
            fs::write(
                plugin.join("slopvac-plugin.toml"),
                format!("{}{provides}", data_manifest(id, "1.0.0")),
            )
            .unwrap();
            let digest = slopvac_plugins::extract::tree_hash_as(
                &plugin,
                slopvac_plugins::extract::ExecSource::Modes,
            )
            .unwrap();
            write!(
                lock,
                "\n[[plugins]]\nid = \"{id}\"\nkind = \"data\"\nversion = \"1.0.0\"\nslopvac_api = 1\n\
                 source = \"plugins/{id}\"\ndigest = \"{digest}\"\n"
            ).unwrap();
            write!(
                config,
                "[[plugins]]\nid = \"{id}\"\nsource = \"plugins/{id}\"\n"
            )
            .unwrap();
        }
        sandbox.write_lock(&lock);
        fs::write(sandbox.project().join("slopvac.toml"), config).unwrap();
        let (exit, stdout, stderr) =
            ran(sandbox
                .slopvac()
                .args(["--offline", "plugins", "list", "--format", "json"]));
        assert_eq!(exit, Some(0), "{stderr}");
        let doc = plugins_output::document(&stdout);
        let plugins = doc["result"]["plugins"].as_array().unwrap();
        let by_id = |id: &str| plugins.iter().find(|p| p["id"] == id).unwrap();
        let (empty, broken) = (by_id("empty"), by_id("broken"));
        assert_eq!(empty["state"], "installed");
        assert_eq!(empty["provides"]["terms"], serde_json::json!([]));
        assert!(empty.get("provides_failure").is_none(), "{empty}");
        assert_eq!(broken["state"], "installed");
        assert!(broken.get("provides").is_none(), "{broken}");
        let failure = &broken["provides_failure"];
        assert_eq!(failure["code"], "plugin-not-loaded", "{failure}");
        assert!(
            failure["reason"]
                .as_str()
                .is_some_and(|r| r.contains("terms/[")),
            "{failure}"
        );
        assert!(doc["result"]["core"].get("provides_failure").is_none());
    }

    /// A locked path plugin whose files change, as `plugins build` changes them with its
    /// `target` directory, still syncs: the lock pins the path and not the content. `plugins
    /// update` leaves the lock as it was, and the lock holds no digest for the plugin.
    #[test]
    fn a_rebuild_inside_a_locked_path_plugin_does_not_fail_sync() {
        let sandbox = Sandbox::new();
        let plugin = sandbox.project().join("plugins/house style");
        fs::create_dir_all(&plugin).unwrap();
        fs::write(
            plugin.join("slopvac-plugin.toml"),
            data_manifest("style", "1.0.0"),
        )
        .unwrap();
        let offline =
            |sandbox: &Sandbox, args: &[&str]| ran(sandbox.slopvac().arg("--offline").args(args));
        let lock = || fs::read_to_string(sandbox.project().join(".slopvac/plugins.lock")).unwrap();
        fs::write(
            sandbox.project().join("slopvac.toml"),
            "schema_version = 3\n",
        )
        .unwrap();
        let (exit, _, stderr) = offline(
            &sandbox,
            &[
                "plugins",
                "add",
                "style",
                "--source",
                "plugins/house style",
                "--version",
                "=1.0.0",
            ],
        );
        assert_eq!(exit, Some(0), "{stderr}");
        let locked = lock();
        let entries: toml::Table = locked.parse().unwrap();
        let entry = entries["plugins"][0].as_table().unwrap();
        assert_eq!(entry["source"].as_str(), Some("plugins/house style"));
        assert!(entry.get("digest").is_none(), "{locked}");

        fs::create_dir_all(plugin.join("target/plugin")).unwrap();
        fs::write(plugin.join("target/plugin/index.json"), "{}").unwrap();
        let (exit, _, stderr) = offline(&sandbox, &["plugins", "sync"]);
        assert_eq!(exit, Some(0), "{stderr}");
        let _ = offline(&sandbox, &["plugins", "update"]);
        assert_eq!(lock(), locked, "update must not change the lock");
    }

    /// A path plugin that an extended config file declares: the project config cannot take
    /// `plugins add` while that file lists plugins, also after the entry is removed from it, and
    /// the recovery is the whole list in the project config, with sources spelled from it. Sync
    /// then reads both directories in place.
    #[test]
    fn a_plugin_an_extended_file_declares_is_added_again_from_a_project_owned_list() {
        let sandbox = Sandbox::new();
        let project = sandbox.project();
        for id in ["style", "other"] {
            let dir = project.join("plugins").join(id);
            fs::create_dir_all(&dir).unwrap();
            fs::write(dir.join("slopvac-plugin.toml"), data_manifest(id, "1.0.0")).unwrap();
        }
        let offline = |args: &[&str]| {
            let out = sandbox
                .slopvac()
                .arg("--offline")
                .args(args)
                .output()
                .unwrap();
            (out.status.code(), String::from_utf8(out.stderr).unwrap())
        };
        let config = |text: &str| fs::write(project.join("slopvac.toml"), text).unwrap();
        fs::create_dir_all(project.join("config")).unwrap();
        fs::write(
            project.join("config/base.toml"),
            "schema_version = 3\n[[plugins]]\nid = \"other\"\nsource = \"../plugins/other\"\n",
        )
        .unwrap();
        config("schema_version = 3\nextends = [\"config/base.toml\"]\n");

        let (inherited, stderr) =
            offline(&["plugins", "add", "style", "--source", "plugins/style"]);
        assert_eq!(inherited, Some(2), "{stderr}");
        assert!(stderr.contains("plugins-add-inherited"), "{stderr}");

        config(
            "schema_version = 3\nextends = [\"config/base.toml\"]\n[[plugins]]\nid = \"other\"\nsource = \"plugins/other\"\n",
        );
        let added = offline(&["plugins", "add", "style", "--source", "plugins/style"]);
        let synced = offline(&["plugins", "sync"]);

        assert_eq!(added.0, Some(0), "{}", added.1);
        assert_eq!(synced.0, Some(0), "{}", synced.1);
        let locked: toml::Table = fs::read_to_string(project.join(".slopvac/plugins.lock"))
            .unwrap()
            .parse()
            .unwrap();
        let sources: Vec<_> = locked["plugins"]
            .as_array()
            .unwrap()
            .iter()
            .map(|p| (p["id"].as_str().unwrap(), p["source"].as_str().unwrap()))
            .collect();
        assert_eq!(sources, [("style", "plugins/style")]);
    }

    /// `plugins trust` of a project directory whose files a load refuses names the command that
    /// diagnoses them and the directory it runs from, and that command reports the refusal: here
    /// `plugins validate` of the locked path, run from the project root, which finds a category
    /// file that is not UTF-8. The command is one a POSIX shell reads back as the path, so a path
    /// with a space or an apostrophe names the directory too, and trust run from a subdirectory
    /// names the same command. The store records no trust.
    #[rstest::rstest]
    #[case::plain("plugins/style", "")]
    #[case::with_a_space("plugins/my style", "")]
    #[case::with_an_apostrophe("plugins/author's style", "")]
    #[case::from_a_subdirectory("plugins/style", "docs")]
    fn trust_of_a_malformed_path_plugin_names_the_command_that_diagnoses_it(
        #[case] rel: &str,
        #[case] cwd: &str,
    ) {
        let sandbox = Sandbox::new();
        let plugin = sandbox.project().join(rel);
        fs::create_dir_all(plugin.join("categories")).unwrap();
        fs::create_dir_all(sandbox.project().join("docs")).unwrap();
        fs::write(
            plugin.join("slopvac-plugin.toml"),
            format!(
                "{}[provides]\ncategories = [\"categories/*.json\"]\n",
                data_manifest("style", "1.0.0")
            ),
        )
        .unwrap();
        fs::write(plugin.join("categories/words.json"), b"\xff\xfe").unwrap();
        fs::write(
            sandbox.project().join("slopvac.toml"),
            "schema_version = 3\n",
        )
        .unwrap();
        let offline = |args: &[&str]| ran(sandbox.slopvac().arg("--offline").args(args));
        let (exit, _, stderr) = offline(&["plugins", "add", "style", "--source", rel]);
        assert_eq!(exit, Some(0), "{stderr}");

        // A GitHub workflow escapes stderr, which doubles each backslash: the command must
        // still paste.
        let (exit, _, stderr) = ran(sandbox
            .slopvac()
            .env("GITHUB_ACTIONS", "true")
            .current_dir(sandbox.project().join(cwd))
            .args(["--offline", "plugins", "trust", "style"]));
        assert_eq!(exit, Some(2), "{stderr}");
        assert!(
            stderr.starts_with("error[plugins-trust-inputs-failed]: "),
            "{stderr}"
        );
        let args = suggested_validate(&stderr);
        assert_eq!(args.last().map(String::as_str), Some(rel), "{stderr}");
        let args: Vec<&str> = args.iter().map(String::as_str).collect();
        // `plugins validate` reports its findings on standard output.
        let (exit, stdout, stderr) = offline(&args);
        assert_eq!(exit, Some(1), "{stdout}{stderr}");
        assert!(
            stdout.starts_with("error[plugin-file-not-text]: "),
            "{stdout}"
        );
        assert!(!trust_file(&sandbox).exists());
    }

    /// `##[` is the one sequence a valid path source can hold that display rewrites, to a text
    /// with a backslash: no command would paste, so the refusal names none.
    #[test]
    fn trust_names_no_command_for_a_path_that_display_rewrites() {
        let sandbox = Sandbox::new();
        let rel = "plugins/a##[b";
        let plugin = sandbox.project().join(rel);
        fs::create_dir_all(plugin.join("categories")).unwrap();
        fs::write(
            plugin.join("slopvac-plugin.toml"),
            format!(
                "{}[provides]\ncategories = [\"categories/*.json\"]\n",
                data_manifest("style", "1.0.0")
            ),
        )
        .unwrap();
        fs::write(plugin.join("categories/words.json"), b"\xff\xfe").unwrap();
        fs::write(
            sandbox.project().join("slopvac.toml"),
            "schema_version = 3\n",
        )
        .unwrap();
        let offline = |args: &[&str]| ran(sandbox.slopvac().arg("--offline").args(args));
        let (exit, _, stderr) = offline(&["plugins", "add", "style", "--source", rel]);
        assert_eq!(exit, Some(0), "{stderr}");

        let (exit, _, stderr) = offline(&["plugins", "trust", "style"]);
        assert_eq!(exit, Some(2), "{stderr}");
        assert!(
            stderr.starts_with("error[plugins-trust-inputs-failed]: "),
            "{stderr}"
        );
        assert!(!stderr.contains("plugins validate"), "{stderr}");
        assert!(!trust_file(&sandbox).exists(), "{stderr}");
    }

    /// A project directory deeper than a plugin may be: `plugins validate` refuses it with
    /// `plugin-too-many-entries`, `plugins trust` refuses it, names that command and records
    /// nothing, and a lint run that loads it in place, trusted, refuses it with the same code,
    /// so all three agree on the listing limits (plugins.md, section 8). The data plugin lists
    /// the directory for its `provides` glob; the code plugin provides no file, so nothing else
    /// lists it. The exact count, depth and exclusion boundaries are the unit tests of
    /// `check_listed_entries`.
    #[rstest::rstest]
    #[case::data_with_a_glob(
        "style",
        format!(
            "{}[provides]\ncategories = [\"categories/*.json\"]\n",
            data_manifest("style", "1.0.0")
        )
    )]
    #[case::code_without_a_glob(
        "fmt",
        "schema_version = 3\nid = \"fmt\"\nversion = \"1.0.0\"\nslopvac_api = 1\n\
         kind = \"code\"\n[provides]\n[plugin]\ncommand = \"bin/fmt\"\nnetwork = false\n\
         hooks = []\nfeatures = { required = [], optional = [] }\n"
            .to_owned()
    )]
    fn validate_trust_and_lint_refuse_the_same_plugin_directory_past_the_listing_limits(
        #[case] id: &str,
        #[case] manifest: String,
    ) {
        let sandbox = Sandbox::new();
        let project = sandbox.project();
        let rel = format!("plugins/{id}");
        let plugin = project.join(&rel);
        let deep = plugin.join("d/".repeat(20));
        fs::create_dir_all(&deep).unwrap();
        fs::create_dir_all(plugin.join("bin")).unwrap();
        fs::write(plugin.join("slopvac-plugin.toml"), manifest).unwrap();
        fs::write(plugin.join("bin/fmt"), "#!/bin/sh\nexit 0\n").unwrap();
        fs::write(deep.join("f.txt"), "").unwrap();
        fs::write(project.join("slopvac.toml"), "schema_version = 3\n").unwrap();
        fs::write(project.join("a.md"), "Some text.\n").unwrap();
        let offline = |args: &[&str]| ran(sandbox.slopvac().arg("--offline").args(args));
        let (exit, _, stderr) = offline(&["plugins", "add", id, "--source", &rel]);
        assert_eq!(exit, Some(0), "{stderr}");

        let (exit, stdout, stderr) = offline(&["plugins", "validate", &rel]);
        assert_eq!(exit, Some(1), "{stdout}{stderr}");
        assert!(
            stdout.starts_with("error[plugin-too-many-entries]: "),
            "{stdout}"
        );

        // `plugins trust` has no JSON output: assert its code, and run the command it names.
        let (exit, _, stderr) = offline(&["plugins", "trust", id]);
        assert_eq!(exit, Some(2), "{stderr}");
        assert!(
            stderr.starts_with("error[plugins-trust-inputs-failed]: "),
            "{stderr}"
        );
        let args = suggested_validate(&stderr);
        let args: Vec<&str> = args.iter().map(String::as_str).collect();
        let (exit, stdout, errors) = offline(&args);
        assert_eq!(exit, Some(1), "{stdout}{errors}");
        assert!(
            stdout.starts_with("error[plugin-too-many-entries]: "),
            "{stdout}"
        );
        assert!(!trust_file(&sandbox).exists(), "{stderr}");

        let out = sandbox
            .slopvac_trusting_data()
            .args(["--offline", "lint", "--format", "json", "a.md"])
            .output()
            .unwrap();
        let report = serde_json::from_slice::<serde_json::Value>(&out.stdout);
        assert!(report.is_ok(), "{}", String::from_utf8_lossy(&out.stdout));
        let report = report.unwrap();
        assert_eq!(out.status.code(), Some(2), "{report}");
        let codes: Vec<&str> = report["notices"]
            .as_array()
            .unwrap()
            .iter()
            .filter_map(|n| n["code"].as_str())
            .collect();
        assert!(codes.contains(&"plugin-too-many-entries"), "{report}");
    }

    /// The arguments of the `slopvac plugins validate` command that `stderr` names, split by
    /// a shell as for a user who pastes it.
    fn suggested_validate(stderr: &str) -> Vec<String> {
        let named = stderr
            .split('`')
            .find(|part| part.starts_with("slopvac plugins validate "));
        assert!(named.is_some(), "names no validate command: {stderr}");
        let words = named.unwrap().trim_start_matches("slopvac ");
        let split = Command::new("sh")
            .arg("-c")
            .arg(format!("printf '%s\\0' {words}"))
            .output()
            .unwrap();
        assert!(split.status.success(), "{named:?}: {split:?}");
        String::from_utf8(split.stdout)
            .unwrap()
            .split_terminator('\0')
            .map(str::to_owned)
            .collect()
    }

    /// The `.error` object of a `--json` run of the `plugins` group.
    fn json_error(cmd: &mut Command) -> (Option<i32>, serde_json::Value) {
        let out = cmd.output().unwrap();
        let doc = serde_json::from_slice::<serde_json::Value>(&out.stdout);
        assert!(doc.is_ok(), "{}", String::from_utf8_lossy(&out.stdout));
        (out.status.code(), doc.unwrap()["error"].clone())
    }

    /// The failures of `plugins add` and `plugins sync` whose cause names no path outside the
    /// project show that cause, not the withheld sentence: a path plugin whose manifest the
    /// loader refuses names its manifest, and a data directory whose `slopvac` entry is a file
    /// names the plugin store, both without an absolute path.
    #[test]
    fn add_and_sync_failures_with_a_path_free_cause_show_it() {
        let sandbox = Sandbox::new();
        let project = sandbox.project();
        let plugin = project.join("plugins/style");
        fs::create_dir_all(&plugin).unwrap();
        fs::write(
            plugin.join("slopvac-plugin.toml"),
            format!(
                "{}homepage = \"https://example.com/a b\"\n",
                data_manifest("style", "1.0.0")
            ),
        )
        .unwrap();
        fs::write(project.join("slopvac.toml"), "schema_version = 3\n").unwrap();
        let root = sandbox.dir.path().to_string_lossy().into_owned();
        let (exit, error) = json_error(sandbox.slopvac().args([
            "--offline",
            "plugins",
            "add",
            "style",
            "--source",
            "plugins/style",
            "--json",
        ]));
        assert_eq!(exit, Some(2), "{error}");
        assert_eq!(error["code"], "sync-failed", "{error}");
        let message = error["message"].as_str().unwrap();
        // The manifest is inside the project, and a data plugin has no Python environment.
        assert!(
            message.contains(" plugins/style/slopvac-plugin.toml "),
            "{message}"
        );
        assert!(!message.contains("Python"), "{message}");
        assert!(!message.contains(&root), "{message}");

        fs::write(
            plugin.join("slopvac-plugin.toml"),
            data_manifest("style", "1.0.0"),
        )
        .unwrap();
        let data = sandbox.dir.path().join("data-file");
        fs::create_dir_all(&data).unwrap();
        fs::write(data.join("slopvac"), "").unwrap();
        let (exit, error) = json_error(sandbox.slopvac().env("XDG_DATA_HOME", &data).args([
            "--offline",
            "plugins",
            "sync",
            "--json",
        ]));
        assert_eq!(exit, Some(2), "{error}");
        assert_eq!(error["code"], "sync-failed", "{error}");
        let message = error["message"].as_str().unwrap();
        assert!(message.contains("plugin store"), "{message}");
        assert!(!message.contains(&root), "{message}");
    }

    /// `plugins sync` names a manifest that it cannot use as policies section 1.7 shows a path:
    /// the manifest of a tree used in place in the project relative to the project root, and the
    /// manifest of a tree extracted to the plugin store as `<external>/slopvac-plugin.toml`.
    #[rstest::rstest]
    #[case::in_place("plugins/style", "plugins/style/slopvac-plugin.toml")]
    #[case::extracted_to_the_store("dist/style.tar.gz", "<external>/slopvac-plugin.toml")]
    fn sync_names_an_unusable_manifest_by_where_its_tree_is(
        #[case] source: &str,
        #[case] shown: &str,
    ) {
        let sandbox = Sandbox::new();
        let project = sandbox.project();
        let manifest = format!(
            "{}homepage = \"https://example.com/a b\"\n",
            data_manifest("style", "1.0.0")
        );
        let digest = if source.ends_with(".tar.gz") {
            let archive = signed_fixture::targz(&[("slopvac-plugin.toml", manifest.as_bytes())]);
            fs::create_dir_all(project.join("dist")).unwrap();
            fs::write(project.join(source), &archive).unwrap();
            slopvac_plugins::oci::Digest::of(&archive).to_string()
        } else {
            let plugin = project.join(source);
            fs::create_dir_all(&plugin).unwrap();
            fs::write(plugin.join("slopvac-plugin.toml"), &manifest).unwrap();
            slopvac_plugins::extract::tree_hash_as(
                &plugin,
                slopvac_plugins::extract::ExecSource::Modes,
            )
            .unwrap()
            .to_string()
        };
        sandbox.write_lock(&format!(
            "\n[[plugins]]\nid = \"style\"\nkind = \"data\"\nversion = \"1.0.0\"\nslopvac_api = 1\n\
             source = \"{source}\"\ndigest = \"{digest}\"\n"
        ));
        fs::write(
            project.join("slopvac.toml"),
            format!("schema_version = 3\n[[plugins]]\nid = \"style\"\nsource = \"{source}\"\n"),
        )
        .unwrap();
        let (exit, error) =
            json_error(
                sandbox
                    .slopvac()
                    .args(["--offline", "plugins", "sync", "--json"]),
            );
        assert_eq!(exit, Some(2), "{error}");
        assert_eq!(error["code"], "sync-failed", "{error}");
        let message = error["message"].as_str().unwrap();
        assert!(
            message.contains(&format!(
                "the manifest {shown} cannot be used: it does not meet the plugin manifest contract"
            )),
            "{message}"
        );
        assert!(
            !message.contains(&sandbox.dir.path().to_string_lossy().into_owned()),
            "{message}"
        );
    }

    /// `plugins status` names a manifest that sync cannot use as that, not as a failed Python
    /// environment, which a data plugin does not have.
    #[test]
    fn status_names_an_unusable_manifest_of_a_data_plugin_without_a_python_environment() {
        let sandbox = Sandbox::new();
        let project = sandbox.project();
        let plugin = project.join("plugins/style");
        fs::create_dir_all(&plugin).unwrap();
        let manifest = plugin.join("slopvac-plugin.toml");
        fs::write(&manifest, data_manifest("style", "1.0.0")).unwrap();
        fs::write(project.join("slopvac.toml"), "schema_version = 3\n").unwrap();
        let added = sandbox
            .slopvac()
            .args([
                "--offline",
                "plugins",
                "add",
                "style",
                "--source",
                "plugins/style",
            ])
            .output()
            .unwrap();
        assert!(added.status.success(), "{added:?}");
        let broken = format!(
            "{}homepage = \"https://example.com/a b\"\n",
            data_manifest("style", "1.0.0")
        );
        fs::write(&manifest, broken).unwrap();
        let out = sandbox
            .slopvac()
            .args(["--offline", "plugins", "status"])
            .output()
            .unwrap();
        assert_eq!(out.status.code(), Some(2), "{out:?}");
        let stdout = String::from_utf8_lossy(&out.stdout);
        let line = stdout
            .lines()
            .find(|l| l.starts_with("style 1.0.0 (data): "))
            .unwrap_or_default();
        let parts: Vec<&str> = line.split("; ").collect();
        assert!(
            parts.contains(&"the manifest plugins/style/slopvac-plugin.toml cannot be used: it does not meet the plugin manifest contract"),
            "{stdout}"
        );
        assert!(!line.contains("python"), "{stdout}");
    }

    /// The trust store file of the sandbox: the state directory under `XDG_STATE_HOME`.
    fn trust_file(sandbox: &Sandbox) -> std::path::PathBuf {
        sandbox.dir.path().join("home/state/slopvac/trust.json")
    }

    /// A version 2 trust store whose one key pin names no registry host.
    fn write_hostless_pin(sandbox: &Sandbox) -> String {
        let key = minisign::KeyPair::generate_unencrypted_keypair()
            .unwrap()
            .pk
            .to_base64();
        let fingerprint = slopvac_plugins::sign::PublicKey::from_base64(&key)
            .unwrap()
            .fingerprint();
        let text = format!(
            "{{\"schema_version\":2,\"records\":[],\"pins\":[{{\"namespace\":\"acme\",\"fingerprint\":\"{fingerprint}\",\"key\":\"{key}\",\"pinned_at\":\"2026-11-01T00:00:00Z\"}}]}}"
        );
        let file = trust_file(sandbox);
        fs::create_dir_all(file.parent().unwrap()).unwrap();
        fs::write(&file, &text).unwrap();
        text
    }

    /// Every `plugins` command builds its key policy from the trust store's pins, so a store whose
    /// pins cannot be read stops the command, and is never read as a store without pins.
    #[rstest::rstest]
    #[case::status(&["--offline", "plugins", "status"])]
    #[case::sync(&["--offline", "plugins", "sync"])]
    fn k23_a_pin_without_a_registry_host_is_a_damaged_store_that_stops_the_command(
        #[case] args: &[&str],
    ) {
        let sandbox = Sandbox::new();
        let before = write_hostless_pin(&sandbox);
        let out = sandbox.slopvac().args(args).assert().code(2);
        let stderr = String::from_utf8(out.get_output().stderr.clone()).unwrap();
        assert_eq!(
            stderr,
            "error[plugins-store-failed]: the trust store <external>/trust.json is damaged: a key pin names no registry host\n"
        );
        assert_eq!(fs::read_to_string(trust_file(&sandbox)).unwrap(), before);
    }

    /// The store of [`write_hostless_pin`] as version 1, the form before pins named a host.
    fn write_version_1_pin(sandbox: &Sandbox) -> String {
        let text =
            write_hostless_pin(sandbox).replacen("\"schema_version\":2", "\"schema_version\":1", 1);
        fs::write(trust_file(sandbox), &text).unwrap();
        text
    }

    /// A version 1 store with a key pin is a damaged store that stops the command: nothing is
    /// migrated, and the file is kept as it is.
    #[rstest::rstest]
    #[case::status(&["--offline", "plugins", "status"])]
    #[case::sync(&["--offline", "plugins", "sync"])]
    fn a_version_1_store_with_a_pin_is_a_damaged_store_that_stops_the_command(
        #[case] args: &[&str],
    ) {
        let sandbox = Sandbox::new();
        let before = write_version_1_pin(&sandbox);
        let out = sandbox.slopvac().args(args).assert().code(2);
        let stderr = String::from_utf8(out.get_output().stderr.clone()).unwrap();
        assert_eq!(
            stderr,
            "error[plugins-store-failed]: the trust store <external>/trust.json is damaged: unsupported schema_version\n"
        );
        assert_eq!(fs::read_to_string(trust_file(&sandbox)).unwrap(), before);
    }

    /// A version 2 pin of a fresh key on `registry`, as `plugins pin` writes it.
    fn pin_json(registry: &str, key: &str) -> String {
        format!(
            "{{\"registry\":\"{registry}\",\"namespace\":\"acme\",\"fingerprint\":\"LEAKME-SECRET-123\",\"key\":\"{key}\",\"pinned_at\":\"2026-11-01T00:00:00Z\"}}"
        )
    }

    fn fresh_key() -> String {
        minisign::KeyPair::generate_unencrypted_keypair()
            .unwrap()
            .pk
            .to_base64()
    }

    /// A kind of damage to a trust store that is not a parse failure.
    #[derive(Debug, Clone, Copy)]
    enum Damage {
        OverCap,
        PinDuplicate,
        UnknownField,
        PinKey,
        PinFingerprint,
        RecordHash,
    }

    /// A damaged store of each kind. Where the kind has a field of its own, that field holds the
    /// secret-looking marker that the test looks for in the output.
    fn damaged_store(kind: Damage) -> String {
        let store = |records: &str, pins: &str| {
            format!("{{\"schema_version\":2,\"records\":[{records}],\"pins\":[{pins}]}}")
        };
        match kind {
            Damage::OverCap => format!(
                "{}{}",
                store("", &pin_json("ghcr.io", &fresh_key())),
                " ".repeat(8 << 20)
            ),
            Damage::PinDuplicate => store(
                "",
                &format!(
                    "{},{}",
                    pin_json("ghcr.io", &fresh_key()),
                    pin_json("ghcr.io:443", &fresh_key())
                ),
            ),
            Damage::UnknownField => {
                "{\"schema_version\":2,\"records\":[],\"pins\":[],\"LEAKME-SECRET-123\":1}"
                    .to_owned()
            }
            Damage::PinKey => store("", &pin_json("ghcr.io", "LEAKME-SECRET-123")),
            // A valid key under a fingerprint that is not its own.
            Damage::PinFingerprint => store("", &pin_json("ghcr.io", &fresh_key())),
            Damage::RecordHash => store(
                "{\"hash\":\"sha256:LEAKME-SECRET-123\",\"name\":\"fmt\",\"version\":null,\"source\":\"test\",\
                 \"key_fingerprint\":null,\"declaration\":{\"network\":false,\"hooks\":[],\
                 \"required_features\":[],\"optional_features\":[]},\"recorded_at\":\"2026-11-01T00:00:00Z\"}",
                "",
            ),
        }
    }

    /// The command names each kind of damage other than a parse failure with its fixed catalog
    /// phrase, and no part of the file reaches the output. The command leaves the file as it is.
    /// The two tests above cover a schema version that this build does not read and a pin with no
    /// registry host.
    #[rstest::rstest]
    #[case::over_cap(Damage::OverCap, &["status"], "larger than 8 MiB")]
    #[case::pin_duplicate(
        Damage::PinDuplicate,
        &["status"],
        "two key pins name the same registry host and namespace"
    )]
    #[case::unknown_field(Damage::UnknownField, &["status"], "it does not hold a valid trust store")]
    #[case::pin_key(
        Damage::PinKey,
        &["status"],
        "a key pin holds a key that is not a minisign public key"
    )]
    #[case::pin_fingerprint(
        Damage::PinFingerprint,
        &["status"],
        "a key pin holds a key that its fingerprint does not name"
    )]
    #[case::record_hash(
        Damage::RecordHash,
        &["untrust", "fmt"],
        "a trust record holds a hash that is not a content hash"
    )]
    fn a_damaged_store_is_named_with_its_fixed_phrase_and_quotes_nothing(
        #[case] kind: Damage,
        #[case] command: &[&str],
        #[case] phrase: &str,
    ) {
        let sandbox = Sandbox::new();
        let before = damaged_store(kind);
        let file = trust_file(&sandbox);
        fs::create_dir_all(file.parent().unwrap()).unwrap();
        fs::write(&file, &before).unwrap();

        let out = sandbox
            .slopvac()
            .args(["--offline", "plugins"])
            .args(command)
            .assert()
            .code(2);

        let (stdout, stderr) = (
            String::from_utf8(out.get_output().stdout.clone()).unwrap(),
            String::from_utf8(out.get_output().stderr.clone()).unwrap(),
        );
        assert_eq!(
            stderr,
            format!(
                "error[plugins-store-failed]: the trust store <external>/trust.json is damaged: {phrase}\n"
            )
        );
        for part in ["LEAKME", "SECRET", "-123"] {
            assert!(
                !stdout.contains(part) && !stderr.contains(part),
                "{stdout}{stderr}"
            );
        }
        assert_eq!(fs::read_to_string(&file).unwrap(), before);
    }

    /// `pin` and `rotate` refuse a reserved namespace before the trust store is read, so a damaged
    /// store does not hide the refusal.
    #[rstest::rstest]
    #[case::pin_core(&["plugins", "pin", "core", &"a".repeat(64), "--key", "missing.pub"], "core")]
    #[case::rotate_slopvac(
        &["plugins", "rotate", "slopvac", &"a".repeat(64), "--statement", "m", "--old-signature", "m", "--new-signature", "m"],
        "slopvac"
    )]
    fn a_reserved_namespace_is_refused_before_a_damaged_store_is_read(
        #[case] args: &[&str],
        #[case] namespace: &str,
    ) {
        let sandbox = Sandbox::new();
        let file = trust_file(&sandbox);
        fs::create_dir_all(file.parent().unwrap()).unwrap();
        fs::write(&file, "{not json").unwrap();
        let out = sandbox.slopvac().args(args).assert().code(2);
        let stderr = String::from_utf8(out.get_output().stderr.clone()).unwrap();
        assert_eq!(
            stderr,
            format!(
                "error[namespace-reserved]: namespace `{namespace}` is reserved; no key can be pinned for it\n"
            )
        );
        assert_eq!(fs::read_to_string(&file).unwrap(), "{not json");
    }

    /// The plugin store is the per-user data directory (doctor.md, "Directories"), never the cache.
    #[test]
    fn sync_writes_the_plugin_store_to_the_data_directory_and_not_the_cache() {
        let sandbox = Sandbox::new();
        sandbox
            .slopvac()
            .args(["--offline", "plugins", "sync"])
            .assert()
            .success();
        let home = sandbox.dir.path().join("home");
        assert!(
            home.join("data/slopvac/trees").is_dir(),
            "no store in the data directory"
        );
        assert!(
            !home.join("cache/slopvac").exists(),
            "the cache directory holds a store"
        );
    }

    #[test]
    fn sync_of_an_unsigned_oci_plugin_exits_2_with_its_own_code() {
        let sandbox = Sandbox::new();
        sandbox.write_lock(
            "\n[[plugins]]\nid = \"style\"\nkind = \"data\"\nversion = \"1.0.0\"\nslopvac_api = 1\n\
             source = \"oci://registry.invalid/acme/style:1.0.0\"\n\
             digest = \"sha256:0123456789abcdef0123456789abcdef0123456789abcdef0123456789abcdef\"\n",
        );
        sandbox
            .slopvac()
            .args(["--offline", "plugins", "sync"])
            .assert()
            .code(2)
            .stderr(predicate::str::starts_with("error[sync-unsigned]: "));
    }

    /// A lock entry with a signature record, for an OCI plugin that no cache holds.
    const SIGNED_UNCACHED: &str = "\n[[plugins]]\nid = \"style\"\nkind = \"data\"\nversion = \"1.0.0\"\n\
        slopvac_api = 1\nsource = \"oci://registry.invalid/acme/style:1.0.0\"\n\
        digest = \"sha256:0123456789abcdef0123456789abcdef0123456789abcdef0123456789abcdef\"\n\
        [plugins.signature]\nkey_id = \"A1B2C3D4E5F60718\"\nnot_before = \"2026-11-01T00:00:00Z\"\n";

    /// Offline mode from any source stops the run before the registry: the cache has no copy, so
    /// the failure is the offline one. A run that went online would fail another way.
    ///
    /// Conformance: N2
    #[rstest::rstest]
    #[case::flag(&["--offline", "plugins", "sync"], &[], None)]
    #[case::environment(&["plugins", "sync"], &[("SLOPVAC_OFFLINE", "1")], None)]
    #[case::project_config(
        &["plugins", "sync"], &[], Some(("slopvac.toml", "schema_version = 3\n[network]\noffline = true\n"))
    )]
    #[case::extended_config(
        &["plugins", "sync"], &[], Some(("slopvac.toml", "schema_version = 3\nextends = [\"base.toml\"]\n"))
    )]
    #[case::extended_true_then_project_false(
        &["plugins", "sync"], &[], Some((
            "slopvac.toml",
            "schema_version = 3\nextends = [\"base.toml\"]\n[network]\noffline = false\n"
        ))
    )]
    fn sync_offline_from_any_source_reports_the_missing_cache_entry(
        #[case] args: &[&str],
        #[case] vars: &[(&str, &str)],
        #[case] config: Option<(&str, &str)>,
    ) {
        let sandbox = Sandbox::new();
        sandbox.write_lock(SIGNED_UNCACHED);
        if let Some((name, text)) = config {
            fs::write(sandbox.project().join(name), text).unwrap();
            fs::write(
                sandbox.project().join("base.toml"),
                "schema_version = 3\n[network]\noffline = true\n",
            )
            .unwrap();
        }
        sandbox
            .slopvac()
            .envs(vars.iter().copied())
            .args(args)
            .assert()
            .code(2)
            .stderr(predicate::str::starts_with(
                "error[offline-plugin-missing]: ",
            ));
    }

    /// The network boundary of a run: a local proxy that counts every connection the binary opens.
    /// The registry and revocation clients read the proxy settings of the environment, so any
    /// request, the revocation fetch included, reaches it. It answers nothing.
    struct NetworkTally {
        port: u16,
        listener: Arc<TcpListener>,
        seen: Arc<AtomicUsize>,
        stop: Arc<AtomicBool>,
        worker: std::sync::Mutex<Option<std::thread::JoinHandle<()>>>,
    }

    impl NetworkTally {
        fn start() -> Self {
            let listener = Arc::new(TcpListener::bind("127.0.0.1:0").expect("bind"));
            listener.set_nonblocking(true).unwrap();
            let port = listener.local_addr().unwrap().port();
            let (seen, stop) = (
                Arc::new(AtomicUsize::new(0)),
                Arc::new(AtomicBool::new(false)),
            );
            let (count, done) = (Arc::clone(&seen), Arc::clone(&stop));
            let accepting = Arc::clone(&listener);
            let worker = std::thread::spawn(move || {
                let listener = accepting;
                while !done.load(Ordering::Acquire) {
                    match listener.accept() {
                        Ok(_) => {
                            count.fetch_add(1, Ordering::AcqRel);
                        }
                        Err(_) => std::thread::sleep(std::time::Duration::from_millis(5)),
                    }
                }
            });
            Self {
                port,
                listener,
                seen,
                stop,
                worker: std::sync::Mutex::new(Some(worker)),
            }
        }

        /// Every connection opened so far. Call it after the child exits. It stops the background
        /// thread and joins it, so a connection that thread accepted is in the count, and then
        /// accepts every connection still waiting in the listen queue. A later call drains the
        /// queue again.
        fn requests(&self) -> usize {
            self.stop.store(true, Ordering::Release);
            if let Some(worker) = self.worker.lock().unwrap().take() {
                worker.join().unwrap();
            }
            while self.listener.accept().is_ok() {
                self.seen.fetch_add(1, Ordering::AcqRel);
            }
            self.seen.load(Ordering::Acquire)
        }

        /// Route every request of a snapbox `cmd` through this proxy.
        fn route_snap(&self, mut cmd: snapbox::cmd::Command) -> snapbox::cmd::Command {
            let url = format!("http://127.0.0.1:{}", self.port);
            for var in [
                "HTTP_PROXY",
                "HTTPS_PROXY",
                "ALL_PROXY",
                "http_proxy",
                "https_proxy",
                "all_proxy",
            ] {
                cmd = cmd.env(var, &url);
            }
            for var in ["NO_PROXY", "no_proxy"] {
                cmd = cmd.env_remove(var);
            }
            cmd
        }

        /// Route every request of `cmd` through this proxy.
        fn route(&self, cmd: &mut Command) {
            let url = format!("http://127.0.0.1:{}", self.port);
            for var in [
                "HTTP_PROXY",
                "HTTPS_PROXY",
                "ALL_PROXY",
                "http_proxy",
                "https_proxy",
                "all_proxy",
            ] {
                cmd.env(var, &url);
            }
            for var in ["NO_PROXY", "no_proxy"] {
                cmd.env_remove(var);
            }
        }
    }

    impl Drop for NetworkTally {
        fn drop(&mut self) {
            self.stop.store(true, Ordering::Release);
        }
    }

    /// `rotate` through the binary with a signature file over its 4 KiB cap, online, with stdin
    /// closed and every request routed to the tally: it exits 2 with the `rotation-invalid` refusal
    /// that names the file, opens no connection, and keeps the pin.
    #[test]
    fn rotate_with_a_signature_file_over_its_cap_exits_2_names_the_file_and_opens_no_connection() {
        let sandbox = Sandbox::new();
        let key = signed_fixture::Key::primary();
        let file = sandbox.dir.path().join("acme.pub");
        fs::write(
            &file,
            format!(
                "untrusted comment: test key\n{}\n",
                key.public().to_base64()
            ),
        )
        .unwrap();
        let fp = key.public().fingerprint();
        sandbox
            .slopvac()
            .args(["--offline", "plugins", "pin", "acme", &fp, "--key"])
            .arg(&file)
            .assert()
            .success();
        let new = signed_fixture::Key::secondary();
        let (old_pk, new_pk) = (key.public(), new.public());
        let statement = format!(
            "{{\"namespace\":\"acme\",\"newKey\":\"{}\",\"newKeyId\":\"{}\",\"notBefore\":\"2026-11-10T00:00:00Z\",\"oldKeyId\":\"{}\",\"schema_version\":1,\"type\":\"rotation\"}}",
            new_pk.to_base64(),
            new_pk.key_id(),
            old_pk.key_id()
        );
        let dir = sandbox.dir.path();
        fs::write(dir.join("rotation.json"), &statement).unwrap();
        fs::write(dir.join("old.minisig"), vec![b'x'; 4097]).unwrap();
        fs::write(dir.join("new.minisig"), new.sign(statement.as_bytes())).unwrap();
        let tally = NetworkTally::start();
        let mut cmd = sandbox.slopvac();
        tally.route(&mut cmd);
        let rotated = cmd
            .args(["plugins", "rotate", "acme", &new_pk.fingerprint()])
            .arg("--statement")
            .arg(dir.join("rotation.json"))
            .arg("--old-signature")
            .arg(dir.join("old.minisig"))
            .arg("--new-signature")
            .arg(dir.join("new.minisig"))
            .write_stdin(Vec::<u8>::new())
            .timeout(std::time::Duration::from_secs(20))
            .assert()
            .code(2);
        assert_eq!(
            String::from_utf8(rotated.get_output().stderr.clone()).unwrap(),
            "error[rotation-invalid]: rotation refused: <external>/old.minisig cannot be read or holds more than 4 KiB\n"
        );
        assert_eq!(tally.requests(), 0, "rotate opened a connection");
        let pins = slopvac_plugins::trust::TrustStore::open(trust_file(&sandbox).parent().unwrap())
            .pinned_map()
            .unwrap();
        let pinned: Vec<(String, String, Vec<String>)> = pins
            .iter()
            .map(|(scope, keys)| {
                (
                    scope.registry().to_owned(),
                    scope.namespace().to_owned(),
                    keys.iter()
                        .map(slopvac_plugins::sign::PublicKey::fingerprint)
                        .collect(),
                )
            })
            .collect();
        assert_eq!(
            pinned,
            [("ghcr.io".to_owned(), "acme".to_owned(), vec![fp])]
        );
    }

    /// Sticky offline: the extended file turns it on, the project turns it off, and the run opens no
    /// connection at all, the revocation fetch included.
    #[test]
    fn sticky_offline_opens_no_connection_when_a_later_layer_says_false() {
        let sandbox = Sandbox::new();
        sandbox.write_lock(SIGNED_UNCACHED);
        fs::write(
            sandbox.project().join("slopvac.toml"),
            "schema_version = 3\nextends = [\"base.toml\"]\n[network]\noffline = false\n",
        )
        .unwrap();
        fs::write(
            sandbox.project().join("base.toml"),
            "schema_version = 3\n[network]\noffline = true\n",
        )
        .unwrap();
        let tally = NetworkTally::start();
        let mut cmd = sandbox.slopvac();
        tally.route(&mut cmd);
        cmd.args(["plugins", "sync"])
            .assert()
            .code(2)
            .stderr(predicate::str::starts_with(
                "error[offline-plugin-missing]: ",
            ));
        assert_eq!(tally.requests(), 0, "an offline run opened a connection");
    }

    /// `SLOPVAC_OFFLINE=1` in the environment with `[network] offline = false` in the config stays
    /// offline: the sync stops at the missing cache entry and never reaches the registry.
    ///
    /// Conformance: N3
    #[test]
    fn the_environment_stays_offline_when_the_config_says_false() {
        let sandbox = Sandbox::new();
        sandbox.write_lock(SIGNED_UNCACHED);
        fs::write(
            sandbox.project().join("slopvac.toml"),
            "schema_version = 3\n[network]\noffline = false\n",
        )
        .unwrap();
        sandbox
            .slopvac()
            .env("SLOPVAC_OFFLINE", "1")
            .args(["plugins", "sync"])
            .assert()
            .code(2)
            .stderr(predicate::str::starts_with(
                "error[offline-plugin-missing]: ",
            ));
    }

    /// The control for the test above: an online run does reach the tally, so a count of zero
    /// there means the run stayed off the network.
    #[test]
    fn an_online_sync_reaches_the_network_tally() {
        let sandbox = Sandbox::new();
        sandbox.write_lock(SIGNED_UNCACHED);
        let tally = NetworkTally::start();
        let mut cmd = sandbox.slopvac();
        tally.route(&mut cmd);
        cmd.args(["plugins", "sync"]).assert().code(2);
        assert!(
            tally.requests() > 0,
            "the tally saw no connection from an online run"
        );
    }

    /// A config id longer than the limit passes the config check but is not a valid plugin id. It
    /// stops the run, and the message names the entry and never the value. (The config check itself
    /// refuses an id with bad characters.) The code is `config-invalid-value`, as contract ruled.
    #[test]
    fn a_too_long_plugin_id_in_the_config_exits_2_and_names_no_value() {
        let id = "a".repeat(5000);
        let sandbox = Sandbox::new();
        sandbox.write_lock(SIGNED_UNCACHED);
        fs::write(
            sandbox.project().join("slopvac.toml"),
            format!(
                "schema_version = 3\n[[plugins]]\nid = \"{id}\"\nsource = \"oci://registry.invalid/acme/x\"\n"
            ),
        )
        .unwrap();
        sandbox
            .slopvac()
            .env("CI", "true")
            .args(["--offline", "plugins", "sync"])
            .assert()
            .code(2)
            .stderr(predicate::str::starts_with("error[config-invalid-value]: "))
            .stderr(predicate::str::contains("plugin entry 1"))
            .stderr(predicate::str::contains(&id).not());
    }

    /// A range that does not parse must stop the run and name the plugin, never the value.
    #[test]
    fn an_invalid_version_range_in_the_config_exits_2_and_names_the_plugin() {
        let sandbox = Sandbox::new();
        fs::write(
            sandbox.project().join("slopvac.toml"),
            "schema_version = 3\n[[plugins]]\nid = \"style\"\nsource = \"oci://registry.invalid/acme/style\"\n\
             version = \"bogus-range\"\n",
        )
        .unwrap();
        sandbox
            .slopvac()
            .args(["--offline", "plugins", "list"])
            .assert()
            .code(2)
            .stderr(predicate::str::starts_with("error[config-invalid-value]: "))
            .stderr(predicate::str::contains("plugin `style`"))
            .stderr(predicate::str::contains("bogus-range").not());
    }

    #[test]
    fn sync_without_a_lock_passes_outside_ci() {
        let sandbox = Sandbox::new();
        sandbox
            .slopvac()
            .args(["--offline", "plugins", "sync"])
            .assert()
            .success();
    }

    /// The output of one run: exit code, standard output and standard error.
    fn ran(cmd: &mut Command) -> (Option<i32>, String, String) {
        let out = cmd.output().unwrap();
        (
            out.status.code(),
            String::from_utf8(out.stdout).unwrap(),
            String::from_utf8(out.stderr).unwrap(),
        )
    }

    /// `--json` and `--format json` print the same one document, which the published schema
    /// accepts. Nothing else goes to standard output or standard error.
    #[test]
    fn sync_json_without_a_lock_prints_one_document_with_no_plugin() {
        let sandbox = Sandbox::new();
        let short = ran(sandbox
            .slopvac()
            .args(["--offline", "plugins", "sync", "--json"]));
        let long =
            ran(sandbox
                .slopvac()
                .args(["--offline", "plugins", "sync", "--format", "json"]));
        assert_eq!(short, long);
        let (code, stdout, stderr) = short;
        assert_eq!(code, Some(0), "{stderr}");
        assert!(stderr.is_empty(), "{stderr}");
        let doc = plugins_output::document(&stdout);
        assert_eq!(doc["command"], "sync");
        assert_eq!(doc["slopvac_version"], env!("CARGO_PKG_VERSION"));
        assert_eq!(doc["result"], serde_json::json!({ "plugins": [] }));
        // No revocation list was ever fetched, which the text report says as a notice line.
        assert_eq!(
            plugins_output::notice_codes(&doc),
            ["revocation-list-missing"]
        );
    }

    /// A failing run prints the document with the error, and keeps its exit code and its error
    /// line on standard error.
    #[rstest::rstest]
    #[case::sync(&["--offline", "plugins", "sync", "--json"], "offline-plugin-missing")]
    #[case::update(&["--offline", "plugins", "update", "--json"], "offline-network-needed")]
    #[case::add(
        &["--offline", "plugins", "add", "other", "--source", "oci://registry.invalid/acme/other", "--json"],
        "offline-network-needed"
    )]
    #[case::outdated(&["--offline", "plugins", "outdated", "--json"], "offline-network-needed")]
    #[case::search(&["--offline", "plugins", "search", "acme", "--json"], "offline-network-needed")]
    fn a_failing_json_run_prints_the_error_and_keeps_exit_2(
        #[case] args: &[&str],
        #[case] code: &str,
    ) {
        let sandbox = Sandbox::new();
        sandbox.write_lock(SIGNED_UNCACHED);
        fs::write(
            sandbox.project().join("slopvac.toml"),
            "schema_version = 3\n",
        )
        .unwrap();
        let (exit, stdout, stderr) = ran(sandbox.slopvac().args(args));
        assert_eq!(exit, Some(2), "{stderr}");
        assert!(stderr.starts_with(&format!("error[{code}]: ")), "{stderr}");
        let doc = plugins_output::document(&stdout);
        assert_eq!(doc["error"]["code"], code, "{stdout}");
        assert!(doc.get("result").is_none(), "{stdout}");
    }

    /// An offline sync that stops on a plugin missing from the cache keeps the revocation
    /// notice that it raised before it stopped.
    #[test]
    fn a_failing_json_sync_keeps_the_revocation_notice() {
        let sandbox = Sandbox::new();
        sandbox.write_lock(SIGNED_UNCACHED);
        fs::write(
            sandbox.project().join("slopvac.toml"),
            "schema_version = 3\n",
        )
        .unwrap();
        let (exit, stdout, stderr) =
            ran(sandbox
                .slopvac()
                .args(["--offline", "plugins", "sync", "--json"]));
        assert_eq!(exit, Some(2), "{stderr}");
        let doc = plugins_output::document(&stdout);
        assert_eq!(doc["error"]["code"], "offline-plugin-missing", "{stdout}");
        assert_eq!(
            plugins_output::notice_codes(&doc),
            ["revocation-list-missing"],
            "{stdout}"
        );
    }

    /// A config that stops the group before the command runs still gives the document.
    #[test]
    fn a_json_run_that_the_config_stops_prints_the_error() {
        let sandbox = Sandbox::new();
        sandbox.write_lock(SIGNED_UNCACHED);
        fs::write(
            sandbox.project().join("slopvac.toml"),
            style_entry("http://registry.invalid/acme/style.tar.gz", None),
        )
        .unwrap();
        let (exit, stdout, stderr) =
            ran(sandbox
                .slopvac()
                .args(["--offline", "plugins", "sync", "--json"]));
        assert_eq!(exit, Some(2), "{stderr}");
        let doc = plugins_output::document(&stdout);
        assert_eq!(doc["command"], "sync");
        assert_eq!(doc["error"]["code"], "config-invalid-value");
        assert!(!stdout.contains("registry.invalid"), "{stdout}");
    }

    /// A `slopvac.toml` that does not parse fails the strict preflight, before the group runs.
    /// The run still prints the document, with the error line on stderr and exit 2.
    #[rstest::rstest]
    #[case::sync("sync")]
    #[case::update("update")]
    #[case::outdated("outdated")]
    fn a_json_run_on_a_malformed_config_prints_the_error_and_keeps_exit_2(#[case] command: &str) {
        let sandbox = Sandbox::new();
        fs::write(
            sandbox.project().join("slopvac.toml"),
            "schema_version = [\n",
        )
        .unwrap();
        let (exit, stdout, stderr) =
            ran(sandbox
                .slopvac()
                .args(["--offline", "plugins", command, "--json"]));
        assert_eq!(exit, Some(2), "{stderr}");
        let line = stderr.lines().next().unwrap_or_default();
        let code = line
            .strip_prefix("error[")
            .and_then(|rest| rest.split_once(']'))
            .map(|(code, _)| code);
        assert!(code.is_some(), "{stderr}");
        let doc = plugins_output::document(&stdout);
        assert_eq!(doc["command"], command);
        assert_eq!(doc["error"]["code"], code.unwrap(), "{stdout}");
        assert_eq!(doc["notices"], serde_json::json!([]));
    }

    /// `--json` stands for `--format json`, so the two do not combine, and the commands that
    /// print no document take neither.
    #[rstest::rstest]
    #[case::with_format(&["plugins", "sync", "--json", "--format", "json"], "cannot be used with")]
    #[case::with_text(&["plugins", "update", "--json", "--format", "text"], "cannot be used with")]
    #[case::outdated(&["plugins", "outdated", "--json", "--format", "json"], "cannot be used with")]
    #[case::search(&["plugins", "search", "acme", "--format", "text", "--json"], "cannot be used with")]
    #[case::publish(
        &["plugins", "publish", "--to", "oci://ghcr.io/acme/x", "--signature", "s", "--json", "--format", "json"],
        "cannot be used with"
    )]
    #[case::status(&["plugins", "status", "--json"], "unexpected argument")]
    #[case::list(&["plugins", "list", "--json", "--format", "json"], "cannot be used with")]
    fn json_flags_that_do_not_apply_are_usage_errors(#[case] args: &[&str], #[case] said: &str) {
        let sandbox = Sandbox::new();
        let (exit, stdout, stderr) = ran(sandbox.slopvac().arg("--offline").args(args));
        assert_eq!(exit, Some(2), "{stderr}");
        assert!(stdout.is_empty(), "{stdout}");
        assert!(stderr.contains(said), "{stderr}");
    }

    /// Conformance: N7
    #[test]
    fn sync_in_ci_without_a_lock_exits_2() {
        let sandbox = Sandbox::new();
        sandbox
            .slopvac()
            .env("CI", "true")
            .args(["--offline", "plugins", "sync"])
            .assert()
            .code(2)
            .stderr(predicate::str::starts_with(
                "error[plugins-lock-unreadable]: ",
            ));
    }

    const STYLE_CONFIG: &str = "schema_version = 3\n[[plugins]]\nid = \"style\"\n\
        source = \"oci://registry.invalid/acme/style\"\n";

    #[test]
    fn sync_in_ci_exits_2_when_a_configured_plugin_is_not_in_the_lock() {
        let sandbox = Sandbox::new();
        // A lock needs at least one entry to be valid, so it locks another plugin that the config
        // also drops. The `unlocked` line is the one under test.
        sandbox.write_lock(&SIGNED_UNCACHED.replace("\"style\"", "\"other\""));
        fs::write(sandbox.project().join("slopvac.toml"), STYLE_CONFIG).unwrap();
        sandbox
            .slopvac()
            .env("CI", "true")
            .args(["--offline", "plugins", "sync"])
            .assert()
            .code(2)
            .stderr(predicate::str::starts_with("error[lock-mismatch]: "))
            .stderr(predicate::str::contains(
                "the lock does not match the configured plugins:",
            ))
            .stderr(predicate::str::contains("unlocked: style"));
    }

    #[test]
    fn sync_in_ci_exits_2_when_a_locked_plugin_is_no_longer_configured() {
        let sandbox = Sandbox::new();
        sandbox.write_lock(SIGNED_UNCACHED);
        fs::write(
            sandbox.project().join("slopvac.toml"),
            "schema_version = 3\n",
        )
        .unwrap();
        sandbox
            .slopvac()
            .env("CI", "true")
            .args(["--offline", "plugins", "sync"])
            .assert()
            .code(2)
            .stderr(predicate::str::starts_with("error[lock-mismatch]: "))
            .stderr(predicate::str::contains("removed: style"));
    }

    /// The lock bytes, to show that a refused CI sync leaves the file as it found it.
    fn lock_bytes(sandbox: &Sandbox) -> Vec<u8> {
        fs::read(sandbox.project().join(".slopvac/plugins.lock")).unwrap()
    }

    /// Writes each `(path, text)` under the project. A path may climb out of it with `..`.
    fn write_files(sandbox: &Sandbox, files: &[(&str, &str)]) {
        for (name, text) in files {
            let path = sandbox.project().join(name);
            fs::create_dir_all(path.parent().unwrap()).unwrap();
            fs::write(path, text).unwrap();
        }
    }

    /// A config entry for `style` with `source` and an optional version requirement.
    fn style_entry(source: &str, version: Option<&str>) -> String {
        let version = version.map_or_else(String::new, |v| format!("version = \"{v}\"\n"));
        format!("schema_version = 3\n[[plugins]]\nid = \"style\"\nsource = \"{source}\"\n{version}")
    }

    /// In CI, a configured source that names another source than the lock, or a locked version
    /// that the configured requirement does not allow, fails before any fetch. The line names the
    /// plugin, and the lockfile is unchanged.
    ///
    /// Conformance: N7
    #[rstest::rstest]
    #[case::other_repository(
        style_entry("oci://registry.invalid/acme/other", None),
        "source: style is configured with a different source from its lock entry"
    )]
    #[case::other_registry_port(
        style_entry("oci://registry.invalid:5000/acme/style", None),
        "source: style is configured with a different source from its lock entry"
    )]
    #[case::path_against_oci(
        style_entry("plugins/style", None),
        "source: style is configured with a different source from its lock entry"
    )]
    #[case::out_of_range(
        style_entry("oci://registry.invalid/acme/style", Some("^2")),
        "out of range: style is locked at 1.0.0, which the configured requirement ^2 does not allow"
    )]
    fn sync_in_ci_exits_2_on_config_drift_and_leaves_the_lock(
        #[case] config: String,
        #[case] line: &str,
    ) {
        let sandbox = Sandbox::new();
        sandbox.write_lock(SIGNED_UNCACHED);
        fs::write(sandbox.project().join("slopvac.toml"), config).unwrap();
        let before = lock_bytes(&sandbox);
        sandbox
            .slopvac()
            .env("CI", "true")
            .args(["--offline", "plugins", "sync"])
            .assert()
            .code(2)
            .stderr(predicate::str::starts_with("error[lock-mismatch]: "))
            .stderr(predicate::str::contains(line));
        assert_eq!(lock_bytes(&sandbox), before);
    }

    /// The documented config form names an OCI repository with no tag, and the lock pins the tag
    /// of the version. They match, so the run goes on to the cache, which here has no copy.
    #[rstest::rstest]
    #[case::untagged(style_entry("oci://registry.invalid/acme/style", None))]
    #[case::untagged_with_a_requirement(style_entry(
        "oci://registry.invalid/acme/style",
        Some("1.0.0")
    ))]
    #[case::other_tag(style_entry("oci://registry.invalid/acme/style:latest", None))]
    fn sync_in_ci_matches_an_untagged_oci_source_with_the_locked_tag(#[case] config: String) {
        let sandbox = Sandbox::new();
        sandbox.write_lock(SIGNED_UNCACHED);
        fs::write(sandbox.project().join("slopvac.toml"), config).unwrap();
        sandbox
            .slopvac()
            .env("CI", "true")
            .args(["--offline", "plugins", "sync"])
            .assert()
            .code(2)
            .stderr(predicate::str::starts_with(
                "error[offline-plugin-missing]: ",
            ));
    }

    /// Outside CI, sync does not compare the config with the lock.
    #[test]
    fn sync_outside_ci_ignores_a_configured_source_that_differs() {
        let sandbox = Sandbox::new();
        sandbox.write_lock(SIGNED_UNCACHED);
        fs::write(
            sandbox.project().join("slopvac.toml"),
            style_entry("oci://registry.invalid/acme/other", Some("^2")),
        )
        .unwrap();
        sandbox
            .slopvac()
            .args(["--offline", "plugins", "sync"])
            .assert()
            .code(2)
            .stderr(predicate::str::starts_with(
                "error[offline-plugin-missing]: ",
            ));
    }

    /// A project plugin at `plugins/style`, locked by its tree hash at that root-relative path.
    fn lock_path_plugin(sandbox: &Sandbox) {
        let plugin = sandbox.project().join("plugins/style");
        fs::create_dir_all(&plugin).unwrap();
        fs::write(
            plugin.join("slopvac-plugin.toml"),
            data_manifest("style", "1.0.0"),
        )
        .unwrap();
        fs::write(plugin.join("rules.yml"), "a: b\n").unwrap();
        let digest = slopvac_plugins::extract::tree_hash_as(
            &plugin,
            slopvac_plugins::extract::ExecSource::Modes,
        )
        .unwrap();
        sandbox.write_lock(&format!(
            "\n[[plugins]]\nid = \"style\"\nkind = \"data\"\nversion = \"1.0.0\"\nslopvac_api = 1\n\
             source = \"plugins/style\"\ndigest = \"{digest}\"\n"
        ));
    }

    /// A config path is relative to the file that declares it. Read that way, each of these names
    /// the locked `plugins/style`, so CI sync installs it in place.
    #[rstest::rstest]
    #[case::root_config(&[("slopvac.toml", "schema_version = 3\n[[plugins]]\nid = \"style\"\nsource = \"plugins/style\"\n")])]
    #[case::extends_from_a_subdirectory(&[
        ("slopvac.toml", "schema_version = 3\nextends = [\"config/base.toml\"]\n"),
        ("config/base.toml", "schema_version = 3\n[[plugins]]\nid = \"style\"\nsource = \"../plugins/style\"\n"),
    ])]
    #[case::extends_from_outside_the_project(&[
        ("slopvac.toml", "schema_version = 3\nextends = [\"../shared/base.toml\"]\n"),
        ("../shared/base.toml", "schema_version = 3\n[[plugins]]\nid = \"style\"\nsource = \"../project/plugins/style\"\n"),
    ])]
    fn sync_in_ci_resolves_a_path_source_against_its_config_file(#[case] files: &[(&str, &str)]) {
        let sandbox = Sandbox::new();
        lock_path_plugin(&sandbox);
        write_files(&sandbox, files);
        sandbox
            .slopvac()
            .env("CI", "true")
            .args(["--offline", "plugins", "sync"])
            .assert()
            .success()
            .stdout(predicate::str::starts_with("style 1.0.0: in place\n"));
    }

    /// A path that resolves to another directory than the locked one is drift.
    #[rstest::rstest]
    #[case::other_directory(&[("slopvac.toml", "schema_version = 3\n[[plugins]]\nid = \"style\"\nsource = \"plugins/other\"\n")])]
    #[case::root_path_in_a_subdirectory_file(&[
        ("slopvac.toml", "schema_version = 3\nextends = [\"config/base.toml\"]\n"),
        ("config/base.toml", "schema_version = 3\n[[plugins]]\nid = \"style\"\nsource = \"plugins/style\"\n"),
    ])]
    fn sync_in_ci_exits_2_when_a_path_source_resolves_elsewhere(#[case] files: &[(&str, &str)]) {
        let sandbox = Sandbox::new();
        lock_path_plugin(&sandbox);
        write_files(&sandbox, files);
        let before = lock_bytes(&sandbox);
        sandbox
            .slopvac()
            .env("CI", "true")
            .args(["--offline", "plugins", "sync"])
            .assert()
            .code(2)
            .stderr(predicate::str::starts_with("error[lock-mismatch]: "))
            .stderr(predicate::str::contains(
                "source: style is configured with a different source from its lock entry",
            ));
        assert_eq!(lock_bytes(&sandbox), before);
    }

    /// A source that the lock would refuse makes the config invalid for every `plugins` command,
    /// in CI or not. The message names the plugin, never the value.
    #[rstest::rstest]
    #[case::sync_in_ci(&["--offline", "plugins", "sync"], true)]
    #[case::sync(&["--offline", "plugins", "sync"], false)]
    #[case::status(&["--offline", "plugins", "status"], false)]
    #[case::list(&["--offline", "plugins", "list"], false)]
    fn an_invalid_source_in_the_config_fails_every_plugins_command(
        #[case] args: &[&str],
        #[case] ci: bool,
    ) {
        let sandbox = Sandbox::new();
        sandbox.write_lock(SIGNED_UNCACHED);
        fs::write(
            sandbox.project().join("slopvac.toml"),
            style_entry("http://registry.invalid/acme/style.tar.gz", None),
        )
        .unwrap();
        let mut cmd = sandbox.slopvac();
        if ci {
            cmd.env("CI", "true");
        }
        cmd.args(args)
            .assert()
            .code(2)
            .stderr(predicate::str::starts_with("error[config-invalid-value]: "))
            .stderr(predicate::str::contains("plugin `style`"))
            .stderr(predicate::str::contains("registry.invalid").not());
    }

    /// An `oci://` source with no repository, or with an empty tag, is malformed. The config may
    /// leave out the tag or digest, but not get one wrong.
    #[rstest::rstest]
    #[case::host_only("oci://registry.invalid")]
    #[case::empty_tag("oci://registry.invalid/acme/style:")]
    #[case::empty_tag_and_a_digest(
        "oci://registry.invalid/acme/style:@sha256:0123456789abcdef0123456789abcdef0123456789abcdef0123456789abcdef"
    )]
    fn a_malformed_oci_source_in_the_config_is_invalid(#[case] source: &str) {
        let sandbox = Sandbox::new();
        sandbox.write_lock(SIGNED_UNCACHED);
        fs::write(
            sandbox.project().join("slopvac.toml"),
            style_entry(source, None),
        )
        .unwrap();
        sandbox
            .slopvac()
            .env("CI", "true")
            .args(["--offline", "plugins", "sync"])
            .assert()
            .code(2)
            .stderr(predicate::str::starts_with("error[config-invalid-value]: "))
            .stderr(predicate::str::contains("plugin `style`"));
    }

    /// An online CI sync refuses drift before it opens any connection, the revocation fetch
    /// included, and leaves the lock as it found it. The control above shows that an online sync
    /// does reach the tally.
    #[test]
    fn an_online_sync_in_ci_refuses_drift_before_any_request() {
        let sandbox = Sandbox::new();
        sandbox.write_lock(SIGNED_UNCACHED);
        fs::write(
            sandbox.project().join("slopvac.toml"),
            style_entry("oci://registry.invalid/acme/other", None),
        )
        .unwrap();
        let before = lock_bytes(&sandbox);
        let tally = NetworkTally::start();
        let mut cmd = sandbox.slopvac();
        tally.route(&mut cmd);
        cmd.env("CI", "true")
            .args(["plugins", "sync"])
            .assert()
            .code(2)
            .stderr(predicate::str::starts_with("error[lock-mismatch]: "));
        assert_eq!(tally.requests(), 0, "a refused sync opened a connection");
        assert_eq!(lock_bytes(&sandbox), before);
    }

    /// A configured source can carry a credential, as user-info (an invalid source) or in a query
    /// (a valid one that differs from the lock). Neither output stream repeats it.
    #[rstest::rstest]
    #[case::user_info(
        "https://reader:hunter2-secret@registry.invalid/style.tar.gz",
        "error[config-invalid-value]: "
    )]
    #[case::query_token(
        "https://registry.invalid/style.tar.gz?token=hunter2-secret",
        "error[lock-mismatch]: "
    )]
    fn sync_in_ci_never_prints_a_configured_credential(#[case] source: &str, #[case] start: &str) {
        let sandbox = Sandbox::new();
        sandbox.write_lock(&SIGNED_UNCACHED.replace(
            "oci://registry.invalid/acme/style:1.0.0",
            "https://registry.invalid/style.tar.gz",
        ));
        fs::write(
            sandbox.project().join("slopvac.toml"),
            style_entry(source, None),
        )
        .unwrap();
        sandbox
            .slopvac()
            .env("CI", "true")
            .args(["--offline", "plugins", "sync"])
            .assert()
            .code(2)
            .stderr(predicate::str::starts_with(start))
            .stderr(predicate::str::contains("hunter2-secret").not())
            .stdout(predicate::str::contains("hunter2-secret").not());
    }

    /// The plugin host starts this executable as the plugin launcher. The binary has to run that
    /// mode, or no git plugin source can be fetched.
    #[test]
    fn the_binary_runs_as_the_plugin_launcher() {
        let sandbox = Sandbox::new();
        sandbox
            .slopvac()
            // The launcher caps its file size at 1 MiB. A coverage build writes a larger
            // profile at exit, so the cap would kill it.
            .env("LLVM_PROFILE_FILE", "/dev/null")
            .args([
                "--slopvac-plugin-launcher",
                "cpu=60",
                "nofile=256",
                "fsize=1048576",
                "data=4294967296",
                "sweep=100",
                "--",
                "/bin/echo",
                "launched",
            ])
            .assert()
            .success()
            .stdout("launched\n");
    }

    /// A launcher call typed by hand with a part missing is a usage error, not a plugin failure.
    #[test]
    fn a_malformed_launcher_invocation_exits_2_with_the_usage_line() {
        let sandbox = Sandbox::new();
        sandbox
            .slopvac()
            .args(["--slopvac-plugin-launcher", "cpu=60"])
            .assert()
            .code(2)
            .stderr(predicate::str::starts_with("slopvac plugin launcher: "))
            .stderr(predicate::str::contains("usage: slopvac-plugin-launcher"));
    }

    /// A valid launcher call hands back the status of the program it ran.
    #[test]
    fn a_valid_launcher_invocation_relays_the_exit_status_of_the_program() {
        let sandbox = Sandbox::new();
        sandbox
            .slopvac()
            // The launcher caps its file size at 1 MiB. A coverage build writes a larger
            // profile at exit, so the cap would kill it.
            .env("LLVM_PROFILE_FILE", "/dev/null")
            .args([
                "--slopvac-plugin-launcher",
                "cpu=60",
                "nofile=256",
                "fsize=1048576",
                "data=4294967296",
                "sweep=100",
                "--",
                "/bin/sh",
                "-c",
                "exit 3",
            ])
            .assert()
            .code(3);
    }

    const FETCHED: &str = "2026-11-30T09:00:00Z";

    /// Cache index `name` from `source` as a fetch at [`FETCHED`] would, with one listing.
    fn cache_index(sandbox: &Sandbox, name: &str, source: &str) {
        let dir = sandbox.dir.path().join("home/cache/slopvac/plugin-index");
        let index = slopvac_plugins::index::Index::parse(include_bytes!(
            "../../../../schemas/v3/conformance/plugin-index/valid/one-data-plugin.json"
        ))
        .unwrap();
        slopvac_plugins::index::IndexCache::new(dir)
            .write(name, source, FETCHED, &index)
            .unwrap();
    }

    const TWO_EXTRAS: &str = "schema_version = 3\n[index]\ndefault = false\n\
        [[index.extra]]\nname = \"one\"\nsource = \"https://one.example/index.json\"\n\
        [[index.extra]]\nname = \"two\"\nsource = \"https://two.example/index.json\"\n";

    fn search_offline(sandbox: &Sandbox, args: &[&str]) -> assert_cmd::assert::Assert {
        sandbox
            .slopvac()
            .env("SLOPVAC_OFFLINE", "1")
            .args(["plugins", "search"])
            .args(args)
            .assert()
    }

    /// Offline, `plugins add` without `--source` refuses before it reads any index: a cached
    /// listing does not resolve the id, and an unknown `--index` is not looked up.
    #[rstest::rstest]
    #[case::cached_listing(&["acme-style"])]
    #[case::unknown_index(&["acme-style", "--index", "nope"])]
    fn an_offline_add_without_a_source_reads_no_index_and_writes_nothing(#[case] args: &[&str]) {
        let sandbox = Sandbox::new();
        let config = sandbox.project().join("slopvac.toml");
        fs::write(&config, TWO_EXTRAS).unwrap();
        cache_index(&sandbox, "one", "https://one.example/index.json");
        sandbox
            .slopvac()
            .env("SLOPVAC_OFFLINE", "1")
            .args(["plugins", "add"])
            .args(args)
            .assert()
            .code(2)
            .stdout("")
            .stderr(
                predicate::str::starts_with("error[offline-network-needed]: ")
                    .and(predicate::str::contains("plugins add")),
            );
        assert_eq!(fs::read_to_string(&config).unwrap(), TWO_EXTRAS);
        assert!(!sandbox.project().join(".slopvac/plugins.lock").exists());
    }

    #[rstest::rstest]
    #[case::namespace("--namespace")]
    #[case::index("--index")]
    fn namespace_and_index_cannot_be_used_with_source(#[case] flag: &str) {
        let sandbox = Sandbox::new();
        let source = "oci://ghcr.io/acme/acme";
        sandbox
            .slopvac()
            .args(["plugins", "add", "acme", "--source", source, flag, "x"])
            .assert()
            .code(2)
            .stderr(
                predicate::str::starts_with("error[usage]: ")
                    .and(predicate::str::contains("cannot be used with")),
            );
    }

    /// Contract case I13 (docs/contract/plugin-index.md).
    #[test]
    fn i13_a_search_reads_the_extra_indexes_in_config_order_and_not_the_default() {
        let sandbox = Sandbox::new();
        fs::write(sandbox.project().join("slopvac.toml"), TWO_EXTRAS).unwrap();
        cache_index(&sandbox, "one", "https://one.example/index.json");
        cache_index(&sandbox, "two", "https://two.example/index.json");
        let listed = format!("  listed by one (cached {FETCHED}), two (cached {FETCHED})\n");
        search_offline(&sandbox, &["acme"])
            .code(0)
            .stdout(predicate::str::contains("acme/acme-style 1.2.0"))
            .stdout(predicate::str::contains(listed))
            .stdout(predicate::str::contains("notice[").not());
    }

    /// Contract case I14 (docs/contract/plugin-index.md).
    #[test]
    fn i14_index_reads_only_the_named_index_and_an_unknown_name_is_refused() {
        let sandbox = Sandbox::new();
        fs::write(sandbox.project().join("slopvac.toml"), TWO_EXTRAS).unwrap();
        cache_index(&sandbox, "one", "https://one.example/index.json");
        cache_index(&sandbox, "two", "https://two.example/index.json");
        search_offline(&sandbox, &["acme", "--index", "two"])
            .code(0)
            .stdout(predicate::str::contains(format!(
                "  listed by two (cached {FETCHED})\n"
            )));
        search_offline(&sandbox, &["acme", "--index", "missing"])
            .code(2)
            .stdout("")
            .stderr(predicate::str::starts_with("error[index-unknown]: "));
    }

    /// Contract case I21 (docs/contract/plugin-index.md).
    #[test]
    fn i21_offline_an_index_without_a_cache_adds_a_notice_and_exits_2() {
        let sandbox = Sandbox::new();
        fs::write(
            sandbox.project().join("slopvac.toml"),
            "schema_version = 3\n[[index.extra]]\nname = \"one\"\n\
             source = \"https://one.example/index.json\"\n",
        )
        .unwrap();
        cache_index(&sandbox, "one", "https://one.example/index.json");
        search_offline(&sandbox, &["acme"])
            .code(2)
            .stdout(predicate::str::contains("acme/acme-style 1.2.0"))
            .stdout(predicate::str::contains(
                "notice[offline-network-needed]: index `slopvac` has no cache",
            ));
    }

    /// The index cache directory of `sandbox`, made private as the cache requires.
    fn private_index_cache(sandbox: &Sandbox) -> std::path::PathBuf {
        use std::os::unix::fs::DirBuilderExt as _;
        let dir = sandbox.dir.path().join("home/cache/slopvac/plugin-index");
        fs::DirBuilder::new()
            .recursive(true)
            .mode(0o700)
            .create(&dir)
            .unwrap();
        dir
    }

    /// A cache file for the default index that reads back but whose signature does not verify:
    /// it carries a statement with a floor but a made-up signature, and the sandbox has no
    /// verified revocation list.
    fn cache_unverifiable_default(sandbox: &Sandbox) {
        use slopvac_plugins::index::{DEFAULT_INDEX_NAME, DEFAULT_INDEX_SOURCE, INDEX_ARTIFACT_ID};
        use slopvac_plugins::oci::{Descriptor, Manifest};
        use slopvac_plugins::sign::Statement;
        let dir = private_index_cache(sandbox);
        let manifest = Manifest {
            schema_version: 2,
            media_type: None,
            artifact_type: None,
            config: Descriptor::for_bytes("application/vnd.oci.empty.v1+json", b"{}"),
            layers: vec![],
            subject: None,
            annotations: std::collections::BTreeMap::new(),
        };
        let statement = Statement::for_manifest(
            "slopvac",
            INDEX_ARTIFACT_ID,
            "1.0.1",
            "0123456789ABCDEF",
            FETCHED,
            &manifest,
        )
        .canonical_bytes();
        let record = serde_json::json!({
            "schema_version": 2,
            "source": DEFAULT_INDEX_SOURCE,
            "fetched_at": FETCHED,
            "floor": {"version": "1.0.1", "not_before": FETCHED},
            "manifest": manifest,
            "statement": String::from_utf8(statement).unwrap(),
            "minisig": "untrusted comment: none",
            "document": "{\"schema_version\":3,\"plugins\":[]}",
        });
        fs::write(
            dir.join(format!("{DEFAULT_INDEX_NAME}.json")),
            serde_json::to_vec(&record).unwrap(),
        )
        .unwrap();
    }

    #[test]
    fn offline_a_refused_cache_prints_its_refusal_and_not_offline_network_needed() {
        let sandbox = Sandbox::new();
        cache_unverifiable_default(&sandbox);
        search_offline(&sandbox, &["acme"])
            .code(2)
            .stdout(predicate::str::contains(
                "notice[index-revocations-unavailable]: ",
            ))
            .stdout(predicate::str::contains("index-signature-invalid").not())
            .stderr(predicate::str::contains("offline-network-needed").not());
    }

    /// A default cache file that is not a cache record, or whose evidence is malformed, counts
    /// as no cache, not as a refusal (plugin-index.md, section 9).
    #[rstest::rstest]
    #[case::not_a_record(false)]
    #[case::no_evidence(true)]
    fn offline_a_malformed_default_cache_is_no_cache(#[case] record: bool) {
        use slopvac_plugins::index::{DEFAULT_INDEX_NAME, DEFAULT_INDEX_SOURCE};
        let sandbox = Sandbox::new();
        let dir = private_index_cache(&sandbox);
        // A record of the default index without its signed evidence.
        let bytes = if record {
            serde_json::to_vec(&serde_json::json!({
                "schema_version": 2,
                "source": DEFAULT_INDEX_SOURCE,
                "fetched_at": FETCHED,
                "document": "{\"schema_version\":3,\"plugins\":[]}",
            }))
            .unwrap()
        } else {
            b"not json".to_vec()
        };
        fs::write(dir.join(format!("{DEFAULT_INDEX_NAME}.json")), bytes).unwrap();
        search_offline(&sandbox, &["acme"])
            .code(2)
            .stdout("")
            .stderr(predicate::str::starts_with(
                "error[offline-network-needed]: ",
            ));
    }

    /// With `[index] default = false` and no extra index, no index is selected: the search reads
    /// every selected index, finds nothing and exits 0, offline as online.
    #[test]
    fn with_no_index_configured_a_search_has_no_results_and_exits_0() {
        let sandbox = Sandbox::new();
        fs::write(
            sandbox.project().join("slopvac.toml"),
            "schema_version = 3\n[index]\ndefault = false\n",
        )
        .unwrap();
        search_offline(&sandbox, &["acme"])
            .code(0)
            .stdout("")
            .stderr("");
    }

    /// Contract case I21 (docs/contract/plugin-index.md).
    #[test]
    fn i21_offline_with_no_cache_at_all_is_offline_network_needed() {
        let sandbox = Sandbox::new();
        search_offline(&sandbox, &["acme"])
            .code(2)
            .stdout("")
            .stderr(predicate::str::starts_with(
                "error[offline-network-needed]: ",
            ));
    }

    /// `[network] offline = true` in the project config, with no flag and no environment
    /// variable, makes `plugins search` send no revocation request: it reads the cache of the
    /// default index, and the revocation list that its signature needs is unavailable.
    #[test]
    fn a_config_offline_search_sends_no_revocation_request_and_uses_the_cache() {
        let sandbox = Sandbox::new();
        cache_unverifiable_default(&sandbox);
        fs::write(
            sandbox.project().join("slopvac.toml"),
            "schema_version = 3\n[network]\noffline = true\n",
        )
        .unwrap();
        let tally = NetworkTally::start();
        let out = tally
            .route_snap(sandbox.snap())
            .args(["plugins", "search", "acme"])
            .output()
            .unwrap();
        assert_eq!(out.status.code(), Some(2));
        assert!(
            String::from_utf8_lossy(&out.stdout)
                .contains("notice[index-revocations-unavailable]: ")
        );
        assert!(!String::from_utf8_lossy(&out.stderr).contains("offline-network-needed"));
        assert_eq!(tally.requests(), 0, "an offline search opened a connection");
    }

    /// The control for the test above: the same search without the config reaches the tally.
    #[test]
    fn an_online_search_reaches_the_network_tally() {
        let sandbox = Sandbox::new();
        cache_unverifiable_default(&sandbox);
        let tally = NetworkTally::start();
        let _ = tally
            .route_snap(sandbox.snap())
            .args(["plugins", "search", "acme"])
            .output();
        assert!(
            tally.requests() > 0,
            "the tally saw no connection from an online search"
        );
    }

    /// A code plugin in the project at `plugins/fmt`, locked by its tree hash.
    fn lock_code_plugin(sandbox: &Sandbox) {
        let plugin = sandbox.project().join("plugins/fmt");
        fs::create_dir_all(plugin.join("bin")).unwrap();
        fs::write(
            plugin.join("slopvac-plugin.toml"),
            "schema_version = 3\nid = \"fmt\"\nversion = \"1.0.0\"\nslopvac_api = 1\nkind = \"code\"\n\
             [provides]\n[plugin]\ncommand = \"bin/fmt\"\nnetwork = false\nhooks = []\n\
             features = { required = [], optional = [] }\n",
        )
        .unwrap();
        fs::write(plugin.join("bin/fmt"), "#!/bin/sh\nexit 0\n").unwrap();
        sandbox.write_lock(
            "\n[[plugins]]\nid = \"fmt\"\nkind = \"code\"\nversion = \"1.0.0\"\nslopvac_api = 1\n\
             source = \"plugins/fmt\"\n",
        );
    }

    /// The trust store that the sandbox's binary writes to.
    fn trust_records(sandbox: &Sandbox) -> usize {
        slopvac_plugins::trust::TrustStore::open(sandbox.dir.path().join("home/state/slopvac"))
            .records()
            .unwrap()
            .len()
    }

    /// The plugin store of the sandbox, which `plugins sync` fills.
    fn plugin_store(sandbox: &Sandbox) -> std::path::PathBuf {
        sandbox.dir.path().join("home/data/slopvac")
    }

    const PLUGIN_MANIFEST: &str = "schema_version = 3\nid = \"fmt\"\nversion = \"1.0.0\"\n\
        slopvac_api = 1\nkind = \"code\"\n[provides]\n[plugin]\ncommand = \"bin/fmt\"\n\
        args = [\"--serve\"]\nnetwork = false\nhooks = []\n\
        features = { required = [], optional = [] }\n";

    /// A `.tar.gz` of a code plugin with this manifest and an empty script.
    fn plugin_targz(manifest: &str) -> Vec<u8> {
        use std::io::Write as _;
        let mut tar = tar::Builder::new(Vec::new());
        for (name, bytes) in [
            ("bin/fmt", &b""[..]),
            ("slopvac-plugin.toml", manifest.as_bytes()),
        ] {
            let mut header = tar::Header::new_gnu();
            header.set_size(bytes.len() as u64);
            header.set_mode(0o644);
            tar.append_data(&mut header, name, bytes).unwrap();
        }
        let mut gz = flate2::write::GzEncoder::new(Vec::new(), flate2::Compression::default());
        gz.write_all(&tar.into_inner().unwrap()).unwrap();
        gz.finish().unwrap()
    }

    /// Extract `archive` into a new directory under `scratch` and return its tree hash and place.
    fn extract_plugin(
        archive: &[u8],
        store: &std::path::Path,
    ) -> slopvac_plugins::extract::Extracted {
        slopvac_plugins::extract::extract_targz(
            archive,
            store,
            slopvac_plugins::extract::Limits::default(),
        )
        .unwrap()
    }

    /// Move the extracted tree `done` to the place that sync keeps the tree `name`.
    fn move_tree_to(
        done: &slopvac_plugins::extract::Extracted,
        trees: &std::path::Path,
        name: &slopvac_plugins::extract::TreeHash,
    ) {
        use std::os::unix::fs::PermissionsExt;
        // A rename to another directory needs write access to the moved directory.
        fs::set_permissions(&done.root, fs::Permissions::from_mode(0o755)).unwrap();
        fs::rename(&done.root, trees.join(format!("tree-{}", name.hex()))).unwrap();
    }

    /// The debug event of a refused load, after its timestamp and level: the fixed message and
    /// exactly two fields, the stable `code` of the refusal and the plugin id `fmt`, once each. Any
    /// other text, such as a path or a refusal sentence, fails.
    fn assert_debug_line(stderr: &str, code: &str) {
        let events: Vec<&str> = stderr
            .lines()
            .filter(|l| l.contains("plugin loader refused"))
            .collect();
        assert_eq!(
            events.len(),
            1,
            "one `plugin loader refused` event:\n{stderr}"
        );
        let split = events[0].split_once(" DEBUG ");
        assert!(split.is_some(), "no DEBUG level: {:?}", events[0]);
        let (timestamp, event) = split.unwrap();
        assert!(!timestamp.contains(' '), "{:?}", events[0]);
        assert_eq!(
            event.trim_start(),
            format!("plugin loader refused code=\"{code}\" plugin=fmt"),
            "{:?}",
            events[0]
        );
    }

    /// One entry of a tree, read without following links.
    #[derive(Debug, PartialEq, Eq)]
    enum Entry {
        File(Vec<u8>),
        Dir,
        Link(std::path::PathBuf),
    }

    /// Every entry under `dir`, by relative path. A link is recorded with its target and never
    /// followed, so swapping a file for a link to the same bytes shows.
    fn snapshot(dir: &std::path::Path) -> std::collections::BTreeMap<String, Entry> {
        fn walk(
            base: &std::path::Path,
            dir: &std::path::Path,
            out: &mut std::collections::BTreeMap<String, Entry>,
        ) {
            for entry in fs::read_dir(dir).unwrap() {
                let path = entry.unwrap().path();
                let rel = path
                    .strip_prefix(base)
                    .unwrap()
                    .to_string_lossy()
                    .into_owned();
                let kind = fs::symlink_metadata(&path).unwrap().file_type();
                if kind.is_symlink() {
                    out.insert(rel, Entry::Link(fs::read_link(&path).unwrap()));
                } else if kind.is_dir() {
                    out.insert(rel, Entry::Dir);
                    walk(base, &path, out);
                } else {
                    out.insert(rel, Entry::File(fs::read(&path).unwrap()));
                }
            }
        }
        let mut out = std::collections::BTreeMap::new();
        walk(dir, dir, &mut out);
        out
    }

    /// Once sync has installed a code plugin, `plugins trust` records trust from the installed
    /// files, and `plugins status` then reports the plugin as trusted.
    #[test]
    fn trust_of_a_synced_code_plugin_records_trust_and_exits_0() {
        let sandbox = Sandbox::new();
        lock_code_plugin(&sandbox);
        sandbox
            .slopvac()
            .args(["--offline", "plugins", "sync"])
            .assert()
            .success();
        sandbox
            .slopvac()
            .args(["--offline", "plugins", "trust", "fmt"])
            .assert()
            .success()
            .stdout(predicate::str::contains(
                "trusted `fmt` with content hash sha256:",
            ));
        assert_eq!(trust_records(&sandbox), 1);
        sandbox
            .slopvac()
            .args(["--offline", "plugins", "status"])
            .assert()
            .success()
            .stdout(predicate::function(|out: &str| {
                out.lines().any(|line| {
                    line.starts_with("fmt 1.0.0 (code): ")
                        && line.ends_with("; trusted")
                        && !line.contains("not trusted")
                })
            }));
    }

    /// A locked code plugin with no installed tree fails for that reason, not for a missing loader.
    /// The debug log names the stable text id of the refusal and the plugin, since the command
    /// withholds the loader's own text.
    #[test]
    fn trust_of_a_locked_code_plugin_that_is_not_synced_exits_2() {
        let sandbox = Sandbox::new();
        sandbox.write_lock(
            "\n[[plugins]]\nid = \"fmt\"\nkind = \"code\"\nversion = \"1.0.0\"\nslopvac_api = 1\n\
             source = \"oci://registry.invalid/acme/fmt:1.0.0\"\n\
             digest = \"sha256:0123456789abcdef0123456789abcdef0123456789abcdef0123456789abcdef\"\n",
        );
        let out = sandbox
            .slopvac()
            .env("SLOPVAC_LOG", "debug")
            .args(["--offline", "plugins", "trust", "fmt"])
            .assert()
            .code(2)
            .stderr(predicate::str::contains(
                "error[plugins-trust-inputs-failed]: ",
            ))
            .stderr(predicate::str::contains("the plugin files are not loaded").not());
        let stderr = String::from_utf8(out.get_output().stderr.clone()).unwrap();
        assert_debug_line(&stderr, "plugin-not-installed");
    }

    /// An id that is not in the lock is refused with exit 2, and nothing is recorded.
    #[test]
    fn trust_of_an_unknown_plugin_exits_2_and_records_nothing() {
        let sandbox = Sandbox::new();
        lock_code_plugin(&sandbox);
        sandbox
            .snap()
            .args(["--offline", "plugins", "trust", "nope"])
            .assert()
            .code(2)
            .stdout_eq("")
            .stderr_eq("error[plugins-unknown-plugin]: `nope` is not in the lock\n");
        assert_eq!(trust_records(&sandbox), 0);
    }

    /// A data plugin is trusted for the content the lock pins, so trust refuses one that is not
    /// installed with exit 2, and nothing is recorded.
    #[test]
    fn trust_of_a_data_plugin_that_is_not_installed_exits_2_and_records_nothing() {
        let sandbox = Sandbox::new();
        sandbox.write_lock(
            "\n[[plugins]]\nid = \"style\"\nkind = \"data\"\nversion = \"1.0.0\"\nslopvac_api = 1\n\
             source = \"plugins/style\"\n\
             digest = \"sha256:0123456789abcdef0123456789abcdef0123456789abcdef0123456789abcdef\"\n",
        );
        sandbox
            .snap()
            .args(["--offline", "plugins", "trust", "style"])
            .assert()
            .code(2)
            .stdout_eq(
                "notice[revocation-list-missing]: no revocation list has been fetched; run `slopvac plugins sync` online\n",
            )
            .stderr_eq(
                "error[plugins-trust-inputs-failed]: cannot load `style` to record trust: the installed plugin is missing or does not match the lock; run `slopvac plugins sync`\n",
            );
        assert_eq!(trust_records(&sandbox), 0);
    }

    /// The lock pins the path of a code plugin, not its content, so a change after sync still
    /// syncs. Trust covers the content: the load's trust decision, as `plugins status` reports
    /// it, refuses the changed tree until `plugins trust` runs again, and accepts it after.
    #[test]
    fn heavy_a_changed_code_path_plugin_needs_trust_again_and_still_syncs() {
        let sandbox = Sandbox::new();
        lock_code_plugin(&sandbox);
        let slopvac = |args: &[&str]| {
            sandbox
                .slopvac()
                .arg("--offline")
                .args(args)
                .assert()
                .success();
        };
        let status = || {
            let out = sandbox
                .slopvac()
                .args(["--offline", "plugins", "status"])
                .output()
                .unwrap();
            (out.status.code(), String::from_utf8(out.stdout).unwrap())
        };
        slopvac(&["plugins", "sync"]);
        slopvac(&["plugins", "trust", "fmt"]);
        let trusted = status();
        assert_eq!(
            trusted,
            (
                Some(0),
                "fmt 1.0.0 (code): installed; trusted\n\
                 notice[revocation-list-missing]: no revocation list has been fetched; \
                 run `slopvac plugins sync` online\n"
                    .to_owned()
            )
        );

        let manifest = sandbox.project().join("plugins/fmt/slopvac-plugin.toml");
        let original = fs::read_to_string(&manifest).unwrap();
        fs::write(
            &manifest,
            original.replace("hooks = []", "args = [\"--extra\"]\nhooks = []"),
        )
        .unwrap();
        slopvac(&["plugins", "sync"]);
        let changed = status();
        assert!(
            changed
                .1
                .contains("not trusted; run `slopvac plugins trust fmt`"),
            "{}",
            changed.1
        );

        slopvac(&["plugins", "trust", "fmt"]);
        assert_eq!(status(), trusted);
    }

    /// A manifest whose id, version or kind differs from the lock entry stops `plugins trust`
    /// with `plugin-manifest-mismatch`, a message that names the field, and nothing is recorded.
    /// Sync refuses a manifest of another kind, so the kind case runs on the project directory
    /// that the lock names, without a sync.
    #[rstest::rstest]
    #[case::id("id = \"fmt\"", "id = \"other\"", "id", true)]
    #[case::version("version = \"1.0.0\"", "version = \"1.1.0\"", "version", true)]
    #[case::kind(
        "kind = \"code\"\n[provides]\n[plugin]\ncommand = \"bin/fmt\"\nnetwork = false\nhooks = []\n\
         features = { required = [], optional = [] }\n",
        "kind = \"data\"\n[provides]\n",
        "kind",
        false
    )]
    fn trust_of_a_code_plugin_whose_manifest_differs_from_the_lock_reports_plugin_manifest_mismatch(
        #[case] from: &str,
        #[case] to: &str,
        #[case] field: &str,
        #[case] synced: bool,
    ) {
        let sandbox = Sandbox::new();
        let plugin = sandbox.project().join("plugins/fmt");
        fs::create_dir_all(plugin.join("bin")).unwrap();
        fs::write(
            plugin.join("slopvac-plugin.toml"),
            "schema_version = 3\nid = \"fmt\"\nversion = \"1.0.0\"\nslopvac_api = 1\nkind = \"code\"\n\
             [provides]\n[plugin]\ncommand = \"bin/fmt\"\nnetwork = false\nhooks = []\n\
             features = { required = [], optional = [] }\n"
                .replacen(from, to, 1),
        )
        .unwrap();
        fs::write(plugin.join("bin/fmt"), "#!/bin/sh\nexit 0\n").unwrap();
        let digest = slopvac_plugins::extract::tree_hash_as(
            &plugin,
            slopvac_plugins::extract::ExecSource::Modes,
        )
        .unwrap();
        sandbox.write_lock(&format!(
            "\n[[plugins]]\nid = \"fmt\"\nkind = \"code\"\nversion = \"1.0.0\"\nslopvac_api = 1\n\
             source = \"plugins/fmt\"\ndigest = \"{digest}\"\n"
        ));
        if synced {
            sandbox
                .slopvac()
                .args(["--offline", "plugins", "sync"])
                .assert()
                .success();
        }

        let out = sandbox
            .slopvac()
            .args(["--offline", "plugins", "trust", "fmt"])
            .assert()
            .code(2);

        assert_eq!(
            String::from_utf8(out.get_output().stderr.clone()).unwrap(),
            format!(
                "error[plugin-manifest-mismatch]: plugin `fmt`: the installed manifest has \
                 another {field} than the lock\n"
            )
        );
        assert_eq!(trust_records(&sandbox), 0);
    }

    /// A plugin whose manifest declares another kind than the lock stops `plugins sync` with
    /// `plugin-manifest-mismatch` and a message that names the plugin and the field.
    #[test]
    fn sync_of_a_plugin_whose_manifest_has_another_kind_than_the_lock_names_it_and_the_field() {
        let sandbox = Sandbox::new();
        let plugin = sandbox.project().join("plugins/fmt");
        fs::create_dir_all(&plugin).unwrap();
        fs::write(
            plugin.join("slopvac-plugin.toml"),
            "schema_version = 3\nid = \"fmt\"\nversion = \"1.0.0\"\nslopvac_api = 1\nkind = \"data\"\n\
             [provides]\n",
        )
        .unwrap();
        let digest = slopvac_plugins::extract::tree_hash_as(
            &plugin,
            slopvac_plugins::extract::ExecSource::Modes,
        )
        .unwrap();
        sandbox.write_lock(&format!(
            "\n[[plugins]]\nid = \"fmt\"\nkind = \"code\"\nversion = \"1.0.0\"\nslopvac_api = 1\n\
             source = \"plugins/fmt\"\ndigest = \"{digest}\"\n"
        ));

        let out = sandbox
            .slopvac()
            .args(["--offline", "plugins", "sync"])
            .assert()
            .code(2);

        assert_eq!(
            String::from_utf8(out.get_output().stderr.clone()).unwrap(),
            "error[plugin-manifest-mismatch]: plugin `fmt`: the manifest has another kind than \
             the lock\n"
        );
    }

    /// A plugin whose manifest names no kind, or is not UTF-8, stops `plugins sync` with
    /// `plugin-manifest-mismatch` and a message that names the plugin. The two cases are two
    /// error variants that share one text.
    #[rstest::rstest]
    #[case::no_kind(
        &b"schema_version = 3\nid = \"fmt\"\nversion = \"1.0.0\"\nslopvac_api = 1\n[provides]\n"[..]
    )]
    #[case::not_utf8(
        &b"# \xff\nschema_version = 3\nid = \"fmt\"\nversion = \"1.0.0\"\nslopvac_api = 1\n\
           kind = \"data\"\n[provides]\n"[..]
    )]
    fn sync_of_a_plugin_whose_manifest_names_no_kind_names_the_plugin(#[case] manifest: &[u8]) {
        let sandbox = Sandbox::new();
        let plugin = sandbox.project().join("plugins/fmt");
        fs::create_dir_all(&plugin).unwrap();
        fs::write(plugin.join("slopvac-plugin.toml"), manifest).unwrap();
        let digest = slopvac_plugins::extract::tree_hash_as(
            &plugin,
            slopvac_plugins::extract::ExecSource::Modes,
        )
        .unwrap();
        sandbox.write_lock(&format!(
            "\n[[plugins]]\nid = \"fmt\"\nkind = \"data\"\nversion = \"1.0.0\"\nslopvac_api = 1\n\
             source = \"plugins/fmt\"\ndigest = \"{digest}\"\n"
        ));

        let out = sandbox
            .slopvac()
            .args(["--offline", "plugins", "sync"])
            .assert()
            .code(2);

        assert_eq!(
            String::from_utf8(out.get_output().stderr.clone()).unwrap(),
            "error[plugin-manifest-mismatch]: plugin `fmt`: the installed manifest is missing, is not valid TOML or names no kind, so it cannot match the lock\n"
        );
    }

    /// A manifest over 1 MiB stops `plugins trust` before it parses anything. The command reports
    /// its own code, the debug log names `plugin-too-large`, and nothing is recorded.
    #[test]
    fn trust_of_a_code_plugin_with_a_manifest_over_1_mib_exits_2_and_records_nothing() {
        let sandbox = Sandbox::new();
        lock_code_plugin(&sandbox);
        sandbox
            .slopvac()
            .args(["--offline", "plugins", "sync"])
            .assert()
            .success();
        let manifest = sandbox.project().join("plugins/fmt/slopvac-plugin.toml");
        let mut text = fs::read_to_string(&manifest).unwrap();
        text.push_str(&"#".repeat(1 << 20));
        fs::write(&manifest, text).unwrap();
        let out = sandbox
            .slopvac()
            .env("SLOPVAC_LOG", "debug")
            .args(["--offline", "plugins", "trust", "fmt"])
            .assert()
            .code(2)
            .stderr(predicate::str::contains(
                "error[plugins-trust-inputs-failed]: ",
            ));
        let stderr = String::from_utf8(out.get_output().stderr.clone()).unwrap();
        assert_debug_line(&stderr, "plugin-too-large");
        assert_eq!(trust_records(&sandbox), 0);
    }

    /// A code plugin in the project at `plugins/fmt` whose manifest is not valid UTF-8, locked
    /// by its tree hash and never synced, since sync refuses such a manifest. The config lists
    /// it, and `doc.md` exists, so `lint` loads it.
    fn lock_code_plugin_whose_manifest_is_not_utf8(sandbox: &Sandbox) {
        let plugin = sandbox.project().join("plugins/fmt");
        fs::create_dir_all(plugin.join("bin")).unwrap();
        fs::write(
            plugin.join("slopvac-plugin.toml"),
            b"# \xff\nschema_version = 3\nid = \"fmt\"\nversion = \"1.0.0\"\nslopvac_api = 1\n\
              kind = \"code\"\n[provides]\n[plugin]\ncommand = \"bin/fmt\"\nnetwork = false\n\
              hooks = []\nfeatures = { required = [], optional = [] }\n",
        )
        .unwrap();
        fs::write(plugin.join("bin/fmt"), "#!/bin/sh\nexit 0\n").unwrap();
        let digest = slopvac_plugins::extract::tree_hash_as(
            &plugin,
            slopvac_plugins::extract::ExecSource::Modes,
        )
        .unwrap();
        sandbox.write_lock(&format!(
            "\n[[plugins]]\nid = \"fmt\"\nkind = \"code\"\nversion = \"1.0.0\"\nslopvac_api = 1\n\
             source = \"plugins/fmt\"\ndigest = \"{digest}\"\n"
        ));
        fs::write(
            sandbox.project().join("slopvac.toml"),
            "schema_version = 3\n\n[[plugins]]\nid = \"fmt\"\nsource = \"plugins/fmt\"\n",
        )
        .unwrap();
        fs::write(sandbox.project().join("doc.md"), "# Title\n\nText.\n").unwrap();
    }

    /// `plugins trust` withholds the refusal of a code-plugin manifest that is not UTF-8: it
    /// reports its own code, the debug log names `plugin-loader-manifest-invalid`, and nothing
    /// is recorded.
    #[test]
    fn trust_of_a_code_plugin_whose_manifest_is_not_utf8_reports_plugins_trust_inputs_failed() {
        let sandbox = Sandbox::new();
        lock_code_plugin_whose_manifest_is_not_utf8(&sandbox);
        let out = sandbox
            .slopvac()
            .env("SLOPVAC_LOG", "debug")
            .args(["--offline", "plugins", "trust", "fmt"])
            .assert()
            .code(2)
            .stderr(predicate::str::contains(
                "error[plugins-trust-inputs-failed]: ",
            ));
        let stderr = String::from_utf8(out.get_output().stderr.clone()).unwrap();
        assert_debug_line(&stderr, "plugin-loader-manifest-invalid");
        assert_eq!(trust_records(&sandbox), 0);
    }

    /// `lint` reads a code-plugin manifest as a plugin file, so one that is not UTF-8 stops the
    /// run with `plugin-file-not-text`.
    #[test]
    fn lint_with_a_code_plugin_whose_manifest_is_not_utf8_reports_plugin_file_not_text() {
        let sandbox = Sandbox::new();
        lock_code_plugin_whose_manifest_is_not_utf8(&sandbox);
        let out = sandbox
            .slopvac()
            .args(["--offline", "lint", "doc.md"])
            .assert()
            .code(2);
        let stderr = String::from_utf8(out.get_output().stderr.clone()).unwrap();
        assert!(
            stderr.starts_with("error[plugin-file-not-text]: "),
            "{stderr}"
        );
    }

    /// An attacker who writes the cache can plant a tree and a record that points at it. The
    /// trusted hash comes from the lock and the cached archive, so the plant is refused.
    /// The native command of an archive plugin is executable after sync, and `plugins trust`
    /// derives the same tree from the cached archive, so it records trust.
    #[test]
    fn trust_of_a_synced_native_archive_plugin_records_trust_and_its_command_is_executable() {
        use std::os::unix::fs::PermissionsExt;
        let sandbox = Sandbox::new();
        let archive = plugin_targz(PLUGIN_MANIFEST);
        fs::create_dir_all(sandbox.project().join("plugins")).unwrap();
        fs::write(sandbox.project().join("plugins/fmt.tar.gz"), &archive).unwrap();
        let digest = slopvac_plugins::oci::Digest::of(&archive);
        sandbox.write_lock(&format!(
            "\n[[plugins]]\nid = \"fmt\"\nkind = \"code\"\nversion = \"1.0.0\"\nslopvac_api = 1\n\
             source = \"plugins/fmt.tar.gz\"\ndigest = \"{digest}\"\n"
        ));
        sandbox
            .slopvac()
            .args(["--offline", "plugins", "sync"])
            .assert()
            .success();
        let store = plugin_store(&sandbox);
        let hash = fs::read_to_string(store.join("refs").join(digest.hex())).unwrap();
        let tree = store.join("trees").join(format!("tree-{}", hash.trim()));

        sandbox
            .slopvac()
            .args(["--offline", "plugins", "trust", "fmt"])
            .assert()
            .success();

        assert_eq!(trust_records(&sandbox), 1);
        let mode = fs::metadata(tree.join("bin/fmt"))
            .unwrap()
            .permissions()
            .mode();
        assert_eq!(mode & 0o7777, 0o555);
    }

    #[test]
    fn trust_of_an_archive_plugin_with_a_swapped_tree_and_a_forged_record_exits_2() {
        let sandbox = Sandbox::new();
        let honest = plugin_targz(PLUGIN_MANIFEST);
        fs::create_dir_all(sandbox.project().join("plugins")).unwrap();
        fs::write(sandbox.project().join("plugins/fmt.tar.gz"), &honest).unwrap();
        let digest = slopvac_plugins::oci::Digest::of(&honest);
        sandbox.write_lock(&format!(
            "\n[[plugins]]\nid = \"fmt\"\nkind = \"code\"\nversion = \"1.0.0\"\nslopvac_api = 1\n\
             source = \"plugins/fmt.tar.gz\"\ndigest = \"{digest}\"\n"
        ));
        sandbox
            .slopvac()
            .args(["--offline", "plugins", "sync"])
            .assert()
            .success();

        let store = plugin_store(&sandbox);
        let trees = store.join("trees");
        let record = store.join("refs").join(digest.hex());
        let honest_hash = slopvac_plugins::extract::TreeHash::from_hex(
            fs::read_to_string(&record).unwrap().trim(),
        )
        .unwrap();
        // Put the evil tree where the honest one was, and point the record at a second copy.
        let evil = plugin_targz(&PLUGIN_MANIFEST.replace("--serve", "--evil"));
        let aside = sandbox.dir.path().join("aside");
        let old = trees.join(format!("tree-{}", honest_hash.hex()));
        {
            use std::os::unix::fs::PermissionsExt;
            fs::set_permissions(&old, fs::Permissions::from_mode(0o755)).unwrap();
        }
        fs::create_dir_all(&aside).unwrap();
        fs::rename(&old, aside.join("honest")).unwrap();
        let planted = extract_plugin(&evil, &aside.join("scratch"));
        move_tree_to(&planted, &trees, &honest_hash);
        let forged = extract_plugin(&evil, &trees);
        fs::write(&record, forged.hash.hex()).unwrap();

        let before = snapshot(&trees);
        let out = sandbox
            .slopvac()
            .env("SLOPVAC_LOG", "debug")
            .args(["--offline", "plugins", "trust", "fmt"])
            .assert()
            .code(2)
            .stderr(predicate::str::contains(
                "error[plugins-trust-inputs-failed]: ",
            ));
        let stderr = String::from_utf8(out.get_output().stderr.clone()).unwrap();
        assert_debug_line(&stderr, "plugin-tampered");
        assert_eq!(trust_records(&sandbox), 0);
        // A read path removes nothing: the trees are byte for byte what they were.
        assert_eq!(snapshot(&trees), before, "trust changed the store");
    }

    /// A lock edited to name a planted artifact has no signature that sync ever checked. `trust` is
    /// the point where a person decides, so it checks the cached signature again.
    #[rstest::rstest]
    #[case::pinnable(
        "acme",
        "error[signature-invalid]: plugin `fmt`: signature check failed: key A1B2C3D4E5F60718 is not pinned for namespace `acme`; pin it with `slopvac plugins pin acme <fingerprint> --key <file> --registry registry.invalid`\n"
    )]
    // The OCI parser accepts an underscore, and `plugins pin` does not, so no pin step can be named.
    // `core` is reserved, so `plugins pin` refuses it with `namespace-reserved`.
    #[case::reserved(
        "core",
        "error[signature-invalid]: signature-invalid: details are withheld because they can name paths outside the project\n"
    )]
    #[case::unpinnable(
        "acme_tools",
        "error[signature-invalid]: signature-invalid: details are withheld because they can name paths outside the project\n"
    )]
    fn trust_of_a_planted_registry_plugin_without_a_valid_signature_exits_2(
        #[case] namespace: &str,
        #[case] expected: &str,
    ) {
        use slopvac_plugins::oci::{Descriptor, Digest, MEDIA_EMPTY, MEDIA_MANIFEST, Manifest};
        use slopvac_plugins::sync::MEDIA_PLUGIN_LAYER;
        let sandbox = Sandbox::new();
        let archive = plugin_targz(PLUGIN_MANIFEST);
        let manifest = Manifest {
            schema_version: 2,
            media_type: Some(MEDIA_MANIFEST.to_owned()),
            artifact_type: Some(signed_fixture::CODE_TYPE.to_owned()),
            config: Descriptor::for_bytes(MEDIA_EMPTY, b"{}"),
            layers: vec![Descriptor::for_bytes(MEDIA_PLUGIN_LAYER, &archive)],
            subject: None,
            annotations: std::collections::BTreeMap::new(),
        };
        let manifest_bytes = serde_json::to_vec(&manifest).unwrap();
        let digest = Digest::of(&manifest_bytes);
        sandbox.write_lock(&format!(
            "\n[[plugins]]\nid = \"fmt\"\nkind = \"code\"\nversion = \"1.0.0\"\nslopvac_api = 1\n\
             source = \"oci://registry.invalid/{namespace}/fmt:1.0.0\"\ndigest = \"{digest}\"\n\
             [plugins.signature]\nkey_id = \"A1B2C3D4E5F60718\"\nnot_before = \"2026-11-01T00:00:00Z\"\n"
        ));
        // The cache as a successful sync leaves it, without a signature layer.
        let store = plugin_store(&sandbox);
        fs::create_dir_all(store.join("blobs")).unwrap();
        fs::write(store.join("blobs").join(digest.hex()), &manifest_bytes).unwrap();
        fs::write(
            store.join("blobs").join(Digest::of(&archive).hex()),
            &archive,
        )
        .unwrap();
        let done = extract_plugin(&archive, &store.join("trees"));
        fs::create_dir_all(store.join("refs")).unwrap();
        fs::write(store.join("refs").join(digest.hex()), done.hash.hex()).unwrap();

        let out = sandbox
            .slopvac()
            .args(["--offline", "plugins", "trust", "fmt"])
            .assert()
            .code(2)
            .stderr(predicate::str::starts_with("error[signature-invalid]: "));
        // No key is pinned for the entry's pair. The lock's key id is well formed, so the text
        // names the pin step: the pair holds no user pin, and the key was not replaced.
        assert_eq!(
            String::from_utf8(out.get_output().stderr.clone()).unwrap(),
            expected
        );
        assert_eq!(trust_records(&sandbox), 0);
    }

    /// A cached signature file that is not what its name says is an input `trust` cannot use, so it
    /// is reported under the code of the command, as a tree that differs is. The command leaves
    /// the cache as it found it: it repairs nothing.
    #[test]
    fn trust_of_a_registry_plugin_with_a_swapped_signature_file_exits_2_and_changes_nothing() {
        use slopvac_plugins::oci::{Descriptor, Digest, MEDIA_EMPTY, MEDIA_MANIFEST, Manifest};
        use slopvac_plugins::sign::{MEDIA_MINISIG, MEDIA_STATEMENT};
        use slopvac_plugins::sync::MEDIA_PLUGIN_LAYER;
        let sandbox = Sandbox::new();
        let archive = plugin_targz(PLUGIN_MANIFEST);
        let statement = b"{}".to_vec();
        let minisig = b"untrusted comment: x\n".to_vec();
        let manifest = Manifest {
            schema_version: 2,
            media_type: Some(MEDIA_MANIFEST.to_owned()),
            artifact_type: Some(signed_fixture::CODE_TYPE.to_owned()),
            config: Descriptor::for_bytes(MEDIA_EMPTY, b"{}"),
            layers: vec![
                Descriptor::for_bytes(MEDIA_PLUGIN_LAYER, &archive),
                Descriptor::for_bytes(MEDIA_STATEMENT, &statement),
                Descriptor::for_bytes(MEDIA_MINISIG, &minisig),
            ],
            subject: None,
            annotations: std::collections::BTreeMap::new(),
        };
        let manifest_bytes = serde_json::to_vec(&manifest).unwrap();
        let digest = Digest::of(&manifest_bytes);
        sandbox.write_lock(&format!(
            "\n[[plugins]]\nid = \"fmt\"\nkind = \"code\"\nversion = \"1.0.0\"\nslopvac_api = 1\n\
             source = \"oci://registry.invalid/acme/fmt:1.0.0\"\ndigest = \"{digest}\"\n\
             [plugins.signature]\nkey_id = \"A1B2C3D4E5F60718\"\nnot_before = \"2026-11-01T00:00:00Z\"\n"
        ));
        let store = plugin_store(&sandbox);
        let blobs = store.join("blobs");
        fs::create_dir_all(&blobs).unwrap();
        fs::write(blobs.join(digest.hex()), &manifest_bytes).unwrap();
        fs::write(blobs.join(Digest::of(&archive).hex()), &archive).unwrap();
        // The statement file holds other bytes than its name says.
        fs::write(blobs.join(Digest::of(&statement).hex()), b"swapped").unwrap();
        fs::write(blobs.join(Digest::of(&minisig).hex()), &minisig).unwrap();
        let done = extract_plugin(&archive, &store.join("trees"));
        fs::create_dir_all(store.join("refs")).unwrap();
        fs::write(store.join("refs").join(digest.hex()), done.hash.hex()).unwrap();
        let before = cached_files(&blobs);

        let out = sandbox
            .slopvac()
            .args(["--offline", "plugins", "trust", "fmt"])
            .assert()
            .code(2)
            .stderr(predicate::str::starts_with(
                "error[plugins-trust-inputs-failed]: ",
            ));

        // No key is pinned for the entry, and the swapped file still reports as a swapped file.
        assert_eq!(
            String::from_utf8(out.get_output().stderr.clone()).unwrap(),
            format!(
                "error[plugins-trust-inputs-failed]: cannot load `fmt` to record trust: plugin `fmt`: \
                 digest mismatch: the lock pins {}, the content is {}\n",
                Digest::of(&statement),
                Digest::of(b"swapped")
            )
        );
        assert_eq!(cached_files(&blobs), before, "trust changed the cache");
        assert_eq!(trust_records(&sandbox), 0);
    }

    /// Why `plugins trust` cannot use the cached copy of `fmt`.
    #[derive(Clone, Copy)]
    enum Unusable {
        NeverSynced,
        TreeChanged,
        ManifestOverCap,
        ManifestOffContract,
        StatementSwapped,
        SignatureSwapped,
    }

    /// Lock `fmt`, and leave its cached copy unusable for `cause`.
    fn unusable(sandbox: &Sandbox, cause: Unusable) {
        use slopvac_plugins::sign::{MEDIA_MINISIG, MEDIA_STATEMENT};
        use std::os::unix::fs::PermissionsExt;
        let writable = |path: &std::path::Path, mode: u32| {
            fs::set_permissions(path, fs::Permissions::from_mode(mode)).unwrap();
        };
        let sync = || {
            sandbox
                .slopvac()
                .args(["--offline", "plugins", "sync"])
                .assert()
                .success();
        };
        let swap = |media: &str| {
            let published = install_signed_fmt(sandbox, &signed_fixture::Key::primary());
            let manifest: slopvac_plugins::oci::Manifest =
                serde_json::from_slice(&published.manifest).unwrap();
            let layer = manifest
                .layers
                .iter()
                .find(|l| l.media_type == media)
                .unwrap();
            let blob = plugin_store(sandbox).join("blobs").join(layer.digest.hex());
            fs::write(blob, b"swapped").unwrap();
        };
        let edit_manifest = |extra: &str| {
            lock_code_plugin(sandbox);
            sync();
            let manifest = sandbox.project().join("plugins/fmt/slopvac-plugin.toml");
            let text = fs::read_to_string(&manifest).unwrap();
            fs::write(&manifest, format!("{text}{extra}")).unwrap();
        };
        match cause {
            Unusable::NeverSynced => {
                cache_signed_fmt(sandbox, &signed_fixture::Key::primary());
            }
            Unusable::TreeChanged => {
                install_signed_fmt(sandbox, &signed_fixture::Key::primary());
                let trees = plugin_store(sandbox).join("trees");
                let tree = fs::read_dir(&trees)
                    .unwrap()
                    .map(|e| e.unwrap().path())
                    .find(|p| {
                        p.file_name()
                            .is_some_and(|n| n.to_string_lossy().starts_with("tree-"))
                    })
                    .unwrap();
                let file = tree.join("bin/fmt");
                let sealed = fs::metadata(&file).unwrap().permissions();
                writable(&file, 0o644);
                fs::write(&file, "x").unwrap();
                fs::set_permissions(&file, sealed).unwrap();
            }
            Unusable::ManifestOverCap => edit_manifest(&"#".repeat(1 << 20)),
            Unusable::ManifestOffContract => edit_manifest("unknown_key = 1\n"),
            Unusable::StatementSwapped => swap(MEDIA_STATEMENT),
            Unusable::SignatureSwapped => swap(MEDIA_MINISIG),
        }
    }

    /// Each cause of `plugins-trust-inputs-failed` leaves the trust store, the installed tree and
    /// the cached files as they were (policies.md, section 3.5). The state directory's other files,
    /// such as a lock file, are not part of the trust store.
    #[rstest::rstest]
    #[case::never_synced(Unusable::NeverSynced)]
    #[case::tree_changed(Unusable::TreeChanged)]
    #[case::manifest_over_cap(Unusable::ManifestOverCap)]
    #[case::manifest_off_contract(Unusable::ManifestOffContract)]
    #[case::statement_swapped(Unusable::StatementSwapped)]
    #[case::signature_swapped(Unusable::SignatureSwapped)]
    fn trust_inputs_failed_changes_no_file(#[case] cause: Unusable) {
        let sandbox = Sandbox::new();
        unusable(&sandbox, cause);
        // Every file of the project, the store and the trust store.
        let kept = || {
            let mut files = snapshot(sandbox.dir.path());
            files.retain(|path, _| {
                !path.starts_with("home/state") || path.starts_with("home/state/slopvac/trust")
            });
            files
        };
        let before = kept();

        sandbox
            .slopvac()
            .args(["--offline", "plugins", "trust", "fmt"])
            .assert()
            .code(2)
            .stderr(predicate::str::starts_with(
                "error[plugins-trust-inputs-failed]: ",
            ));

        assert_eq!(kept(), before);
    }

    /// `fmt` signed by `key` on `registry.example/acme`, with its manifest, layer, statement and
    /// signature in the cache and its lock entry. The tree is not installed.
    fn cache_signed_fmt(sandbox: &Sandbox, key: &signed_fixture::Key) -> signed_fixture::Published {
        let p = signed_fixture::publish_as(
            signed_fixture::CODE_TYPE,
            key,
            "acme",
            "fmt",
            "1.0.0",
            SIGNED_NOT_BEFORE,
            &[
                ("bin/fmt", b""),
                ("slopvac-plugin.toml", PLUGIN_MANIFEST.as_bytes()),
            ],
        );
        p.cache_into(&plugin_store(sandbox));
        sandbox.write_lock(&format!(
            "\n[[plugins]]\nid = \"fmt\"\nkind = \"code\"\nversion = \"1.0.0\"\nslopvac_api = 1\n\
             source = \"oci://{SIGNED_REGISTRY}/acme/fmt:1.0.0\"\ndigest = \"{}\"\n\n\
             [plugins.signature]\nkey_id = \"{}\"\nnot_before = \"{SIGNED_NOT_BEFORE}\"\n",
            p.digest, p.key_id
        ));
        p
    }

    /// A tree that sync never installed is the input `trust` cannot load, also when the signing key
    /// has no pin and the cached signature files are intact: the missing tree is reported, not the
    /// key.
    #[test]
    fn trust_of_an_unpinned_signed_plugin_with_no_installed_tree_reports_the_missing_tree() {
        let sandbox = Sandbox::new();
        cache_signed_fmt(&sandbox, &signed_fixture::Key::primary());

        let out = sandbox
            .slopvac()
            .args(["--offline", "plugins", "trust", "fmt"])
            .assert()
            .code(2);

        assert_eq!(
            String::from_utf8(out.get_output().stderr.clone()).unwrap(),
            "error[plugins-trust-inputs-failed]: cannot load `fmt` to record trust: \
             plugins-trust-inputs-failed: details are withheld because they can name paths outside \
             the project\n"
        );
        assert_eq!(trust_records(&sandbox), 0);
    }

    /// How [`cache_fmt_signed_wrongly`] breaks the signature of `fmt`.
    #[derive(Debug, Clone, Copy)]
    enum BadSignature {
        /// The manifest has no statement and no signature layer.
        Missing,
        /// The signature layer holds a signature by the same key over other bytes.
        Wrong,
    }

    /// `fmt` from `registry.example/acme`, cached with its tree installed and every blob matching
    /// its digest, and with a signature that is broken as `how` says. The lock records `key` as
    /// the signer.
    fn cache_fmt_signed_wrongly(sandbox: &Sandbox, key: &signed_fixture::Key, how: BadSignature) {
        use slopvac_plugins::oci::{Descriptor, Digest, Manifest};
        use slopvac_plugins::sign::{MEDIA_MINISIG, MEDIA_STATEMENT};
        let files: [(&str, &[u8]); 2] = [
            ("bin/fmt", b""),
            ("slopvac-plugin.toml", PLUGIN_MANIFEST.as_bytes()),
        ];
        let p = signed_fixture::publish_as(
            signed_fixture::CODE_TYPE,
            key,
            "acme",
            "fmt",
            "1.0.0",
            SIGNED_NOT_BEFORE,
            &files,
        );
        let mut manifest: Manifest = serde_json::from_slice(&p.manifest).unwrap();
        let store = plugin_store(sandbox);
        let blobs = store.join("blobs");
        fs::create_dir_all(&blobs).unwrap();
        for (digest, bytes) in &p.blobs {
            fs::write(blobs.join(digest.split_once(':').unwrap().1), bytes).unwrap();
        }
        match how {
            BadSignature::Missing => manifest
                .layers
                .retain(|l| l.media_type != MEDIA_STATEMENT && l.media_type != MEDIA_MINISIG),
            BadSignature::Wrong => {
                let other = key.sign(b"other bytes");
                for layer in &mut manifest.layers {
                    if layer.media_type == MEDIA_MINISIG {
                        *layer = Descriptor::for_bytes(MEDIA_MINISIG, other.as_bytes());
                    }
                }
                fs::write(blobs.join(Digest::of(other.as_bytes()).hex()), &other).unwrap();
            }
        }
        let manifest_bytes = serde_json::to_vec(&manifest).unwrap();
        let digest = Digest::of(&manifest_bytes);
        fs::write(blobs.join(digest.hex()), &manifest_bytes).unwrap();
        let archive = signed_fixture::targz(&files);
        let done = extract_plugin(&archive, &store.join("trees"));
        fs::create_dir_all(store.join("refs")).unwrap();
        fs::write(store.join("refs").join(digest.hex()), done.hash.hex()).unwrap();
        sandbox.write_lock(&format!(
            "\n[[plugins]]\nid = \"fmt\"\nkind = \"code\"\nversion = \"1.0.0\"\nslopvac_api = 1\n\
             source = \"oci://{SIGNED_REGISTRY}/acme/fmt:1.0.0\"\ndigest = \"{digest}\"\n\n\
             [plugins.signature]\nkey_id = \"{}\"\nnot_before = \"{SIGNED_NOT_BEFORE}\"\n",
            key.public().key_id()
        ));
    }

    /// With the signing key pinned, every blob matching its name and the tree installed, only the
    /// signature check stands between the cache and a trust record. A signature that is missing or
    /// does not verify is refused, and nothing is recorded.
    #[rstest::rstest]
    #[case::missing(BadSignature::Missing)]
    #[case::wrong(BadSignature::Wrong)]
    fn trust_with_the_key_pinned_refuses_a_cached_signature_that_does_not_verify(
        #[case] how: BadSignature,
    ) {
        let sandbox = Sandbox::new();
        let key = signed_fixture::Key::primary();
        pin_through_the_binary(&sandbox, &key);
        cache_fmt_signed_wrongly(&sandbox, &key, how);

        let out = sandbox
            .slopvac()
            .args(["--offline", "plugins", "trust", "fmt"])
            .assert()
            .code(2);

        assert_eq!(
            String::from_utf8(out.get_output().stderr.clone()).unwrap(),
            "error[signature-invalid]: signature-invalid: details are withheld because they can name \
             paths outside the project\n"
        );
        assert_eq!(trust_records(&sandbox), 0);
    }

    /// Every file in `dir`, by name, with its bytes.
    fn cached_files(dir: &std::path::Path) -> std::collections::BTreeMap<String, Vec<u8>> {
        fs::read_dir(dir)
            .unwrap()
            .map(|e| e.unwrap())
            .filter(|e| e.path().is_file())
            .map(|e| {
                (
                    e.file_name().to_string_lossy().into_owned(),
                    fs::read(e.path()).unwrap(),
                )
            })
            .collect()
    }

    /// With the update check off, each command that has no network path finishes while a proxy
    /// that counts and answers nothing stands in for the network, and it sees no connection. The
    /// run has 60 seconds, so a command that waits on a refused connection fails the test.
    #[rstest::rstest]
    #[case::lint(&["lint", "doc.md"])]
    #[case::validate(&["validate", "--config", "slopvac.toml"])]
    #[case::rules(&["rules"])]
    #[case::explain(&["explain", "core:ai-residue.chat-leakage"])]
    #[case::prime(&["prime"])]
    #[case::reference(&["reference"])]
    #[case::claims(&["claims", "doc.md", "--original", "doc.md"])]
    fn a_command_with_no_network_path_finishes_when_every_connection_is_refused(
        #[case] args: &[&str],
    ) {
        let sandbox = Sandbox::new();
        fs::write(
            sandbox.project().join("slopvac.toml"),
            "schema_version = 3\n",
        )
        .unwrap();
        fs::write(
            sandbox.project().join("doc.md"),
            "# Title\n\nPlain words here.\n",
        )
        .unwrap();
        let tally = NetworkTally::start();
        let mut cmd = sandbox.slopvac();
        tally.route(&mut cmd);
        let out = cmd
            .args(args)
            .timeout(std::time::Duration::from_secs(60))
            .output()
            .expect("the command finishes within 60 seconds");
        assert!(
            matches!(out.status.code(), Some(0..=2)),
            "the command did not exit normally: {:?}",
            out.status
        );
        assert_eq!(tally.requests(), 0, "the command opened a connection");
    }

    /// The long flags that one help page lists.
    fn long_flags(help: &str) -> Vec<String> {
        help.split_whitespace()
            .filter(|word| word.starts_with("--"))
            .map(|word| {
                word.trim_end_matches(|c: char| !c.is_ascii_alphanumeric())
                    .split('=')
                    .next()
                    .unwrap_or_default()
                    .to_string()
            })
            .collect()
    }

    /// `--offline` is on every help page, and no page lists a flag whose name turns the network
    /// on. Only `--offline` itself is a network flag.
    ///
    /// Conformance: N3
    #[rstest::rstest]
    #[case::root(&["--help"])]
    #[case::lint(&["lint", "--help"])]
    #[case::plugins_sync(&["plugins", "sync", "--help"])]
    #[case::review(&["review", "--help"])]
    fn the_help_lists_no_flag_that_turns_offline_mode_off(#[case] args: &[&str]) {
        let sandbox = Sandbox::new();
        let out = sandbox.slopvac().args(args).assert().success();
        let help = String::from_utf8(out.get_output().stdout.clone()).unwrap();
        let flags = long_flags(&help);
        assert!(
            flags.iter().any(|f| f == "--offline"),
            "--offline is missing:\n{help}"
        );
        let turn_on: Vec<&String> = flags
            .iter()
            .filter(|f| f.contains("online") || f.contains("network") || f.contains("no-offline"))
            .collect();
        assert!(turn_on.is_empty(), "{turn_on:?} in:\n{help}");
    }

    /// `plugins sync` installs a code plugin and records no trust for it.
    ///
    /// Conformance: N8
    #[test]
    fn sync_never_records_trust_for_a_code_plugin() {
        let sandbox = Sandbox::new();
        lock_code_plugin(&sandbox);
        sandbox
            .slopvac()
            .args(["--offline", "plugins", "sync"])
            .assert()
            .success();
        assert_eq!(trust_records(&sandbox), 0);
    }

    /// An offline `plugins update` stops before it reads the lock and leaves the trust store as it
    /// found it. The N8 test that runs a real update is in `slopvac-plugins`, in `command.rs`.
    #[test]
    fn an_offline_update_records_no_trust_for_a_code_plugin() {
        let sandbox = Sandbox::new();
        lock_code_plugin(&sandbox);
        sandbox
            .slopvac()
            .args(["--offline", "plugins", "sync"])
            .assert()
            .success();
        sandbox
            .slopvac()
            .args(["--offline", "plugins", "update"])
            .assert()
            .code(2);
        assert_eq!(trust_records(&sandbox), 0);
    }

    /// Neither command takes `--yes`, and each refuses it as a usage error.
    ///
    /// Conformance: N8
    #[rstest::rstest]
    #[case::sync(&["--offline", "plugins", "sync", "--yes"])]
    #[case::update(&["--offline", "plugins", "update", "--yes"])]
    fn sync_and_update_refuse_a_yes_flag(#[case] args: &[&str]) {
        let sandbox = Sandbox::new();
        lock_code_plugin(&sandbox);
        sandbox
            .slopvac()
            .args(args)
            .assert()
            .code(2)
            .stderr(predicate::str::contains("--yes"));
    }

    /// In CI, a locked path archive that no longer hashes to the lock's digest stops the run
    /// with exit 2, and the lock stays as it was. A path directory has no digest to differ from.
    ///
    /// Conformance: N7
    #[test]
    fn sync_in_ci_exits_2_on_a_digest_mismatch_and_leaves_the_lock() {
        let sandbox = Sandbox::new();
        let archive = |rules: &str| {
            let manifest = data_manifest("style", "1.0.0");
            signed_fixture::targz(&[
                ("slopvac-plugin.toml", manifest.as_bytes()),
                ("rules.yml", rules.as_bytes()),
            ])
        };
        let locked = archive("a: b\n");
        fs::create_dir_all(sandbox.project().join("dist")).unwrap();
        let file = sandbox.project().join("dist/style.tar.gz");
        fs::write(&file, &locked).unwrap();
        sandbox.write_lock(&format!(
            "\n[[plugins]]\nid = \"style\"\nkind = \"data\"\nversion = \"1.0.0\"\nslopvac_api = 1\n\
             source = \"dist/style.tar.gz\"\ndigest = \"{}\"\n",
            slopvac_plugins::oci::Digest::of(&locked)
        ));
        fs::write(
            sandbox.project().join("slopvac.toml"),
            "schema_version = 3\n[[plugins]]\nid = \"style\"\nsource = \"dist/style.tar.gz\"\n",
        )
        .unwrap();
        fs::write(&file, archive("a: c\n")).unwrap();
        let before = lock_bytes(&sandbox);
        sandbox
            .slopvac()
            .env("CI", "true")
            .args(["--offline", "plugins", "sync"])
            .assert()
            .code(2)
            .stderr(predicate::str::starts_with("error[digest-mismatch]: "));
        assert_eq!(lock_bytes(&sandbox), before);
    }

    // ---- A pin that `plugins pin` writes is the key a signed `plugins sync` verifies with ----

    const SIGNED_NOT_BEFORE: &str = "2026-11-01T00:00:00Z";
    const SIGNED_REGISTRY: &str = "registry.example";

    /// A data plugin `style` signed by `key` in namespace `acme`, cached in the sandbox's plugin
    /// store the way an earlier online sync leaves it, and locked with its signature.
    fn cache_signed_style(
        sandbox: &Sandbox,
        key: &signed_fixture::Key,
    ) -> signed_fixture::Published {
        let p = signed_fixture::publish(
            key,
            "acme",
            "style",
            "1.2.0",
            SIGNED_NOT_BEFORE,
            &[
                (
                    "slopvac-plugin.toml",
                    data_manifest("style", "1.2.0").as_bytes(),
                ),
                ("pack.toml", b"id = \"style\"\n"),
                ("rules/a.yml", b"rule: a\n"),
            ],
        );
        p.cache_into(&sandbox.dir.path().join("home/data/slopvac"));
        sandbox.write_lock(&format!(
            "\n[[plugins]]\nid = \"style\"\nkind = \"data\"\nversion = \"1.2.0\"\nslopvac_api = 1\n\
             source = \"oci://{SIGNED_REGISTRY}/acme/style:1.2.0\"\ndigest = \"{}\"\n\n\
             [plugins.signature]\nkey_id = \"{}\"\nnot_before = \"{SIGNED_NOT_BEFORE}\"\n",
            p.digest, p.key_id
        ));
        p
    }

    /// The hash of the tree in the plugin layer that the manifest of `published` names, worked out
    /// from the layer bytes and not from the store.
    fn locked_tree(published: &signed_fixture::Published) -> slopvac_plugins::extract::TreeHash {
        let manifest: serde_json::Value = serde_json::from_slice(&published.manifest).unwrap();
        let layer = manifest["layers"]
            .as_array()
            .unwrap()
            .iter()
            .find(|l| l["mediaType"] == "application/vnd.slopvac.plugin.layer.v1.tar+gzip")
            .and_then(|l| l["digest"].as_str())
            .unwrap();
        let scratch = tempfile::tempdir().unwrap();
        extract_plugin(&published.blobs[layer], scratch.path()).hash
    }

    /// Pin `key` for `acme` on [`SIGNED_REGISTRY`] through the binary.
    fn pin_through_the_binary(sandbox: &Sandbox, key: &signed_fixture::Key) {
        pin_for_namespace(sandbox, key, "acme");
    }

    /// `plugins pin` for a pair that already has the same key keeps the existing pin and exits 0
    /// (plugins.md, section 7): `trust.json` keeps its bytes and its inode.
    #[test]
    fn pinning_the_same_key_again_keeps_the_pin_and_exits_0() {
        use std::os::unix::fs::MetadataExt as _;
        let sandbox = Sandbox::new();
        let key = signed_fixture::Key::primary();
        pin_through_the_binary(&sandbox, &key);
        let store = trust_file(&sandbox);
        let read = || {
            (
                fs::read(&store).unwrap(),
                fs::metadata(&store).unwrap().ino(),
            )
        };
        let pinned = read();

        // The helper asserts exit 0.
        pin_through_the_binary(&sandbox, &key);

        assert_eq!(read(), pinned);
    }

    /// Pin `key` for `namespace` on the signed registry, through the binary.
    fn pin_for_namespace(sandbox: &Sandbox, key: &signed_fixture::Key, namespace: &str) {
        let file = sandbox.dir.path().join(format!("{namespace}.pub"));
        fs::write(
            &file,
            format!(
                "untrusted comment: test key\n{}\n",
                key.public().to_base64()
            ),
        )
        .unwrap();
        sandbox
            .slopvac()
            .args(["--offline", "plugins", "pin", namespace])
            .arg(key.public().fingerprint())
            .arg("--key")
            .arg(&file)
            .args(["--registry", SIGNED_REGISTRY])
            .assert()
            .success();
    }

    fn stderr_code(out: &assert_cmd::assert::Assert) -> String {
        let stderr = String::from_utf8(out.get_output().stderr.clone()).unwrap();
        stderr
            .strip_prefix("error[")
            .and_then(|rest| rest.split_once(']'))
            .map(|(code, _)| code.to_owned())
            .expect("stderr starts with an error code")
    }

    #[test]
    fn a_key_pinned_with_plugins_pin_verifies_a_signed_sync() {
        let sandbox = Sandbox::new();
        let key = signed_fixture::Key::primary();
        let published = cache_signed_style(&sandbox, &key);
        let before = sandbox
            .slopvac()
            .args(["--offline", "plugins", "sync"])
            .assert()
            .code(2);
        assert_eq!(
            stderr_code(&before),
            "signature-invalid",
            "no pin, no verification"
        );
        pin_through_the_binary(&sandbox, &key);
        sandbox
            .slopvac()
            .args(["--offline", "plugins", "sync"])
            .assert()
            .success();
        assert!(
            sandbox.dir.path().join("home/data/slopvac/trees").is_dir(),
            "sync installed the plugin"
        );
        // The one installed tree is the tree of the plugin layer that the locked manifest names, and
        // it holds the files that the signed artifact carries, byte for byte. Trees are named
        // relative to the store, so a failure shows no temporary path.
        let trees_dir = plugin_store(&sandbox).join("trees");
        let expected = format!("tree-{}", locked_tree(&published).hex());
        let trees: Vec<String> = fs::read_dir(&trees_dir)
            .unwrap()
            .map(|e| e.unwrap().file_name().to_string_lossy().into_owned())
            .filter(|n| n.starts_with("tree-"))
            .collect();
        assert_eq!(trees, std::slice::from_ref(&expected));
        assert_eq!(
            snapshot(&trees_dir.join(&expected)),
            std::collections::BTreeMap::from([
                (
                    "pack.toml".to_owned(),
                    Entry::File(b"id = \"style\"\n".to_vec())
                ),
                ("rules".to_owned(), Entry::Dir),
                ("rules/a.yml".to_owned(), Entry::File(b"rule: a\n".to_vec())),
                (
                    "slopvac-plugin.toml".to_owned(),
                    Entry::File(
                        b"schema_version = 3\nid = \"style\"\nversion = \"1.2.0\"\nslopvac_api = 1\n\
                          kind = \"data\"\n"
                            .to_vec()
                    )
                ),
            ])
        );
    }

    /// Pin the key `b64` with fingerprint `fingerprint` for `acme` on `registry` through the binary.
    fn pin_text_through_the_binary(
        sandbox: &Sandbox,
        b64: &str,
        fingerprint: &str,
        registry: &str,
    ) {
        let file = sandbox.dir.path().join(format!("acme-{registry}.pub"));
        fs::write(&file, format!("untrusted comment: test key\n{b64}\n")).unwrap();
        sandbox
            .slopvac()
            .args(["--offline", "plugins", "pin", "acme", fingerprint, "--key"])
            .arg(&file)
            .args(["--registry", registry])
            .assert()
            .success();
    }

    /// Pin the key `b64` with fingerprint `fingerprint` for `namespace` on `registry` through the
    /// binary.
    fn pin_text_in(
        sandbox: &Sandbox,
        namespace: &str,
        b64: &str,
        fingerprint: &str,
        registry: &str,
    ) {
        let file = sandbox
            .dir
            .path()
            .join(format!("{namespace}-{registry}.pub"));
        fs::write(&file, format!("untrusted comment: test key\n{b64}\n")).unwrap();
        sandbox
            .slopvac()
            .args([
                "--offline",
                "plugins",
                "pin",
                namespace,
                fingerprint,
                "--key",
            ])
            .arg(&file)
            .args(["--registry", registry])
            .assert()
            .success();
    }

    /// Two pairs pin keys that share one minisign key id, and the key of the other pair is pinned
    /// first: on another registry, or on the same registry in a namespace that sorts before
    /// `acme`, so a lookup by registry alone would find it first. `plugins trust` of a signed code
    /// plugin from [`SIGNED_REGISTRY`] records, in the trust store itself, the fingerprint of the
    /// key that its own registry and namespace pin.
    #[rstest::rstest]
    #[case::another_registry("ghcr.io", "acme")]
    #[case::another_namespace_on_the_same_registry(SIGNED_REGISTRY, "able")]
    fn trust_records_the_fingerprint_of_the_key_pinned_on_the_plugins_own_registry(
        #[case] twin_registry: &str,
        #[case] twin_namespace: &str,
    ) {
        let sandbox = Sandbox::new();
        let key = signed_fixture::Key::primary();
        let scoped = key.public();
        let twin = {
            let mut bytes = minisign::PublicKey::from_base64(&scoped.to_base64())
                .unwrap()
                .to_bytes();
            let last = bytes.len() - 1;
            bytes[last] ^= 0x01;
            minisign::PublicKey::from_bytes(&bytes).unwrap().to_base64()
        };
        let twin_pk = slopvac_plugins::sign::PublicKey::from_base64(&twin).unwrap();
        assert_eq!(twin_pk.key_id(), scoped.key_id());
        assert_ne!(twin_pk.fingerprint(), scoped.fingerprint());
        pin_text_in(
            &sandbox,
            twin_namespace,
            &twin,
            &twin_pk.fingerprint(),
            twin_registry,
        );
        pin_text_through_the_binary(
            &sandbox,
            &scoped.to_base64(),
            &scoped.fingerprint(),
            SIGNED_REGISTRY,
        );

        let p = signed_fixture::publish_as(
            signed_fixture::CODE_TYPE,
            &key,
            "acme",
            "fmt",
            "1.0.0",
            SIGNED_NOT_BEFORE,
            &[
                ("bin/fmt", b""),
                ("slopvac-plugin.toml", PLUGIN_MANIFEST.as_bytes()),
            ],
        );
        p.cache_into(&plugin_store(&sandbox));
        sandbox.write_lock(&format!(
            "\n[[plugins]]\nid = \"fmt\"\nkind = \"code\"\nversion = \"1.0.0\"\nslopvac_api = 1\n\
             source = \"oci://{SIGNED_REGISTRY}/acme/fmt:1.0.0\"\ndigest = \"{}\"\n\n\
             [plugins.signature]\nkey_id = \"{}\"\nnot_before = \"{SIGNED_NOT_BEFORE}\"\n",
            p.digest, p.key_id
        ));
        sandbox
            .slopvac()
            .args(["--offline", "plugins", "sync"])
            .assert()
            .success();
        sandbox
            .slopvac()
            .args(["--offline", "plugins", "trust", "fmt"])
            .assert()
            .success();

        let records =
            slopvac_plugins::trust::TrustStore::open(sandbox.dir.path().join("home/state/slopvac"))
                .records()
                .unwrap();
        let recorded: Vec<(&str, Option<&str>)> = records
            .iter()
            .map(|r| (r.name.as_str(), r.key_fingerprint.as_deref()))
            .collect();
        assert_eq!(recorded, [("fmt", Some(scoped.fingerprint().as_str()))]);
    }

    /// K16: once a rotation replaces the pin, the cached entry that the old key signed no longer
    /// verifies, and sync refuses it with `signature-invalid`.
    #[test]
    fn k16_after_a_rotation_sync_refuses_the_entry_the_old_key_signed() {
        let sandbox = Sandbox::new();
        let (old, new) = (
            signed_fixture::Key::primary(),
            signed_fixture::Key::secondary(),
        );
        cache_signed_style(&sandbox, &old);
        pin_through_the_binary(&sandbox, &old);
        sandbox
            .slopvac()
            .args(["--offline", "plugins", "sync"])
            .assert()
            .success();

        rotate_acme(&sandbox, &old, &new);

        let after = sandbox
            .slopvac()
            .args(["--offline", "plugins", "sync"])
            .assert()
            .code(2);
        assert_eq!(stderr_code(&after), "signature-invalid");
    }

    /// A pin holds the key and the fingerprint that the user confirmed. A pin whose key is not
    /// the key of its fingerprint is a damaged store: `sync` stops before it installs the cached
    /// entry, and the store keeps every byte.
    #[test]
    fn sync_refuses_a_pin_whose_key_does_not_match_its_fingerprint_and_installs_nothing() {
        let sandbox = Sandbox::new();
        let (signer, other) = (
            signed_fixture::Key::primary(),
            signed_fixture::Key::secondary(),
        );
        cache_signed_style(&sandbox, &signer);
        let before = format!(
            "{{\"schema_version\":2,\"records\":[],\"pins\":[{{\"registry\":\"{SIGNED_REGISTRY}\",\"namespace\":\"acme\",\"fingerprint\":\"{}\",\"key\":\"{}\",\"pinned_at\":\"2026-11-01T00:00:00Z\"}}]}}",
            other.public().fingerprint(),
            signer.public().to_base64()
        );
        let file = trust_file(&sandbox);
        fs::create_dir_all(file.parent().unwrap()).unwrap();
        fs::write(&file, &before).unwrap();

        let out = sandbox
            .slopvac()
            .args(["--offline", "plugins", "sync"])
            .assert()
            .code(2);

        assert_eq!(stderr_code(&out), "plugins-store-failed");
        assert_eq!(fs::read_to_string(&file).unwrap(), before);
        let trees = plugin_store(&sandbox).join("trees");
        // Only an absent directory or an empty one holds no tree; any other failure to read it
        // fails the test.
        let installed = match fs::read_dir(&trees) {
            Ok(dir) => dir.count(),
            Err(e) if e.kind() == std::io::ErrorKind::NotFound => 0,
            Err(e) => panic!("the tree directory cannot be read: {e}"),
        };
        assert_eq!(installed, 0, "sync installed a tree under the damaged pin");
    }

    /// Replace the pin of `old` for `acme` on [`SIGNED_REGISTRY`] with `new`, by the rotation that
    /// `plugins rotate` accepts, recorded in the sandbox's trust store. The binary takes its
    /// revocation list from the compiled root only, so this hands the store an empty list itself.
    fn rotate_acme(sandbox: &Sandbox, old: &signed_fixture::Key, new: &signed_fixture::Key) {
        use slopvac_plugins::revoke::RevocationList;
        use slopvac_plugins::sign::{PinScope, RotationProof};
        use slopvac_plugins::trust::TrustStore;

        let (old_pk, new_pk) = (old.public(), new.public());
        let statement = format!(
            "{{\"namespace\":\"acme\",\"newKey\":\"{}\",\"newKeyId\":\"{}\",\"notBefore\":\"2026-11-10T00:00:00Z\",\"oldKeyId\":\"{}\",\"schema_version\":1,\"type\":\"rotation\"}}",
            new_pk.to_base64(),
            new_pk.key_id(),
            old_pk.key_id()
        );
        let (old_sig, new_sig) = (
            old.sign(statement.as_bytes()),
            new.sign(statement.as_bytes()),
        );
        TrustStore::open(sandbox.dir.path().join("home/state/slopvac"))
            .rotate_key(
                &PinScope::new(SIGNED_REGISTRY, "acme"),
                &RotationProof {
                    statement: statement.as_bytes(),
                    old_signature: &old_sig,
                    new_signature: &new_sig,
                    new_key: &new_pk,
                },
                &RevocationList::default(),
                "2026-11-14T00:00:00Z",
            )
            .unwrap();
    }

    // ---- `lint` loads a signed entry only while its signing key is pinned (TM-84, TM-85) ----

    const RULEPACK_MANIFEST: &str = "schema_version = 3\nid = \"rulepack\"\nversion = \"1.0.0\"\n\
        slopvac_api = 1\nkind = \"data\"\n\n[provides]\ncategories = [\"categories/c.json\"]\n\
        prime = [\"prime/notes.md\"]\n";
    /// One rule, `rulepack:c.hit`, on a word that no core rule matches.
    const RULEPACK_CATEGORY: &str = r#"{"schema_version":3,"id":"c","title":"T","description":"D","rules":[{"id":"hit","name":"N","message":"Found {match}.","severity":"warning","match":{"kind":"tokens","tokens":["zorbleflux"]},"citation":{"source":"s"}}]}"#;
    /// The `prime` snippet of `rulepack`, which holds the marker [`RULEPACK_MARKER`].
    const RULEPACK_NOTE: &str = "Spell rulepackqx-marker in lower case.\n";
    /// A word that only the `prime` snippet of `rulepack` holds.
    const RULEPACK_MARKER: &str = "rulepackqx-marker";

    /// The lock entry of `rulepack` as `published`, with a signature table naming `key_id`, or
    /// with none.
    fn rulepack_lock(published: &signed_fixture::Published, key_id: Option<&str>) -> String {
        let signature = key_id.map_or_else(String::new, |key_id| {
            format!(
                "\n[plugins.signature]\nkey_id = \"{key_id}\"\nnot_before = \"{SIGNED_NOT_BEFORE}\"\n"
            )
        });
        format!(
            "\n[[plugins]]\nid = \"rulepack\"\nkind = \"data\"\nversion = \"1.0.0\"\nslopvac_api = 1\n\
             source = \"oci://{SIGNED_REGISTRY}/acme/rulepack:1.0.0\"\ndigest = \"{}\"\n{signature}",
            published.digest
        )
    }

    /// The signed lock entry of `rulepack` as `published`, with its source stripped of the tag
    /// that a reference needs and its digest and signature kept.
    fn rulepack_lock_untagged(published: &signed_fixture::Published) -> String {
        rulepack_lock(published, Some(&published.key_id)).replace(
            &format!("oci://{SIGNED_REGISTRY}/acme/rulepack:1.0.0"),
            &format!("oci://{SIGNED_REGISTRY}/acme/rulepack"),
        )
    }

    /// `rulepack` signed by `key` in namespace `acme`, with `key` pinned through the binary and
    /// the tree installed by an offline sync. The config lists the plugin, `doc.md` holds the word
    /// its rule matches, and a lint run reports that rule. The plugin ships the `prime` snippet
    /// [`RULEPACK_NOTE`].
    fn install_signed_rulepack(
        sandbox: &Sandbox,
        key: &signed_fixture::Key,
    ) -> signed_fixture::Published {
        let published = signed_fixture::publish(
            key,
            "acme",
            "rulepack",
            "1.0.0",
            SIGNED_NOT_BEFORE,
            &[
                ("slopvac-plugin.toml", RULEPACK_MANIFEST.as_bytes()),
                ("categories/c.json", RULEPACK_CATEGORY.as_bytes()),
                ("prime/notes.md", RULEPACK_NOTE.as_bytes()),
            ],
        );
        published.cache_into(&sandbox.dir.path().join("home/data/slopvac"));
        sandbox.write_lock(&rulepack_lock(&published, Some(&published.key_id)));
        pin_through_the_binary(sandbox, key);
        sandbox
            .slopvac()
            .args(["--offline", "plugins", "sync"])
            .assert()
            .success();
        fs::write(
            sandbox.project().join("slopvac.toml"),
            format!(
                "schema_version = 3\n\n[[plugins]]\nid = \"rulepack\"\n\
                 source = \"oci://{SIGNED_REGISTRY}/acme/rulepack:1.0.0\"\n"
            ),
        )
        .unwrap();
        fs::write(
            sandbox.project().join("doc.md"),
            "# Title\n\nA zorbleflux here.\n",
        )
        .unwrap();
        let (code, rules, stderr) = lint_doc(sandbox);
        assert!(
            rules.iter().any(|rule| rule == "rulepack:c.hit"),
            "with its key pinned, the plugin's rule reports: {code:?} {rules:?}\n{stderr}"
        );
        published
    }

    /// `slopvac lint --format json doc.md`: the exit code, the rule id of each finding, and
    /// stderr.
    fn lint_doc(sandbox: &Sandbox) -> (Option<i32>, Vec<String>, String) {
        let out = sandbox
            .slopvac_trusting_data()
            .args(["lint", "--format", "json", "doc.md"])
            .output()
            .unwrap();
        let report: serde_json::Value =
            serde_json::from_slice(&out.stdout).unwrap_or(serde_json::Value::Null);
        let rules = report["documents"]
            .as_array()
            .into_iter()
            .flatten()
            .flat_map(|d| d["findings"].as_array().into_iter().flatten())
            .filter_map(|f| f["rule_id"].as_str().map(str::to_owned))
            .collect();
        (
            out.status.code(),
            rules,
            String::from_utf8(out.stderr).unwrap(),
        )
    }

    /// The lockfile bytes and every entry of the plugin store, to show that a run left them as
    /// it found them.
    fn lock_and_store(sandbox: &Sandbox) -> (Vec<u8>, std::collections::BTreeMap<String, Entry>) {
        (
            lock_bytes(sandbox),
            snapshot(&sandbox.dir.path().join("home/data/slopvac")),
        )
    }

    /// Take every pin out of the sandbox's trust store, as a user who edits the store does.
    fn remove_pins(sandbox: &Sandbox) {
        let file = sandbox.dir.path().join("home/state/slopvac/trust.json");
        let mut store: serde_json::Value =
            serde_json::from_slice(&fs::read(&file).unwrap()).unwrap();
        assert!(
            store["pins"]
                .as_array()
                .is_some_and(|pins| !pins.is_empty()),
            "the store holds the pin: {store}"
        );
        store["pins"] = serde_json::Value::Array(Vec::new());
        fs::write(&file, serde_json::to_vec(&store).unwrap()).unwrap();
    }

    /// How the key that signed an installed entry stops being pinned.
    #[derive(Debug, Clone, Copy)]
    enum Unpinned {
        Removed,
        Rotated,
        /// The pin stays for the same namespace, on another registry host.
        MovedToAnotherRegistry,
    }

    /// Move every pin of the sandbox's trust store to registry host `other.example`.
    fn move_pins_to_another_registry(sandbox: &Sandbox) {
        let file = sandbox.dir.path().join("home/state/slopvac/trust.json");
        let mut store: serde_json::Value =
            serde_json::from_slice(&fs::read(&file).unwrap()).unwrap();
        let pins = store["pins"].as_array_mut().unwrap();
        assert!(!pins.is_empty(), "the store holds the pin");
        for pin in pins {
            assert_eq!(pin["registry"], SIGNED_REGISTRY, "{pin}");
            pin["registry"] = "other.example".into();
        }
        fs::write(&file, serde_json::to_vec(&store).unwrap()).unwrap();
    }

    /// TM-84: a data plugin synced under a pinned key loads in `lint` only while that key is
    /// pinned for its registry host and namespace. Once the user removes the pin, `plugins rotate`
    /// replaces it, or it moves to another registry host, the run refuses the
    /// entry with `signature-invalid` and exits 2, and the plugin adds no rule. The run leaves the
    /// lockfile and the plugin store as it found them.
    #[rstest::rstest]
    #[case::pin_removed(Unpinned::Removed)]
    #[case::pin_rotated(Unpinned::Rotated)]
    #[case::pin_on_another_registry(Unpinned::MovedToAnotherRegistry)]
    fn heavy_tm84_lint_refuses_an_entry_whose_signing_key_is_no_longer_pinned(
        #[case] how: Unpinned,
    ) {
        let sandbox = Sandbox::new();
        let (old, new) = (
            signed_fixture::Key::primary(),
            signed_fixture::Key::secondary(),
        );
        install_signed_rulepack(&sandbox, &old);
        match how {
            Unpinned::Removed => remove_pins(&sandbox),
            Unpinned::Rotated => rotate_acme(&sandbox, &old, &new),
            Unpinned::MovedToAnotherRegistry => move_pins_to_another_registry(&sandbox),
        }
        let before = lock_and_store(&sandbox);

        let (code, rules, stderr) = lint_doc(&sandbox);

        assert_eq!(code, Some(2), "{stderr}");
        assert!(stderr.starts_with("error[signature-invalid]: "), "{stderr}");
        assert!(
            !rules.iter().any(|rule| rule.starts_with("rulepack:")),
            "{rules:?}"
        );
        assert_eq!(
            lock_and_store(&sandbox),
            before,
            "lint changed the lock or store"
        );
    }

    /// How a lock edit changes the signature table of an installed entry.
    #[derive(Debug, Clone, Copy)]
    enum SignatureEdit {
        Deleted,
        KeyIdOfAnotherKey,
    }

    /// TM-85: with its signing key still pinned, an entry whose lock drops its `signature` loads
    /// in `lint` as `sync-unsigned` on a machine that holds no provenance floor for it (R26), and
    /// one whose `key_id` names another key as `signature-invalid`. Each run exits 2, the plugin
    /// adds no rule, and the run leaves the lockfile and the plugin store as it found them. With
    /// the floor that the sync recorded, the dropped signature is TM-97's.
    #[rstest::rstest]
    #[case::signature_deleted(SignatureEdit::Deleted, "sync-unsigned")]
    #[case::key_id_changed(SignatureEdit::KeyIdOfAnotherKey, "signature-invalid")]
    fn heavy_tm85_lint_refuses_an_entry_whose_lock_drops_or_swaps_its_signature(
        #[case] edit: SignatureEdit,
        #[case] refusal: &str,
    ) {
        let sandbox = Sandbox::new();
        let published = install_signed_rulepack(&sandbox, &signed_fixture::Key::primary());
        let key_id = match edit {
            SignatureEdit::Deleted => {
                fs::remove_file(provenance_file(&sandbox)).unwrap();
                None
            }
            SignatureEdit::KeyIdOfAnotherKey => {
                Some(signed_fixture::Key::secondary().public().key_id())
            }
        };
        sandbox.write_lock(&rulepack_lock(&published, key_id.as_deref()));
        let before = lock_and_store(&sandbox);

        let (code, rules, stderr) = lint_doc(&sandbox);

        assert_eq!(code, Some(2), "{stderr}");
        assert!(
            stderr.starts_with(&format!("error[{refusal}]: ")),
            "{stderr}"
        );
        assert!(
            !rules.iter().any(|rule| rule.starts_with("rulepack:")),
            "{rules:?}"
        );
        assert_eq!(
            lock_and_store(&sandbox),
            before,
            "lint changed the lock or store"
        );
    }

    // ---- a synced-plugin load refuses a lock entry below its provenance floor (TM-97) ----

    /// The provenance record of the sandbox, in the state directory under `XDG_STATE_HOME`.
    fn provenance_file(sandbox: &Sandbox) -> std::path::PathBuf {
        sandbox
            .dir
            .path()
            .join("home/state/slopvac/provenance.json")
    }

    /// What a run must leave as it found it: the lockfile bytes and the plugin store, and the
    /// bytes of the provenance record, or `None` for no record.
    type LockStoreAndFloor = (
        (Vec<u8>, std::collections::BTreeMap<String, Entry>),
        Option<Vec<u8>>,
    );

    /// The lockfile bytes, the plugin store and the bytes of the provenance record, to show
    /// that a run left them as it found them. Only a missing record is `None`: any other read
    /// error fails the test.
    fn lock_store_and_floor(sandbox: &Sandbox) -> LockStoreAndFloor {
        let record = fs::read(provenance_file(sandbox))
            .map(Some)
            .or_else(|e| match e.kind() {
                std::io::ErrorKind::NotFound => Ok(None),
                _ => Err(e),
            })
            .expect("reading the provenance record");
        (lock_and_store(sandbox), record)
    }

    /// A copy of `rulepack` at `plugins/rulepack` in the project, and its lock entry with that
    /// directory as a path source, the digest its tree hashes to and no signature.
    fn rulepack_in_place(sandbox: &Sandbox) -> String {
        let dir = sandbox.project().join("plugins/rulepack");
        fs::create_dir_all(dir.join("categories")).unwrap();
        fs::create_dir_all(dir.join("prime")).unwrap();
        fs::write(dir.join("slopvac-plugin.toml"), RULEPACK_MANIFEST).unwrap();
        fs::write(dir.join("categories/c.json"), RULEPACK_CATEGORY).unwrap();
        fs::write(dir.join("prime/notes.md"), RULEPACK_NOTE).unwrap();
        let digest = slopvac_plugins::extract::tree_hash_as(
            &dir,
            slopvac_plugins::extract::ExecSource::Modes,
        )
        .unwrap();
        format!(
            "\n[[plugins]]\nid = \"rulepack\"\nkind = \"data\"\nversion = \"1.0.0\"\n\
             slopvac_api = 1\nsource = \"plugins/rulepack\"\ndigest = \"{digest}\"\n"
        )
    }

    /// How a lock edit takes an entry below the floor that its verified sync recorded.
    #[derive(Debug, Clone, Copy)]
    enum FloorEdit {
        /// The id now names a directory in the project that holds a plugin no one signed.
        PathSource,
        /// The same OCI entry with its `signature` table deleted.
        SignatureDropped,
        /// The same OCI entry with its digest and signature kept and its tag removed.
        InvalidReference,
    }

    /// TM-97: a data plugin synced from a signed OCI source records a provenance floor. After its
    /// lock entry is edited to a path source, and after its `signature` is deleted, `lint`
    /// refuses the entry with `lock-provenance-downgrade` and exit 2 before it reads the plugin
    /// tree, and the plugin adds no rule. The dropped signature reports the floor, not
    /// `sync-unsigned`: the floor check runs before the pin check. The run leaves the lockfile,
    /// the plugin store and the provenance record as it found them.
    #[rstest::rstest]
    #[case::path_source(FloorEdit::PathSource)]
    #[case::signature_dropped(FloorEdit::SignatureDropped)]
    #[case::invalid_reference(FloorEdit::InvalidReference)]
    fn heavy_tm97_lint_refuses_a_lock_entry_below_its_provenance_floor(#[case] edit: FloorEdit) {
        let sandbox = Sandbox::new();
        let published = install_signed_rulepack(&sandbox, &signed_fixture::Key::primary());
        assert!(
            provenance_file(&sandbox).is_file(),
            "the verified sync recorded a floor"
        );
        let entry = match edit {
            FloorEdit::PathSource => rulepack_in_place(&sandbox),
            FloorEdit::SignatureDropped => rulepack_lock(&published, None),
            FloorEdit::InvalidReference => rulepack_lock_untagged(&published),
        };
        sandbox.write_lock(&entry);
        let before = lock_store_and_floor(&sandbox);

        let (code, rules, stderr) = lint_doc(&sandbox);

        assert_eq!(code, Some(2), "{rules:?}\n{stderr}");
        assert!(
            stderr.starts_with("error[lock-provenance-downgrade]: "),
            "{stderr}"
        );
        assert!(stderr.contains("`rulepack`"), "{stderr}");
        assert!(
            !rules.iter().any(|rule| rule.starts_with("rulepack:")),
            "{rules:?}"
        );
        assert_eq!(
            lock_store_and_floor(&sandbox),
            before,
            "lint changed the lock, the store or the provenance record"
        );
    }

    /// TM-97: `prime` loads the plugins that the config lists through the same checked load as
    /// `lint`. Installed, `rulepack` adds its snippet to `prime`. After its lock entry is edited
    /// to a path source, and after its `signature` is deleted, `prime` prints the built-in
    /// guidance without the snippet, then refuses the entry with `lock-provenance-downgrade` and
    /// exit 2. The run leaves the lockfile, the plugin store and the provenance record as it
    /// found them.
    #[rstest::rstest]
    #[case::path_source(FloorEdit::PathSource)]
    #[case::signature_dropped(FloorEdit::SignatureDropped)]
    #[case::invalid_reference(FloorEdit::InvalidReference)]
    fn nightly_tm97_prime_refuses_a_lock_entry_below_its_provenance_floor(#[case] edit: FloorEdit) {
        let sandbox = Sandbox::new();
        let published = install_signed_rulepack(&sandbox, &signed_fixture::Key::primary());
        let (code, stdout, stderr) = prime(&sandbox);
        assert_eq!(code, Some(0), "{stdout}\n{stderr}");
        assert!(stdout.contains(RULEPACK_MARKER), "{stdout}");
        let entry = match edit {
            FloorEdit::PathSource => rulepack_in_place(&sandbox),
            FloorEdit::SignatureDropped => rulepack_lock(&published, None),
            FloorEdit::InvalidReference => rulepack_lock_untagged(&published),
        };
        sandbox.write_lock(&entry);
        let before = lock_store_and_floor(&sandbox);

        let (code, stdout, stderr) = prime(&sandbox);

        assert_eq!(code, Some(2), "{stdout}\n{stderr}");
        assert!(
            stderr.starts_with("error[lock-provenance-downgrade]: "),
            "{stderr}"
        );
        assert!(stderr.contains("`rulepack`"), "{stderr}");
        assert!(stdout.contains("slopvac lint"), "{stdout}");
        assert!(!stdout.contains(RULEPACK_MARKER), "{stdout}");
        assert!(!stdout.contains("## Plugin notes"), "{stdout}");
        assert_eq!(
            lock_store_and_floor(&sandbox),
            before,
            "prime changed the lock, the store or the provenance record"
        );
    }

    /// `slopvac prime`: the exit code, stdout and stderr.
    fn prime(sandbox: &Sandbox) -> (Option<i32>, String, String) {
        prime_with(sandbox, &[])
    }

    /// `slopvac prime` with `args`: the exit code, stdout and stderr.
    fn prime_with(sandbox: &Sandbox, args: &[&str]) -> (Option<i32>, String, String) {
        let out = sandbox
            .slopvac_trusting_data()
            .arg("prime")
            .args(args)
            .output()
            .unwrap();
        (
            out.status.code(),
            String::from_utf8(out.stdout).unwrap(),
            String::from_utf8(out.stderr).unwrap(),
        )
    }

    /// A word that only the `prime` snippet of `neighbour` holds.
    const NEIGHBOUR_MARKER: &str = "neighbourqx-marker";

    /// `rulepack` as [`install_signed_rulepack`] installs it, after the unsigned data plugin
    /// `neighbour` at `plugins/neighbour` in the project, which ships only a `prime` snippet that
    /// holds [`NEIGHBOUR_MARKER`]. The config and the lock list `neighbour` first, and an offline
    /// sync installs both. `prime` then prints both snippets, `neighbour`'s first, and exits 0.
    /// Returns `rulepack` as published and the lock entry of `neighbour`.
    fn install_neighbour_and_signed_rulepack(
        sandbox: &Sandbox,
    ) -> (signed_fixture::Published, String) {
        let published = install_signed_rulepack(sandbox, &signed_fixture::Key::primary());
        let dir = sandbox.project().join("plugins/neighbour");
        fs::create_dir_all(dir.join("prime")).unwrap();
        fs::write(
            dir.join("slopvac-plugin.toml"),
            format!(
                "{}\n[provides]\nprime = [\"prime/notes.md\"]\n",
                data_manifest("neighbour", "1.0.0")
            ),
        )
        .unwrap();
        fs::write(
            dir.join("prime/notes.md"),
            format!("Spell {NEIGHBOUR_MARKER} in lower case.\n"),
        )
        .unwrap();
        let digest = slopvac_plugins::extract::tree_hash_as(
            &dir,
            slopvac_plugins::extract::ExecSource::Modes,
        )
        .unwrap();
        let neighbour = format!(
            "\n[[plugins]]\nid = \"neighbour\"\nkind = \"data\"\nversion = \"1.0.0\"\n\
             slopvac_api = 1\nsource = \"plugins/neighbour\"\ndigest = \"{digest}\"\n"
        );
        sandbox.write_lock(&format!(
            "{neighbour}{}",
            rulepack_lock(&published, Some(&published.key_id))
        ));
        sandbox
            .slopvac()
            .args(["--offline", "plugins", "sync"])
            .assert()
            .success();
        fs::write(
            sandbox.project().join("slopvac.toml"),
            format!(
                "schema_version = 3\n\n[[plugins]]\nid = \"neighbour\"\nsource = \"plugins/neighbour\"\n\n\
                 [[plugins]]\nid = \"rulepack\"\n\
                 source = \"oci://{SIGNED_REGISTRY}/acme/rulepack:1.0.0\"\n"
            ),
        )
        .unwrap();
        let (code, stdout, stderr) = prime(sandbox);
        assert_eq!(code, Some(0), "{stdout}\n{stderr}");
        let first = stdout.find(NEIGHBOUR_MARKER).expect(&stdout);
        let second = stdout.find(RULEPACK_MARKER).expect(&stdout);
        assert!(first < second, "{stdout}");
        (published, neighbour)
    }

    /// How a test makes the checked load refuse `rulepack` after `neighbour` loads.
    #[derive(Debug, Clone, Copy)]
    enum PrimeRefusal {
        /// The lock entry names a path source, below the floor its verified sync recorded.
        FloorPathSource,
        /// The lock entry drops its `signature`, below the floor its verified sync recorded.
        FloorSignatureDropped,
        /// The lock entry drops its `signature` on a machine that holds no floor for it.
        UnsignedWithoutFloor,
        /// The lock entry's `key_id` names a key that did not sign it.
        KeyIdOfAnotherKey,
        /// The user removed the pin of the key that signed the entry.
        PinRemoved,
        /// The cached revocation list does not verify.
        RevocationListUnverified,
    }

    /// The load is all or nothing: when it refuses `rulepack`, listed after the plugin
    /// `neighbour` that loads on its own, `prime` prints the built-in guidance with neither
    /// plugin's snippet, then exits 2 under the refusal's code. Each refusal is one that `lint`
    /// gives for the same edit: the provenance floor (TM-97), a dropped or swapped signature with
    /// the key still pinned (TM-85), a removed pin (TM-84) and a damaged revocation list. The
    /// run leaves the lockfile, the plugin store and the provenance record as it found them.
    #[rstest::rstest]
    #[case::floor_path_source(PrimeRefusal::FloorPathSource, "lock-provenance-downgrade")]
    #[case::floor_signature_dropped(
        PrimeRefusal::FloorSignatureDropped,
        "lock-provenance-downgrade"
    )]
    #[case::unsigned_without_floor(PrimeRefusal::UnsignedWithoutFloor, "sync-unsigned")]
    #[case::key_id_of_another_key(PrimeRefusal::KeyIdOfAnotherKey, "signature-invalid")]
    #[case::pin_removed(PrimeRefusal::PinRemoved, "signature-invalid")]
    #[case::revocation_list_unverified(
        PrimeRefusal::RevocationListUnverified,
        "revocation-cache-invalid"
    )]
    fn nightly_prime_prints_no_snippet_when_the_load_refuses_a_later_plugin(
        #[case] how: PrimeRefusal,
        #[case] refusal: &str,
    ) {
        let sandbox = Sandbox::new();
        let (published, neighbour) = install_neighbour_and_signed_rulepack(&sandbox);
        let rulepack = match how {
            PrimeRefusal::FloorPathSource => Some(rulepack_in_place(&sandbox)),
            PrimeRefusal::FloorSignatureDropped => Some(rulepack_lock(&published, None)),
            PrimeRefusal::UnsignedWithoutFloor => {
                fs::remove_file(provenance_file(&sandbox)).unwrap();
                Some(rulepack_lock(&published, None))
            }
            PrimeRefusal::KeyIdOfAnotherKey => Some(rulepack_lock(
                &published,
                Some(&signed_fixture::Key::secondary().public().key_id()),
            )),
            PrimeRefusal::PinRemoved => {
                remove_pins(&sandbox);
                None
            }
            PrimeRefusal::RevocationListUnverified => {
                fs::write(
                    sandbox.dir.path().join("home/state/slopvac/revocations.json"),
                    r#"{"schema_version":1,"fetched_at":"2026-11-10T00:00:00Z","statement":"{}","minisig":"x"}"#,
                )
                .unwrap();
                None
            }
        };
        if let Some(rulepack) = rulepack {
            sandbox.write_lock(&format!("{neighbour}{rulepack}"));
        }
        let before = lock_store_and_floor(&sandbox);

        let (code, stdout, stderr) = prime(&sandbox);

        assert_eq!(code, Some(2), "{stdout}\n{stderr}");
        assert!(
            stderr.starts_with(&format!("error[{refusal}]: ")),
            "{stderr}"
        );
        assert!(stdout.contains("slopvac lint"), "{stdout}");
        assert!(!stdout.contains(NEIGHBOUR_MARKER), "{stdout}");
        assert!(!stdout.contains(RULEPACK_MARKER), "{stdout}");
        assert!(!stdout.contains("## Plugin notes"), "{stdout}");
        assert_eq!(
            lock_store_and_floor(&sandbox),
            before,
            "prime changed the lock, the store or the provenance record"
        );
    }

    /// A word that only the project's `.slopvac/PRIME.md` holds.
    const PROJECT_MARKER: &str = "projectqx-marker";

    /// [`install_signed_rulepack`] with a `.slopvac/PRIME.md` that holds [`PROJECT_MARKER`] for
    /// the base topic and for `write`, so `prime` prints the snippet and the notes. Returns
    /// `rulepack` as published.
    fn install_signed_rulepack_with_project_notes(sandbox: &Sandbox) -> signed_fixture::Published {
        let published = install_signed_rulepack(sandbox, &signed_fixture::Key::primary());
        let notes = sandbox.project().join(".slopvac/PRIME.md");
        fs::create_dir_all(notes.parent().unwrap()).unwrap();
        fs::write(
            &notes,
            format!(
                "Spell {PROJECT_MARKER} in lower case.\n\
                 <!-- slopvac:topic write -->\nWrite {PROJECT_MARKER} in lower case.\n"
            ),
        )
        .unwrap();
        let (code, stdout, stderr) = prime(sandbox);
        assert_eq!(code, Some(0), "{stdout}\n{stderr}");
        assert!(stdout.contains(RULEPACK_MARKER), "{stdout}");
        assert!(stdout.contains(PROJECT_MARKER), "{stdout}");
        published
    }

    /// Take the plugins out of the config and delete `.slopvac/PRIME.md`, so `prime` prints the
    /// built-in guidance alone.
    fn drop_plugins_and_project_notes(sandbox: &Sandbox) {
        fs::remove_file(sandbox.project().join(".slopvac/PRIME.md")).unwrap();
        fs::write(
            sandbox.project().join("slopvac.toml"),
            "schema_version = 3\n",
        )
        .unwrap();
    }

    /// The fallback on a refusal is the built-in guidance only: with a `.slopvac/PRIME.md`
    /// present, the base topic prints neither the snippet nor the project's notes, so its stdout
    /// is exactly what `prime` prints with no plugin listed and no notes file. It exits 2 under
    /// the refusal's code.
    #[test]
    fn nightly_a_refused_prime_prints_only_the_built_in_guidance() {
        let sandbox = Sandbox::new();
        let published = install_signed_rulepack_with_project_notes(&sandbox);
        sandbox.write_lock(&rulepack_lock(&published, None));

        let (code, stdout, stderr) = prime(&sandbox);

        assert_eq!(code, Some(2), "{stdout}\n{stderr}");
        assert!(
            stderr.starts_with("error[lock-provenance-downgrade]: "),
            "{stderr}"
        );
        assert!(!stdout.contains(PROJECT_MARKER), "{stdout}");
        assert!(!stdout.contains(RULEPACK_MARKER), "{stdout}");
        drop_plugins_and_project_notes(&sandbox);
        let (built_in_code, built_in, built_in_err) = prime(&sandbox);
        assert_eq!(built_in_code, Some(0), "{built_in}\n{built_in_err}");
        assert_eq!(stdout, built_in);
    }

    /// A named topic shows no plugin snippet, so it loads no plugin: with a listed plugin that
    /// the load would refuse, `prime write` and `prime review` exit 0 and print what they print
    /// with no plugin listed.
    #[rstest::rstest]
    #[case::write("write")]
    #[case::review("review")]
    fn heavy_a_named_prime_topic_loads_no_plugin(#[case] topic: &str) {
        let sandbox = Sandbox::new();
        let published = install_signed_rulepack(&sandbox, &signed_fixture::Key::primary());
        sandbox.write_lock(&rulepack_lock(&published, None));
        let before = lock_store_and_floor(&sandbox);

        let (code, stdout, stderr) = prime_with(&sandbox, &[topic]);

        assert_eq!(code, Some(0), "{stdout}\n{stderr}");
        assert_eq!(stderr, "");
        assert_eq!(lock_store_and_floor(&sandbox), before);
        fs::write(
            sandbox.project().join("slopvac.toml"),
            "schema_version = 3\n",
        )
        .unwrap();
        let (bare_code, bare, bare_err) = prime_with(&sandbox, &[topic]);
        assert_eq!(bare_code, Some(0), "{bare}\n{bare_err}");
        assert_eq!(stdout, bare);
    }

    /// The doctor line that refuses `rulepack` below its floor, for the state of its entry.
    fn doctor_refused_line(edit: FloorEdit) -> String {
        let state = match edit {
            FloorEdit::PathSource => "in-place",
            FloorEdit::SignatureDropped | FloorEdit::InvalidReference => "recorded",
        };
        format!("  rulepack 1.0.0 (data) {state}, refused: lock-provenance-downgrade")
    }
    /// The remedy of a real downgrade: the one flag `plugins sync` takes for it.
    const DOWNGRADE_REMEDY_TAIL: &str = "run `slopvac plugins sync --allow-provenance-downgrade`.";
    /// The remedy of a dropped signature: no flag accepts it.
    const SIGNATURE_DROPPED_REMEDY_TAIL: &str =
        "restore the lock entry that records the verified signature.";
    /// The remedy of an invalid reference: no flag accepts it.
    const INVALID_REFERENCE_REMEDY_TAIL: &str = "correct or restore the lock entry's source.";

    /// TM-97: `doctor` loads the synced plugins through the same path as `lint`, so it reports
    /// an entry below its floor as refused with `lock-provenance-downgrade`, not `sync-unsigned`,
    /// exits 2, and leaves the lockfile, the store and the record as it found them. The remedy
    /// line follows the refusal line at once and depends on the cause: a real downgrade names the
    /// flag of `plugins sync`, and a dropped signature, which no flag accepts, says to restore
    /// the verified entry. The flag appears nowhere else, and never as a flag of doctor.
    #[rstest::rstest]
    #[case::path_source(FloorEdit::PathSource, DOWNGRADE_REMEDY_TAIL, 1)]
    #[case::signature_dropped(FloorEdit::SignatureDropped, SIGNATURE_DROPPED_REMEDY_TAIL, 0)]
    #[case::invalid_reference(FloorEdit::InvalidReference, INVALID_REFERENCE_REMEDY_TAIL, 0)]
    fn heavy_tm97_doctor_refuses_a_lock_entry_below_its_provenance_floor(
        #[case] edit: FloorEdit,
        #[case] remedy_tail: &str,
        #[case] flag_mentions: usize,
    ) {
        let sandbox = Sandbox::new();
        let published = install_signed_rulepack(&sandbox, &signed_fixture::Key::primary());
        let entry = match edit {
            FloorEdit::PathSource => rulepack_in_place(&sandbox),
            FloorEdit::SignatureDropped => rulepack_lock(&published, None),
            FloorEdit::InvalidReference => rulepack_lock_untagged(&published),
        };
        sandbox.write_lock(&entry);
        let before = lock_store_and_floor(&sandbox);

        let out = sandbox.slopvac().arg("doctor").output().unwrap();

        let (stdout, stderr) = (
            String::from_utf8_lossy(&out.stdout),
            String::from_utf8_lossy(&out.stderr),
        );
        assert_eq!(out.status.code(), Some(2), "{stdout}\n{stderr}");
        let lines: Vec<&str> = stdout.lines().collect();
        let at = lines
            .iter()
            .position(|l| *l == doctor_refused_line(edit))
            .unwrap_or_else(|| panic!("no refusal line in\n{stdout}\n{stderr}"));
        let remedy = lines.get(at + 1).copied().unwrap_or_default();
        assert!(
            remedy.starts_with("    `rulepack` was locked from ") && remedy.ends_with(remedy_tail),
            "the line after the refusal is not its remedy: {remedy:?}\n{stdout}"
        );
        assert_eq!(
            stdout.matches("--allow-provenance-downgrade").count(),
            flag_mentions,
            "{stdout}"
        );
        assert!(
            !stdout.contains("doctor --allow-provenance-downgrade"),
            "{stdout}"
        );
        assert!(!stdout.contains("sync-unsigned"), "{stdout}");
        assert_eq!(lock_store_and_floor(&sandbox), before);
    }

    /// TM-97: the refusal of the load names a remedy that `lint` and `doctor` can follow. It must
    /// not tell the user to pass a flag to the command that refused, each flag it names is one
    /// that `plugins sync` takes, and lint and doctor print the same sentence for the same cause.
    #[rstest::rstest]
    #[case::path_source(FloorEdit::PathSource, DOWNGRADE_REMEDY_TAIL)]
    #[case::signature_dropped(FloorEdit::SignatureDropped, SIGNATURE_DROPPED_REMEDY_TAIL)]
    #[case::invalid_reference(FloorEdit::InvalidReference, INVALID_REFERENCE_REMEDY_TAIL)]
    fn nightly_tm97_load_refusal_names_no_flag_that_lint_and_doctor_do_not_take(
        #[case] edit: FloorEdit,
        #[case] remedy_tail: &str,
    ) {
        let sandbox = Sandbox::new();
        let published = install_signed_rulepack(&sandbox, &signed_fixture::Key::primary());
        let entry = match edit {
            FloorEdit::PathSource => rulepack_in_place(&sandbox),
            FloorEdit::SignatureDropped => rulepack_lock(&published, None),
            FloorEdit::InvalidReference => rulepack_lock_untagged(&published),
        };
        sandbox.write_lock(&entry);
        let (_, _, lint_stderr) = lint_doc(&sandbox);
        let doctor = sandbox.slopvac().arg("doctor").output().unwrap();
        let doctor_text = format!(
            "{}\n{}",
            String::from_utf8_lossy(&doctor.stdout),
            String::from_utf8_lossy(&doctor.stderr)
        );
        let sync_help = sandbox
            .slopvac()
            .args(["plugins", "sync", "--help"])
            .output()
            .unwrap();
        let sync_help = String::from_utf8_lossy(&sync_help.stdout).into_owned();

        assert!(
            lint_stderr.contains("lint and doctor do not accept a lower provenance")
                && lint_stderr.contains(remedy_tail),
            "{lint_stderr}"
        );
        assert_eq!(doctor.status.code(), Some(2), "{doctor_text}");
        assert!(
            doctor_text
                .lines()
                .any(|line| line == doctor_refused_line(edit)),
            "{doctor_text}"
        );
        for text in [&lint_stderr, &doctor_text] {
            assert!(
                !text.contains("pass `--allow-provenance-downgrade`"),
                "{text}"
            );
            for flag in text
                .split(|c: char| !(c == '-' || c.is_ascii_alphanumeric()))
                .filter(|word| word.starts_with("--") && word.len() > 2)
            {
                assert!(sync_help.contains(flag), "`plugins sync` takes no {flag}");
            }
        }
        // Doctor carries the whole sentence that lint prints, as its indented remedy line.
        let lint_message = lint_stderr
            .lines()
            .find_map(|line| line.strip_prefix("error[lock-provenance-downgrade]: "))
            .unwrap_or_else(|| panic!("no refusal in\n{lint_stderr}"));
        let lines: Vec<&str> = doctor_text.lines().collect();
        let at = lines
            .iter()
            .position(|line| *line == doctor_refused_line(edit))
            .unwrap();
        assert_eq!(
            lines.get(at + 1).map(|line| line.strip_prefix("    ")),
            Some(Some(lint_message)),
            "doctor's remedy is not lint's message\n{doctor_text}"
        );
        assert!(lint_message.ends_with(remedy_tail), "{lint_message}");
        if !matches!(edit, FloorEdit::PathSource) {
            // No flag accepts these causes, so neither output names one.
            for text in [&lint_stderr, &doctor_text] {
                assert!(!text.contains("--allow-provenance-downgrade"), "{text}");
            }
        }
    }

    /// The refusal of an untagged OCI reference below the floor, which names no flag: the
    /// reference cannot parse, so the flag would not help.
    fn assert_untagged_refusal_names_no_flag(out: &std::process::Output) {
        let stderr = String::from_utf8_lossy(&out.stderr);
        assert_eq!(out.status.code(), Some(2), "{stderr}");
        assert!(
            stderr.starts_with("error[lock-provenance-downgrade]: "),
            "{stderr}"
        );
        assert!(
            stderr.contains("no longer a valid OCI reference with a tag or digest")
                && stderr.contains("correct or restore the lock entry's source"),
            "{stderr}"
        );
        assert!(!stderr.contains("--allow-provenance-downgrade"), "{stderr}");
    }

    /// `plugins sync` refuses an untagged OCI reference below the floor and advises correcting
    /// or restoring the lock entry.
    #[test]
    fn heavy_sync_untagged_reference_below_the_floor_names_no_flag() {
        let sandbox = Sandbox::new();
        let published = install_signed_rulepack(&sandbox, &signed_fixture::Key::primary());
        sandbox.write_lock(&rulepack_lock_untagged(&published));

        let out = sandbox
            .slopvac()
            .args(["--offline", "plugins", "sync"])
            .output()
            .unwrap();

        assert_untagged_refusal_names_no_flag(&out);
    }

    /// An online `plugins update` checks the lock against the floor before it fetches, so it
    /// refuses an untagged OCI reference below the floor with the same advice and no request.
    #[test]
    fn heavy_online_update_untagged_reference_below_the_floor_names_no_flag() {
        let sandbox = Sandbox::new();
        let published = install_signed_rulepack(&sandbox, &signed_fixture::Key::primary());
        sandbox.write_lock(&rulepack_lock_untagged(&published));

        let tally = NetworkTally::start();
        let mut cmd = sandbox.slopvac();
        tally.route(&mut cmd);
        let out = cmd.args(["plugins", "update"]).output().unwrap();

        assert_untagged_refusal_names_no_flag(&out);
        assert_eq!(tally.requests(), 0, "a refused update opened a connection");
    }

    /// `plugins trust` refuses an untagged OCI reference below the floor of a code plugin and
    /// advises correcting or restoring the lock entry.
    #[test]
    fn trust_untagged_reference_below_the_floor_names_no_flag() {
        let sandbox = Sandbox::new();
        install_signed_fmt(&sandbox, &signed_fixture::Key::primary());
        let lock_path = sandbox.project().join(".slopvac/plugins.lock");
        let lock = fs::read_to_string(&lock_path).unwrap();
        let untagged = lock.replace(
            &format!("oci://{SIGNED_REGISTRY}/acme/fmt:1.0.0"),
            &format!("oci://{SIGNED_REGISTRY}/acme/fmt"),
        );
        assert_ne!(lock, untagged);
        fs::write(&lock_path, untagged).unwrap();

        let out = sandbox
            .slopvac()
            .args(["--offline", "plugins", "trust", "fmt"])
            .output()
            .unwrap();

        assert_untagged_refusal_names_no_flag(&out);
    }

    /// TM-97: a provenance record that does not parse stops `lint` with `plugins-store-failed`
    /// and exit 2, before the plugin loads. The text names the record as an external file and
    /// quotes nothing from it, and the run leaves the record as it found it.
    #[test]
    fn heavy_tm97_lint_refuses_a_damaged_provenance_record_with_plugins_store_failed() {
        let sandbox = Sandbox::new();
        install_signed_rulepack(&sandbox, &signed_fixture::Key::primary());
        fs::write(provenance_file(&sandbox), b"{\"secret-text\": [").unwrap();
        let before = lock_store_and_floor(&sandbox);

        let (code, rules, stderr) = lint_doc(&sandbox);

        assert_eq!(code, Some(2), "{rules:?}\n{stderr}");
        assert!(
            stderr.starts_with("error[plugins-store-failed]: "),
            "{stderr}"
        );
        assert!(stderr.contains("provenance.json"), "{stderr}");
        assert!(!stderr.contains("secret-text"), "{stderr}");
        assert!(
            !rules.iter().any(|rule| rule.starts_with("rulepack:")),
            "{rules:?}"
        );
        assert_eq!(lock_store_and_floor(&sandbox), before);
    }

    /// A missing provenance record holds no floor: the signed entry that the sync installed
    /// loads, and the run creates no record.
    #[test]
    fn nightly_lint_loads_a_signed_entry_that_no_floor_covers_and_records_none() {
        let sandbox = Sandbox::new();
        install_signed_rulepack(&sandbox, &signed_fixture::Key::primary());
        fs::remove_file(provenance_file(&sandbox)).unwrap();

        let (code, rules, stderr) = lint_doc(&sandbox);

        assert!(
            rules.iter().any(|rule| rule == "rulepack:c.hit"),
            "{code:?} {rules:?}\n{stderr}"
        );
        assert!(!provenance_file(&sandbox).exists(), "lint wrote a record");
    }

    /// The floor check reads the record and writes nothing: with no state directory, a path
    /// plugin loads in `lint`, and the run leaves the state directory uncreated.
    #[test]
    fn lint_with_no_state_directory_loads_a_path_plugin_and_creates_none() {
        let sandbox = Sandbox::new();
        sandbox.write_lock(&rulepack_in_place(&sandbox));
        fs::write(
            sandbox.project().join("slopvac.toml"),
            "schema_version = 3\n\n[[plugins]]\nid = \"rulepack\"\nsource = \"plugins/rulepack\"\n",
        )
        .unwrap();
        fs::write(
            sandbox.project().join("doc.md"),
            "# Title\n\nA zorbleflux here.\n",
        )
        .unwrap();
        let state = sandbox.dir.path().join("home/state");
        assert!(!state.exists());

        let (code, rules, stderr) = lint_doc(&sandbox);

        assert!(
            rules.iter().any(|rule| rule == "rulepack:c.hit"),
            "{code:?} {rules:?}\n{stderr}"
        );
        assert!(!state.exists(), "lint created the state directory");
    }

    /// A first floor is recorded only once the entry's install can publish: a signed
    /// replacement of a working path plugin whose manifest does not match its lock entry fails
    /// the sync with exit 2, and leaves no tree, no floor and the lock as it was. Restoring the
    /// earlier lock restores service: a plain sync and `lint` load the path plugin again.
    #[test]
    fn heavy_a_signed_replacement_whose_manifest_differs_records_no_floor_and_the_earlier_lock_still_loads()
     {
        let sandbox = Sandbox::new();
        let in_place = rulepack_in_place(&sandbox);
        sandbox.write_lock(&in_place);
        fs::write(
            sandbox.project().join("slopvac.toml"),
            "schema_version = 3\n\n[[plugins]]\nid = \"rulepack\"\nsource = \"plugins/rulepack\"\n",
        )
        .unwrap();
        fs::write(
            sandbox.project().join("doc.md"),
            "# Title\n\nA zorbleflux here.\n",
        )
        .unwrap();
        let synced = sandbox
            .slopvac()
            .args(["--offline", "plugins", "sync"])
            .output()
            .unwrap();
        assert!(synced.status.success(), "{synced:?}");
        // The manifest declares another `slopvac_api` than the lock entry, so the install
        // refuses the tree that the signature covers.
        let key = signed_fixture::Key::primary();
        let published = signed_fixture::publish(
            &key,
            "acme",
            "rulepack",
            "1.0.0",
            SIGNED_NOT_BEFORE,
            &[
                (
                    "slopvac-plugin.toml",
                    RULEPACK_MANIFEST
                        .replace("slopvac_api = 1", "slopvac_api = 2")
                        .as_bytes(),
                ),
                ("categories/c.json", RULEPACK_CATEGORY.as_bytes()),
                ("prime/notes.md", RULEPACK_NOTE.as_bytes()),
            ],
        );
        published.cache_into(&sandbox.dir.path().join("home/data/slopvac"));
        pin_through_the_binary(&sandbox, &key);
        sandbox.write_lock(&rulepack_lock(&published, Some(&published.key_id)));
        let before = lock_store_and_floor(&sandbox);
        assert_eq!(
            before.1, None,
            "the sync of the path plugin recorded a floor"
        );

        let refused = sandbox
            .slopvac()
            .args(["--offline", "plugins", "sync"])
            .output()
            .unwrap();

        let stderr = String::from_utf8_lossy(&refused.stderr);
        assert_eq!(refused.status.code(), Some(2), "{stderr}");
        assert!(
            stderr.starts_with("error[plugin-manifest-mismatch]: "),
            "{stderr}"
        );
        // The staging area that the refused extraction used is not a published tree.
        let published = |((lock, mut store), record): LockStoreAndFloor| {
            store.retain(|path, _| !path.starts_with("trees/.staging"));
            ((lock, store), record)
        };
        assert_eq!(
            published(lock_store_and_floor(&sandbox)),
            published(before),
            "the refused sync changed the lock, published a tree or recorded a floor"
        );
        sandbox.write_lock(&in_place);
        let restored = sandbox
            .slopvac()
            .args(["--offline", "plugins", "sync"])
            .output()
            .unwrap();
        assert!(restored.status.success(), "{restored:?}");
        let (code, rules, stderr) = lint_doc(&sandbox);
        assert!(
            rules.iter().any(|rule| rule == "rulepack:c.hit"),
            "{code:?} {rules:?}\n{stderr}"
        );
    }

    const RULECODE_MANIFEST: &str = "schema_version = 3\nid = \"rulecode\"\nversion = \"1.0.0\"\n\
        slopvac_api = 1\nkind = \"code\"\n\n[provides]\ncategories = [\"categories/c.json\"]\n\n\
        [plugin]\ncommand = \"bin/rulecode\"\nnetwork = false\nhooks = []\n\
        features = { required = [], optional = [] }\n";

    /// A code plugin signed by a key pinned for its namespace and trusted with `plugins trust`
    /// loads in `lint`: the trust answer binds the key that signed it, as `plugins trust`
    /// recorded it, and the plugin's rule reports.
    #[test]
    fn a_pinned_signed_trusted_code_plugin_rule_reports_in_lint() {
        let sandbox = Sandbox::new();
        let key = signed_fixture::Key::primary();
        let published = signed_fixture::publish_as(
            signed_fixture::CODE_TYPE,
            &key,
            "acme",
            "rulecode",
            "1.0.0",
            SIGNED_NOT_BEFORE,
            &[
                ("slopvac-plugin.toml", RULECODE_MANIFEST.as_bytes()),
                ("bin/rulecode", b""),
                ("categories/c.json", RULEPACK_CATEGORY.as_bytes()),
            ],
        );
        published.cache_into(&plugin_store(&sandbox));
        sandbox.write_lock(&format!(
            "\n[[plugins]]\nid = \"rulecode\"\nkind = \"code\"\nversion = \"1.0.0\"\nslopvac_api = 1\n\
             source = \"oci://{SIGNED_REGISTRY}/acme/rulecode:1.0.0\"\ndigest = \"{}\"\n\n\
             [plugins.signature]\nkey_id = \"{}\"\nnot_before = \"{SIGNED_NOT_BEFORE}\"\n",
            published.digest, published.key_id
        ));
        pin_through_the_binary(&sandbox, &key);
        sandbox
            .slopvac()
            .args(["--offline", "plugins", "sync"])
            .assert()
            .success();
        sandbox
            .slopvac()
            .args(["--offline", "plugins", "trust", "rulecode"])
            .assert()
            .success();
        fs::write(
            sandbox.project().join("slopvac.toml"),
            format!(
                "schema_version = 3\n\n[[plugins]]\nid = \"rulecode\"\n\
                 source = \"oci://{SIGNED_REGISTRY}/acme/rulecode:1.0.0\"\n"
            ),
        )
        .unwrap();
        fs::write(
            sandbox.project().join("doc.md"),
            "# Title\n\nA zorbleflux here.\n",
        )
        .unwrap();

        let (code, rules, stderr) = lint_doc(&sandbox);

        assert!(
            rules.iter().any(|rule| rule == "rulecode:c.hit"),
            "{code:?} {rules:?}\n{stderr}"
        );
    }

    /// `fmt` signed by `key`, with `key` pinned through the binary and the tree installed by an
    /// offline sync: what a person holds before `plugins trust`.
    fn install_signed_fmt(
        sandbox: &Sandbox,
        key: &signed_fixture::Key,
    ) -> signed_fixture::Published {
        pin_through_the_binary(sandbox, key);
        let published = cache_signed_fmt(sandbox, key);
        sandbox
            .slopvac()
            .args(["--offline", "plugins", "sync"])
            .assert()
            .success();
        published
    }

    /// The pair holds a pin, or holds none.
    #[derive(Debug, Clone, Copy)]
    enum Pin {
        Present,
        Absent,
    }

    /// With the tree installed, a cached statement or signature file that is gone while the
    /// manifest still names it is what the load refuses, whether the pair has a pin or not:
    /// `trust` reports that refusal, with its code, and records nothing.
    #[rstest::rstest]
    #[case::pinned_signature(Pin::Present, slopvac_plugins::sign::MEDIA_MINISIG)]
    #[case::pinned_statement(Pin::Present, slopvac_plugins::sign::MEDIA_STATEMENT)]
    #[case::unpinned_signature(Pin::Absent, slopvac_plugins::sign::MEDIA_MINISIG)]
    #[case::unpinned_statement(Pin::Absent, slopvac_plugins::sign::MEDIA_STATEMENT)]
    fn trust_reports_the_loads_refusal_for_a_cached_signature_file_that_is_gone(
        #[case] pin: Pin,
        #[case] gone: &str,
    ) {
        use slopvac_plugins::oci::Manifest;
        let sandbox = Sandbox::new();
        let published = install_signed_fmt(&sandbox, &signed_fixture::Key::primary());
        if let Pin::Absent = pin {
            // The store held only the pin, so without the file the pair has no pin.
            fs::remove_file(trust_file(&sandbox)).unwrap();
        }
        let manifest: Manifest = serde_json::from_slice(&published.manifest).unwrap();
        let layer = manifest
            .layers
            .iter()
            .find(|l| l.media_type == gone)
            .unwrap();
        fs::remove_file(
            plugin_store(&sandbox)
                .join("blobs")
                .join(layer.digest.hex()),
        )
        .unwrap();

        let out = sandbox
            .slopvac()
            .args(["--offline", "plugins", "trust", "fmt"])
            .assert()
            .code(2);

        let stderr = String::from_utf8(out.get_output().stderr.clone()).unwrap();
        match pin {
            Pin::Present => assert_eq!(
                stderr,
                "error[signature-invalid]: signature-invalid: details are withheld because they can name \
                 paths outside the project\n"
            ),
            // The pair holds no user pin, and the lock's key id is well formed: the text names
            // the pin step.
            Pin::Absent => {
                let key_id = signed_fixture::Key::primary().public().key_id();
                let head = format!(
                    "error[signature-invalid]: plugin `fmt`: signature check failed: key {key_id} \
                     is not pinned for namespace `acme`; pin it with `slopvac plugins pin acme \
                     <fingerprint> --key <file> --registry registry.example`\n"
                );
                assert_eq!(stderr, head);
            }
        }
        assert_eq!(trust_records(&sandbox), 0);
    }

    /// After a rotation the pair pins only the new key, and the installed tree is the one the old
    /// key signed. `trust` reports the load's refusal with its code and its next step, to update.
    #[test]
    fn trust_after_a_rotation_reports_the_loads_refusal_with_the_update_hint() {
        let sandbox = Sandbox::new();
        let (old, new) = (
            signed_fixture::Key::primary(),
            signed_fixture::Key::secondary(),
        );
        install_signed_fmt(&sandbox, &old);
        rotate_acme(&sandbox, &old, &new);

        let out = sandbox
            .slopvac()
            .args(["--offline", "plugins", "trust", "fmt"])
            .assert()
            .code(2);

        assert_eq!(
            String::from_utf8(out.get_output().stderr.clone()).unwrap(),
            format!(
                "error[signature-invalid]: plugin `fmt`: signature check failed: key {} is not \
                 pinned for namespace `acme`, which pins another key; run `slopvac plugins update` \
                 for a release that key signs\n",
                old.public().key_id()
            )
        );
        assert_eq!(trust_records(&sandbox), 0);
    }

    /// A data plugin's approval follows the same signature gate as a load: after a rotation the
    /// pair pins only the new key, so the installed tree that the old key signed gets no trust
    /// record, and the trust store keeps every byte.
    #[test]
    fn trust_of_a_data_plugin_after_a_rotation_refuses_the_entry_the_old_key_signed() {
        let sandbox = Sandbox::new();
        let (old, new) = (
            signed_fixture::Key::primary(),
            signed_fixture::Key::secondary(),
        );
        cache_signed_style(&sandbox, &old);
        pin_through_the_binary(&sandbox, &old);
        sandbox
            .slopvac()
            .args(["--offline", "plugins", "sync"])
            .assert()
            .success();
        rotate_acme(&sandbox, &old, &new);
        let before = fs::read(trust_file(&sandbox)).unwrap();

        let out = sandbox
            .slopvac()
            .args(["--offline", "plugins", "trust", "style"])
            .assert()
            .code(2);

        assert_eq!(stderr_code(&out), "signature-invalid");
        assert_eq!(fs::read(trust_file(&sandbox)).unwrap(), before);
    }

    /// The pair pins `pinned`, and the lock names it, but the cached statement claims the key id
    /// `claimed` in the namespace `namespace`, and no key the policy holds for that namespace has
    /// that id. The tree is installed and every blob matches its name. Sync would refuse the
    /// entry, so the cache is filled the way a planted one is.
    fn cache_fmt_claiming(
        sandbox: &Sandbox,
        pinned: &signed_fixture::Key,
        claimed: &str,
        namespace: &str,
    ) {
        pin_through_the_binary(sandbox, pinned);
        cache_fmt_planted(
            sandbox,
            pinned,
            claimed,
            namespace,
            "acme",
            &pinned.public().key_id(),
        );
    }

    /// The cache holds `fmt` the way [`cache_fmt_claiming`] leaves it, signed by `signer`, with a
    /// statement that claims `claimed` in `namespace`, and a lock entry in `lock_namespace` that
    /// names the key id `lock_key_id`. The caller pins what the case needs.
    fn cache_fmt_planted(
        sandbox: &Sandbox,
        signer: &signed_fixture::Key,
        claimed: &str,
        namespace: &str,
        lock_namespace: &str,
        lock_key_id: &str,
    ) {
        let files: [(&str, &[u8]); 2] = [
            ("bin/fmt", b""),
            ("slopvac-plugin.toml", PLUGIN_MANIFEST.as_bytes()),
        ];
        let p = signed_fixture::publish_claiming_as(
            signed_fixture::CODE_TYPE,
            signer,
            claimed,
            namespace,
            "fmt",
            "1.0.0",
            SIGNED_NOT_BEFORE,
            &files,
        );
        let store = plugin_store(sandbox);
        p.cache_into(&store);
        let done = extract_plugin(&signed_fixture::targz(&files), &store.join("trees"));
        fs::create_dir_all(store.join("refs")).unwrap();
        fs::write(
            store.join("refs").join(p.digest.split_once(':').unwrap().1),
            done.hash.hex(),
        )
        .unwrap();
        sandbox.write_lock(&format!(
            "\n[[plugins]]\nid = \"fmt\"\nkind = \"code\"\nversion = \"1.0.0\"\nslopvac_api = 1\n\
             source = \"oci://{SIGNED_REGISTRY}/{lock_namespace}/fmt:1.0.0\"\ndigest = \"{}\"\n\n\
             [plugins.signature]\nkey_id = \"{lock_key_id}\"\nnot_before = \"{SIGNED_NOT_BEFORE}\"\n",
            p.digest,
        ));
    }

    /// A key id that the cached statement claims, and that is not 16 uppercase hex digits, is not
    /// shown: `trust` reports the refusal with the withheld sentence, and stderr holds no control
    /// byte.
    #[rstest::rstest]
    #[case::terminal_control("\u{1b}[31m0123456789AB")]
    #[case::malformed_printable("not-a-key-id")]
    #[case::sixteen_bytes_with_a_control("\u{1b}123456789ABCDEF")]
    #[case::sixteen_bytes_with_a_non_hex_digit("0123456789ABCDEG")]
    #[case::sixteen_bytes_of_lowercase_hex("0123456789abcdef")]
    fn trust_withholds_a_claimed_key_id_that_is_not_a_key_id(#[case] claimed: &str) {
        let sandbox = Sandbox::new();
        cache_fmt_claiming(&sandbox, &signed_fixture::Key::secondary(), claimed, "acme");

        let out = sandbox
            .slopvac()
            .args(["--offline", "plugins", "trust", "fmt"])
            .assert()
            .code(2);

        let stderr = out.get_output().stderr.clone();
        assert_eq!(
            String::from_utf8(stderr.clone()).unwrap(),
            "error[signature-invalid]: signature-invalid: details are withheld because they can name \
             paths outside the project\n"
        );
        assert!(
            stderr
                .iter()
                .all(|&b| (b >= 0x20 || b == b'\n') && b != 0x7f),
            "stderr holds a control byte: {stderr:?}"
        );
        assert_eq!(trust_records(&sandbox), 0);
    }

    /// A cached statement that claims another namespace than the lock entry's, with a well-formed
    /// key id, never gets that namespace into the message. A key id that the entry's own pair pins
    /// is not a key replacement, so the refusal is withheld. For any other key id the lookup also
    /// misses under the claimed namespace, and pinning a key cannot fix a namespace mismatch, so
    /// the refusal is the identity mismatch, withheld the same way, also when another namespace
    /// pins that key.
    #[rstest::rstest]
    #[case::the_key_the_pair_pins(
        signed_fixture::Key::secondary().public().key_id(),
        None,
        "error[signature-invalid]: signature-invalid: details are withheld because they can name \
         paths outside the project\n".to_owned()
    )]
    #[case::another_key(
        signed_fixture::Key::primary().public().key_id(),
        None,
        "error[signature-invalid]: signature-invalid: details are withheld because they can name \
         paths outside the project\n".to_owned()
    )]
    #[case::another_key_pinned_for_a_third_namespace(
        signed_fixture::Key::primary().public().key_id(),
        Some("third"),
        "error[signature-invalid]: signature-invalid: details are withheld because they can name \
         paths outside the project\n".to_owned()
    )]
    fn trust_never_names_a_namespace_that_only_the_statement_claims(
        #[case] claimed: String,
        #[case] pinned_for: Option<&str>,
        #[case] expected: String,
    ) {
        let sandbox = Sandbox::new();
        cache_fmt_claiming(
            &sandbox,
            &signed_fixture::Key::secondary(),
            &claimed,
            "elsewhere",
        );
        if let Some(namespace) = pinned_for {
            pin_for_namespace(&sandbox, &signed_fixture::Key::primary(), namespace);
        }

        let out = sandbox
            .slopvac()
            .args(["--offline", "plugins", "trust", "fmt"])
            .assert()
            .code(2);

        let stderr = String::from_utf8(out.get_output().stderr.clone()).unwrap();
        assert_eq!(stderr, expected);
        assert!(!stderr.contains("elsewhere"), "{stderr}");
        assert_eq!(trust_records(&sandbox), 0);
    }

    /// The first-party namespace takes no user pin: its pair holds only the compiled key. A cached
    /// statement that names another namespace and claims another well-formed key id is therefore not
    /// a key replacement, and `trust` withholds the refusal. The text neither names the statement's
    /// namespace nor says that `slopvac` pins another key. The same holds when the statement names
    /// `slopvac` itself.
    #[rstest::rstest]
    #[case::another_namespace("elsewhere")]
    #[case::the_same_namespace("slopvac")]
    fn trust_does_not_say_the_first_party_namespace_pins_another_key(#[case] statement_ns: &str) {
        let sandbox = Sandbox::new();
        let compiled = slopvac_plugins::sign::KeyPolicy::compiled()
            .unwrap()
            .first_party[0]
            .key_id();
        let signer = signed_fixture::Key::secondary();
        cache_fmt_planted(
            &sandbox,
            &signer,
            &signer.public().key_id(),
            statement_ns,
            "slopvac",
            &compiled,
        );

        let out = sandbox
            .slopvac()
            .args(["--offline", "plugins", "trust", "fmt"])
            .assert()
            .code(2);

        let stderr = String::from_utf8(out.get_output().stderr.clone()).unwrap();
        assert_eq!(
            stderr,
            "error[signature-invalid]: signature-invalid: details are withheld because they can name \
             paths outside the project\n"
        );
        assert!(!stderr.contains("elsewhere"), "{stderr}");
        assert!(!stderr.contains("pins another key"), "{stderr}");
        assert!(!stderr.contains("plugins update"), "{stderr}");
        assert_eq!(trust_records(&sandbox), 0);
    }

    /// A lock entry in the first-party namespace that names a well-formed key id other than the
    /// compiled key is refused before any cached file is read. The pair has no user pin, so `trust`
    /// withholds the refusal and does not say that `slopvac` pins another key.
    #[test]
    fn trust_withholds_a_first_party_lock_entry_that_names_another_key() {
        let sandbox = Sandbox::new();
        let signer = signed_fixture::Key::secondary();
        let named = signer.public().key_id();
        cache_fmt_planted(&sandbox, &signer, &named, "slopvac", "slopvac", &named);

        let out = sandbox
            .slopvac()
            .args(["--offline", "plugins", "trust", "fmt"])
            .assert()
            .code(2);

        let stderr = String::from_utf8(out.get_output().stderr.clone()).unwrap();
        assert_eq!(
            stderr,
            "error[signature-invalid]: signature-invalid: details are withheld because they can name \
             paths outside the project\n"
        );
        assert!(!stderr.contains("pins another key"), "{stderr}");
        assert!(!stderr.contains("plugins update"), "{stderr}");
        assert_eq!(trust_records(&sandbox), 0);
    }

    /// K22: `pin` and `rotate` run online with stdin closed and every request routed to a tally
    /// that answers nothing. Each finishes within the deadline with its own result, prompts for
    /// nothing, and opens no connection.
    #[test]
    fn k22_pin_and_rotate_finish_with_stdin_closed_and_open_no_connection() {
        let sandbox = Sandbox::new();
        let key = signed_fixture::Key::primary();
        let file = sandbox.dir.path().join("acme.pub");
        fs::write(
            &file,
            format!(
                "untrusted comment: test key\n{}\n",
                key.public().to_base64()
            ),
        )
        .unwrap();
        // A rotation from the pinned key to another that passes every check of its files, so
        // rotate gets as far as the revocation list, which this machine never fetched.
        let new = signed_fixture::Key::secondary();
        let (old_pk, new_pk) = (key.public(), new.public());
        let statement = format!(
            "{{\"namespace\":\"acme\",\"newKey\":\"{}\",\"newKeyId\":\"{}\",\"notBefore\":\"2026-11-10T00:00:00Z\",\"oldKeyId\":\"{}\",\"schema_version\":1,\"type\":\"rotation\"}}",
            new_pk.to_base64(),
            new_pk.key_id(),
            old_pk.key_id()
        );
        let dir = sandbox.dir.path();
        fs::write(dir.join("rotation.json"), &statement).unwrap();
        fs::write(dir.join("old.minisig"), key.sign(statement.as_bytes())).unwrap();
        fs::write(dir.join("new.minisig"), new.sign(statement.as_bytes())).unwrap();
        let tally = NetworkTally::start();
        let run = |args: Vec<std::ffi::OsString>| {
            let mut cmd = sandbox.slopvac();
            tally.route(&mut cmd);
            cmd.args(["plugins"])
                .args(args)
                .write_stdin(Vec::<u8>::new())
                .timeout(std::time::Duration::from_secs(20))
                .assert()
        };
        let fp = key.public().fingerprint();
        run(vec![
            "pin".into(),
            "acme".into(),
            fp.clone().into(),
            "--key".into(),
            file.into(),
        ])
        .success()
        .stdout(format!("pinned key {fp} for namespace `acme` on ghcr.io\n"));
        assert_eq!(tally.requests(), 0, "pin opened a connection");
        let rotated = run(vec![
            "rotate".into(),
            "acme".into(),
            new_pk.fingerprint().into(),
            "--statement".into(),
            dir.join("rotation.json").into(),
            "--old-signature".into(),
            dir.join("old.minisig").into(),
            "--new-signature".into(),
            dir.join("new.minisig").into(),
        ])
        .code(2);
        assert_eq!(stderr_code(&rotated), "rotation-revocations-missing");
        assert_eq!(
            String::from_utf8(rotated.get_output().stderr.clone()).unwrap(),
            "error[rotation-revocations-missing]: rotation refused: no revocation list has been fetched, so a revoked key cannot be ruled out; run `slopvac plugins sync` online\n"
        );
        assert_eq!(tally.requests(), 0, "pin or rotate opened a connection");
    }

    /// A code plugin `democode` in `plug/democode` whose `bin/run` has mode 0755, and a config
    /// that lists no plugin. Returns the plugin directory and the config path.
    #[cfg(unix)]
    fn executable_path_plugin(sandbox: &Sandbox) -> (std::path::PathBuf, std::path::PathBuf) {
        use std::os::unix::fs::PermissionsExt;
        let plugin = sandbox.project().join("plug/democode");
        fs::create_dir_all(plugin.join("bin")).unwrap();
        fs::write(
            plugin.join("slopvac-plugin.toml"),
            "schema_version = 3\nid = \"democode\"\nversion = \"0.1.0\"\nkind = \"code\"\n\
             slopvac_api = 1\ndescription = \"Demo\"\n\n[plugin]\ncommand = \"bin/run\"\nnetwork = false\n\
             hooks = []\nfeatures = { required = [], optional = [] }\n",
        )
        .unwrap();
        fs::write(plugin.join("bin/run"), "#!/bin/sh\nexit 0\n").unwrap();
        fs::set_permissions(plugin.join("bin/run"), fs::Permissions::from_mode(0o755)).unwrap();
        let config = sandbox.project().join("slopvac.toml");
        fs::write(&config, "schema_version = 3\n").unwrap();
        (plugin, config)
    }

    /// `manifest` padded with a trailing comment to exactly `total` bytes.
    fn padded_manifest(manifest: &str, total: usize) -> String {
        let fill = total - manifest.len() - 2;
        format!("{manifest}#{}\n", "x".repeat(fill))
    }

    /// The stderr that a manifest over the size limit gives `add` and `update`.
    const TOO_LARGE: &str = "error[plugin-manifest-mismatch]: plugin `democode`: the installed manifest is over the 262144 byte limit, so it cannot match the lock\n";

    /// `plugins add` takes a manifest of exactly 262144 bytes, refuses one of 262145 with the
    /// size-limit text, and leaves the lock byte for byte as it was.
    #[cfg(unix)]
    #[rstest::rstest]
    #[case::at_the_limit(262_144, true)]
    #[case::over_the_limit(262_145, false)]
    fn add_applies_the_manifest_size_limit(#[case] total: usize, #[case] accepted: bool) {
        let sandbox = Sandbox::new();
        let (plugin, _) = executable_path_plugin(&sandbox);
        let manifest_path = plugin.join("slopvac-plugin.toml");
        let manifest = fs::read_to_string(&manifest_path).unwrap();
        fs::write(&manifest_path, padded_manifest(&manifest, total)).unwrap();
        lock_code_plugin(&sandbox);
        let lock_path = sandbox.project().join(".slopvac/plugins.lock");
        let lock = fs::read(&lock_path).unwrap();

        let assert = sandbox
            .snap()
            .env("SLOPVAC_OFFLINE", "1")
            .args(["plugins", "add", "democode", "--source", "plug/democode"])
            .assert();
        if accepted {
            assert.code(0);
            assert_ne!(fs::read(&lock_path).unwrap(), lock);
        } else {
            assert.code(2).stdout_eq("").stderr_eq(TOO_LARGE);
            assert_eq!(fs::read(&lock_path).unwrap(), lock);
        }
    }

    /// A path plugin that an earlier version locked with a manifest of 262145 bytes: `plugins
    /// sync` now refuses it with the size-limit text and leaves the lock byte for byte as it was.
    #[test]
    fn sync_refuses_a_path_plugin_locked_with_a_manifest_over_the_limit() {
        let sandbox = Sandbox::new();
        let plugin = sandbox.project().join("plugins/style");
        fs::create_dir_all(&plugin).unwrap();
        let manifest = padded_manifest(&data_manifest("style", "1.0.0"), 262_145);
        fs::write(plugin.join("slopvac-plugin.toml"), manifest).unwrap();
        fs::write(plugin.join("rules.yml"), "a: b\n").unwrap();
        let digest = slopvac_plugins::extract::tree_hash_as(
            &plugin,
            slopvac_plugins::extract::ExecSource::Modes,
        )
        .unwrap();
        sandbox.write_lock(&format!(
            "\n[[plugins]]\nid = \"style\"\nkind = \"data\"\nversion = \"1.0.0\"\nslopvac_api = 1\n\
             source = \"plugins/style\"\ndigest = \"{digest}\"\n"
        ));
        let lock_path = sandbox.project().join(".slopvac/plugins.lock");
        let lock = fs::read(&lock_path).unwrap();
        sandbox
            .snap()
            .args(["--offline", "plugins", "sync"])
            .assert()
            .code(2)
            .stdout_eq("")
            .stderr_eq("error[plugin-manifest-mismatch]: plugin `style`: the installed manifest is over the 262144 byte limit, so it cannot match the lock\n");
        assert_eq!(fs::read(&lock_path).unwrap(), lock);
    }

    /// J08 S11 (JV-0007): a path code plugin whose command has mode 0755 and that has no
    /// `.slopvac-exec` list is added (plugins.md, section 2: a directory plugin keeps the modes
    /// of its source).
    #[cfg(unix)]
    #[test]
    fn a_path_code_plugin_with_an_executable_command_is_added() {
        let sandbox = Sandbox::new();
        let (_, config) = executable_path_plugin(&sandbox);

        sandbox
            .slopvac()
            .env("SLOPVAC_OFFLINE", "1")
            .args(["plugins", "add", "democode", "--source", "plug/democode"])
            .assert()
            .code(0)
            .stdout(predicate::str::contains("plugins trust democode"));
        assert!(
            fs::read_to_string(&config)
                .unwrap()
                .contains("id = \"democode\"")
        );
        assert!(sandbox.project().join(".slopvac/plugins.lock").exists());
    }

    /// A directory plugin whose `.slopvac-exec` exists but omits the executable command is still
    /// refused, and no config entry is written: the list decides when the tree has one.
    #[cfg(unix)]
    #[test]
    fn a_path_code_plugin_whose_list_omits_the_executable_command_is_refused() {
        let sandbox = Sandbox::new();
        let (plugin, config) = executable_path_plugin(&sandbox);
        fs::write(plugin.join(".slopvac-exec"), "").unwrap();

        sandbox
            .slopvac()
            .env("SLOPVAC_OFFLINE", "1")
            .args(["plugins", "add", "democode", "--source", "plug/democode"])
            .assert()
            .code(2);
        assert!(
            !fs::read_to_string(&config)
                .unwrap()
                .contains("id = \"democode\"")
        );
    }

    /// A directory named `.slopvac-exec` is a directory of the plugin, not a list: the plugin
    /// is added, and the copy that a run makes can hold the directory.
    #[cfg(unix)]
    #[test]
    fn a_path_code_plugin_with_a_directory_named_like_the_list_is_added() {
        let sandbox = Sandbox::new();
        let (plugin, config) = executable_path_plugin(&sandbox);
        fs::create_dir(plugin.join(".slopvac-exec")).unwrap();
        fs::write(plugin.join(".slopvac-exec/note"), "x\n").unwrap();

        sandbox
            .slopvac()
            .env("SLOPVAC_OFFLINE", "1")
            .args(["plugins", "add", "democode", "--source", "plug/democode"])
            .assert()
            .code(0);
        assert!(
            fs::read_to_string(&config)
                .unwrap()
                .contains("id = \"democode\"")
        );
    }
}
