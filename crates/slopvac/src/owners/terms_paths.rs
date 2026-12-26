//! The files that `slopvac terms suggest` reads for one `PATHS` operand.
//!
//! A directory is walked as `slopvac lint` walks it: the same discovery, so the same skipped
//! directories, symlink rule and prose file types. Each file found then follows its own nearest
//! config, as in `lint`: that config's `exclude` drops it, and a config that does not load stops
//! the run unless the config above it excludes the file. Any other operand is read as the one
//! file it names: it does not go through discovery, so a quoted glob is not expanded.

use std::cell::RefCell;
use std::path::{Path, PathBuf};

use slopvac_config::{ConfigError, Discovery};
use slopvac_engine::discover::{Options, Selection, discover};
use slopvac_terms::TermsError;
use slopvac_terms::cli::SuggestFile;

use crate::cli_messages::IoMessage;
use crate::errors::CliError;

/// How the operands of one `terms suggest` run find their files: one config discovery for the
/// run, so a config is read once, and the first config failure, which the caller reports in
/// place of the terms error that stops the run.
pub(super) struct Walk<'a> {
    root: &'a Path,
    discovery: Discovery<'a>,
    failure: RefCell<Option<CliError>>,
    /// The default terms file that `suggest --accept` changes, when every file it reads must
    /// read that file.
    dictionary: Option<PathBuf>,
}

impl<'a> Walk<'a> {
    pub(super) fn new(root: &'a Path, discovery: Discovery<'a>) -> Self {
        Self {
            root,
            discovery,
            failure: RefCell::new(None),
            dictionary: None,
        }
    }

    /// Refuse every file whose config does not read `dictionary`, the default terms file that
    /// an implicit `suggest --accept` changes: a term accepted there would not reach its lint.
    pub(super) fn accepting_into(mut self, dictionary: PathBuf) -> Self {
        self.dictionary = Some(dictionary);
        self
    }

    /// The config failure that stopped the run, if one did.
    pub(super) fn failure(self) -> Option<CliError> {
        self.failure.into_inner()
    }

    /// The files of `operand`, named as discovery builds them from the operand.
    pub(super) fn expand(&self, operand: &str) -> Result<Vec<SuggestFile>, TermsError> {
        let target = self
            .root
            .join(slopvac_engine::discover::resolve_target(Path::new(operand)));
        if !target.is_dir() {
            self.reads_dictionary(Path::new(operand))?;
            return Ok(vec![SuggestFile::given(operand)]);
        }
        let found = discover(
            &[operand],
            Options::default().with_selection(Selection::Prose),
        )
        .map_err(|e| TermsError::Io {
            path: operand.to_owned(),
            message: e.to_string(),
        })?;
        let mut files = Vec::new();
        for file in found.files {
            if self.excluded(&file.path)? {
                continue;
            }
            self.reads_dictionary(&file.path)?;
            files.push(SuggestFile {
                shown: slopvac_sanitize::line(&file.path.to_string_lossy()),
                path: file.path,
            });
        }
        Ok(files)
    }

    /// Stop the run, keeping the refusal for the caller, when the dictionary of
    /// [`Walk::accepting_into`] is set and `file`, relative to the root, does not read it: its
    /// nearest config lists other terms files, or has another root, or there is none. A config
    /// that does not load stops the run as [`Walk::excluded`] stops it.
    fn reads_dictionary(&self, file: &Path) -> Result<(), TermsError> {
        let Some(dictionary) = &self.dictionary else {
            return Ok(());
        };
        let joined = self.root.join(file);
        let reads = match self.discovery.nearest(&config_dir(self.root, file)) {
            Ok(None) => false,
            Ok(Some(config)) => {
                let absolute = std::fs::canonicalize(&joined).unwrap_or_else(|_| joined.clone());
                let rel = absolute.strip_prefix(&config.root).unwrap_or(&absolute);
                let resolved = crate::lint_settings::resolve(
                    &config,
                    rel,
                    &crate::lint_settings::DocumentLayers::default(),
                    crate::lint_settings::presets(),
                );
                let same = |path: &Path| {
                    path == dictionary
                        || std::fs::canonicalize(path).ok()
                            == std::fs::canonicalize(dictionary).ok()
                            && path.exists()
                };
                if resolved.get(&["terms", "files"]).is_none() {
                    same(&config.root.join(slopvac_terms::cli::DEFAULT_FILE))
                } else {
                    crate::lint_terms::inputs(&resolved, config.project_root())
                        .files
                        .iter()
                        .any(|path| same(path))
                }
            }
            Err(err) => {
                let shown = err.to_string();
                self.failure
                    .borrow_mut()
                    .get_or_insert_with(|| crate::engine::config_error(&err, self.root));
                return Err(failed(&err, shown));
            }
        };
        if reads {
            return Ok(());
        }
        let shown = |path: &Path| crate::redact::shown_path(path, self.root);
        let refusal = IoMessage::usage(&IoMessage::TermsAcceptOtherDictionary {
            file: shown(&joined),
            dictionary: shown(dictionary),
        });
        self.failure.borrow_mut().get_or_insert(refusal);
        Err(TermsError::Io {
            path: file.display().to_string(),
            message: String::new(),
        })
    }

    /// Whether the nearest config of `file` excludes it. A config that does not load excludes
    /// the file only when the config above it does; otherwise its failure is kept for the
    /// caller and the run stops.
    fn excluded(&self, file: &Path) -> Result<bool, TermsError> {
        let joined = self.root.join(file);
        let absolute = std::fs::canonicalize(&joined).unwrap_or(joined);
        let dir = config_dir(self.root, file);
        match self.discovery.nearest(&dir) {
            Ok(None) => Ok(false),
            Ok(Some(config)) => Ok(excludes(&config, &absolute)),
            Err(err) => {
                if self.excluded_by_enclosing(&dir, &absolute) {
                    return Ok(true);
                }
                let shown = err.to_string();
                self.failure
                    .borrow_mut()
                    .get_or_insert_with(|| crate::engine::config_error(&err, self.root));
                Err(failed(&err, shown))
            }
        }
    }

    /// Whether the config that encloses the failed nearest config of `dir` excludes `absolute`,
    /// as `lint` decides it for a config that does not load.
    fn excluded_by_enclosing(&self, dir: &Path, absolute: &Path) -> bool {
        let nearest = match self.discovery.nearest_path(dir) {
            Ok(Some(nearest)) => nearest,
            Err(err) => match err.source_file() {
                Some(file) => file.to_path_buf(),
                None => return false,
            },
            Ok(None) => return false,
        };
        self.discovery
            .enclosing_excluded_by(&nearest, absolute)
            .is_some()
    }
}

/// Whether `config` excludes the file at `absolute`. A file outside its root is not excluded by
/// its own `exclude`, only by that of an enclosing config, as `lint` decides it.
fn excludes(config: &slopvac_config::LoadedConfig, absolute: &Path) -> bool {
    let rel = absolute.strip_prefix(&config.root).unwrap_or(absolute);
    config.is_excluded(rel)
}

/// The directory whose nearest config applies to `file`, as `lint` picks it.
fn config_dir(root: &Path, file: &Path) -> PathBuf {
    let absolute = root.join(file);
    match absolute.parent() {
        Some(dir) if !dir.as_os_str().is_empty() => dir.to_path_buf(),
        _ => root.to_path_buf(),
    }
}

/// The terms error that stops the run for a config failure. The caller reports the config
/// failure itself, so this one is never shown.
fn failed(err: &ConfigError, message: String) -> TermsError {
    TermsError::Io {
        path: err
            .source_file()
            .map_or_else(String::new, |p| p.display().to_string()),
        message,
    }
}
