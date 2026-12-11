//! The content checks of `slopvac validate`: the terms files, blocklists and path-source
//! plugins that a config names, each read by the loader that a run uses for it.
//!
//! `slopvac-config` runs the checks through its [`ContentChecks`] hook, because those loaders
//! depend on it.

use std::path::Path;

use serde_json::Value as Json;
use slopvac_config::LoadedConfig;
use slopvac_config::validate::{ContentChecks, Finding, TermList};
use slopvac_plugins::lock::{ConfiguredSource, SourceKind};

use slopvac_plugin_loader::SyncedError;

use crate::errors::CliError;
use crate::plugin_author::Loaded;
use crate::plugin_loader::LoadRefusal;

/// The loaders of a lint run, as `slopvac validate` checks the files a config names.
pub(crate) struct RunLoaders;

/// A finding for `file`, rendered from `error`.
fn finding(file: String, error: &CliError, unreadable: bool) -> Finding {
    Finding {
        file,
        rendered: error.to_string(),
        unreadable,
    }
}

impl ContentChecks for RunLoaders {
    fn terms_file(&self, list: TermList, path: &Path, cwd: &Path) -> Option<Finding> {
        let blocklist = list == TermList::Blocklists;
        let (error, unreadable) = crate::lint_terms::check_file(path, blocklist, cwd).err()?;
        Some(finding(
            crate::redact::shown_path(path, cwd),
            &error,
            unreadable,
        ))
    }

    /// Each `[[plugins]]` entry whose source is a directory in the project, loaded in place as
    /// `plugins validate` loads it. Any other source is a sync input, not a project file, and
    /// is not checked.
    fn plugins(&self, config: &LoadedConfig, cwd: &Path) -> Vec<Finding> {
        let Some(Json::Array(entries)) = config.project_value(&["plugins"]) else {
            return Vec::new();
        };
        let root = &config.root;
        let declaring_dir = crate::run::plugins_dir(Some(config), root);
        let declaring_file = crate::redact::shown_path(&declaring_dir, cwd);
        let invalid = |message: String| {
            let error = crate::run::plugin_config_invalid(message);
            finding(declaring_file.clone(), &error, false)
        };
        let mut out = Vec::new();
        for (index, entry) in entries.iter().enumerate() {
            let Some(id) = entry.get("id").and_then(Json::as_str) else {
                continue;
            };
            let pack = match slopvac_plugins::config_id(index + 1, id) {
                Ok(pack) => pack,
                Err(message) => {
                    out.push(invalid(message));
                    continue;
                }
            };
            let text = entry.get("source").and_then(Json::as_str).unwrap_or("");
            let source = match slopvac_plugins::config_source(id, text, root, &declaring_dir) {
                Ok(ConfiguredSource::Named(source)) => source,
                // A path out of the project names no project directory; sync refuses it.
                Ok(_) => continue,
                Err(message) => {
                    out.push(invalid(message));
                    continue;
                }
            };
            let SourceKind::Path(rel) = source.kind() else {
                continue;
            };
            let dir = match slopvac_plugins::sync::in_place_dir(root, &pack, rel) {
                Ok(Some(dir)) => dir,
                // Not a directory: an archive in the project, or nothing yet.
                Ok(None) => continue,
                // A path that cannot be read, has a link or leaves the root is refused with the
                // code and text that lint gives it, and exits 2 as lint does: each is a read
                // refusal (policies.md, section 1.9).
                Err(e) => {
                    let refusal = LoadRefusal::Synced(SyncedError::StoreUnreadable {
                        id: pack.to_string(),
                        source: Box::new(e),
                    });
                    let error = CliError::escaping(refusal.code(), &refusal.to_string());
                    out.push(finding(declaring_file.clone(), &error, true));
                    continue;
                }
            };
            let shown = crate::redact::shown_path(&dir, cwd);
            match crate::plugin_author::load(&dir, cwd) {
                Ok(Loaded::Plugin(_)) => {}
                Ok(Loaded::Invalid(error)) => out.push(finding(shown, &error, false)),
                Err(error) => out.push(finding(shown, &error, true)),
            }
        }
        out
    }
}
