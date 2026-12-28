//! The cached revocation list, as doctor reports it (doctor.md, section 2.8).
//!
//! Doctor never fetches the list. It reads the cache that `plugins sync` writes in the state
//! directory, which verifies the signed list against the release root compiled into the binary,
//! and reports the signed `issued` and `expires` times and the unsigned fetch time beside them.

use std::path::Path;

use slopvac_plugins::revoke::{self, RevocationNotice, Revocations};
use slopvac_plugins::sign::utc_seconds;

use super::{RevocationFacts, RevocationProbe};

/// Opens the cache file at a path: `Ok(None)` when it does not exist, `Err` when it is not a
/// file doctor reads.
pub type Opener = fn(&Path) -> Result<Option<std::fs::File>, ()>;

/// Reads the revocation list cache of the per-user state directory at the time `now`.
///
/// `O` opens the cache file; [`CachedRevocations::at`] uses `open_regular`.
#[derive(Debug, Clone)]
pub struct CachedRevocations<O = Opener> {
    /// The time of the run, as `YYYY-MM-DDTHH:MM:SSZ`.
    now: String,
    /// Opens the cache file once; the list is read from the file it returns.
    open: O,
}

impl CachedRevocations {
    /// A probe for a run at `now`, as `YYYY-MM-DDTHH:MM:SSZ`.
    #[must_use]
    pub fn at(now: String) -> Self {
        Self::opening_with(now, open_regular)
    }
}

impl<O: Fn(&Path) -> Result<Option<std::fs::File>, ()>> CachedRevocations<O> {
    /// A probe for a run at `now` that opens the cache file with `open`.
    const fn opening_with(now: String, open: O) -> Self {
        Self { now, open }
    }

    fn read(&self, state_dir: &Path) -> RevocationFacts {
        let Ok(source) = slopvac_plugins::oci::Reference::parse(revoke::DEFAULT_SOURCE) else {
            return RevocationFacts::invalid();
        };
        let Ok(revocations) = Revocations::with_compiled_root(state_dir, source, &self.now) else {
            return RevocationFacts::invalid();
        };
        // The cache reader of the plugins library opens the path as it stands, so a FIFO there
        // would block it. Doctor opens the file once, without blocking and without following a
        // link, checks that descriptor is a regular file and reads the list from it, so a file
        // that replaces the path after the check is never opened. Only a missing file is an
        // absent cache: a path through a file is one the library cannot read either.
        let file = match (self.open)(&revocations.cache_file()) {
            Ok(Some(file)) => file,
            Ok(None) => return RevocationFacts::absent(),
            Err(()) => return RevocationFacts::invalid(),
        };
        self.read_opened(&revocations, file)
    }

    /// The facts of the cache file `file`, which `open_regular` opened.
    fn read_opened(&self, revocations: &Revocations, file: std::fs::File) -> RevocationFacts {
        let Ok(current) = revocations.cached_from(file) else {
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

/// The regular file at `path`, opened once without blocking and without following a link at
/// `path`: `Ok(None)` when it does not exist, and `Err` for any other failure or any other kind
/// of file.
fn open_regular(path: &Path) -> Result<Option<std::fs::File>, ()> {
    let mut opts = std::fs::OpenOptions::new();
    opts.read(true);
    #[cfg(unix)]
    {
        use std::os::unix::fs::OpenOptionsExt;
        // A FIFO with no writer would block an ordinary open.
        let flags = rustix::fs::OFlags::NONBLOCK | rustix::fs::OFlags::NOFOLLOW;
        opts.custom_flags(i32::try_from(flags.bits()).unwrap_or_default());
    }
    match opts.open(path) {
        Ok(file) => match file.metadata() {
            Ok(meta) if meta.is_file() => Ok(Some(file)),
            _ => Err(()),
        },
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => Ok(None),
        Err(_) => Err(()),
    }
}

/// Whole days from `now` to `end`, both `YYYY-MM-DDTHH:MM:SSZ`, rounded down, so negative once
/// `end` has passed. `None` when either is not such a time.
fn days_until(end: &str, now: &str) -> Option<i64> {
    Some((utc_seconds(end)? - utc_seconds(now)?).div_euclid(86_400))
}

impl<O: Fn(&Path) -> Result<Option<std::fs::File>, ()>> RevocationProbe for CachedRevocations<O> {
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

    fn revocations(state_dir: &Path) -> Revocations {
        let source = slopvac_plugins::oci::Reference::parse(revoke::DEFAULT_SOURCE).unwrap();
        Revocations::with_compiled_root(state_dir, source, "2026-12-05T00:00:00Z").unwrap()
    }

    #[cfg(unix)]
    fn mkfifo(path: &Path) {
        use slopvac_fs::fork_fence::FencedCommand as _;
        let made = std::process::Command::new("mkfifo")
            .arg(path)
            .status_fenced()
            .unwrap();
        assert!(made.success());
    }

    /// The list is read from the file the probe opened. The opener here opens the cache and
    /// then unlinks its path, as a concurrent writer could: a probe that opened the path again
    /// would find no cache and say `absent`; the damaged file it opened says `invalid`.
    #[test]
    fn the_cache_is_read_from_the_file_the_probe_opened_not_from_the_path_again() {
        let dir = tempfile::tempdir().unwrap();
        let path = revocations(dir.path()).cache_file();
        std::fs::write(&path, b"{\"schema_version\":1}").unwrap();
        let unlinks = std::cell::Cell::new(0);
        let open_then_unlink = |at: &Path| {
            unlinks.set(unlinks.get() + 1);
            let file = open_regular(at);
            std::fs::remove_file(at).unwrap();
            file
        };
        let probe =
            CachedRevocations::opening_with("2026-12-05T00:00:00Z".to_owned(), open_then_unlink);
        let facts = probe.facts(Some(dir.path())).unwrap();
        assert_eq!(unlinks.get(), 1);
        assert!(!path.exists());
        assert_eq!(facts, RevocationFacts::invalid());
        // A FIFO swapped in at the path after the open is not opened either.
        #[cfg(unix)]
        {
            use std::os::unix::fs::FileTypeExt as _;
            std::fs::write(&path, b"{}").unwrap();
            let swaps = std::cell::Cell::new(0);
            let open_then_fifo = |at: &Path| {
                swaps.set(swaps.get() + 1);
                let file = open_regular(at);
                std::fs::remove_file(at).unwrap();
                mkfifo(at);
                file
            };
            let probe =
                CachedRevocations::opening_with("2026-12-05T00:00:00Z".to_owned(), open_then_fifo);
            let facts = probe.facts(Some(dir.path())).unwrap();
            assert_eq!(swaps.get(), 1);
            assert!(std::fs::metadata(&path).unwrap().file_type().is_fifo());
            assert_eq!(facts, RevocationFacts::invalid());
        }
    }

    /// A FIFO at the cache path is refused at the open, before any read could wait for a
    /// writer.
    #[cfg(unix)]
    #[test]
    fn a_fifo_at_the_cache_path_is_an_invalid_cache() {
        let dir = tempfile::tempdir().unwrap();
        mkfifo(&revocations(dir.path()).cache_file());
        let probe = CachedRevocations::at("2026-12-05T00:00:00Z".to_owned());
        assert_eq!(probe.facts(Some(dir.path())).unwrap().status, "invalid");
    }

    /// A symlink at the cache path is not a regular file and is not followed, even to a file
    /// that does not exist.
    #[cfg(unix)]
    #[test]
    fn a_symlink_at_the_cache_path_is_an_invalid_cache() {
        let dir = tempfile::tempdir().unwrap();
        let target = dir.path().join("missing.json");
        std::os::unix::fs::symlink(&target, revocations(dir.path()).cache_file()).unwrap();
        let probe = CachedRevocations::at("2026-12-05T00:00:00Z".to_owned());
        assert_eq!(probe.facts(Some(dir.path())).unwrap().status, "invalid");
    }

    #[test]
    fn no_state_directory_is_an_absent_list() {
        let probe = CachedRevocations::at("2026-12-05T00:00:00Z".to_owned());
        assert_eq!(probe.facts(None), Some(RevocationFacts::absent()));
    }
}
