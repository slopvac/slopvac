//! Merging the results of several plugin indexes and caching each one (plugin-index.md
//! sections 7 and 8, conformance I15 to I18 and I24).
#![allow(clippy::unwrap_used, reason = "test code: a panic is a failed test")]

use rstest::rstest;
use semver::Version;
use slopvac_plugins::index::{
    Index, IndexCache, IndexCacheError, IndexEntry, IndexEvidence, IndexFloor,
    MAX_DESCRIPTION_CHARS, MAX_INDEX_BYTES, MAX_SOURCE_CHARS, PackKind, PublisherKey, merge_search,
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
        kind: PackKind::Data,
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

#[test]
fn a_higher_score_outranks_the_index_order() {
    let a = index(vec![entry("acme", "x-style", "oci://ghcr.io/a/x", 'a')]);
    let b = index(vec![entry("acme", "style", "oci://ghcr.io/b/s", 'a')]);
    let hits = merge_search(&[("slopvac", &a), ("acme", &b)], "style", 10);
    assert_eq!(hits[0].entry.id, "style");
}

// ---- cache (section 8) ----

fn one() -> Index {
    index(vec![style("acme", "oci://ghcr.io/acme/style", 'a')])
}

#[test]
fn a_cached_index_reads_back_with_its_fetch_time() {
    let dir = tempfile::tempdir().unwrap();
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
fn i24_a_changed_source_discards_the_cache() {
    let dir = tempfile::tempdir().unwrap();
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

#[test]
fn a_damaged_cache_file_is_no_cache() {
    let dir = tempfile::tempdir().unwrap();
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
    let dir = tempfile::tempdir().unwrap();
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
        let low = IndexEvidence::for_tests(&Index::default(), low);
        let refused = cache.write_default("slopvac", src, NOW, &low);
        assert!(
            matches!(refused, Err(IndexCacheError::BelowFloor)),
            "{refused:?}"
        );
    }
    let back = cache.read("slopvac", src, true).unwrap();
    assert_eq!(back.floor(), Some(&high));
    assert_eq!(back.index(), &one());
}

// ---- the record size and the cache lock ----

const SRC: &str = "oci://ghcr.io/slopvac/plugin-index";

/// The size of the cache file that `evidence` gives.
fn record_len(evidence: &IndexEvidence) -> u64 {
    let dir = tempfile::tempdir().unwrap();
    let cache = IndexCache::new(dir.path());
    cache.write_default("slopvac", SRC, NOW, evidence).unwrap();
    std::fs::metadata(cache.file("slopvac").unwrap())
        .unwrap()
        .len()
}

#[test]
fn a_record_at_the_read_cap_round_trips() {
    let floor = IndexFloor::new("1.0.5", "2026-11-05T00:00:00Z");
    let evidence = IndexEvidence::for_tests(&one(), floor.clone());
    let len = record_len(&evidence);
    let dir = tempfile::tempdir().unwrap();
    let cache = IndexCache::with_cap_for_tests(dir.path(), len);
    cache.write_default("slopvac", SRC, NOW, &evidence).unwrap();
    let back = cache.read("slopvac", SRC, true).unwrap();
    assert_eq!((back.index(), back.floor()), (&one(), Some(&floor)));
}

#[test]
fn a_record_over_the_read_cap_is_refused_and_keeps_the_old_cache_and_floor() {
    let old = IndexFloor::new("1.0.5", "2026-11-05T00:00:00Z");
    let small = IndexEvidence::for_tests(&Index::default(), old.clone());
    let new = IndexFloor::new("1.0.6", "2026-11-06T00:00:00Z");
    let big = IndexEvidence::for_tests(&one(), new);
    let dir = tempfile::tempdir().unwrap();
    // The cap admits the small record and not the big one.
    let cache = IndexCache::with_cap_for_tests(dir.path(), record_len(&big) - 1);
    cache
        .write_default("slopvac", SRC, EARLIER, &small)
        .unwrap();
    let refused = cache.write_default("slopvac", SRC, NOW, &big);
    assert!(
        matches!(refused, Err(IndexCacheError::TooLarge { .. })),
        "{refused:?}"
    );
    assert_eq!(refused.unwrap_err().code(), "plugins-index-too-big");
    let kept = cache.read("slopvac", SRC, true).unwrap();
    assert_eq!(
        (kept.index(), kept.floor(), kept.fetched_at()),
        (&Index::default(), Some(&old), EARLIER)
    );
}

#[test]
fn a_latest_read_without_the_lock_fails_closed() {
    let dir = tempfile::tempdir().unwrap();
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

/// A compact document of `n` entries with sources and descriptions at their caps.
fn compact(n: usize) -> Vec<u8> {
    let entries = (0..n)
        .map(|i| {
            let prefix = format!("oci://ghcr.io/acme/p{i}/");
            let mut e = entry("acme", &format!("p{i}"), "", 'a');
            e.source = format!("{prefix}{}", "s".repeat(MAX_SOURCE_CHARS - prefix.len()));
            e.description = "d".repeat(MAX_DESCRIPTION_CHARS);
            e
        })
        .collect();
    let pretty: serde_json::Value = serde_json::from_str(&index(entries).to_json()).unwrap();
    serde_json::to_vec(&pretty).unwrap()
}

#[test]
fn a_compact_document_near_the_limit_round_trips_and_keeps_its_floor() {
    // The largest compact document under the cap. Its pretty form is over the cap, so a cache
    // that re-encoded it could not read it back.
    let per_entry = compact(2).len() - compact(1).len();
    let mut n = MAX_INDEX_BYTES / per_entry;
    let mut bytes = compact(n);
    while bytes.len() > MAX_INDEX_BYTES {
        n -= 1;
        bytes = compact(n);
    }
    let canonical = Index::parse(&bytes).unwrap();
    assert!(
        canonical.to_json().len() > MAX_INDEX_BYTES,
        "the pretty form is over the cap"
    );
    let dir = tempfile::tempdir().unwrap();
    let cache = IndexCache::new(dir.path());
    let src = "oci://ghcr.io/slopvac/plugin-index";
    let floor = IndexFloor::new("1.0.5", "2026-11-05T00:00:00Z");
    let text = String::from_utf8(bytes).unwrap();
    let evidence = IndexEvidence::for_tests_with_document(&text, floor.clone());
    cache
        .write_default("slopvac", src, EARLIER, &evidence)
        .unwrap();
    let back = cache.read("slopvac", src, true).unwrap();
    assert_eq!((back.index(), back.floor()), (&canonical, Some(&floor)));
    // An older index is still a rollback.
    let older = IndexEvidence::for_tests(&one(), IndexFloor::new("1.0.4", "2026-11-05T00:00:00Z"));
    let refused = cache.write_default("slopvac", src, NOW, &older);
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
fn a_reader_with_a_new_source_never_removes_a_file_written_for_it_meanwhile() {
    let (old_src, new_src) = ("https://a.example/i.json", "https://b.example/i.json");
    let dir = tempfile::tempdir().unwrap();
    let cache = IndexCache::new(dir.path());
    cache
        .write("acme", old_src, EARLIER, &Index::default())
        .unwrap();
    // The record that a search with the new source writes.
    let other = tempfile::tempdir().unwrap();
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

#[test]
fn a_failed_write_for_a_changed_source_keeps_the_old_record_and_its_floor() {
    let (old_src, new_src) = (
        "oci://ghcr.io/slopvac/plugin-index",
        "oci://ghcr.io/x/plugin-index",
    );
    let floor = IndexFloor::new("1.0.5", "2026-11-05T00:00:00Z");
    let dir = tempfile::tempdir().unwrap();
    let old = IndexEvidence::for_tests(&Index::default(), floor.clone());
    IndexCache::new(dir.path())
        .write_default("slopvac", old_src, EARLIER, &old)
        .unwrap();
    let len = std::fs::metadata(dir.path().join("slopvac.json"))
        .unwrap()
        .len();
    // A cap that the old record fits and the new one does not: the write fails late, after the
    // floor lookup and before the replace.
    let cache = IndexCache::with_cap_for_tests(dir.path(), len);
    let newer = IndexEvidence::for_tests(&one(), IndexFloor::new("1.0.6", "2026-11-06T00:00:00Z"));
    let refused = cache.write_default("slopvac", new_src, NOW, &newer);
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
    let old = IndexEvidence::for_tests(
        &Index::default(),
        IndexFloor::new("1.0.5", "2026-11-05T00:00:00Z"),
    );
    let dir = tempfile::tempdir().unwrap();
    let cache = IndexCache::new(dir.path());
    cache.write_default("slopvac", src, EARLIER, &old).unwrap();
    let before = std::fs::read(cache.file("slopvac").unwrap()).unwrap();
    let new = IndexEvidence::for_tests(&one(), floor);
    let refused = cache.write_default("slopvac", src, now, &new);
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
    let dir = tempfile::tempdir().unwrap();
    let cache = IndexCache::new(dir.path());
    let refused = cache.write("acme", "https://a.example/i.json", "now", &one());
    assert!(
        matches!(refused, Err(IndexCacheError::Record)),
        "{refused:?}"
    );
    assert!(!cache.file("acme").unwrap().exists());
}
