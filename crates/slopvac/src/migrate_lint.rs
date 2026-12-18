//! The config resolver that `slopvac migrate` lints each side with: the same path from a
//! config to engine settings that `slopvac lint` takes.

use std::fs;
use std::path::{Path, PathBuf};

use slopvac_config::{ConfigError, LoadedConfig};
use slopvac_engine::{Engine, Input};
use slopvac_migrate::{Configure, DocumentSettings, Error, SettingsOf};

use crate::engine::{block_errors, config_error, file_settings, probe_settings, rel_text};
use crate::errors::CliError;
use crate::lint_settings::{self, DocumentBlocks, DocumentLayers, Overrides};
use crate::rule_catalog::{Catalog, Purpose, RunPlugins};

/// The file name of a 3.0 config.
const CONFIG_NAME: &str = "slopvac.toml";

/// Resolves each config the way `slopvac lint` does, with no command-line overrides.
#[derive(Debug)]
pub struct MigrateConfigure {
    rules: Catalog,
}

impl MigrateConfigure {
    /// A resolver over the shipped rules, built for describing. It resolves settings and
    /// detects genres and matches no text, so its patterns skip the JIT; the rule sets that
    /// match are built by `engine_linter`.
    ///
    /// # Errors
    /// `rules-unavailable` when the shipped rules do not load.
    pub fn load() -> Result<Self, CliError> {
        Ok(Self {
            rules: Catalog::load_for(Purpose::Describe)?,
        })
    }
}

/// The migrate linter. Its rule sets are built for matching, on the JIT, at the first lint
/// of a document and not before.
///
/// # Errors
/// `rules-unavailable` when the shipped rules do not load for the configure step.
pub(crate) fn engine_linter() -> Result<slopvac_migrate::EngineLinter, CliError> {
    Ok(slopvac_migrate::EngineLinter::deferred(
        Box::new(|| {
            crate::rule_catalog::core(Purpose::Match)
                .map(|set| vec![set])
                .map_err(lint_error)
        }),
        Box::new(MigrateConfigure::load()?),
    ))
}

/// The failure as migrate reports it: the unescaped text, which migrate escapes once.
fn lint_error(err: CliError) -> Error {
    Error::Lint(err.report_message.unwrap_or(err.message))
}

impl MigrateConfigure {
    /// The config of `dir`, from `config`, its text, with everything it extends.
    fn loaded(dir: &Path, config: Option<&str>) -> Result<LoadedConfig, Error> {
        Self::load_config(dir, config).map_err(|e| lint_error(config_error(&e, dir)))
    }

    /// As [`Self::loaded`], with the failure left as the config crate reports it.
    fn load_config(dir: &Path, config: Option<&str>) -> Result<LoadedConfig, ConfigError> {
        match config {
            Some(text) => slopvac_config::load_text(
                &dir.join(CONFIG_NAME),
                CONFIG_NAME,
                text.to_owned(),
                lint_settings::presets(),
            ),
            None => Ok(LoadedConfig::without_files(dir.to_owned())),
        }
    }
}

/// The first symlink on the way to one of `files`, from `root` down: the file itself or a
/// directory above it. A link outside the project whose target is a proper ancestor of `root`
/// does not count (`/tmp` -> `/private/tmp`, or an alias in a sibling directory), wherever it
/// sits on the path. `root` is canonical. A link inside the project always counts, whatever it
/// points to.
fn symlink_on_path(files: &[PathBuf], root: &Path) -> Option<PathBuf> {
    files.iter().find_map(|file| {
        let mut path = PathBuf::new();
        file.components().find_map(|part| {
            path.push(part);
            let is_link = fs::symlink_metadata(&path).is_ok_and(|m| m.file_type().is_symlink());
            (is_link && !ancestor_alias(&path, root)).then(|| canonical_parent_join(&path))
        })
    })
}

/// Whether `link` lies outside the project and resolves to a proper ancestor of `root`.
fn ancestor_alias(link: &Path, root: &Path) -> bool {
    let to_ancestor =
        fs::canonicalize(link).is_ok_and(|canon| canon != root && root.starts_with(canon));
    let outside = link
        .parent()
        .map(fs::canonicalize)
        .is_some_and(|parent| parent.is_ok_and(|parent| !parent.starts_with(root)));
    to_ancestor && outside
}

/// `link` with its parent canonicalized and the link name kept, so a link reached through an
/// accepted ancestor alias shows under the canonical project root. The link itself is not
/// resolved. When the parent cannot be resolved, `link` is returned as it is.
fn canonical_parent_join(link: &Path) -> PathBuf {
    match (link.parent().map(fs::canonicalize), link.file_name()) {
        (Some(Ok(parent)), Some(name)) => parent.join(name),
        _ => link.to_path_buf(),
    }
}

impl Configure for MigrateConfigure {
    fn check_root(&self, root: &Path, config: Option<&str>) -> Result<(), Error> {
        // Migrate refuses to compare through a symlink, and lint follows it, so a symlink in the way to a file of
        // the root config's `extends` chain, or the file itself, stops the comparison as
        // incomplete. The check runs on what the load reached even when the load fails, so a
        // dangling link gets this error and not the read error.
        let loaded = match Self::load_config(root, config) {
            Ok(loaded) => loaded,
            Err(e) => {
                return Err(match symlink_on_path(e.dependencies(), root) {
                    Some(link) => slopvac_migrate::config_symlink(&slopvac_fs::display_under_root(
                        &link, root,
                    )),
                    None => lint_error(config_error(&e, root)),
                });
            }
        };
        if let Some(link) = symlink_on_path(loaded.dependencies(), root) {
            return Err(slopvac_migrate::config_symlink(
                &slopvac_fs::display_under_root(&link, root),
            ));
        }
        // A lint run loads the plugins that its root config lists (config.md, section 1.3.1),
        // and the comparison loads none, so it cannot resolve genres, styles and rules as that
        // run does. It stops as incomplete instead of reading the documents with the core packs
        // alone. A nested config's list does not count, since lint reads plugins from the run
        // root only.
        let plugins = RunPlugins::of(Some(&loaded)).map_err(lint_error)?;
        if plugins.is_empty() {
            return Ok(());
        }
        // The file that supplied the list: the root config, or a file it extends.
        let file = loaded
            .project_setting(&["plugins"])
            .and_then(|s| lint_settings::redacted(&s.source, root).file)
            .unwrap_or_else(|| CONFIG_NAME.to_owned());
        Err(slopvac_migrate::plugins_not_loaded(&file))
    }

    fn load<'a>(&'a self, dir: &Path, config: Option<&str>) -> Result<SettingsOf<'a>, Error> {
        let loaded = Self::loaded(dir, config)?;
        // Unknown rule ids only warn in `slopvac lint`, so they do not stop the comparison.
        lint_settings::validate(&loaded, &self.rules).map_err(lint_error)?;
        // The genre of a document follows its content, and the settings follow the genre, so
        // an engine over the settings before any genre layer reads each document first, as a
        // lint run does. It shares the rule sets this resolver already loaded.
        let settings = probe_settings(&self.rules, &loaded, Path::new(""), &Overrides::default())
            .map_err(lint_error)?;
        let probe = Engine::new_shared(self.rules.shared_sets(), settings)
            .map_err(|e| Error::Lint(e.to_string()))?;
        let root = dir.to_path_buf();
        Ok(Box::new(move |rel, text| {
            let shown = rel.display().to_string();
            let kind = slopvac_lsp::buffer_kind(&shown);
            let blocks = DocumentBlocks::read(text, &shown, kind, Some(&loaded));
            // A block or directive that a lint run reports as an error stops the comparison,
            // as a document that was not checked in full does.
            if let Some(failure) = block_errors(&shown, text, &blocks).into_iter().next() {
                return Err(Error::Lint(format!("{}: {}", failure.code, failure.raw)));
            }
            // Lint refuses a front matter name that no plugin has or that two share.
            lint_settings::validate_front_matter(&blocks, &self.rules, &root)
                .map_err(|e| Error::Lint(format!("{}: {}", e.code, e.message)))?;
            let relative = rel_text(rel);
            let mut input = Input::new(&shown, text)
                .with_kind(kind)
                .with_relative_path(&relative);
            let declared = blocks.declared_genre();
            if let Some(genre) = &declared {
                input = input.with_declared_genre(genre);
            }
            let detected = probe
                .preparse(&input)
                .ok()
                .and_then(|pre| probe.detect_genre(&input, &pre).ok().flatten());
            let layers = DocumentLayers::from_blocks(&blocks).with_detected_genre(detected);
            file_settings(&self.rules, &loaded, rel, &Overrides::default(), &layers)
                .map(|(settings, _)| DocumentSettings::new(settings).with_declared_genre(declared))
                .map_err(lint_error)
        }))
    }
}
