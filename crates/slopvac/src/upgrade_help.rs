//! The help of a refusal for a file newer than this build: the upgrade command of the channel
//! that owns the running binary, or the releases page. A run looks it up once and passes it to
//! each loader that can refuse such a file.

use std::path::Path;

use slopvac_config::UpgradeHelp;
use slopvac_update::install::{RELEASES_URL, UpgradeAdvice, upgrade_advice};

use crate::env::Env;

/// The upgrade help of the running executable in a run in `cwd`, with `env` as the environment.
pub(crate) fn lookup(env: &dyn Env, cwd: &Path) -> UpgradeHelp {
    let exe = std::env::current_exe().and_then(std::fs::canonicalize);
    let cwd = std::fs::canonicalize(cwd);
    let advice = match (exe, cwd) {
        (Ok(exe), Ok(cwd)) => upgrade_advice(&exe, &cwd, &|name| env.var(name)),
        _ => UpgradeAdvice::Releases,
    };
    match advice {
        UpgradeAdvice::Command(command) => UpgradeHelp::command(&command),
        UpgradeAdvice::Releases => UpgradeHelp::releases(RELEASES_URL),
    }
}
