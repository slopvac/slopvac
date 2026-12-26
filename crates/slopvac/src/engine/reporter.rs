//! Which config a plugin reporter runs under (per-file config design, section 2.3, option A).
//!
//! A plugin reporter receives the whole report, so every config that can put something into the
//! report takes part in the choice: the config of each selected input, of each skipped named
//! input (the config of the file it resolves to), of each operand whose discovery failed, and of
//! each directory the run validates. The
//! core defaults and a config that does not load each count as a config of their own. Without
//! `--config`, the reporter runs only when they are all one config.

use std::collections::HashMap;
use std::collections::hash_map::Entry;
use std::path::{Path, PathBuf};
use std::sync::Arc;

use slopvac_config::{ConfigError, LoadedConfig};
use slopvac_messages::Catalog as _;

use super::messages::{EngineMessage, InputPhrase};
use super::plugin_sets::config_file;
use super::{Configs, Discovered, LintRequest, config_dir, config_error};
use crate::errors::CliError;
use crate::preflight::Network;
use crate::redact;

/// The most configs that the `reporter-config-ambiguous` message names.
const NAMED: usize = 5;

/// One config that takes part in a run.
pub(super) enum Participant {
    /// The core defaults of an input under no config.
    Core,
    /// A config that loaded.
    File(Arc<LoadedConfig>),
    /// A config that did not load: the file it names, and the failure.
    Unknown(PathBuf, ConfigError),
}

impl Participant {
    /// The identity of this config: `None` for the core defaults, else its file.
    fn key(&self) -> Option<PathBuf> {
        #[cfg(test)]
        key_tally::add();
        match self {
            Self::Core => None,
            Self::File(config) => Some(config_file(config)),
            Self::Unknown(file, _) => Some(file.clone()),
        }
    }
}

/// The participating configs of the run, each once, in the order of its first contributor:
/// standard input, then for each operand in order its discovery failure, its files and its
/// skipped named files, then each directory that the run validates. Each comes with whether it
/// counts under the diff scope of the run: under `--diff-base` or `--diff-working-tree` a config
/// counts for the network policy and the reporter only through an input that the scope keeps
/// (config.md, section 1.3.5), and a named file that the scope drops, an operand whose
/// discovery failed, or a directory that the run only validates, does not make it count.
/// Without a scope every participant counts.
pub(super) fn participating(
    request: &LintRequest,
    found: &Discovered,
    configs: &Configs<'_>,
) -> Vec<(Participant, bool)> {
    let mut list = List::default();
    if request.stdin.is_some() {
        list.add_dir(configs, &request.root, (true, true));
    }
    for (target, result) in request.targets.iter().zip(&found.targets) {
        let Ok(files) = result else {
            // The failure is reported either way; under a diff scope the operand keeps no
            // input, so its config does not count.
            let scoped = request.diff_scope.is_none();
            list.add_dir(configs, &config_dir(&request.root, target), (true, scoped));
            continue;
        };
        for (file, resolved) in &files.files {
            let dir = config_dir(&request.root, &resolved.path);
            if kept(request, configs, &resolved.path) {
                list.add_dir(configs, &dir, (true, true));
            } else if file.named {
                let scoped = crate::diff_scope::in_scope(request, &resolved.path);
                list.add_dir(configs, &dir, (true, scoped));
            }
        }
        for (_, resolved) in &files.skipped {
            let scoped = crate::diff_scope::in_scope(request, &resolved.path);
            list.add_dir(
                configs,
                &config_dir(&request.root, &resolved.path),
                (true, scoped),
            );
        }
    }
    for dir in found.dirs.keys() {
        list.add_dir(configs, dir, (false, request.diff_scope.is_none()));
    }
    list.entries
}

/// Whether the walked file at `path` enters the report: its config does not exclude it, or does
/// not load, and the diff scope keeps it.
fn kept(request: &LintRequest, configs: &Configs<'_>, path: &Path) -> bool {
    let included = match super::config_for_file(configs, &request.root, path) {
        Ok(Some((config, rel))) => !config.is_excluded(&rel),
        Ok(None) | Err(_) => true,
    };
    included && crate::diff_scope::in_scope(request, path)
}

/// The participants found so far, each once, with whether any of its contributors counts
/// under the diff scope, and the index of each in `entries` by its key.
#[derive(Default)]
struct List {
    entries: Vec<(Participant, bool)>,
    index: HashMap<Option<PathBuf>, usize>,
}

impl List {
    /// Add the config of the files in `dir`. A directory under no config adds the core
    /// defaults when `input` holds an input; a validated directory under no config adds none.
    /// `scoped` says whether this contributor counts under the diff scope.
    fn add_dir(&mut self, configs: &Configs<'_>, dir: &Path, (input, scoped): (bool, bool)) {
        let participant = match configs.of(dir) {
            Ok(Some(config)) => Participant::File(config),
            Ok(None) if input => Participant::Core,
            Ok(None) => return,
            Err(err) => {
                let file = configs
                    .discovery
                    .nearest_path(dir)
                    .ok()
                    .flatten()
                    .or_else(|| err.source_file().map(Path::to_path_buf))
                    .unwrap_or_else(|| dir.join("slopvac.toml"));
                Participant::Unknown(file, err)
            }
        };
        let next = self.entries.len();
        match self.index.entry(participant.key()) {
            Entry::Occupied(at) => self.entries[*at.get()].1 |= scoped,
            Entry::Vacant(slot) => {
                slot.insert(next);
                self.entries.push((participant, scoped));
            }
        }
    }
}

/// The tally of participant keys built, for the tests: each costs a path copy, so a run that
/// builds more than a constant number per contributor does quadratic work.
#[cfg(test)]
pub(super) mod key_tally {
    use std::cell::Cell;

    thread_local! {
        static KEYS: Cell<usize> = const { Cell::new(0) };
    }

    pub(super) fn add() {
        KEYS.with(|c| c.set(c.get() + 1));
    }

    /// The keys built on this thread since the last take, which resets the tally.
    pub(in crate::engine) fn take() -> usize {
        KEYS.take()
    }
}

/// The config that the selected plugin reporter runs under: the `--config` file, or the one
/// participating config of the run (`None` for the core defaults). Under a diff scope only the
/// participants that count under it take part, as for the network policy; a run in which none
/// counts takes all of them.
///
/// # Errors
/// `reporter-config-ambiguous` when the run takes more than one config, and the load failure of
/// the one config when it does not load.
pub(super) fn config(
    request: &LintRequest,
    list: Vec<(Participant, bool)>,
    configs: &Configs<'_>,
) -> Result<Option<Arc<LoadedConfig>>, CliError> {
    if let Some(explicit) = &configs.explicit {
        return Ok(Some(Arc::clone(explicit)));
    }
    let any_counts = list.iter().any(|(_, counts)| *counts);
    let mut list: Vec<Participant> = list
        .into_iter()
        .filter(|(_, counts)| *counts || !any_counts)
        .map(|(p, _)| p)
        .collect();
    if list.len() > 1 {
        return Err(ambiguous(request, &list));
    }
    match list.pop() {
        Some(Participant::File(config)) => Ok(Some(config)),
        Some(Participant::Unknown(_, err)) => Err(config_error(&err, &request.root)),
        Some(Participant::Core) | None => Ok(None),
    }
}

/// The network policy of the run's own network actions, the update check and the reporter
/// (config.md, section 1.3.5): offline when the run is, or when any of `list` that counts under
/// the diff scope is offline or did not load; no update check when any of them sets
/// `update_check = false` or did not load.
pub(super) fn network(request: &LintRequest, list: &[(Participant, bool)]) -> Network {
    let mut network = Network {
        offline: request.offline,
        ..Network::default()
    };
    for (participant, _) in list.iter().filter(|(_, counts)| *counts) {
        match participant {
            Participant::Core => {}
            Participant::File(config) => {
                let own = Network::of(config);
                network.offline |= own.offline;
                if own.update_check == Some(false) {
                    network.update_check = Some(false);
                }
            }
            Participant::Unknown(..) => {
                network.offline = true;
                network.update_check = Some(false);
            }
        }
    }
    network
}

/// The refusal of a plugin reporter in a run that takes the configs of `list`.
fn ambiguous(request: &LintRequest, list: &[Participant]) -> CliError {
    let shown = |p: &Participant| match p.key() {
        Some(file) => redact::shown_path(&file, &request.root),
        None => InputPhrase::CoreDefaults.as_static().to_owned(),
    };
    let mut names: Vec<String> = list.iter().take(NAMED).map(shown).collect();
    if list.len() > NAMED {
        names.push(slopvac_messages::render(
            &EngineMessage::ReporterConfigsMore {
                count: list.len() - NAMED,
            },
        ));
    }
    let format = request
        .reporter
        .as_ref()
        .map_or_default(|r| format!("plugin:{}:{}", r.plugin, r.hook));
    let message = EngineMessage::ReporterConfigAmbiguous {
        format,
        count: list.len(),
        configs: names.join(", "),
    };
    CliError::from_text(
        message.code(),
        slopvac_sanitize::line(&slopvac_messages::render(&message)),
    )
}

#[cfg(test)]
#[allow(
    clippy::unwrap_used,
    clippy::expect_used,
    reason = "test code: a panic is a failed test"
)]
mod tests {
    use std::fs;
    use std::path::Path;

    use crate::engine::{EngineLinter, LintRequest, Linter as _, RunOutcome};
    use crate::output::PluginFormat;

    /// `lint --format plugin:acme:html <targets>` in `root`, in-process.
    fn lint(root: &Path, targets: &[&str]) -> RunOutcome {
        let request = LintRequest {
            root: root.to_path_buf(),
            targets: targets.iter().map(|t| root.join(t)).collect(),
            offline: true,
            reporter: Some(PluginFormat {
                plugin: "acme".to_owned(),
                hook: "html".to_owned(),
            }),
            ..LintRequest::default()
        };
        EngineLinter.lint(&request)
    }

    fn codes(outcome: &RunOutcome) -> Vec<&str> {
        outcome.incomplete.iter().map(|e| e.code).collect()
    }

    fn project(root: &Path, dir: &str) {
        fs::create_dir_all(root.join(dir)).unwrap();
        fs::write(root.join(dir).join("slopvac.toml"), "schema_version = 3\n").unwrap();
    }

    /// A supported file of `a/` and a named unsupported file of `b/`: two configs, so the
    /// reporter is refused before any input is linted, in both operand orders.
    #[test]
    fn a_supported_file_of_a_and_a_named_unsupported_file_of_b() {
        let dir = tempfile::tempdir().unwrap();
        let root = dir.path();
        project(root, "a");
        project(root, "b");
        fs::write(root.join("a/x.md"), "# T\n\nText.\n").unwrap();
        fs::write(root.join("b/y.bin"), "x").unwrap();

        for targets in [["a/x.md", "b/y.bin"], ["b/y.bin", "a/x.md"]] {
            let outcome = lint(root, &targets);

            assert_eq!(
                codes(&outcome),
                ["reporter-config-ambiguous"],
                "{targets:?}"
            );
            assert_eq!(outcome.report.documents.len(), 0);
            assert!(outcome.reporter.is_none());
        }
    }

    /// An empty directory operand takes part: `b/` selects no file, and its config still makes
    /// the run take two configs.
    #[test]
    fn an_empty_directory_operand_takes_part_in_the_reporter_check() {
        let dir = tempfile::tempdir().unwrap();
        let root = dir.path();
        project(root, "a");
        project(root, "b");
        fs::write(root.join("a/x.md"), "# T\n\nText.\n").unwrap();

        let outcome = lint(root, &["a/x.md", "b"]);

        assert_eq!(codes(&outcome), ["reporter-config-ambiguous"]);
    }

    /// A validated parent config takes part: `outer/` holds only the child project `outer/c/`,
    /// which does not extend it.
    #[test]
    fn a_validated_parent_config_takes_part_in_the_reporter_check() {
        let dir = tempfile::tempdir().unwrap();
        let root = dir.path();
        project(root, "outer");
        project(root, "outer/c");
        fs::write(root.join("outer/c/x.md"), "# T\n\nText.\n").unwrap();

        let outcome = lint(root, &["outer"]);

        assert_eq!(codes(&outcome), ["reporter-config-ambiguous"]);
    }

    /// One config with a named unsupported file of its own: one participant, so the check goes
    /// on to that config, which lists no reporter.
    #[test]
    fn one_config_with_a_named_unsupported_file_takes_that_config() {
        let dir = tempfile::tempdir().unwrap();
        let root = dir.path();
        project(root, "a");
        fs::write(root.join("a/x.md"), "# T\n\nText.\n").unwrap();
        fs::write(root.join("a/y.bin"), "x").unwrap();

        let outcome = lint(root, &["a/x.md", "a/y.bin"]);

        assert_eq!(codes(&outcome), ["hook-not-allowed"]);
    }

    /// Whether `lint --format plugin:acme:html <targets>` in `root` records an offline network
    /// policy. The run records it before the reporter check refuses it, so no input is linted.
    fn offline(root: &Path, targets: &[&str]) -> bool {
        let request = LintRequest {
            root: root.to_path_buf(),
            targets: targets.iter().map(|t| root.join(t)).collect(),
            reporter: Some(PluginFormat {
                plugin: "acme".to_owned(),
                hook: "html".to_owned(),
            }),
            ..LintRequest::default()
        };
        let outcome = EngineLinter.lint(&request);
        outcome
            .network
            .expect("the run records its network policy")
            .offline
    }

    /// A named link that the run skips takes part under the config of the file it resolves to:
    /// `link.adoc` at the online root points to `off/page.adoc`, whose config is offline and maps
    /// no `.adoc`, so the run is offline in either operand order. Without the link it is online.
    #[cfg(unix)]
    #[test]
    fn a_skipped_named_link_folds_the_network_policy_of_its_target() {
        let dir = tempfile::tempdir().unwrap();
        let root = dir.path();
        fs::write(root.join("slopvac.toml"), "schema_version = 3\n").unwrap();
        fs::create_dir_all(root.join("off")).unwrap();
        fs::write(
            root.join("off/slopvac.toml"),
            "schema_version = 3\n\n[network]\noffline = true\n",
        )
        .unwrap();
        fs::write(root.join("off/page.adoc"), "text\n").unwrap();
        fs::write(root.join("x.md"), "# T\n\nText.\n").unwrap();
        std::os::unix::fs::symlink("off/page.adoc", root.join("link.adoc")).unwrap();

        assert!(!offline(root, &["x.md"]));
        assert!(offline(root, &["x.md", "link.adoc"]));
        assert!(offline(root, &["link.adoc", "x.md"]));
    }

    /// An offline config folds into the run whichever operand comes first: the root config is
    /// offline and `c/` is online.
    #[test]
    fn an_offline_config_folds_into_the_run_in_either_operand_order() {
        let dir = tempfile::tempdir().unwrap();
        let root = dir.path();
        fs::write(
            root.join("slopvac.toml"),
            "schema_version = 3\n\n[network]\noffline = true\n",
        )
        .unwrap();
        project(root, "c");
        fs::write(root.join("x.md"), "# T\n\nText.\n").unwrap();
        fs::write(root.join("c/x.md"), "# T\n\nText.\n").unwrap();

        assert!(!offline(root, &["c/x.md"]));
        assert!(offline(root, &["x.md", "c/x.md"]));
        assert!(offline(root, &["c/x.md", "x.md"]));
    }

    /// `git <args>` in `root`, with no user or system git config and no `GIT_` variable of the
    /// test's own environment.
    fn git(root: &Path, args: &[&str]) {
        use slopvac_fs::fork_fence::FencedCommand as _;
        let mut command = std::process::Command::new("git");
        for (name, _) in std::env::vars_os() {
            if name.to_string_lossy().starts_with("GIT_") {
                command.env_remove(name);
            }
        }
        let status = command
            .current_dir(root)
            .env("GIT_CONFIG_NOSYSTEM", "1")
            .env("GIT_CONFIG_GLOBAL", "/dev/null")
            .args(args)
            .status_fenced()
            .unwrap();
        assert!(status.success(), "git {args:?}");
    }

    /// `lint --format plugin:acme:html --diff-working-tree <targets>` in `root`, committed
    /// first so the diff scope keeps no input, with `--offline` when `offline` holds.
    fn clean_tree_lint(root: &Path, targets: &[&str], offline: bool) -> RunOutcome {
        git(root, &["init", "-q"]);
        git(root, &["add", "."]);
        git(
            root,
            &[
                "-c",
                "user.email=t@example.com",
                "-c",
                "user.name=T",
                "-c",
                "commit.gpgsign=false",
                "commit",
                "-q",
                "-m",
                "base",
            ],
        );
        let request = LintRequest {
            root: root.to_path_buf(),
            targets: targets.iter().map(|t| root.join(t)).collect(),
            offline,
            diff_scope: Some(crate::diff_scope::working_tree(root)),
            reporter: Some(PluginFormat {
                plugin: "acme".to_owned(),
                hook: "html".to_owned(),
            }),
            ..LintRequest::default()
        };
        EngineLinter.lint(&request)
    }

    /// The network policy that a clean-tree run recorded, which the update check reads.
    fn policy(outcome: &RunOutcome) -> crate::preflight::Network {
        outcome.network.expect("the run records its network policy")
    }

    const OFFLINE: &str = "schema_version = 3\n\n[network]\noffline = true\n";

    /// Review r5, P2 (lead ruling: offline is a safety setting): when the diff scope keeps no
    /// input, the one config that the reporter falls back to makes the run offline, so the
    /// update check of the run does not run either, as the reporter preflight is offline.
    #[test]
    fn the_offline_fallback_config_of_a_clean_tree_makes_the_update_policy_offline() {
        let dir = tempfile::tempdir().unwrap();
        let root = dir.path();
        fs::write(root.join("slopvac.toml"), OFFLINE).unwrap();
        fs::write(root.join("x.md"), "# T\n\nText.\n").unwrap();

        let outcome = clean_tree_lint(root, &["x.md"], false);

        assert_eq!(
            outcome.report.documents.len(),
            0,
            "the diff scope keeps no input"
        );
        assert!(policy(&outcome).offline, "{:?}", codes(&outcome));
    }

    /// `--offline` keeps a clean-tree run offline under an online fallback config.
    #[test]
    fn the_offline_flag_keeps_a_clean_tree_run_offline() {
        let dir = tempfile::tempdir().unwrap();
        let root = dir.path();
        fs::write(root.join("slopvac.toml"), "schema_version = 3\n").unwrap();
        fs::write(root.join("x.md"), "# T\n\nText.\n").unwrap();

        let outcome = clean_tree_lint(root, &["x.md"], true);

        assert!(policy(&outcome).offline);
    }

    /// Two configs stay ambiguous in a clean tree, one of them offline: the reporter is refused
    /// and none is built.
    #[test]
    fn two_configs_of_a_clean_tree_stay_ambiguous() {
        let dir = tempfile::tempdir().unwrap();
        let root = dir.path();
        fs::write(root.join("slopvac.toml"), "schema_version = 3\n").unwrap();
        fs::create_dir_all(root.join("off")).unwrap();
        fs::write(root.join("off/slopvac.toml"), OFFLINE).unwrap();
        fs::write(root.join("x.md"), "# T\n\nText.\n").unwrap();
        fs::write(root.join("off/y.md"), "# T\n\nText.\n").unwrap();

        let outcome = clean_tree_lint(root, &["x.md", "off/y.md"], false);

        assert_eq!(codes(&outcome), ["reporter-config-ambiguous"]);
        assert!(outcome.reporter.is_none());
    }

    /// An online fallback config leaves the update policy of a clean-tree run as it was: online,
    /// with the update check left to the defaults.
    #[test]
    fn an_online_fallback_config_leaves_the_clean_tree_update_policy_unchanged() {
        let dir = tempfile::tempdir().unwrap();
        let root = dir.path();
        fs::write(root.join("slopvac.toml"), "schema_version = 3\n").unwrap();
        fs::write(root.join("x.md"), "# T\n\nText.\n").unwrap();

        let outcome = clean_tree_lint(root, &["x.md"], false);

        let network = policy(&outcome);
        assert!(!network.offline);
        assert_eq!(network.update_check, None);
    }

    /// Review r6, P2: the fallback config's `update_check = false` reaches the update check of a
    /// clean-tree run, which then refreshes no stale cache and gives no notice. The diff scope
    /// keeps no input, so no document is checked.
    #[test]
    fn the_update_opt_out_of_a_clean_tree_fallback_config_stops_the_update_check() {
        let dir = tempfile::tempdir().unwrap();
        let root = dir.path();
        fs::write(
            root.join("slopvac.toml"),
            "schema_version = 3\n\n[network]\nupdate_check = false\n",
        )
        .unwrap();
        fs::write(root.join("x.md"), "# T\n\nText.\n").unwrap();

        let outcome = clean_tree_lint(root, &["x.md"], false);

        assert_eq!(outcome.documents, 0);
        assert_eq!(outcome.report.documents.len(), 0);
        let network = policy(&outcome);
        assert!(!network.offline);
        assert_eq!(network.update_check, Some(false));
        assert_eq!(
            crate::run::after_run_update_tests::after("lint", outcome.network),
            (0, false)
        );
    }

    /// The control: the same clean-tree run without the opt-out refreshes the stale cache once
    /// and gives the notice from it.
    #[test]
    fn a_clean_tree_fallback_config_without_the_opt_out_keeps_the_update_check() {
        let dir = tempfile::tempdir().unwrap();
        let root = dir.path();
        fs::write(root.join("slopvac.toml"), "schema_version = 3\n").unwrap();
        fs::write(root.join("x.md"), "# T\n\nText.\n").unwrap();

        let outcome = clean_tree_lint(root, &["x.md"], false);

        assert_eq!(outcome.report.documents.len(), 0);
        assert_eq!(
            crate::run::after_run_update_tests::after("lint", outcome.network),
            (1, true)
        );
    }

    /// The message names each config by its shown path, at most five and then a count.
    #[test]
    fn the_refusal_names_five_configs_and_counts_the_rest() {
        let dir = tempfile::tempdir().unwrap();
        let root = dir.path();
        let mut targets = Vec::new();
        for n in 0..7 {
            let name = format!("p{n}");
            project(root, &name);
            fs::write(root.join(&name).join("x.md"), "# T\n\nText.\n").unwrap();
            targets.push(format!("{name}/x.md"));
        }
        let targets: Vec<&str> = targets.iter().map(String::as_str).collect();

        let outcome = lint(root, &targets);

        let message = &outcome.incomplete[0].message;
        assert!(message.contains("p4/slopvac.toml, 2 more"), "{message}");
        assert!(!message.contains("p5/"), "{message}");
    }
}
