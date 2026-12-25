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

use crate::errors::CliError;

/// How the operands of one `terms suggest` run find their files: one config discovery for the
/// run, so a config is read once, and the first config failure, which the caller reports in
/// place of the terms error that stops the run.
pub(super) struct Walk<'a> {
    root: &'a Path,
    discovery: Discovery<'a>,
    failure: RefCell<Option<CliError>>,
}

impl<'a> Walk<'a> {
    pub(super) fn new(root: &'a Path, discovery: Discovery<'a>) -> Self {
        Self {
            root,
            discovery,
            failure: RefCell::new(None),
        }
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
            files.push(SuggestFile {
                shown: slopvac_sanitize::line(&file.path.to_string_lossy()),
                path: file.path,
            });
        }
        Ok(files)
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
        let Ok(Some(config)) = self.discovery.enclosing(&nearest) else {
            return false;
        };
        excludes(&config, absolute)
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
