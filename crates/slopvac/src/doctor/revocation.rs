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
        // The cache reader opens the file as it stands, so a FIFO there would block it. Doctor
        // checks that the path is a regular file first.
        match std::fs::metadata(revocations.cache_file()) {
            Err(e) if e.kind() == std::io::ErrorKind::NotFound => return RevocationFacts::absent(),
            Ok(meta) if meta.is_file() => {}
            _ => return RevocationFacts::invalid(),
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
        let expires = current.list.expires().map(str::to_owned);
        let days_left = expires.as_deref().and_then(|end| days_until(end, &self.now));
        RevocationFacts {
            status: if expired { "expired" } else { "ok" },
            issued: current.list.issued().map(str::to_owned),
            expires,
            fetched_at: current.fetched_at,
            days_left,
        }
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

    #[test]
    fn no_state_directory_is_an_absent_list() {
        let probe = CachedRevocations::at("2026-12-05T00:00:00Z".to_owned());
        assert_eq!(probe.facts(None), Some(RevocationFacts::absent()));
    }
}
