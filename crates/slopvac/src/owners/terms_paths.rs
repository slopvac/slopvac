//! The files that `slopvac terms suggest` reads for one `PATHS` operand.
//!
//! A directory is walked as `slopvac lint` walks it: the same discovery, so the same skipped
//! directories, symlink rule and prose file types, and the `exclude` list of the nearest
//! config. A file or a glob goes through the same discovery too.

use std::path::Path;

use slopvac_config::Discovery;
use slopvac_engine::discover::{Options, Selection, discover};
use slopvac_terms::TermsError;
use slopvac_terms::cli::SuggestFile;

/// The files of `operand`, named as discovery builds them from the operand.
pub(super) fn expand(root: &Path, operand: &str) -> Result<Vec<SuggestFile>, TermsError> {
    let target = root.join(slopvac_engine::discover::resolve_target(Path::new(operand)));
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
    let config = Discovery::new(crate::lint_settings::presets())
        .nearest(&target)
        .ok()
        .flatten();
    Ok(found
        .files
        .into_iter()
        .filter(|file| {
            let abs = std::fs::canonicalize(root.join(&file.path)).unwrap_or_default();
            !config
                .as_ref()
                .and_then(|c| abs.strip_prefix(&c.root).ok().map(|rel| c.is_excluded(rel)))
                .unwrap_or(false)
        })
        .map(|file| SuggestFile {
            shown: slopvac_sanitize::line(&file.path.to_string_lossy()),
            path: file.path,
        })
        .collect())
}
