//! The synced plugins of a run: the `[[plugins]]` list of the run's root config, loaded from
//! the project's lock and the plugin store (config.md, section 1.3.1). A run loads one plugin
//! set, once, and every settings group shares its rule sets.

use std::path::PathBuf;

use slopvac_config::LoadedConfig;
use slopvac_model::PackId;
use slopvac_packs::{Limits, Packs, SyncedError};
use slopvac_plugins::lock::read_project_lock;
use slopvac_plugins::sync::Store;
use slopvac_rules::RuleSet;

use crate::errors::CliError;
use crate::plugin_loader::{LoadRefusal, RecordedTrust};

/// The plugins one run loads: the ids its root config lists, and the project root whose lock
/// pins them.
#[derive(Debug, Default)]
pub(crate) struct RunPlugins {
    root: PathBuf,
    ids: Vec<PackId>,
}

impl RunPlugins {
    /// The plugins that `config`, the run's root config, lists. With no config, or a config
    /// with no `plugins` key, the run loads none.
    ///
    /// # Errors
    /// `config-invalid-value` for an entry whose id is not a valid plugin id, as every
    /// `plugins` command refuses it.
    pub(crate) fn of(config: Option<&LoadedConfig>) -> Result<Self, CliError> {
        let Some(config) = config else {
            return Ok(Self::default());
        };
        let mut ids = Vec::new();
        if let Some(serde_json::Value::Array(entries)) = config.project_value(&["plugins"]) {
            for (index, entry) in entries.iter().enumerate() {
                let Some(id) = entry.get("id").and_then(|v| v.as_str()) else {
                    continue;
                };
                let locked = slopvac_plugins::config_id(index + 1, id)
                    .map_err(crate::run::plugin_config_invalid)?;
                // A lock id is a valid plugin id, so this refuses nothing `config_id` accepted.
                let id = slopvac_packs::from_lock_id(&locked).map_err(|_| {
                    crate::run::plugin_config_invalid(
                        slopvac_plugins::config_id(index + 1, "")
                            .err()
                            .unwrap_or_default(),
                    )
                })?;
                ids.push(id);
            }
        }
        Ok(Self {
            root: config.root.clone(),
            ids,
        })
    }

    /// The rule set of each listed plugin and of each plugin it requires, in dependency order.
    /// The core pack loads first under the same run budget, and a plugin tagger may not emit a
    /// tag in `reserved`, the context tags that the run's genres declare. The rules of
    /// `built_in`, the sets the binary ships, count as the core's, so a plugin rule with one of
    /// their local ids is refused.
    ///
    /// # Errors
    /// The refusal of the first plugin that does not load, under its own code, such as
    /// `plugin-not-locked`, `plugin-revoked`, `revocation-cache-invalid`, `plugin-untrusted`,
    /// `plugin-hash-mismatch` or `plugin-rule-id-collision`, and `plugin-not-loaded` for a
    /// refusal with no code of its own. Each makes the run incomplete.
    pub(crate) fn load(
        &self,
        reserved: &[String],
        built_in: &[&RuleSet],
    ) -> Result<Vec<RuleSet>, CliError> {
        if self.ids.is_empty() {
            return Ok(Vec::new());
        }
        let lock = read_project_lock(&self.root, false)
            .map_err(|e| CliError::escaping(e.code(), &e.to_string()))?;
        let dirs = crate::run::plugin_dirs(&crate::env::SystemEnv, self.root.clone())?;
        // One policy, with the user's pins, decides both the pin check of each entry and the
        // key a trust answer binds. The load and the trust answer read the same revocation
        // cache, and neither fetches.
        let (policy, revocations) = crate::run::trust_inputs(&dirs.state_dir, &self.root)?;
        let trust = RecordedTrust::new(&dirs.state_dir, revocations.clone());
        let store = Store::new(&dirs.cache_dir);
        let packs = Packs::with_synced_within(
            &self.ids,
            &lock,
            &self.root,
            &store,
            &trust,
            &policy,
            &slopvac_plugins::revoke::Revocations::new(
                self.root.join("no-revocation-list-9132"),
                Vec::new(),
                slopvac_plugins::oci::Reference::parse(slopvac_plugins::revoke::DEFAULT_SOURCE)
                    .expect("the default source parses"),
                "2026-11-29T00:00:00Z",
            )
            .expect("the clock parses"),
            Limits::default(),
            reserved,
            built_in,
        )
        .map_err(refusal)?;
        // The core pack comes first. The binary's core rules come from the catalogue itself.
        Ok(packs.into_rule_sets().into_iter().skip(1).collect())
    }
}

/// The refusal of a plugin load, under the code of its cause.
fn refusal(error: SyncedError) -> CliError {
    let refusal = LoadRefusal::Synced(error);
    CliError::escaping(refusal.code(), &refusal.to_string())
}
