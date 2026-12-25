//! The cached revocation list, as doctor reports it (doctor.md, section 2.8).
//!
//! Doctor never fetches the list. It reads the cache that `plugins sync` writes in the state
//! directory, which verifies the signed list against the release root compiled into the binary,
//! and reports the signed `issued` and `expires` times and the unsigned fetch time beside them.

use std::path::Path;

use slopvac_plugins::revoke::{self, RevocationNotice, Revocations};
use slopvac_plugins::sign::utc_seconds;

use super::{RevocationFacts, RevocationProbe};

/// Reads the revocation list cache of the per-user state directory at the time `now`.
#[derive(Debug, Clone)]
pub struct CachedRevocations {
    /// The time of the run, as `YYYY-MM-DDTHH:MM:SSZ`.
    now: String,
}

impl CachedRevocations {
    /// A probe for a run at `now`, as `YYYY-MM-DDTHH:MM:SSZ`.
    #[must_use]
    pub const fn at(now: String) -> Self {
        Self { now }
    }

    fn read(&self, state_dir: &Path) -> RevocationFacts {
        let Ok(source) = slopvac_plugins::oci::Reference::parse(revoke::DEFAULT_SOURCE) else {
            return RevocationFacts::invalid();
        };
        let Ok(revocations) = Revocations::with_compiled_root(state_dir, source, &self.now) else {
            return RevocationFacts::invalid();
        };
        // The cache reader of the plugins library opens the file as it stands, so a FIFO there
        // would block it. Doctor's bounded reader opens it without blocking first and stops
        // at anything but a regular file.
        // The cache reader of the plugins library opens the file as it stands, so a FIFO there
        // would block it. Doctor opens it without blocking first and stops at anything but a
        // regular file. Only a missing file is an absent cache: a path through a file is one
        // the library cannot read either.
        match regular_file(&revocations.cache_file()) {
            Ok(true) => {}
            Ok(false) => return RevocationFacts::absent(),
            Err(()) => return RevocationFacts::invalid(),
        }
        let Ok(current) = revocations.cached() else {
            return RevocationFacts::invalid();
        };
        if current.notices.contains(&RevocationNotice::Missing) {
            return RevocationFacts::absent();
        }
        let expired = current
            .notices
            .iter()
            .any(|n| matches!(n, RevocationNotice::Stale { .. }));
        let ends = current.list.expires().map(str::to_owned);
        let days_left = ends.as_deref().and_then(|end| days_until(end, &self.now));
        RevocationFacts {
            status: if expired { "expired" } else { "ok" },
            issued: current.list.issued().map(str::to_owned),
            expires: ends,
            fetched_at: current.fetched_at,
            days_left,
        }
    }
}

/// Whether `path` is a regular file, opened without blocking: `Ok(false)` when it does not
/// exist, and `Err` for any other failure or any other kind of file.
fn regular_file(path: &Path) -> Result<bool, ()> {
    let mut opts = std::fs::OpenOptions::new();
    opts.read(true);
    #[cfg(unix)]
    {
        use std::os::unix::fs::OpenOptionsExt;
        // A FIFO with no writer would block an ordinary open.
        opts.custom_flags(i32::try_from(rustix::fs::OFlags::NONBLOCK.bits()).unwrap_or_default());
    }
    match opts.open(path) {
        Ok(file) => file
            .metadata()
            .map(|m| m.is_file())
            .map_err(|_| ())
            .and_then(|regular| if regular { Ok(true) } else { Err(()) }),
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => Ok(false),
        Err(_) => Err(()),
    }
}

/// Whole days from `now` to `end`, both `YYYY-MM-DDTHH:MM:SSZ`, rounded down, so negative once
/// `end` has passed. `None` when either is not such a time.
fn days_until(end: &str, now: &str) -> Option<i64> {
    Some((utc_seconds(end)? - utc_seconds(now)?).div_euclid(86_400))
}

impl RevocationProbe for CachedRevocations {
    fn facts(&self, state_dir: Option<&Path>) -> Option<RevocationFacts> {
        Some(state_dir.map_or_else(RevocationFacts::absent, |dir| self.read(dir)))
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn days_until_rounds_down_and_goes_negative_after_the_end() {
        let end = "2026-12-12T00:00:00Z";
        assert_eq!(days_until(end, "2026-12-05T00:00:00Z"), Some(7));
        assert_eq!(days_until(end, "2026-12-05T00:00:01Z"), Some(6));
        assert_eq!(days_until(end, "2026-12-11T23:59:59Z"), Some(0));
        assert_eq!(days_until(end, "2026-12-12T00:00:01Z"), Some(-1));
        assert_eq!(days_until("garbage", "2026-12-05T00:00:00Z"), None);
    }

    /// A state directory below a file holds no readable cache: `invalid`, as the plugins
    /// library reads it, not `absent`.
    #[test]
    fn a_state_directory_below_a_file_is_an_invalid_cache() {
        let dir = tempfile::tempdir().unwrap();
        let file = dir.path().join("file");
        std::fs::write(&file, b"x").unwrap();
        let probe = CachedRevocations::at("2026-12-05T00:00:00Z".to_owned());
        let facts = probe.facts(Some(&file.join("slopvac"))).unwrap();
        assert_eq!(facts.status, "invalid");
        let missing = dir.path().join("missing/slopvac");
        assert_eq!(probe.facts(Some(&missing)).unwrap().status, "absent");
        // A symlink whose target runs through the file is just as unreadable.
        #[cfg(unix)]
        {
            let link = dir.path().join("link");
            std::os::unix::fs::symlink(file.join("slopvac"), &link).unwrap();
            assert_eq!(probe.facts(Some(&link)).unwrap().status, "invalid");
        }
    }

    #[test]
    fn no_state_directory_is_an_absent_list() {
        let probe = CachedRevocations::at("2026-12-05T00:00:00Z".to_owned());
        assert_eq!(probe.facts(None), Some(RevocationFacts::absent()));
    }
}
