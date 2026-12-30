//! Merging the results of several plugin indexes and caching each one (plugin-index.md
//! sections 7 and 8, conformance I15 to I18 and I24).
#![allow(clippy::unwrap_used, reason = "test code: a panic is a failed test")]

use slopvac_fs::fork_fence::FencedCommand as _;
use std::os::unix::fs::{PermissionsExt, symlink};
use std::path::Path;

use rstest::rstest;
use semver::Version;
use slopvac_plugins::index::{
    Index, IndexCache, IndexCacheError, IndexEntry, IndexError, IndexEvidence, IndexFloor,
    MAX_DESCRIPTION_CHARS, MAX_INDEX_BYTES, MAX_SOURCE_CHARS, PluginKind, PublisherKey,
    listings_for_id, merge_search,
};

const NOW: &str = "2026-12-01T10:00:00Z";
const EARLIER: &str = "2026-11-30T09:00:00Z";

fn entry(namespace: &str, id: &str, source: &str, fingerprint: char) -> IndexEntry {
    IndexEntry {
        id: id.into(),
        namespace: namespace.into(),
        name: id.into(),
        description: "A plugin.".into(),
        version: Version::new(1, 0, 0),
        kind: PluginKind::Data,
        slopvac_api: 1,
        source: source.into(),
        publisher_key: PublisherKey {
            key_id: "0123456789ABCDEF".into(),
            fingerprint: fingerprint.to_string().repeat(64),
        },
    }
}

fn index(entries: Vec<IndexEntry>) -> Index {
    Index::new(entries).unwrap()
}

fn style(namespace: &str, source: &str, fingerprint: char) -> IndexEntry {
    entry(namespace, "style", source, fingerprint)
}

// ---- merge (section 7) ----

#[test]
fn a_higher_score_outranks_the_index_order() {
    let a = index(vec![entry("acme", "x-style", "oci://ghcr.io/a/x", 'a')]);
    let b = index(vec![entry("acme", "style", "oci://ghcr.io/b/s", 'a')]);
    let hits = merge_search(&[("slopvac", &a), ("acme", &b)], "style", 10);
    assert_eq!(hits[0].entry.id, "style");
}

#[test]
fn the_listings_of_an_id_match_the_whole_id_only() {
    let a = index(vec![
        entry("acme", "style", "oci://ghcr.io/acme/style", 'a'),
        entry("acme", "style-extra", "oci://ghcr.io/acme/extra", 'a'),
        entry("acme", "x-style", "oci://ghcr.io/acme/x", 'a'),
    ]);
    let hits = listings_for_id(&[("acme", &a)], "style");
    let ids: Vec<_> = hits.iter().map(|h| &*h.entry.id).collect();
    assert_eq!(ids, ["style"]);
}

// ---- cache (section 8) ----

/// A directory for a cache: the user's, closed to group and others, as the cache requires.
fn private_dir() -> tempfile::TempDir {
    tempfile::Builder::new()
        .permissions(std::fs::Permissions::from_mode(0o700))
        .tempdir()
        .unwrap()
}

fn one() -> Index {
    index(vec![style("acme", "oci://ghcr.io/acme/style", 'a')])
}

#[test]
fn a_cached_index_reads_back_with_its_fetch_time() {
    let dir = private_dir();
    let cache = IndexCache::new(dir.path());
    cache
        .write("acme", "https://a.example/i.json", EARLIER, &one())
        .unwrap();
    let back = cache
        .read("acme", "https://a.example/i.json", false)
        .unwrap();
    assert_eq!(back.index(), &one());
    assert_eq!(back.fetched_at(), EARLIER);
}

#[test]
fn a_damaged_cache_file_is_no_cache() {
    let dir = private_dir();
    let cache = IndexCache::new(dir.path());
    std::fs::write(cache.file("acme").unwrap(), b"{\"schema_version\":1}").unwrap();
    assert!(
        cache
            .read("acme", "https://a.example/i.json", false)
            .is_none()
    );
}

#[test]
fn the_cached_floor_never_falls() {
    let dir = private_dir();
    let cache = IndexCache::new(dir.path());
    let src = "oci://ghcr.io/slopvac/plugin-index";
    let high = IndexFloor::new("1.0.5", "2026-11-05T00:00:00Z");
    cache
        .write_default(
            "slopvac",
            src,
            NOW,
            &IndexEvidence::for_tests(&one(), high.clone()),
        )
        .unwrap();
    for low in [
        IndexFloor::new("1.0.4", "2026-11-06T00:00:00Z"),
        IndexFloor::new("1.0.6", "2026-11-04T00:00:00Z"),
    ] {
        let refused = cache.write_default(
            "slopvac",
            src,
            NOW,
            &IndexEvidence::for_tests(&Index::default(), low.clone()),
        );
        assert!(
            matches!(refused, Err(IndexCacheError::BelowFloor)),
            "{refused:?}"
        );
    }
    let back = cache.read("slopvac", src, true).unwrap();
    assert_eq!(back.floor(), Some(&high));
    assert_eq!(back.index(), &one());
}

/// The floor of the record is the one its statement sets. The copy of it beside the statement
/// is not signed, so an edit to that copy alone lowers nothing.
#[test]
fn an_edit_to_the_stored_floor_alone_lowers_no_floor() {
    let dir = private_dir();
    let cache = IndexCache::new(dir.path());
    let src = "oci://ghcr.io/slopvac/plugin-index";
    let high = IndexFloor::new("1.0.5", "2026-11-05T00:00:00Z");
    cache
        .write_default(
            "slopvac",
            src,
            NOW,
            &IndexEvidence::for_tests(&one(), high.clone()),
        )
        .unwrap();
    let path = cache.file("slopvac").unwrap();
    let mut doc: serde_json::Value =
        serde_json::from_slice(&std::fs::read(&path).unwrap()).unwrap();
    doc["floor"]["version"] = serde_json::Value::String("1.0.1".to_owned());
    doc["floor"]["not_before"] = serde_json::Value::String("2026-10-01T00:00:00Z".to_owned());
    std::fs::write(&path, serde_json::to_vec(&doc).unwrap()).unwrap();
    let back = cache.read("slopvac", src, true).unwrap();
    assert_eq!(back.floor(), Some(&high));
    let refused = cache.write_default(
        "slopvac",
        src,
        NOW,
        &IndexEvidence::for_tests(
            &Index::default(),
            IndexFloor::new("1.0.4", "2026-11-05T00:00:00Z"),
        ),
    );
    assert!(
        matches!(refused, Err(IndexCacheError::BelowFloor)),
        "{refused:?}"
    );
}

// ---- the record size and the cache lock ----

const DEFAULT_SRC: &str = "oci://ghcr.io/slopvac/plugin-index";

/// The size of the cache file that `evidence` gives.
fn record_len(evidence: &IndexEvidence) -> u64 {
    let dir = private_dir();
    let cache = IndexCache::new(dir.path());
    cache
        .write_default("slopvac", DEFAULT_SRC, NOW, evidence)
        .unwrap();
    std::fs::metadata(cache.file("slopvac").unwrap())
        .unwrap()
        .len()
}

#[test]
fn a_record_at_the_read_cap_round_trips() {
    let floor = IndexFloor::new("1.0.5", "2026-11-05T00:00:00Z");
    let evidence = IndexEvidence::for_tests(&one(), floor.clone());
    let len = record_len(&evidence);
    let dir = private_dir();
    let cache = IndexCache::with_cap_for_tests(dir.path(), len);
    cache
        .write_default("slopvac", DEFAULT_SRC, NOW, &evidence)
        .unwrap();
    let back = cache.read("slopvac", DEFAULT_SRC, true).unwrap();
    assert_eq!((back.index(), back.floor()), (&one(), Some(&floor)));
}

#[test]
fn a_record_over_the_read_cap_is_refused_and_keeps_the_old_cache_and_floor() {
    let old = IndexFloor::new("1.0.5", "2026-11-05T00:00:00Z");
    let small = IndexEvidence::for_tests(&Index::default(), old.clone());
    let new = IndexFloor::new("1.0.6", "2026-11-06T00:00:00Z");
    let big = IndexEvidence::for_tests(&one(), new);
    let dir = private_dir();
    // The cap admits the small record and not the big one.
    let cache = IndexCache::with_cap_for_tests(dir.path(), record_len(&big) - 1);
    cache
        .write_default("slopvac", DEFAULT_SRC, EARLIER, &small)
        .unwrap();
    let refused = cache.write_default("slopvac", DEFAULT_SRC, NOW, &big);
    assert!(
        matches!(refused, Err(IndexCacheError::TooLarge { .. })),
        "{refused:?}"
    );
    assert_eq!(refused.unwrap_err().code(), "plugins-index-too-big");
    let kept = cache.read("slopvac", DEFAULT_SRC, true).unwrap();
    assert_eq!(
        (kept.index(), kept.floor(), kept.fetched_at()),
        (&Index::default(), Some(&old), EARLIER)
    );
}

#[test]
fn a_latest_read_without_the_lock_fails_closed() {
    let dir = private_dir();
    let cache = IndexCache::new(dir.path());
    cache
        .write("acme", "https://a.example/i.json", EARLIER, &one())
        .unwrap();
    // A directory where the lock file goes: the lock cannot be taken.
    let lock = dir.path().join(".lock");
    std::fs::remove_file(&lock).unwrap();
    std::fs::create_dir(&lock).unwrap();
    let latest = cache.read_latest("acme", "https://a.example/i.json", false);
    let err = latest.unwrap_err();
    assert!(matches!(err, IndexCacheError::Io { .. }), "{err:?}");
    assert_eq!(err.code(), "plugins-index-cache-lock");
    // A plain read still sees the file; only the locked read refuses.
    assert!(
        cache
            .read("acme", "https://a.example/i.json", false)
            .is_some()
    );
}

// ---- the cache keeps the bytes it was given, and decides a source change under the lock ----

/// `n` entries with sources and descriptions at their caps.
fn capped_entries(n: usize) -> Vec<IndexEntry> {
    (0..n)
        .map(|i| {
            // Zero-padded, so the ids sort in index order.
            let prefix = format!("oci://ghcr.io/acme/p{i:06}/");
            let mut e = entry("acme", &format!("p{i:06}"), "", 'a');
            e.source = format!("{prefix}{}", "s".repeat(MAX_SOURCE_CHARS - prefix.len()));
            e.description = "d".repeat(MAX_DESCRIPTION_CHARS);
            e
        })
        .collect()
}

/// The size that `e` names when it refuses an index whose canonical form is over
/// [`MAX_INDEX_BYTES`], or `None` for any other refusal.
fn over_the_cap(e: &IndexError) -> Option<usize> {
    let rest = e.message.strip_prefix("the index would be ")?;
    let (size, limit) = rest.split_once(" bytes; the limit is ")?;
    if !e.pointer.is_empty() || limit != MAX_INDEX_BYTES.to_string() {
        return None;
    }
    size.parse().ok().filter(|size| *size > MAX_INDEX_BYTES)
}

#[test]
fn nightly_a_compact_document_near_the_limit_round_trips_and_keeps_its_floor() {
    // The largest index the constructor accepts: its canonical form is under the cap, so the
    // reader takes it back. The cached bytes are the compact form, which the cache must keep as
    // given rather than re-encode.
    let per_entry =
        index(capped_entries(2)).to_json().len() - index(capped_entries(1)).to_json().len();
    let mut n = MAX_INDEX_BYTES / per_entry + 1;
    let canonical = loop {
        match Index::new(capped_entries(n)) {
            Ok(index) => break index,
            Err(e) => {
                assert!(
                    over_the_cap(&e).is_some(),
                    "only the size cap stops it: {e:?}"
                );
                n -= 1;
            }
        }
    };
    // One more entry fails on the size cap, so the fixture is within one entry of it.
    let one_more = Index::new(capped_entries(n + 1)).unwrap_err();
    let over = over_the_cap(&one_more)
        .unwrap_or_else(|| panic!("one more entry fails on the size cap: {one_more:?}"));
    let size = canonical.to_json().len();
    assert!(size <= MAX_INDEX_BYTES);
    assert!(
        over - size < 2 * per_entry,
        "the refused index is one entry larger"
    );
    assert!(
        MAX_INDEX_BYTES - size < over - size,
        "the room left is less than one entry"
    );
    let pretty: serde_json::Value = serde_json::from_str(&canonical.to_json()).unwrap();
    let bytes = serde_json::to_vec(&pretty).unwrap();
    assert!(bytes.len() < canonical.to_json().len());
    assert_eq!(Index::parse(&bytes).unwrap(), canonical);
    let dir = private_dir();
    let cache = IndexCache::new(dir.path());
    let src = "oci://ghcr.io/slopvac/plugin-index";
    let floor = IndexFloor::new("1.0.5", "2026-11-05T00:00:00Z");
    let text = String::from_utf8(bytes.clone()).unwrap();
    let evidence = IndexEvidence::for_tests_with_document(&text, floor.clone());
    cache
        .write_default("slopvac", src, EARLIER, &evidence)
        .unwrap();
    let record = std::fs::read(cache.file("slopvac").unwrap()).unwrap();
    let stored: serde_json::Value = serde_json::from_slice(&record).unwrap();
    assert!(
        stored["document"].as_str().unwrap().as_bytes() == bytes.as_slice(),
        "the cache stores the document byte for byte"
    );
    let back = cache.read("slopvac", src, true).unwrap();
    assert_eq!((back.index(), back.floor()), (&canonical, Some(&floor)));
    // The compact form with one more entry is under the byte cap of a document, but its
    // canonical form is not: the cache refuses it on the size cap and keeps the record.
    let mut grown = pretty;
    let extra: serde_json::Value =
        serde_json::from_str(&index(vec![capped_entries(n + 1).pop().unwrap()]).to_json()).unwrap();
    grown["plugins"]
        .as_array_mut()
        .unwrap()
        .push(extra["plugins"][0].clone());
    let grown = serde_json::to_vec(&grown).unwrap();
    assert!(grown.len() <= MAX_INDEX_BYTES);
    let newer = IndexFloor::new("1.0.6", "2026-11-06T00:00:00Z");
    let grown = IndexEvidence::for_tests_with_document(&String::from_utf8(grown).unwrap(), newer);
    let refused = cache.write_default("slopvac", src, NOW, &grown);
    assert!(
        matches!(&refused, Err(IndexCacheError::Document(e)) if over_the_cap(e) == Some(over)),
        "{refused:?}"
    );
    assert!(
        std::fs::read(cache.file("slopvac").unwrap()).unwrap() == record,
        "a refused write keeps the record"
    );
    // An older index is still a rollback.
    let older = IndexFloor::new("1.0.4", "2026-11-05T00:00:00Z");
    let refused = cache.write_default(
        "slopvac",
        src,
        NOW,
        &IndexEvidence::for_tests(&one(), older.clone()),
    );
    assert!(
        matches!(refused, Err(IndexCacheError::BelowFloor)),
        "{refused:?}"
    );
    assert_eq!(
        cache.read("slopvac", src, true).unwrap().fetched_at(),
        EARLIER
    );
}

#[test]
fn a_failed_write_for_a_changed_source_keeps_the_old_record_and_its_floor() {
    let (old_src, new_src) = (
        "oci://ghcr.io/slopvac/plugin-index",
        "oci://ghcr.io/x/plugin-index",
    );
    let floor = IndexFloor::new("1.0.5", "2026-11-05T00:00:00Z");
    let dir = private_dir();
    IndexCache::new(dir.path())
        .write_default(
            "slopvac",
            old_src,
            EARLIER,
            &IndexEvidence::for_tests(&Index::default(), floor.clone()),
        )
        .unwrap();
    let len = std::fs::metadata(dir.path().join("slopvac.json"))
        .unwrap()
        .len();
    // A cap that the old record fits and the new one does not: the write fails late, after the
    // floor lookup and before the replace.
    let cache = IndexCache::with_cap_for_tests(dir.path(), len);
    let newer = IndexFloor::new("1.0.6", "2026-11-06T00:00:00Z");
    let refused = cache.write_default(
        "slopvac",
        new_src,
        NOW,
        &IndexEvidence::for_tests(&one(), newer.clone()),
    );
    assert!(
        matches!(refused, Err(IndexCacheError::TooLarge { .. })),
        "{refused:?}"
    );
    let kept = cache.read("slopvac", old_src, true).unwrap();
    assert_eq!(
        (kept.index(), kept.floor(), kept.fetched_at()),
        (&Index::default(), Some(&floor), EARLIER)
    );
}

#[rstest]
#[case::fetch_time("yesterday", IndexFloor::new("1.0.6", "2026-11-06T00:00:00Z"))]
#[case::floor_version(NOW, IndexFloor::new("1.0", "2026-11-06T00:00:00Z"))]
#[case::floor_not_before(NOW, IndexFloor::new("1.0.6", "soon"))]
fn a_write_with_a_malformed_time_or_floor_is_refused_and_changes_nothing(
    #[case] now: &str,
    #[case] floor: IndexFloor,
) {
    let src = "oci://ghcr.io/slopvac/plugin-index";
    let old = IndexFloor::new("1.0.5", "2026-11-05T00:00:00Z");
    let dir = private_dir();
    let cache = IndexCache::new(dir.path());
    cache
        .write_default(
            "slopvac",
            src,
            EARLIER,
            &IndexEvidence::for_tests(&Index::default(), old.clone()),
        )
        .unwrap();
    let before = std::fs::read(cache.file("slopvac").unwrap()).unwrap();
    let refused = cache.write_default(
        "slopvac",
        src,
        now,
        &IndexEvidence::for_tests(&one(), floor.clone()),
    );
    assert!(
        matches!(refused, Err(IndexCacheError::Record)),
        "{refused:?}"
    );
    assert_eq!(
        std::fs::read(cache.file("slopvac").unwrap()).unwrap(),
        before
    );
}

#[test]
fn a_write_with_a_malformed_time_for_an_extra_index_is_refused() {
    let dir = private_dir();
    let cache = IndexCache::new(dir.path());
    let refused = cache.write("acme", "https://a.example/i.json", "now", &one());
    assert!(
        matches!(refused, Err(IndexCacheError::Record)),
        "{refused:?}"
    );
    assert!(!cache.file("acme").unwrap().exists());
}

// ---- the cache directory and its lock (threat model E9, CWE-59 and CWE-732) ----

const SRC: &str = "https://a.example/i.json";

/// The permission bits of `path`, read without following a link.
fn mode(path: &Path) -> u32 {
    std::fs::symlink_metadata(path)
        .unwrap()
        .permissions()
        .mode()
        & 0o7777
}

fn set_mode(path: &Path, bits: u32) {
    std::fs::set_permissions(path, std::fs::Permissions::from_mode(bits)).unwrap();
}

/// Whether `result` is a refusal at the step `step`.
fn failed_at(result: &Result<(), IndexCacheError>, step: &str) -> bool {
    matches!(result, Err(IndexCacheError::Io { what, .. }) if *what == step)
}

#[test]
fn a_linked_cache_directory_is_neither_read_nor_written_nor_chmodded() {
    let root = private_dir();
    let real = root.path().join("real");
    IndexCache::new(&real)
        .write("acme", SRC, EARLIER, &one())
        .unwrap();
    set_mode(&real, 0o755);
    let link = root.path().join("link");
    symlink(&real, &link).unwrap();
    let cache = IndexCache::new(&link);
    assert!(
        cache.read("acme", SRC, false).is_none(),
        "a record read through a link is no cache"
    );
    let before = std::fs::read(real.join("acme.json")).unwrap();
    let refused = cache.write("acme", SRC, NOW, &Index::default());
    assert!(failed_at(&refused, "open its directory"), "{refused:?}");
    assert_eq!(mode(&real), 0o755, "the linked directory keeps its mode");
    assert_eq!(std::fs::read(real.join("acme.json")).unwrap(), before);
}

#[rstest]
#[case::group_writable(0o770)]
#[case::world_writable(0o777)]
fn a_cache_directory_open_to_others_is_neither_read_nor_written(#[case] bits: u32) {
    let dir = private_dir();
    let cache = IndexCache::new(dir.path());
    cache.write("acme", SRC, EARLIER, &one()).unwrap();
    set_mode(dir.path(), bits);
    assert!(
        cache.read("acme", SRC, false).is_none(),
        "a record that others could have written is no cache"
    );
    let before = std::fs::read(cache.file("acme").unwrap()).unwrap();
    let refused = cache.write("acme", SRC, NOW, &Index::default());
    assert!(failed_at(&refused, "open its directory"), "{refused:?}");
    assert_eq!(mode(dir.path()), bits, "the directory keeps its mode");
    assert_eq!(std::fs::read(cache.file("acme").unwrap()).unwrap(), before);
}

#[test]
fn a_linked_lock_file_is_refused_and_its_target_is_left_alone() {
    let dir = private_dir();
    let outside = private_dir();
    let target = outside.path().join("target");
    std::fs::write(&target, b"kept").unwrap();
    symlink(&target, dir.path().join(".lock")).unwrap();
    let cache = IndexCache::new(dir.path());
    let refused = cache.write("acme", SRC, NOW, &one());
    assert!(failed_at(&refused, "take its lock"), "{refused:?}");
    assert!(!cache.file("acme").unwrap().exists());
    assert_eq!(std::fs::read(&target).unwrap(), b"kept");
}

#[test]
fn a_lock_that_is_a_fifo_is_refused_without_blocking() {
    let dir = private_dir();
    let made = std::process::Command::new("mkfifo")
        .arg(dir.path().join(".lock"))
        .status_fenced()
        .unwrap();
    assert!(made.success(), "mkfifo");
    let cache = IndexCache::new(dir.path());
    let refused = cache.write("acme", SRC, NOW, &one());
    assert!(failed_at(&refused, "take its lock"), "{refused:?}");
    assert!(!cache.file("acme").unwrap().exists());
}

// ---- a write that replaced the file but could not sync the directory after it ----

/// Close `dir` to reads while keeping writes and lookups. A rename in it still works, but the
/// directory can no longer be opened for the sync that follows the rename.
fn close_to_reads(dir: &Path) {
    set_mode(dir, 0o300);
}

#[test]
fn a_write_whose_directory_sync_fails_after_the_replace_is_committed() {
    if rustix::process::geteuid().is_root() {
        eprintln!("skipped: mode 0300 does not stop root from opening the directory");
        return;
    }
    // The fault fails the directory sync of slopvac-fs after its replace, and nothing before it.
    let probe = private_dir();
    let root =
        cap_std::fs::Dir::open_ambient_dir(probe.path(), cap_std::ambient_authority()).unwrap();
    let probe_path = probe.path().to_owned();
    let faulted = slopvac_fs::write_atomic_if(
        &root,
        Path::new("f"),
        b"new",
        slopvac_fs::WriteOptions::new(),
        |_, _| {
            close_to_reads(&probe_path);
            Ok(true)
        },
    );
    set_mode(probe.path(), 0o700);
    assert!(
        matches!(
            faulted,
            Err(slopvac_fs::Error::Io {
                op: slopvac_fs::Op::SyncDirectory,
                ..
            })
        ),
        "{faulted:?}"
    );
    assert_eq!(std::fs::read(probe.path().join("f")).unwrap(), b"new");

    let src = "oci://ghcr.io/slopvac/plugin-index";
    let dir = private_dir();
    let cache = IndexCache::new(dir.path());
    let old = IndexFloor::new("1.0.5", "2026-11-05T00:00:00Z");
    cache
        .write_default(
            "slopvac",
            src,
            EARLIER,
            &IndexEvidence::for_tests(&Index::default(), old.clone()),
        )
        .unwrap();
    let path = dir.path().to_owned();
    let faulty = cache
        .clone()
        .with_before_replace_for_tests(move || close_to_reads(&path));
    let newer = IndexFloor::new("1.0.6", "2026-11-06T00:00:00Z");
    let written = faulty.write_default(
        "slopvac",
        src,
        NOW,
        &IndexEvidence::for_tests(&one(), newer.clone()),
    );
    set_mode(dir.path(), 0o700);
    assert!(
        written.is_ok(),
        "the replaced record is the cache: {written:?}"
    );
    let back = cache.read("slopvac", src, true).unwrap();
    assert_eq!(
        (back.index(), back.floor(), back.fetched_at()),
        (&one(), Some(&newer), NOW)
    );
}

mod conformance {
    use super::*;

    /// Contract case I15 (docs/contract/plugin-index.md).
    #[test]
    fn i15_one_listing_in_two_indexes_is_one_result_listed_by_both() {
        let a = index(vec![style("acme", "oci://ghcr.io/acme/style", 'a')]);
        let mut other = style("acme", "oci://ghcr.io/acme/style", 'a');
        other.description = "Another description.".into();
        let b = index(vec![other]);
        let hits = merge_search(&[("slopvac", &a), ("acme", &b)], "style", 10);
        assert_eq!(hits.len(), 1);
        assert_eq!(hits[0].listed_by, ["slopvac", "acme"]);
        assert_eq!(
            hits[0].entry.description, "A plugin.",
            "the first index's fields"
        );
        assert!(!hits[0].conflicting);
    }

    /// Contract case I16 (docs/contract/plugin-index.md).
    #[rstest]
    #[case::by_source(style("acme", "oci://ghcr.io/evil/style", 'a'))]
    #[case::by_key(style("acme", "oci://ghcr.io/acme/style", 'b'))]
    fn i16_conflicting_listings_are_all_kept_and_marked(#[case] other: IndexEntry) {
        let a = index(vec![style("acme", "oci://ghcr.io/acme/style", 'a')]);
        let b = index(vec![other.clone()]);
        let hits = merge_search(&[("slopvac", &a), ("acme", &b)], "style", 10);
        assert_eq!(hits.len(), 2);
        assert!(hits.iter().all(|h| h.conflicting));
        assert_eq!(hits[1].entry, &other);
        assert_eq!(hits[1].listed_by, ["acme"]);
    }

    /// Contract case I17 (docs/contract/plugin-index.md).
    #[test]
    fn i17_a_first_party_listing_from_an_extra_index_alone_is_not_in_the_slopvac_index() {
        let listed = style("slopvac", "oci://ghcr.io/slopvac/style", 'a');
        let default = index(vec![listed.clone()]);
        let extra = index(vec![
            listed,
            entry("slopvac", "style-extra", "oci://ghcr.io/x/style", 'b'),
        ]);
        let hits = merge_search(&[("slopvac", &default), ("acme", &extra)], "style", 10);
        let marked: Vec<_> = hits
            .iter()
            .map(|h| (&*h.entry.id, h.not_in_default))
            .collect();
        assert_eq!(marked, [("style", false), ("style-extra", true)]);

        // With the default index off, every `slopvac` listing is marked.
        let hits = merge_search(&[("acme", &extra)], "style", 10);
        assert!(hits.iter().all(|h| h.not_in_default));
    }

    /// Contract case I18 (docs/contract/plugin-index.md).
    #[test]
    fn i18_a_tie_between_conflicting_listings_goes_to_the_earlier_index() {
        // The later index's source sorts first, so only the index order can put it second.
        let first = index(vec![style("acme", "oci://ghcr.io/z/style", 'a')]);
        let second = index(vec![style("acme", "oci://ghcr.io/a/style", 'a')]);
        let third = index(vec![style("acme", "oci://ghcr.io/m/style", 'a')]);
        let hits = merge_search(
            &[("slopvac", &first), ("one", &second), ("two", &third)],
            "style",
            10,
        );
        let order: Vec<_> = hits.iter().map(|h| h.listed_by[0]).collect();
        assert_eq!(order, ["slopvac", "one", "two"]);
        let hits = merge_search(&[("two", &third), ("one", &second)], "style", 10);
        let order: Vec<_> = hits.iter().map(|h| h.listed_by[0]).collect();
        assert_eq!(order, ["two", "one"]);
    }

    /// Contract case I24 (docs/contract/plugin-index.md).
    #[test]
    fn i24_a_changed_source_discards_the_cache() {
        let dir = private_dir();
        let cache = IndexCache::new(dir.path());
        cache
            .write("acme", "https://a.example/i.json", EARLIER, &one())
            .unwrap();
        assert!(
            cache
                .read("acme", "https://b.example/i.json", false)
                .is_none()
        );
        assert!(
            !cache.file("acme").unwrap().exists(),
            "the old file is removed"
        );
        assert!(
            cache
                .read("acme", "https://a.example/i.json", false)
                .is_none()
        );
    }

    /// Contract case I15 (docs/contract/plugin-index.md).
    /// Contract case I16 (docs/contract/plugin-index.md).
    #[test]
    fn the_listings_of_an_id_are_merged_marked_and_ordered_by_namespace_then_index() {
        let first = index(vec![
            style("zeta", "oci://ghcr.io/zeta/style", 'a'),
            style("acme", "oci://ghcr.io/z/style", 'a'),
        ]);
        let second = index(vec![
            style("acme", "oci://ghcr.io/a/style", 'a'),
            style("zeta", "oci://ghcr.io/zeta/style", 'a'),
        ]);
        let hits = listings_for_id(&[("one", &first), ("two", &second)], "style");
        let got: Vec<_> = hits
            .iter()
            .map(|h| (&*h.entry.namespace, h.listed_by.clone(), h.conflicting))
            .collect();
        assert_eq!(
            got,
            [
                ("acme", vec!["one"], true),
                ("acme", vec!["two"], true),
                ("zeta", vec!["one", "two"], false),
            ]
        );
    }

    /// Contract case I24 (docs/contract/plugin-index.md).
    #[test]
    fn a_reader_with_a_new_source_never_removes_a_file_written_for_it_meanwhile() {
        let (old_src, new_src) = ("https://a.example/i.json", "https://b.example/i.json");
        let dir = private_dir();
        let cache = IndexCache::new(dir.path());
        cache
            .write("acme", old_src, EARLIER, &Index::default())
            .unwrap();
        // The record that a search with the new source writes.
        let other = private_dir();
        let fresh_cache = IndexCache::new(other.path());
        fresh_cache.write("acme", new_src, NOW, &one()).unwrap();
        let fresh = std::fs::read(fresh_cache.file("acme").unwrap()).unwrap();
        // A writer holds the cache lock.
        let lock = std::fs::OpenOptions::new()
            .write(true)
            .open(dir.path().join(".lock"))
            .unwrap();
        lock.lock().unwrap();
        // A reader with the new source has read the old file and waits for the lock.
        let (seen, waiting) = std::sync::mpsc::channel();
        let reader = {
            let cache = cache.clone().with_before_lock_for_tests(move || {
                seen.send(()).unwrap();
            });
            std::thread::spawn(move || cache.read("acme", new_src, false))
        };
        waiting.recv().unwrap();
        // The writer installs the new record and lets go of the lock.
        std::fs::write(cache.file("acme").unwrap(), &fresh).unwrap();
        drop(lock);
        let read = reader.join().unwrap();
        assert!(
            cache.file("acme").unwrap().exists(),
            "the fresh file is kept"
        );
        assert_eq!(read.map(|r| r.index().clone()), Some(one()));
    }
}
