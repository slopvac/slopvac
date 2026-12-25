//! Per-user directories, resolved by `slopvac-fs` so that doctor reports the locations the plugin
//! store and the trust store use.

use slopvac_fs::DirKind;

use super::{Dirs, Located};
use crate::env::{Env, user_dir};

/// The cache, data and state directories from the shared resolver.
#[derive(Debug, Clone, Copy, Default)]
pub struct SharedDirs;

impl SharedDirs {
    fn locate(kind: DirKind, env: &dyn Env) -> Located {
        // The resolution of the plugin commands, account home included, so the revocation
        // cache and the stores doctor reads are the ones those commands use.
        user_dir(env, kind).map_or_else(
            |_| Located::unresolved(),
            |d| Located::at(d.path, d.source).shown_as(shown(kind, d.source)),
        )
    }
}

/// The location of a directory spelled from how it was chosen, with no absolute path: the
/// variable that names it, or the home-relative default (doctor.md, section 3).
fn shown(kind: DirKind, source: &str) -> String {
    let (var, default) = match kind {
        DirKind::Cache => ("XDG_CACHE_HOME", ".cache"),
        DirKind::Data => ("XDG_DATA_HOME", ".local/share"),
        _ => ("XDG_STATE_HOME", ".local/state"),
    };
    if source == var {
        format!("${var}/slopvac")
    } else if source == "default" {
        format!("~/{default}/slopvac")
    } else {
        // `SLOPVAC_CACHE_DIR` names the directory itself.
        format!("${source}")
    }
}

impl Dirs for SharedDirs {
    fn cache(&self, env: &dyn Env) -> Located {
        Self::locate(DirKind::Cache, env)
    }

    fn data(&self, env: &dyn Env) -> Located {
        Self::locate(DirKind::Data, env)
    }

    fn state(&self, env: &dyn Env) -> Located {
        Self::locate(DirKind::State, env)
    }
}
