//! A trusted fixer plugin run through the installed `slopvac` binary, for the hook wiring S4
//! contract tests (`hooks_s4_*.rs`).
//!
//! [`World`] builds a project with one or more code plugins from `fixtures/hooks/s4/fixer_plugin.py`.
//! Each plugin is installed as a path source, locked by its tree hash, and trusted with
//! `slopvac plugins`. The project has per-user directories of its own. The plugin logs every
//! start and every `fixer/fix` request, and answers from a script the test writes, so a test
//! asserts on what the host sent and on the bytes the run left on disk. Nothing in the binary is
//! replaced.
#![allow(
    dead_code,
    unreachable_pub,
    reason = "shared by more than one test binary, and each uses only part of it"
)]
#![allow(
    clippy::expect_used,
    clippy::unwrap_used,
    clippy::panic,
    reason = "test code: a panic is a failed test"
)]

use serde_json::{Value, json};
use slopvac_fs::fork_fence::FencedCommand as _;
use snapbox::cmd::{Command, cargo_bin};
use std::fmt::Write as _;
use std::fs;
use std::path::{Path, PathBuf};
use std::process::Output;

const PLUGIN: &str = include_str!("../../fixtures/hooks/s4/fixer_plugin.py");

/// The prose rule with no built-in fix that flags "effortless".
pub(crate) const MARKETING: &str = "core:prose-discipline.marketing-lexicon";
/// A second rule that flags "effortless", on the same span as [`MARKETING`].
pub(crate) const INFLATION: &str = "core:prose-inflation.slop-lexicon";
/// The rule that flags "We", with no built-in fix.
pub(crate) const FIRST_PERSON: &str = "core:prose-craft.first-person-plural";
/// The rule that has a built-in fix for "leverage" once the config turns it on.
pub(crate) const SUBSTITUTION: &str = "core:ste-words.approved-word-substitution";
/// The config line that turns [`SUBSTITUTION`] on. STE ships off.
pub(crate) const STE_ON: &str = "[rules]\n\"ste-words.approved-word-substitution\" = \"warning\"\n";

/// One code plugin of a [`World`]: its id and its hooks as `(kind, id)` pairs.
pub(crate) struct Plugin {
    pub(crate) id: &'static str,
    pub(crate) hooks: Vec<(&'static str, &'static str)>,
}

impl Plugin {
    /// A plugin `id` whose hooks are fixers with the ids `fixers`.
    pub(crate) fn fixers(id: &'static str, fixers: &[&'static str]) -> Self {
        Self {
            id,
            hooks: fixers.iter().map(|f| ("fixer", *f)).collect(),
        }
    }

    fn manifest(&self, log_dir: &Path) -> String {
        let decls: Vec<String> = self
            .hooks
            .iter()
            .map(|(kind, id)| {
                if *kind == "extractor" {
                    format!("{{ kind = \"{kind}\", id = \"{id}\", suffixes = [\".adoc\"] }}")
                } else if *kind == "tagger" {
                    format!("{{ kind = \"{kind}\", id = \"{id}\", tags = [\"acme-sentinel\"] }}")
                } else {
                    format!("{{ kind = \"{kind}\", id = \"{id}\" }}")
                }
            })
            .collect();
        format!(
            "schema_version = 3\nid = \"{}\"\nversion = \"1.0.0\"\nslopvac_api = 1\n\
             kind = \"code\"\n[provides]\n[plugin]\ncommand = \"bin/plugin\"\n\
             args = ['{}', '{}']\nnetwork = false\nhooks = [{}]\n\
             features = {{ required = [], optional = [] }}\n",
            self.id,
            log_dir.display(),
            self.hooks
                .iter()
                .map(|(k, i)| format!("{k}:{i}"))
                .collect::<Vec<_>>()
                .join(","),
            decls.join(", ")
        )
    }
}

/// A Python 3 that runs with an empty environment, as a plugin child does.
pub(crate) fn python() -> PathBuf {
    let path = std::env::var_os("PATH").unwrap_or_default();
    std::env::split_paths(&path)
        .map(|dir| dir.join("python3"))
        .find(|cand| {
            std::process::Command::new(cand)
                .env_clear()
                .args(["-c", "import json"])
                .status_fenced()
                .is_ok_and(|s| s.success())
        })
        .expect("a python3 on PATH that runs with an empty environment")
}

/// A project with code plugins locked by their tree hashes, a config, and per-user
/// directories of its own.
pub(crate) struct World {
    dir: tempfile::TempDir,
    plugins: Vec<&'static str>,
    /// The config without the tail, which `trust` runs under.
    base_config: String,
}

/// One finished `slopvac` run: the process output and its standard output as JSON, if it was.
pub(crate) struct Run {
    pub(crate) out: Output,
    pub(crate) json: Option<Value>,
}

impl Run {
    /// The exit code.
    pub(crate) fn code(&self) -> Option<i32> {
        self.out.status.code()
    }

    /// The JSON report, which the run must have written to standard output.
    pub(crate) fn report(&self) -> &Value {
        self.json.as_ref().unwrap_or_else(|| {
            panic!(
                "a JSON report on stdout\nstdout: {}\nstderr: {}",
                String::from_utf8_lossy(&self.out.stdout),
                self.stderr()
            )
        })
    }

    pub(crate) fn stderr(&self) -> String {
        String::from_utf8_lossy(&self.out.stderr).into_owned()
    }

    pub(crate) fn stdout(&self) -> String {
        String::from_utf8_lossy(&self.out.stdout).into_owned()
    }

    /// The `notices` of the report with the code `code`.
    pub(crate) fn notices(&self, code: &str) -> Vec<Value> {
        self.report()["notices"]
            .as_array()
            .map_or_default(|all| all.iter().filter(|n| n["code"] == code).cloned().collect())
    }

    /// The report carries exactly one notice with `code`, at `path` (`None`: a notice about no
    /// file), and it is a warning. The fields are read from the JSON report, never from text.
    pub(crate) fn expect_notice(&self, code: &str, path: Option<&str>) {
        let found = self.notices(code);
        assert_eq!(found.len(), 1, "notices with {code}: {found:?}");
        assert_eq!(found[0]["level"], "warning", "{:?}", found[0]);
        assert_eq!(found[0]["path"].as_str(), path, "{:?}", found[0]);
    }

    /// The run was refused as a usage error under `code`: exit 2, nothing on standard output,
    /// and the first line of standard error is the typed `error[<code>]: ` line.
    pub(crate) fn expect_refused(&self, code: &str) {
        assert_eq!(self.code(), Some(2), "{}", self.stderr());
        assert!(self.out.stdout.is_empty(), "{}", self.stdout());
        let stderr = self.stderr();
        let first = stderr.lines().next().unwrap_or_default();
        assert!(first.starts_with(&format!("error[{code}]: ")), "{stderr}");
    }

    /// The `(rule_id, matched_text)` of each finding of the one document, in report order.
    pub(crate) fn findings(&self) -> Vec<(String, String)> {
        let docs = self.report()["documents"].as_array().expect("documents");
        assert_eq!(docs.len(), 1, "{}", self.report());
        docs[0]["findings"]
            .as_array()
            .expect("findings")
            .iter()
            .map(|f| {
                (
                    f["rule_id"].as_str().expect("rule_id").to_owned(),
                    f["matched_text"].as_str().unwrap_or_default().to_owned(),
                )
            })
            .collect()
    }

    /// Whether the one document has a finding of `rule`.
    pub(crate) fn has_rule(&self, rule: &str) -> bool {
        self.findings().iter().any(|(r, _)| r == rule)
    }
}

impl World {
    /// A project with `plugins` installed and locked, and the config `schema_version = 3`, one
    /// `[[plugins]]` entry per plugin, then `config_tail`. No plugin is trusted yet.
    pub(crate) fn new(plugins: &[Plugin], config_tail: &str) -> Self {
        use std::os::unix::fs::PermissionsExt;
        let mut world = Self {
            dir: tempfile::tempdir().expect("tempdir"),
            plugins: plugins.iter().map(|p| p.id).collect(),
            base_config: String::new(),
        };
        let project = world.project();
        fs::create_dir_all(project.join(".slopvac")).unwrap();
        let mut lock = String::from("schema_version = 3\n");
        let mut config = String::from("schema_version = 3\n\n");
        for plugin in plugins {
            let root = project.join("plugins").join(plugin.id);
            fs::create_dir_all(root.join("bin")).unwrap();
            fs::create_dir_all(world.logs(plugin.id)).unwrap();
            fs::write(
                root.join("slopvac-plugin.toml"),
                plugin.manifest(&world.logs(plugin.id)),
            )
            .unwrap();
            let script = root.join("bin/plugin");
            fs::write(&script, format!("#!{}\n{PLUGIN}", python().display())).unwrap();
            fs::set_permissions(&script, fs::Permissions::from_mode(0o755)).unwrap();
            fs::write(root.join(".slopvac-exec"), "bin/plugin\n").unwrap();
            let digest = slopvac_plugins::extract::tree_hash_as(
                &root,
                slopvac_plugins::extract::ExecSource::Modes,
            )
            .unwrap();
            write!(
                lock,
                "\n[[plugins]]\nid = \"{id}\"\nkind = \"code\"\nversion = \"1.0.0\"\n\
                 slopvac_api = 1\nsource = \"plugins/{id}\"\ndigest = \"{digest}\"\n",
                id = plugin.id
            )
            .unwrap();
            write!(
                config,
                "[[plugins]]\nid = \"{id}\"\nsource = \"plugins/{id}\"\n\n",
                id = plugin.id
            )
            .unwrap();
        }
        world.base_config.clone_from(&config);
        config.push_str(config_tail);
        fs::write(project.join(".slopvac/plugins.lock"), lock).unwrap();
        fs::write(project.join("slopvac.toml"), config).unwrap();
        world
    }

    /// The project directory, where every command runs.
    pub(crate) fn project(&self) -> PathBuf {
        self.dir.path().join("project")
    }

    /// The directory plugin `id` logs to.
    pub(crate) fn logs(&self, id: &str) -> PathBuf {
        self.dir.path().join("logs").join(id)
    }

    /// The installed binary, run in the project with per-user directories of the world's own.
    pub(crate) fn slopvac(&self) -> Command {
        let home = self.dir.path().join("home");
        let mut cmd = Command::new(cargo_bin!("slopvac"))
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

    /// Sync the plugins in place and record the user's trust in each of them.
    ///
    /// The plugin commands run under the config without the tail, so that a build that does not
    /// read `[hooks]` yet still trusts the plugins, and a test fails where it asserts.
    pub(crate) fn trust(&self) {
        let full = fs::read_to_string(self.project().join("slopvac.toml")).unwrap();
        self.write_config(&self.base_config);
        self.slopvac()
            .args(["--offline", "plugins", "sync"])
            .assert()
            .success();
        for id in &self.plugins {
            self.slopvac()
                .args(["--offline", "plugins", "trust", id])
                .assert()
                .success();
        }
        self.write_config(&full);
    }

    /// A nested project at `dir` that does not extend the root config: a copy of the root
    /// config, the plugins and the lock, with the plugins trusted there.
    pub(crate) fn nested(&self, dir: &str) {
        let project = self.project();
        let nested = project.join(dir);
        for sub in ["plugins", ".slopvac"] {
            copy_tree(&project.join(sub), &nested.join(sub));
        }
        fs::copy(project.join("slopvac.toml"), nested.join("slopvac.toml")).unwrap();
        for id in &self.plugins {
            self.slopvac()
                .current_dir(&nested)
                .args(["--offline", "plugins", "trust", id])
                .assert()
                .success();
        }
    }

    /// Install a second version of the plugin `id` at `plugins/<dir>`, whose manifest offers the
    /// hook `hook.1` in place of `hook.0`, record the user's trust in it, and return the lock
    /// that pins it in place of the first. The lock and the config on disk stay as they were.
    pub(crate) fn second_version(&self, id: &str, dir: &str, hook: (&str, &str)) -> String {
        use std::os::unix::fs::PermissionsExt;
        let project = self.project();
        let (first, second) = (
            project.join("plugins").join(id),
            project.join("plugins").join(dir),
        );
        fs::create_dir_all(second.join("bin")).unwrap();
        let manifest = fs::read_to_string(first.join("slopvac-plugin.toml"))
            .unwrap()
            .replace(&format!(":{}'", hook.0), &format!(":{}'", hook.1))
            .replace(
                &format!("id = \"{}\" }}", hook.0),
                &format!("id = \"{}\" }}", hook.1),
            );
        fs::write(second.join("slopvac-plugin.toml"), manifest).unwrap();
        fs::copy(first.join("bin/plugin"), second.join("bin/plugin")).unwrap();
        fs::set_permissions(second.join("bin/plugin"), fs::Permissions::from_mode(0o755)).unwrap();
        fs::copy(first.join(".slopvac-exec"), second.join(".slopvac-exec")).unwrap();
        let digest = |root: &Path| {
            slopvac_plugins::extract::tree_hash_as(
                root,
                slopvac_plugins::extract::ExecSource::Modes,
            )
            .unwrap()
            .to_string()
        };
        let (lock_path, config_path) = (
            project.join(".slopvac/plugins.lock"),
            project.join("slopvac.toml"),
        );
        let (lock, config) = (
            fs::read_to_string(&lock_path).unwrap(),
            fs::read_to_string(&config_path).unwrap(),
        );
        let (from, to) = (
            format!("source = \"plugins/{id}\""),
            format!("source = \"plugins/{dir}\""),
        );
        let swapped = lock
            .replace(&from, &to)
            .replace(&digest(&first), &digest(&second));
        assert_ne!(swapped, lock, "the lock pins the second version");
        fs::write(&lock_path, &swapped).unwrap();
        fs::write(&config_path, config.replace(&from, &to)).unwrap();
        self.slopvac()
            .args(["--offline", "plugins", "trust", id])
            .assert()
            .success();
        fs::write(&lock_path, lock).unwrap();
        fs::write(&config_path, config).unwrap();
        swapped
    }

    /// List `document-path` as an optional feature in the manifest of plugin `id`, lock the
    /// changed tree, and make the plugin ask for it in its `initialize` reply. The plugin needs
    /// trust again.
    pub(crate) fn offer_document_path(&self, id: &str) {
        let root = self.project().join("plugins").join(id);
        let digest = || {
            slopvac_plugins::extract::tree_hash_as(
                &root,
                slopvac_plugins::extract::ExecSource::Modes,
            )
            .unwrap()
            .to_string()
        };
        let before = digest();
        let manifest = root.join("slopvac-plugin.toml");
        let text = fs::read_to_string(&manifest).unwrap();
        let offered = text.replace("optional = []", "optional = [\"document-path\"]");
        assert_ne!(offered, text, "the manifest lists its optional features");
        fs::write(&manifest, offered).unwrap();
        let lock_path = self.project().join(".slopvac/plugins.lock");
        let lock = fs::read_to_string(&lock_path).unwrap();
        fs::write(&lock_path, lock.replace(&before, &digest())).unwrap();
        fs::write(self.logs(id).join("features.json"), r#"["document-path"]"#).unwrap();
    }

    /// Run `slopvac <args>` in the project.
    pub(crate) fn run(&self, args: &[&str]) -> Run {
        let out = self.slopvac().args(args).output().expect("run");
        let json = serde_json::from_slice(&out.stdout).ok();
        Run { out, json }
    }

    /// `slopvac lint --fix --format json <extra...> <target>`.
    pub(crate) fn fix(&self, target: &str, extra: &[&str]) -> Run {
        let mut args = vec!["lint", "--fix", "--format", "json"];
        args.extend_from_slice(extra);
        args.push(target);
        self.run(&args)
    }

    /// Write a file of the project, creating its directories.
    pub(crate) fn write(&self, rel: &str, text: &str) {
        let path = self.project().join(rel);
        fs::create_dir_all(path.parent().unwrap()).unwrap();
        fs::write(path, text).unwrap();
    }

    /// The bytes of a file of the project.
    pub(crate) fn read(&self, rel: &str) -> Vec<u8> {
        fs::read(self.project().join(rel)).unwrap()
    }

    /// The text of a file of the project.
    pub(crate) fn text(&self, rel: &str) -> String {
        String::from_utf8(self.read(rel)).unwrap()
    }

    /// The modification time of a file of the project.
    pub(crate) fn mtime(&self, rel: &str) -> std::time::SystemTime {
        fs::metadata(self.project().join(rel))
            .unwrap()
            .modified()
            .unwrap()
    }

    /// Replace the project config.
    pub(crate) fn write_config(&self, text: &str) {
        fs::write(self.project().join("slopvac.toml"), text).unwrap();
    }

    /// How the hooks answer their next request: `{hook id: entry}` (see `fixer_plugin.py`).
    pub(crate) fn script(&self, plugin: &str, hooks: &Value) {
        fs::write(
            self.logs(plugin).join("script.json"),
            json!({ "hooks": hooks }).to_string(),
        )
        .unwrap();
    }

    /// Make the plugin send `n` unsolicited notifications when it receives `shutdown`, and
    /// answer its hooks with no edits.
    pub(crate) fn shutdown_noise(&self, plugin: &str, n: usize) {
        fs::write(
            self.logs(plugin).join("script.json"),
            json!({ "hooks": {}, "shutdown_noise": n }).to_string(),
        )
        .unwrap();
    }

    /// As [`World::shutdown_noise`], but only the first process of the plugin that shuts down
    /// sends the messages; a later process, such as the copy of a nested config, sends none.
    pub(crate) fn shutdown_noise_once(&self, plugin: &str, n: usize) {
        fs::write(
            self.logs(plugin).join("script.json"),
            json!({ "hooks": {}, "shutdown_noise": n, "shutdown_noise_once": true }).to_string(),
        )
        .unwrap();
    }

    /// Make the plugin send one frame with the body `body`, as is, when it receives `shutdown`,
    /// and answer its hooks with no edits.
    pub(crate) fn shutdown_raw(&self, plugin: &str, body: &str) {
        fs::write(
            self.logs(plugin).join("script.json"),
            json!({ "hooks": {}, "shutdown_raw": body }).to_string(),
        )
        .unwrap();
    }

    /// Make the plugin pass its output pipes at `shutdown` to the process that listens on the
    /// Unix socket `socket`, so the pipes outlast the plugin.
    pub(crate) fn shutdown_hand_off(&self, plugin: &str, socket: &Path) {
        fs::write(
            self.logs(plugin).join("script.json"),
            json!({ "hooks": {}, "shutdown_hand_off": socket }).to_string(),
        )
        .unwrap();
    }

    /// How many times the plugin process started.
    pub(crate) fn spawns(&self, plugin: &str) -> usize {
        fs::read_to_string(self.logs(plugin).join("spawns")).map_or(0, |s| s.lines().count())
    }

    /// The params of every `fixer/fix` request the plugin received, in order.
    pub(crate) fn fix_requests(&self, plugin: &str) -> Vec<Value> {
        lines(&self.logs(plugin).join("fix_requests"))
    }

    /// The params of every `extractor/extract` request the plugin received, in order.
    pub(crate) fn extract_requests(&self, plugin: &str) -> Vec<Value> {
        lines(&self.logs(plugin).join("extract_requests"))
    }

    /// The findings that the plugin was sent in all of its `fixer/fix` requests, as
    /// `(rule, matched text)` pairs, where the text is the slice of the sent document at the
    /// finding's span.
    pub(crate) fn sent_findings(&self, plugin: &str) -> Vec<(String, String)> {
        let mut all = Vec::new();
        for request in self.fix_requests(plugin) {
            for doc in request["documents"].as_array().expect("documents") {
                let text = doc["text"].as_str().expect("text").as_bytes();
                for f in doc["findings"].as_array().expect("findings") {
                    let s = usize::try_from(f["span"]["start"].as_u64().expect("start")).unwrap();
                    let e = usize::try_from(f["span"]["end"].as_u64().expect("end")).unwrap();
                    all.push((
                        f["rule"].as_str().expect("rule").to_owned(),
                        String::from_utf8_lossy(&text[s..e]).into_owned(),
                    ));
                }
            }
        }
        all
    }

    /// Run git in the project with a private identity and no user or system config.
    pub(crate) fn git(&self, args: &[&str]) {
        let status = std::process::Command::new("git")
            .current_dir(self.project())
            .env_clear()
            .env("PATH", std::env::var_os("PATH").unwrap_or_default())
            .env("HOME", self.dir.path().join("home"))
            .env("GIT_CONFIG_GLOBAL", "/dev/null")
            .env("GIT_CONFIG_NOSYSTEM", "1")
            .args(["-c", "user.name=T", "-c", "user.email=t@example.com"])
            .args([
                "-c",
                "commit.gpgsign=false",
                "-c",
                "init.defaultBranch=main",
            ])
            .args(args)
            .status_fenced()
            .expect("run git");
        assert!(status.success(), "git {args:?}");
    }

    /// Make the project a repository whose one commit holds everything written so far.
    pub(crate) fn commit_all(&self) {
        self.git(&["init", "-q"]);
        self.git(&["add", "-A"]);
        self.git(&["commit", "-q", "-m", "base"]);
    }
}

fn lines(path: &Path) -> Vec<Value> {
    fs::read_to_string(path)
        .unwrap_or_default()
        .lines()
        .map(|l| serde_json::from_str(l).unwrap())
        .collect()
}

/// A `[[hooks.fixers]]` table.
pub(crate) fn fixer_entry(hook: &str, rules: &[&str]) -> String {
    let rules: Vec<String> = rules.iter().map(|r| format!("\"{r}\"")).collect();
    format!(
        "[[hooks.fixers]]\nhook = \"{hook}\"\nrules = [{}]\n\n",
        rules.join(", ")
    )
}

/// A world with one plugin `acme` that offers the fixer `fix`, trusted, and a config that routes
/// `rules` to it, followed by `extra` config.
pub(crate) fn acme(rules: &[&str], extra: &str) -> World {
    let config = format!("{}{extra}", fixer_entry("acme:fix", rules));
    let world = World::new(&[Plugin::fixers("acme", &["fix"])], &config);
    world.trust();
    world
}

/// Replace `"effortless"` with `"acmefixed"` in every document: one edit for each occurrence.
pub(crate) fn replace_effortless() -> Value {
    json!({ "fix": { "edits": [{ "find": "effortless", "with": "acmefixed", "occurrence": "all" }] } })
}

/// `n` lines of `It is effortless.`, one paragraph each.
pub(crate) fn effortless_lines(n: usize) -> String {
    "It is effortless.\n\n".repeat(n)
}

/// Copy the tree at `from` to `to`, with each file's permissions.
fn copy_tree(from: &Path, to: &Path) {
    fs::create_dir_all(to).unwrap();
    for entry in fs::read_dir(from).unwrap() {
        let entry = entry.unwrap();
        let target = to.join(entry.file_name());
        if entry.file_type().unwrap().is_dir() {
            copy_tree(&entry.path(), &target);
        } else {
            fs::copy(entry.path(), target).unwrap();
        }
    }
}
