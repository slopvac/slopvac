//! Reading, caching and merging several plugin indexes (plugin-index.md sections 7 to 9,
//! conformance I15 to I18, I20 to I22, I24 and I27). The signed default index has its cases in
//! `index_signed.rs`.
#![allow(clippy::unwrap_used, reason = "test code: a panic is a failed test")]

mod oci_server;

use std::io::{BufRead, BufReader, Write};
use std::net::TcpListener;
use std::thread;
use std::time::{Duration, Instant};

use oci_server::{Response, Server};
use rstest::rstest;
use semver::Version;
use slopvac_plugins::index::{
    Index, IndexCache, IndexEntry, IndexFloor, IndexNotice, IndexReader, IndexSpec,
    MEDIA_PLUGIN_INDEX, PackKind, PublisherKey, merge_search,
};
use slopvac_plugins::oci::{Anonymous, Client, Descriptor, MEDIA_MANIFEST, Manifest};
use slopvac_plugins::sign::{MEDIA_MINISIG, MEDIA_STATEMENT};
use slopvac_plugins::sync::Network;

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
        .write("acme", "https://a.example/i.json", EARLIER, &one(), None)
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
        .write("acme", "https://a.example/i.json", EARLIER, &one(), None)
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
        .write("slopvac", src, NOW, &one(), Some(&high))
        .unwrap();
    for low in [
        IndexFloor::new("1.0.4", "2026-11-06T00:00:00Z"),
        IndexFloor::new("1.0.6", "2026-11-04T00:00:00Z"),
    ] {
        assert!(
            cache
                .write("slopvac", src, NOW, &Index::default(), Some(&low))
                .is_err()
        );
    }
    let back = cache.read("slopvac", src, true).unwrap();
    assert_eq!(back.floor(), Some(&high));
    assert_eq!(back.index(), &one());
}

// ---- unsigned extra indexes over the network (section 9) ----

fn online() -> Client {
    Client::with_loopback_http_for_tests(Box::new(Anonymous))
}

/// Serve `body` at `/index.json`, or `status` with no body.
fn https_index(status: u16, body: Vec<u8>) -> (Server, String) {
    let server = Server::start(move |_| Response::new(status).body(body.clone()));
    let source = format!("https://{}/index.json", server.registry());
    (server, source)
}

fn read(
    cache: &IndexCache,
    spec: &IndexSpec,
    network: &Network<'_>,
) -> slopvac_plugins::index::IndexRead {
    IndexReader::new(cache, None, NOW).read(spec, network)
}

#[test]
fn a_fresh_extra_index_is_read_and_cached() {
    let (_server, source) = https_index(200, one().to_json().into_bytes());
    let dir = tempfile::tempdir().unwrap();
    let cache = IndexCache::new(dir.path());
    let client = online();
    let r = read(
        &cache,
        &IndexSpec::extra("acme", &source),
        &Network::Online(&client),
    );
    assert_eq!(
        (r.index(), r.notice(), r.cached_at()),
        (Some(&one()), None, None)
    );
    assert_eq!(
        cache.read("acme", &source, false).unwrap().fetched_at(),
        NOW
    );
}

fn bad_entry() -> Vec<u8> {
    one()
        .to_json()
        .replace("\"data\"", "\"other\"")
        .into_bytes()
}

#[rstest]
#[case::http_error(500, Vec::new())]
#[case::over_the_cap(200, vec![b' '; slopvac_plugins::index::MAX_INDEX_BYTES + 1])]
#[case::bad_entry(200, bad_entry())]
fn i20_a_failed_fetch_shows_the_cache_with_a_notice(#[case] status: u16, #[case] body: Vec<u8>) {
    let (_server, source) = https_index(status, body);
    let dir = tempfile::tempdir().unwrap();
    let cache = IndexCache::new(dir.path());
    cache.write("acme", &source, EARLIER, &one(), None).unwrap();
    let client = online();
    let r = read(
        &cache,
        &IndexSpec::extra("acme", &source),
        &Network::Online(&client),
    );
    assert_eq!(r.notice(), Some(IndexNotice::FetchFailed));
    assert_eq!(r.notice().unwrap().code(), "index-fetch-failed");
    assert_eq!((r.index(), r.cached_at()), (Some(&one()), Some(EARLIER)));
    let kept = cache.read("acme", &source, false).unwrap();
    assert_eq!(
        kept.fetched_at(),
        EARLIER,
        "a failed fetch never touches the cache"
    );
}

#[test]
fn a_failed_index_with_no_cache_adds_nothing() {
    let (_server, source) = https_index(404, Vec::new());
    let dir = tempfile::tempdir().unwrap();
    let client = online();
    let r = read(
        &IndexCache::new(dir.path()),
        &IndexSpec::extra("acme", &source),
        &Network::Online(&client),
    );
    assert_eq!(
        (r.index(), r.notice()),
        (None, Some(IndexNotice::FetchFailed))
    );
}

#[test]
fn i21_offline_reads_only_the_caches() {
    let dir = tempfile::tempdir().unwrap();
    let cache = IndexCache::new(dir.path());
    // Nothing listens here, so a connection attempt would fail the cached read.
    let (a, b) = ("https://127.0.0.1:9/a.json", "https://127.0.0.1:9/b.json");
    cache.write("one", a, EARLIER, &one(), None).unwrap();
    let r = read(&cache, &IndexSpec::extra("one", a), &Network::Offline);
    assert_eq!(
        (r.index(), r.notice(), r.cached_at()),
        (Some(&one()), None, Some(EARLIER))
    );
    let r = read(&cache, &IndexSpec::extra("two", b), &Network::Offline);
    assert_eq!(
        (r.index(), r.notice()),
        (None, Some(IndexNotice::OfflineNoCache))
    );
    assert_eq!(r.notice().unwrap().code(), "offline-network-needed");
}

#[test]
fn i22_an_extra_oci_index_ignores_a_signature_next_to_its_document() {
    let document = one().to_json().into_bytes();
    let layers = [
        (MEDIA_PLUGIN_INDEX, document.clone()),
        (MEDIA_STATEMENT, b"not a statement".to_vec()),
        (MEDIA_MINISIG, b"not a signature".to_vec()),
    ];
    let manifest = Manifest {
        schema_version: 2,
        media_type: Some(MEDIA_MANIFEST.into()),
        artifact_type: None,
        config: Descriptor::for_bytes("application/vnd.oci.empty.v1+json", b"{}"),
        layers: layers
            .iter()
            .map(|(m, b)| Descriptor::for_bytes(m, b))
            .collect(),
        subject: None,
        annotations: std::collections::BTreeMap::new(),
    };
    let body = serde_json::to_vec(&manifest).unwrap();
    let doc_digest = manifest.layers[0].digest.to_string();
    let server = Server::start(move |req| {
        if req.path.ends_with("/manifests/latest") {
            Response::new(200)
                .header("Content-Type", MEDIA_MANIFEST)
                .body(body.clone())
        } else if req.path.ends_with(&doc_digest) {
            Response::new(200).body(document.clone())
        } else {
            Response::new(404)
        }
    });
    let source = format!("oci://{}/acme/index", server.registry());
    let dir = tempfile::tempdir().unwrap();
    let client = online();
    let r = read(
        &IndexCache::new(dir.path()),
        &IndexSpec::extra("acme", &source),
        &Network::Online(&client),
    );
    assert_eq!((r.index(), r.notice()), (Some(&one()), None));
    let signature_reads = server
        .requests()
        .iter()
        .filter(|q| {
            q.path.contains("/blobs/") && !q.path.ends_with(&manifest.layers[0].digest.to_string())
        })
        .count();
    assert_eq!(signature_reads, 0, "the signature layers are never fetched");
}

/// A host that sends its headers and then `per_tick` body bytes every 100 ms, or none.
fn slow_host(per_tick: usize) -> String {
    let listener = TcpListener::bind("127.0.0.1:0").unwrap();
    let addr = listener.local_addr().unwrap();
    thread::spawn(move || {
        for conn in listener.incoming() {
            let Ok(mut conn) = conn else { continue };
            thread::spawn(move || {
                let mut reader = BufReader::new(conn.try_clone().unwrap());
                let mut line = String::new();
                while reader.read_line(&mut line).is_ok_and(|n| n > 2) {
                    line.clear();
                }
                let head = "HTTP/1.1 200 OK\r\nContent-Length: 1000000\r\n\r\n";
                if conn.write_all(head.as_bytes()).is_err() {
                    return;
                }
                let started = Instant::now();
                while started.elapsed() < Duration::from_secs(30) {
                    thread::sleep(Duration::from_millis(100));
                    if conn.write_all(&vec![b' '; per_tick]).is_err() {
                        return;
                    }
                }
            });
        }
    });
    format!("https://{addr}/index.json")
}

#[rstest]
#[case::stalls(0)]
#[case::trickles(1)]
fn i27_a_slow_index_is_a_failed_fetch_and_the_good_one_answers(#[case] per_tick: usize) {
    let slow = slow_host(per_tick);
    let (_server, good) = https_index(200, one().to_json().into_bytes());
    let dir = tempfile::tempdir().unwrap();
    let cache = IndexCache::new(dir.path());
    cache.write("slow", &slow, EARLIER, &one(), None).unwrap();
    let client = Client::with_recv_timeout_for_tests(Box::new(Anonymous), Duration::from_secs(1));
    let network = Network::Online(&client);
    let started = Instant::now();
    let reads = IndexReader::new(&cache, None, NOW).read_all(
        &[
            IndexSpec::extra("slow", &slow),
            IndexSpec::extra("good", &good),
        ],
        &network,
    );
    assert!(
        started.elapsed() < Duration::from_secs(20),
        "the body deadline cut it off"
    );
    assert_eq!(reads[0].notice(), Some(IndexNotice::FetchFailed));
    assert_eq!(reads[0].cached_at(), Some(EARLIER));
    assert_eq!((reads[1].index(), reads[1].notice()), (Some(&one()), None));
}
