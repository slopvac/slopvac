//! The configs that `slopvac lint` finds above the migration root, as the planner and the
//! comparison both find and read them (`docs/contract/config.md`, sections 2 and 5).

use std::path::{Path, PathBuf};

use slopvac_fs::InputKind;

use crate::Error;
use crate::config::Bounds;
use crate::limits::{Budget, Kind};
use crate::messages::config_symlink;
use crate::walk::is_ceiling;

const CONFIG_NAME: &str = "slopvac.toml";

/// A config above the migration root: its directory, and its text or why it could not be read.
/// Lint skips such a config when it encloses a nearer one and fails when it is the nearest, so
/// the caller decides which holds.
#[derive(Debug)]
pub(crate) struct Found {
    pub(crate) dir: PathBuf,
    pub(crate) text: Result<String, Error>,
}

/// What the walk above the migration root found.
#[derive(Debug, Default)]
pub(crate) struct Ancestors {
    /// The configs, nearest first.
    pub(crate) configs: Vec<Found>,
    /// Whether a 2.x config source ended the walk. Lint's discovery fails there, so a directory
    /// with no nearer config has a config that cannot be built rather than none.
    pub(crate) ended_by_legacy: bool,
}

/// The configs that lint finds above `bounds.base`, nearest first: the `slopvac.toml` of each
/// parent directory that holds one. In a directory with none, a 2.x config source ends the
/// walk, as it ends lint's discovery: a `.slopvac.toml` file, or a `pyproject.toml` that has a
/// `[tool.slopvac]` table or cannot be read. A directory that holds `.git`, or the home
/// directory `home`, ends it after its own files are checked, and the walk does not start when
/// `bounds.base` is one.
///
/// # Errors
/// A `slopvac.toml` or a probed `pyproject.toml` that is a symlink, which lint follows and
/// `migrate` does not, a link met while reading one, a file that is not regular, and a read
/// over the run's limits.
pub(crate) fn configs_above(
    bounds: &Bounds,
    home: Option<&Path>,
    budget: &mut Budget,
) -> Result<Ancestors, Error> {
    let base = &bounds.base;
    let mut found = Ancestors::default();
    if is_ceiling(base, home) {
        return Ok(found);
    }
    for dir in base.ancestors().skip(1) {
        let config = dir.join(CONFIG_NAME);
        if is_file(&config, base)? {
            let text = read(&config, bounds, budget)?;
            found.configs.push(Found {
                dir: dir.to_owned(),
                text,
            });
        } else if ends_discovery(dir, bounds, budget)? {
            found.ended_by_legacy = true;
            break;
        }
        if is_ceiling(dir, home) {
            break;
        }
    }
    Ok(found)
}

/// Whether `file` is a regular file, after refusing a link there. The link comes first, so a
/// dangling one is refused rather than skipped. A link to a directory or another non-file is
/// no file, as for lint.
fn is_file(file: &Path, base: &Path) -> Result<bool, Error> {
    let target = std::fs::metadata(file);
    if std::fs::symlink_metadata(file).is_ok_and(|m| m.file_type().is_symlink())
        && target.as_ref().map_or(true, std::fs::Metadata::is_file)
    {
        return Err(config_symlink(&slopvac_fs::display_under_root(file, base)));
    }
    Ok(target.is_ok_and(|m| m.is_file()))
}

/// Whether lint's discovery ends at `dir`, which holds no `slopvac.toml`, because it holds a
/// 2.x config source (`slopvac_config::discover`).
fn ends_discovery(dir: &Path, bounds: &Bounds, budget: &mut Budget) -> Result<bool, Error> {
    if dir.join(".slopvac.toml").is_file() {
        return Ok(true);
    }
    let pyproject = dir.join("pyproject.toml");
    if !is_file(&pyproject, &bounds.base)? {
        return Ok(false);
    }
    // Lint's walk ends at a `pyproject.toml` it cannot read, as at one with a 2.x table.
    Ok(read(&pyproject, bounds, budget)?.map_or(true, |text| {
        slopvac_config::discover::pyproject_stops_discovery(&text)
    }))
}

/// Read `file`, found above the migration root, without blocking and without following a link.
/// Inside the project's repository every component below the repository root is opened through
/// a handle on it, so a directory or file swapped for a link since the walk saw it cannot take
/// the read out of the repository (`docs/contract/policies.md`, section 1). With no repository,
/// only the file itself is opened without following a link.
///
/// The outer `Err` stops the run: a link met on the way, which gets the symlink refusal the
/// walk gives (`docs/contract/config.md`, section 5), a file that is not regular, or a read
/// over the run's limits. The inner one is any other failed read.
pub(crate) fn read(
    file: &Path,
    bounds: &Bounds,
    budget: &mut Budget,
) -> Result<Result<String, Error>, Error> {
    let shown = slopvac_fs::display_under_root(file, &bounds.base);
    let below = bounds
        .repository
        .as_deref()
        .and_then(|repo| Some((repo, file.strip_prefix(repo).ok()?)));
    let read = match below {
        Some((repo, rel)) => budget.read_regular_below(repo, rel, file, &shown, Kind::Config),
        None => budget.read_regular(file, &shown, Kind::Config),
    };
    match read {
        Ok(text) => Ok(Ok(text)),
        Err(Error::Read { ref source, .. })
            if matches!(
                source.input_kind(),
                Some(InputKind::Symlink | InputKind::UnsafePath)
            ) =>
        {
            Err(config_symlink(&shown))
        }
        Err(e @ (Error::RunLimit { .. } | Error::Unsafe(_))) => Err(e),
        Err(e) => Ok(Err(e.at(Path::new(&shown)))),
    }
}

#[cfg(test)]
#[cfg(unix)]
#[path = "above_tests.rs"]
mod tests;
