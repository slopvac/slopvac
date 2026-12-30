//! Reading unsigned extra plugin indexes over the network and offline (plugin-index.md
//! section 9, conformance I20 to I22 and I27). The signed default index has its cases in
//! `index_signed.rs`, and the cache and the merge theirs in `index_cache.rs`.
#![allow(clippy::unwrap_used, reason = "test code: a panic is a failed test")]

use crate::log_capture;
use crate::oci_server;
use crate::plugins_output;

use std::io::{self, BufRead, BufReader, Write};
use std::net::TcpListener;
use std::os::unix::fs::PermissionsExt as _;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, mpsc};
use std::thread;
use std::time::Duration;

use oci_server::{RefusedHelper, Response, Server};
use rstest::rstest;
use slopvac_plugins::index::{
    Index, IndexCache, IndexNotice, IndexRead, IndexReader, IndexSpec, MAX_INDEX_BYTES,
    MEDIA_PLUGIN_INDEX,
};
use slopvac_plugins::oci::{Anonymous, Client, Descriptor, MEDIA_MANIFEST, Manifest, OciError};
use slopvac_plugins::revoke::Revocations;
use slopvac_plugins::sign::KeyPolicy;
use slopvac_plugins::sign::{MEDIA_MINISIG, MEDIA_STATEMENT};
use slopvac_plugins::sync::Network;
use slopvac_plugins::{
    Dirs, IndexSearch, Runner, command, run_json, run_with_notices, search_json,
    search_with_notices,
};
use std::path::Path;

const NOW: &str = "2026-12-01T10:00:00Z";
const EARLIER: &str = "2026-11-30T09:00:00Z";

/// A directory for a cache: the user's, closed to group and others, as the cache requires.
fn private_dir() -> tempfile::TempDir {
    tempfile::Builder::new()
        .permissions(std::fs::Permissions::from_mode(0o700))
        .tempdir()
        .unwrap()
}

/// A valid index with one entry.
fn one() -> Index {
    Index::parse(include_bytes!(
        "../../../../schemas/v3/conformance/plugin-index/valid/one-data-plugin.json"
    ))
    .unwrap()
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

fn read(cache: &IndexCache, spec: &IndexSpec, network: Network<'_>) -> IndexRead {
    IndexReader::new(cache, None, None, NOW).read(spec, &network)
}

#[test]
fn a_fresh_extra_index_is_read_and_cached() {
    let (_server, source) = https_index(200, one().to_json().into_bytes());
    let dir = private_dir();
    let cache = IndexCache::new(dir.path());
    let client = online();
    let r = read(
        &cache,
        &IndexSpec::extra("acme", &source),
        Network::Online(&client),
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

#[test]
fn a_failed_index_with_no_cache_adds_nothing() {
    let (_server, source) = https_index(404, Vec::new());
    let dir = private_dir();
    let client = online();
    let r = read(
        &IndexCache::new(dir.path()),
        &IndexSpec::extra("acme", &source),
        Network::Online(&client),
    );
    assert_eq!(
        (r.index(), r.notice()),
        (None, Some(IndexNotice::FetchFailed))
    );
}

/// An OCI artifact whose layers are `layers`, the first one the index document. Gives its
/// manifest and a registry handler that serves it at the tag `latest`.
fn oci_index(
    layers: &[(&str, Vec<u8>)],
) -> (
    Manifest,
    impl Fn(&oci_server::Request) -> Response + Send + Sync + 'static,
) {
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
    let document = layers[0].1.clone();
    let doc_digest = manifest.layers[0].digest.to_string();
    let handler = move |req: &oci_server::Request| {
        if req.path.ends_with("/manifests/latest") {
            Response::new(200)
                .header("Content-Type", MEDIA_MANIFEST)
                .body(body.clone())
        } else if req.path.ends_with(&doc_digest) {
            Response::new(200).body(document.clone())
        } else {
            Response::new(404)
        }
    };
    (manifest, handler)
}

/// Holds a slow host's connections open until released. The test owns it, and only the
/// owner releases on drop; host threads and the watchdog get a [`Gate`] that does not, so
/// a thread exiting never sets the flag the test reads.
#[derive(Default)]
struct Hold(Arc<AtomicBool>);

/// A handle to a [`Hold`] for other threads: it can read and release, and never releases on drop.
#[derive(Clone)]
struct Gate(Arc<AtomicBool>);

impl Hold {
    fn gate(&self) -> Gate {
        Gate(Arc::clone(&self.0))
    }

    fn release(&self) {
        self.0.store(true, Ordering::SeqCst);
    }

    fn released(&self) -> bool {
        self.0.load(Ordering::SeqCst)
    }
}

impl Gate {
    fn release(&self) {
        self.0.store(true, Ordering::SeqCst);
    }

    fn released(&self) -> bool {
        self.0.load(Ordering::SeqCst)
    }
}

impl Drop for Hold {
    fn drop(&mut self) {
        self.release();
    }
}

/// A host that sends its headers and then `per_tick` body bytes every 100 ms, or none,
/// and keeps the connection open until `hold` is released.
fn slow_host(per_tick: usize, hold: &Hold) -> String {
    let hold = hold.gate();
    let listener = TcpListener::bind("127.0.0.1:0").unwrap();
    let addr = listener.local_addr().unwrap();
    thread::spawn(move || {
        for conn in listener.incoming() {
            let Ok(mut conn) = conn else { continue };
            let hold = hold.clone();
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
                while !hold.released() {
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

// ---- what a refused extra index logs, and the download cap ----

#[test]
fn a_refused_extra_index_logs_no_text_from_its_document() {
    // An otherwise valid entry whose version is not semver: the reader's message quotes the
    // version, so a log of that message would carry the marker.
    let marker = "LEAKED-FROM-THE-DOCUMENT";
    let mut doc: serde_json::Value = serde_json::from_str(&one().to_json()).unwrap();
    doc["plugins"][0]["version"] = serde_json::Value::String(marker.to_owned());
    let body = doc.to_string();
    let (_server, source) = https_index(200, body.into_bytes());
    let dir = private_dir();
    let cache = IndexCache::new(dir.path());
    let capture = log_capture::Capture::default();
    // Other tests in this binary hit the same callsites on their own threads, with no
    // subscriber. While the capture is the only live dispatcher, tracing caches the interest
    // that such a thread computes for every thread; a second one makes each event ask.
    let _second = tracing::Dispatch::new(tracing::subscriber::NoSubscriber::default());
    let r = tracing::subscriber::with_default(capture.clone(), || {
        read(
            &cache,
            &IndexSpec::extra("acme", &source),
            Network::Online(&online()),
        )
    });
    assert_eq!(r.notice(), Some(IndexNotice::FetchFailed));
    let events = capture.events();
    assert!(!events.is_empty(), "the refusal is logged");
    for (_, fields) in events {
        for (name, value) in fields {
            assert!(!value.contains(marker), "{name} = {value}");
        }
    }
}

/// A sink that counts what it is given and keeps none of it.
#[derive(Default)]
struct Counted(usize);

impl Write for Counted {
    fn write(&mut self, buf: &[u8]) -> io::Result<usize> {
        self.0 += buf.len();
        Ok(buf.len())
    }
    fn flush(&mut self) -> io::Result<()> {
        Ok(())
    }
}

#[test]
fn a_download_whose_content_length_is_over_the_cap_is_refused_before_its_body() {
    let (_server, url) = https_index(200, vec![b' '; 4097]);
    let mut sink = Counted::default();
    let err = online().download(&url, 4096, &mut sink).unwrap_err();
    assert!(matches!(err, OciError::TooLarge { .. }), "{err:?}");
    assert_eq!(sink.0, 0, "no byte of the body reaches the sink");
}

/// A host that sends `len` bytes with no `Content-Length` and then closes.
fn unsized_host(len: usize) -> String {
    let listener = TcpListener::bind("127.0.0.1:0").unwrap();
    let addr = listener.local_addr().unwrap();
    thread::spawn(move || {
        for conn in listener.incoming() {
            let Ok(mut conn) = conn else { continue };
            let mut reader = BufReader::new(conn.try_clone().unwrap());
            let mut line = String::new();
            while reader.read_line(&mut line).is_ok_and(|n| n > 2) {
                line.clear();
            }
            let head = "HTTP/1.1 200 OK\r\nConnection: close\r\n\r\n";
            let _ = conn.write_all(head.as_bytes());
            let _ = conn.write_all(&vec![b' '; len]);
        }
    });
    format!("https://{addr}/index.json")
}

#[test]
fn an_unsized_download_over_the_cap_never_gives_the_sink_more_than_the_cap() {
    let url = unsized_host(64 * 1024);
    let mut sink = Counted::default();
    let err = online().download(&url, 4096, &mut sink).unwrap_err();
    assert!(matches!(err, OciError::TooLarge { .. }), "{err:?}");
    assert!(sink.0 <= 4096, "the sink got {} bytes", sink.0);
    let mut buf = Vec::new();
    let _ = online().download(&url, 4096, &mut buf);
    assert!(
        buf.len() <= 4096 && buf.capacity() <= 8192,
        "{} of {}",
        buf.len(),
        buf.capacity()
    );
}

#[test]
fn an_unsized_download_at_the_cap_is_accepted() {
    let url = unsized_host(4096);
    let mut sink = Counted::default();
    online().download(&url, 4096, &mut sink).unwrap();
    assert_eq!(sink.0, 4096);
}

#[test]
fn a_fallback_that_cannot_take_the_cache_lock_shows_no_cache() {
    let (_server, source) = https_index(500, Vec::new());
    let dir = private_dir();
    let cache = IndexCache::new(dir.path());
    cache.write("acme", &source, EARLIER, &one()).unwrap();
    let lock = dir.path().join(".lock");
    std::fs::remove_file(&lock).unwrap();
    std::fs::create_dir(&lock).unwrap();
    let r = read(
        &cache,
        &IndexSpec::extra("acme", &source),
        Network::Online(&online()),
    );
    assert_eq!(
        (r.index(), r.notice()),
        (None, Some(IndexNotice::FetchFailed))
    );
}

// ---- the credential helper notice of a search (policies.md, section 3.5) ----

#[test]
fn a_search_whose_refused_helper_falls_back_to_anonymous_access_prints_one_notice_and_exits_0() {
    let (_, handler) = oci_index(&[(MEDIA_PLUGIN_INDEX, one().to_json().into_bytes())]);
    let server = Server::start(oci_server::with_auth("reg", None, handler));
    let source = format!("oci://{}/acme/index", server.registry());
    let dir = private_dir();
    let client = Client::with_loopback_http_for_tests(Box::new(RefusedHelper("<external>/bin")));
    let search = IndexSearch::new(
        Network::Online(&client),
        None,
        None,
        vec![IndexSpec::extra("acme", &source)],
        Some(IndexCache::new(dir.path())),
        NOW,
    );
    let matches = command()
        .try_get_matches_from(["plugins", "search", "acme"])
        .unwrap();
    let (_, m) = matches.subcommand().unwrap();
    let (mut out, mut notices) = (Vec::new(), Vec::new());
    let code = search_with_notices(&search, m, &mut out, &mut notices).unwrap();
    let (out, notices) = (
        String::from_utf8(out).unwrap(),
        String::from_utf8(notices).unwrap(),
    );
    assert_eq!(code, 0, "{out}{notices}");
    assert!(out.contains("acme/acme-style 1.2.0"), "{out}");
    assert!(!out.contains("notice["), "{out}");
    let lines: Vec<&str> = notices.lines().collect();
    assert_eq!(lines.len(), 1, "{notices}");
    assert!(
        lines[0].starts_with("notice[credential-helper-anonymous]: "),
        "{notices}"
    );
    assert!(lines[0].contains(&server.registry()), "{notices}");
}

/// A runner over `client` that searches the one extra index `acme` at `source`, with its cache
/// in `cache` and its state in `state`.
fn search_runner<'a>(
    client: &'a Client,
    policy: &'a KeyPolicy,
    revocations: &'a Revocations,
    source: &str,
    cache: &Path,
    state: &Path,
) -> Runner<'a> {
    let dirs = Dirs::new(
        state.join("project"),
        state.join("store"),
        state.join("state"),
    );
    Runner::new(dirs, Network::Online(client), policy, revocations, NOW)
        .with_indexes(vec![IndexSpec::extra("acme", source)])
        .with_index_cache(IndexCache::new(cache))
}

/// The revocations of a runner whose list is never read: no default index is selected.
fn unused_revocations(state: &Path) -> Revocations {
    let source =
        slopvac_plugins::oci::Reference::parse(slopvac_plugins::revoke::DEFAULT_SOURCE).unwrap();
    Revocations::new(state.join("state"), Vec::new(), source, NOW).unwrap()
}

/// `plugins search --format json` through the command dispatch, with the same refused helper:
/// the listing is in `result`, and the fallback is one `credential-helper-anonymous` notice of
/// the document. Neither standard output nor the notice stream of the text dispatch carries a
/// `notice[` line, and the text dispatch of the same search prints exactly one there.
#[test]
fn a_json_search_whose_refused_helper_falls_back_to_anonymous_access_holds_one_notice() {
    let (_, handler) = oci_index(&[(MEDIA_PLUGIN_INDEX, one().to_json().into_bytes())]);
    let server = Server::start(oci_server::with_auth("reg", None, handler));
    let source = format!("oci://{}/acme/index", server.registry());
    let (cache, state) = (private_dir(), private_dir());
    let client = Client::with_loopback_http_for_tests(Box::new(RefusedHelper("<external>/bin")));
    let (policy, revocations) = (KeyPolicy::default(), unused_revocations(state.path()));
    let runner = search_runner(
        &client,
        &policy,
        &revocations,
        &source,
        cache.path(),
        state.path(),
    );
    let matches = command()
        .try_get_matches_from(["plugins", "search", "acme"])
        .unwrap();
    let mut out = Vec::new();
    let code = run_json(&matches, &runner, &mut out, str::to_owned).unwrap();
    let out = String::from_utf8(out).unwrap();
    assert_eq!(code, 0, "{out}");
    assert!(!out.contains("notice["), "{out}");
    let doc = plugins_output::document(&out);
    assert_eq!(doc["command"], "search");
    let listing = &doc["result"]["listings"][0];
    assert_eq!(listing["namespace"], "acme", "{out}");
    assert_eq!(listing["id"], "acme-style", "{out}");
    assert_eq!(listing["version"], "1.2.0", "{out}");
    assert_eq!(
        listing["listed_by"],
        serde_json::json!([{ "index": "acme" }]),
        "{out}"
    );
    assert_eq!(
        plugins_output::notice_codes(&doc),
        ["credential-helper-anonymous"]
    );
    let message = doc["notices"][0]["message"].as_str().unwrap();
    assert!(message.contains(&server.registry()), "{message}");

    // The binary's search entry gives the same document.
    let search = IndexSearch::new(
        Network::Online(&client),
        None,
        None,
        vec![IndexSpec::extra("acme", &source)],
        Some(IndexCache::new(cache.path())),
        NOW,
    );
    let (_, m) = matches.subcommand().unwrap();
    let mut direct = Vec::new();
    search_json(&search, m, &mut direct, str::to_owned).unwrap();
    let direct = plugins_output::document(&String::from_utf8(direct).unwrap());
    assert_eq!(direct["result"], doc["result"]);

    // The text dispatch of the same search writes the notice line on the notice stream, which
    // the JSON dispatch has no use for.
    let (mut text, mut notices) = (Vec::new(), Vec::new());
    run_with_notices(&matches, &runner, &mut text, &mut notices).unwrap();
    let (text, notices) = (
        String::from_utf8(text).unwrap(),
        String::from_utf8(notices).unwrap(),
    );
    assert!(!text.contains("notice["), "{text}");
    assert_eq!(notices.lines().count(), 1, "{notices}");
}

/// A listing whose source carries a credential in its query or fragment shows the source
/// without them in the document, and a Git source keeps its commit pin.
#[rstest]
#[case::oci_query_and_fragment(
    "oci://ghcr.io/acme/style?token=SECRET-Q#SECRET-F",
    "oci://ghcr.io/acme/style"
)]
#[case::git_query(
    "git+https://example.com/acme/style.git?token=SECRET-Q@0123456789abcdef0123456789abcdef01234567",
    "git+https://example.com/acme/style.git@0123456789abcdef0123456789abcdef01234567"
)]
fn a_json_search_shows_no_credential_from_a_source_query_or_fragment(
    #[case] listed: &str,
    #[case] shown: &str,
) {
    let text = one()
        .to_json()
        .replace("oci://ghcr.io/acme/slopvac-plugin-acme-style", listed);
    assert!(
        Index::parse(text.as_bytes()).is_ok(),
        "the index accepts {listed}"
    );
    let (_, handler) = oci_index(&[(MEDIA_PLUGIN_INDEX, text.into_bytes())]);
    let server = Server::start(handler);
    let source = format!("oci://{}/acme/index", server.registry());
    let dir = private_dir();
    let client = online();
    let search = IndexSearch::new(
        Network::Online(&client),
        None,
        None,
        vec![IndexSpec::extra("acme", &source)],
        Some(IndexCache::new(dir.path())),
        NOW,
    );
    let matches = command()
        .try_get_matches_from(["plugins", "search", "acme"])
        .unwrap();
    let (_, m) = matches.subcommand().unwrap();
    let mut out = Vec::new();
    search_json(&search, m, &mut out, str::to_owned).unwrap();
    let out = String::from_utf8(out).unwrap();
    assert!(!out.contains("SECRET"), "{out}");
    let doc = plugins_output::document(&out);
    assert_eq!(doc["result"]["listings"][0]["source"], shown, "{out}");
}

mod conformance {
    use super::*;

    /// Contract case I20 (docs/contract/plugin-index.md).
    #[rstest]
    #[case::http_error(500, Vec::new())]
    #[case::over_the_cap(200, vec![b' '; MAX_INDEX_BYTES + 1])]
    #[case::bad_entry(200, bad_entry())]
    fn i20_a_failed_fetch_shows_the_cache_with_a_notice(
        #[case] status: u16,
        #[case] body: Vec<u8>,
    ) {
        let (_server, source) = https_index(status, body);
        let dir = private_dir();
        let cache = IndexCache::new(dir.path());
        cache.write("acme", &source, EARLIER, &one()).unwrap();
        let client = online();
        let r = read(
            &cache,
            &IndexSpec::extra("acme", &source),
            Network::Online(&client),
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

    /// Contract case I21 (docs/contract/plugin-index.md).
    #[test]
    fn i21_offline_reads_only_the_caches() {
        let dir = private_dir();
        let cache = IndexCache::new(dir.path());
        // Nothing listens here, so a connection attempt would fail the cached read.
        let (a, b) = ("https://127.0.0.1:9/a.json", "https://127.0.0.1:9/b.json");
        cache.write("one", a, EARLIER, &one()).unwrap();
        let r = read(&cache, &IndexSpec::extra("one", a), Network::Offline);
        assert_eq!(
            (r.index(), r.notice(), r.cached_at()),
            (Some(&one()), None, Some(EARLIER))
        );
        let r = read(&cache, &IndexSpec::extra("two", b), Network::Offline);
        assert_eq!(
            (r.index(), r.notice()),
            (None, Some(IndexNotice::OfflineNoCache))
        );
        assert_eq!(r.notice().unwrap().code(), "offline-network-needed");
    }

    /// Contract case I22 (docs/contract/plugin-index.md).
    #[test]
    fn i22_an_extra_oci_index_ignores_a_signature_next_to_its_document() {
        let document = one().to_json().into_bytes();
        let layers = [
            (MEDIA_PLUGIN_INDEX, document),
            (MEDIA_STATEMENT, b"not a statement".to_vec()),
            (MEDIA_MINISIG, b"not a signature".to_vec()),
        ];
        let (manifest, handler) = oci_index(&layers);
        let server = Server::start(handler);
        let source = format!("oci://{}/acme/index", server.registry());
        let dir = private_dir();
        let client = online();
        let r = read(
            &IndexCache::new(dir.path()),
            &IndexSpec::extra("acme", &source),
            Network::Online(&client),
        );
        assert_eq!((r.index(), r.notice()), (Some(&one()), None));
        let signature_reads = server
            .requests()
            .iter()
            .filter(|q| {
                q.path.contains("/blobs/")
                    && !q.path.ends_with(&manifest.layers[0].digest.to_string())
            })
            .count();
        assert_eq!(signature_reads, 0, "the signature layers are never fetched");
    }

    /// Contract case I27 (docs/contract/plugin-index.md).
    #[rstest]
    #[case::stalls(0)]
    #[case::trickles(1)]
    fn nightly_i27_a_slow_index_is_a_failed_fetch_and_the_good_one_answers(
        #[case] per_tick: usize,
    ) {
        let hold = Hold::default();
        let slow = slow_host(per_tick, &hold);
        let (_server, good) = https_index(200, one().to_json().into_bytes());
        let dir = private_dir();
        let cache = IndexCache::new(dir.path());
        cache.write("slow", &slow, EARLIER, &one()).unwrap();
        let client =
            Client::with_recv_timeout_for_tests(Box::new(Anonymous), Duration::from_secs(1));
        let network = Network::Online(&client);
        // The host holds its connection until released, so only the client's own
        // deadline can end the fetch. The watchdog bounds a hang, then releases.
        let (done, stop) = mpsc::channel::<()>();
        let watchdog = {
            let hold = hold.gate();
            thread::spawn(move || {
                let hung = stop.recv_timeout(Duration::from_secs(30)).is_err();
                if hung {
                    hold.release();
                }
                hung
            })
        };
        let reads = IndexReader::new(&cache, None, None, NOW).read_all(
            &[
                IndexSpec::extra("slow", &slow),
                IndexSpec::extra("good", &good),
            ],
            &network,
        );
        let released_early = hold.released();
        let _ = done.send(());
        assert!(
            !watchdog.join().unwrap(),
            "hung: the fetch outlasted its deadline"
        );
        assert!(
            !released_early,
            "the host was released before the fetch failed"
        );
        hold.release();
        assert_eq!(reads[0].notice(), Some(IndexNotice::FetchFailed));
        assert_eq!(reads[0].cached_at(), Some(EARLIER));
        assert_eq!((reads[1].index(), reads[1].notice()), (Some(&one()), None));
    }
}
