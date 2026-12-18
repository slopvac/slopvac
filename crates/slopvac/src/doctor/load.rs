//! Whether each locked plugin loads as a lint run would load it (doctor.md, section 2.4).

use std::cell::OnceCell;
use std::path::Path;

use slopvac_plugins::lock::PackId;

use crate::rule_catalog::{Catalog, RunPlugins};

/// The code of a lock entry below its provenance floor.
const DOWNGRADE_CODE: &str = "lock-provenance-downgrade";

/// Why a locked plugin does not load: the code a lint run reports, and the typed cause.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Refusal {
    /// The stable code of the refusal, as a lint run reports it.
    pub code: &'static str,
    /// The id of the code plugin that has no recorded approval, when that is the cause: the
    /// plugin that `plugins trust` clears, the one checked or a plugin it requires. `None` for
    /// every other cause, a launch that no trust covers included.
    pub awaiting_trust: Option<String>,
    /// The load's own sentence for the refusal, which names the remedy, when the refusal has one
    /// that the user can follow: a lock entry below its provenance floor. `None` otherwise.
    pub remedy: Option<String>,
}

impl Refusal {
    /// A refusal whose cause is not a missing approval.
    #[must_use]
    pub const fn other(code: &'static str) -> Self {
        Self {
            code,
            awaiting_trust: None,
            remedy: None,
        }
    }
}

/// Loads one locked plugin, for the `load` of its report entry.
pub trait PluginLoad {
    /// `Ok` when plugin `id`, with the plugins it requires, loads from the lock of
    /// `project_root` and the plugin store.
    ///
    /// # Errors
    /// The [`Refusal`] of the first plugin that does not load.
    fn load(&self, project_root: &Path, id: &PackId) -> Result<(), Refusal>;
}

/// The load of a lint run that lists one plugin: the core rules and the binary's built-in sets
/// first, under the run's budget, with the context tags of the built-in genres reserved. The
/// built-in catalogue is loaded once, on the first plugin doctor checks.
#[derive(Debug, Default)]
pub struct RunLoad {
    catalog: OnceCell<Result<Catalog, &'static str>>,
}

impl PluginLoad for RunLoad {
    fn load(&self, project_root: &Path, id: &PackId) -> Result<(), Refusal> {
        let catalog = self
            .catalog
            .get_or_init(|| Catalog::load().map_err(|e| e.code))
            .as_ref()
            .map_err(|code| Refusal::other(code))?;
        // A lock id is a valid plugin id, so the conversion refuses nothing the lock accepted.
        let id = slopvac_plugin_loader::from_lock_id(id)
            .map_err(|_| Refusal::other(crate::plugin_loader::not_loaded_code()))?;
        let plugins = RunPlugins::listed(project_root.to_owned(), vec![id]);
        catalog
            .check_plugins(&plugins, &crate::lint_settings::declared_contexts())
            .map_err(|refused| Refusal {
                code: refused.error.code,
                awaiting_trust: refused.awaiting_trust,
                remedy: (refused.error.code == DOWNGRADE_CODE).then_some(refused.error.message),
            })
    }
}
