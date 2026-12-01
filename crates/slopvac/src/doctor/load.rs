//! Whether each locked plugin loads as a lint run would load it (doctor.md, section 2.4).

use std::cell::OnceCell;
use std::path::Path;

use slopvac_plugins::lock::PackId;

use crate::rule_catalog::{Catalog, RunPlugins};

/// Loads one locked plugin, for the `load` of its report entry.
pub trait PluginLoad {
    /// `Ok` when plugin `id`, with the plugins it requires, loads from the lock of
    /// `project_root` and the plugin store. Otherwise the code of the refusal.
    ///
    /// # Errors
    /// The stable code of the refusal, as a lint run reports it.
    fn load(&self, project_root: &Path, id: &PackId) -> Result<(), &'static str>;
}

/// The load of a lint run that lists one plugin: the core rules and the binary's built-in sets
/// first, under the run's budget, with the context tags of the built-in genres reserved. The
/// built-in catalogue is loaded once, on the first plugin doctor checks.
#[derive(Debug, Default)]
pub struct RunLoad {
    catalog: OnceCell<Result<Catalog, &'static str>>,
}

impl PluginLoad for RunLoad {
    fn load(&self, project_root: &Path, id: &PackId) -> Result<(), &'static str> {
        let catalog = self
            .catalog
            .get_or_init(|| Catalog::load().map_err(|e| e.code))
            .as_ref()
            .map_err(|code| *code)?;
        // A lock id is a valid plugin id, so the conversion refuses nothing the lock accepted.
        let id =
            slopvac_packs::from_lock_id(id).map_err(|_| crate::plugin_loader::not_loaded_code())?;
        let plugins = RunPlugins::listed(project_root.to_owned(), vec![id]);
        catalog
            .check_plugins(&plugins, &crate::lint_settings::declared_contexts())
            .map_err(|e| e.code)
    }
}
