//! `slopvac self update` through the public `Runtime` interface, with an injected fetcher.
#![allow(clippy::unwrap_used, reason = "test code: a panic is a failed test")]

use std::collections::{BTreeMap, HashMap};
use std::path::Path;
use std::sync::Arc;
use std::sync::atomic::{AtomicUsize, Ordering};

use slopvac_update::command::{self, Runtime, Supported};
use slopvac_update::fetch::{FetchError, Fetcher};
use slopvac_update::install;
use slopvac_update::verify::{
    ArtifactVerifier, MinisignVerifier, ReleaseFile, ReleaseVerifier, VerifyError,
};

const LATEST: &str = "https://api.github.com/repos/slopvac/slopvac/releases/latest";
const RELEASES: &str = "https://api.github.com/repos/slopvac/slopvac/releases?per_page=100";
const BASE: &str = "https://example.test/dl";
/// The variable that locates the per-user config directory (receipts) on this platform.
const CONFIG_HOME_VAR: &str = if cfg!(windows) {
    "LOCALAPPDATA"
} else {
    "XDG_CONFIG_HOME"
};
const TARGET: &str = "aarch64-apple-darwin";

struct Server {
    files: HashMap<String, Vec<u8>>,
    hits: AtomicUsize,
}

impl Fetcher for Server {
    fn get(&self, url: &str, _limit: u64) -> Result<Vec<u8>, FetchError> {
        self.hits.fetch_add(1, Ordering::SeqCst);
        self.files
            .get(url)
            .cloned()
            .ok_or_else(|| FetchError::Network(format!("404 {url}")))
    }
}

struct Fixed(Result<(), VerifyError>);
impl ArtifactVerifier for Fixed {
    fn verify(&self, _: &[u8], _: &[u8], _: &ReleaseFile<'_>) -> Result<(), VerifyError> {
        self.0.clone()
    }
}

fn archive(binary: &[u8]) -> Vec<u8> {
    let mut b = tar::Builder::new(Vec::new());
    let mut h = tar::Header::new_gnu();
    h.set_size(binary.len() as u64);
    h.set_mode(0o755);
    h.set_cksum();
    b.append_data(&mut h, "slopvac-aarch64-apple-darwin/slopvac", binary)
        .unwrap();
    let mut gz = flate2::write::GzEncoder::new(Vec::new(), flate2::Compression::fast());
    std::io::Write::write_all(&mut gz, &b.into_inner().unwrap()).unwrap();
    gz.finish().unwrap()
}

fn server(latest: &str) -> Arc<Server> {
    let url = format!("{BASE}/v{latest}/slopvac-{TARGET}.tar.gz");
    Arc::new(Server {
        files: HashMap::from([
            (
                LATEST.to_owned(),
                format!(r#"{{"tag_name":"v{latest}","draft":false,"prerelease":false}}"#)
                    .into_bytes(),
            ),
            (format!("{url}.minisig"), b"sig".to_vec()),
            (url, archive(b"new binary")),
        ]),
        hits: AtomicUsize::new(0),
    })
}

struct Fixture {
    dir: tempfile::TempDir,
    exe: std::path::PathBuf,
}

/// An installer-managed install: a receipt that names the install prefix.
fn installed() -> Fixture {
    installed_under(false)
}

/// An installer-managed install whose receipt names the prefix through a symlink when `linked`.
/// The fixture's `exe` is the resolved path, as the running binary sees itself.
fn installed_under(linked: bool) -> Fixture {
    let dir = tempfile::tempdir().unwrap();
    let real = std::fs::canonicalize(dir.path())
        .unwrap()
        .join("home/.cargo");
    std::fs::create_dir_all(real.join("bin")).unwrap();
    let prefix = if linked {
        let link = dir.path().join("link");
        link_dir(&real, &link);
        link
    } else {
        real.clone()
    };
    let exe = real.join("bin/slopvac");
    std::fs::write(&exe, b"old binary").unwrap();
    // An executable mode, so an update that reset it to 0644 would show in the snapshots.
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;
        std::fs::set_permissions(&exe, std::fs::Permissions::from_mode(0o755)).unwrap();
    }
    let cfg = dir.path().join("cfg/slopvac");
    std::fs::create_dir_all(&cfg).unwrap();
    let receipt = serde_json::json!({
        "binaries": ["slopvac"],
        "install_layout": "cargo-home",
        "install_prefix": prefix,
        "source": {"app_name": "slopvac", "owner": "slopvac", "name": "slopvac", "release_type": "github"},
    });
    std::fs::write(cfg.join("slopvac-receipt.json"), receipt.to_string()).unwrap();
    Fixture { dir, exe }
}

#[cfg(unix)]
fn link_dir(target: &Path, link: &Path) {
    std::os::unix::fs::symlink(target, link).unwrap();
}

#[cfg(windows)]
fn link_dir(target: &Path, link: &Path) {
    std::os::windows::fs::symlink_dir(target, link).unwrap();
}

fn runtime(fx: &Fixture, server: Arc<Server>, verifier: Box<dyn ArtifactVerifier>) -> Runtime {
    let cfg = fx.dir.path().join("cfg").display().to_string();
    let cache = fx.dir.path().join("cache").display().to_string();
    let var = Box::new(move |k: &str| match k {
        k if k == CONFIG_HOME_VAR => Some(cfg.clone()),
        "SLOPVAC_CACHE_DIR" => Some(cache.clone()),
        _ => None,
    });
    let mut rt = Runtime::with_var(false, "3.0.0", None, var);
    rt.exe.clone_from(&fx.exe);
    rt.fetcher = server;
    rt.verifier = verifier;
    BASE.clone_into(&mut rt.download_base);
    rt.target = Some(TARGET);
    rt.now = 5_000;
    rt
}

fn update(rt: &Runtime) -> Result<String, command::Failure> {
    let matches = command::command().get_matches_from(["self", "update"]);
    command::run(&matches, rt)
}

fn content(path: &Path) -> Vec<u8> {
    std::fs::read(path).unwrap()
}

/// The installed binary's bytes and permissions, taken before an update attempt.
struct Snapshot {
    bytes: Vec<u8>,
    permissions: std::fs::Permissions,
}

fn snapshot(fx: &Fixture) -> Snapshot {
    Snapshot {
        bytes: content(&fx.exe),
        permissions: std::fs::metadata(&fx.exe).unwrap().permissions(),
    }
}

/// The binary is byte for byte what `before` recorded, with the same mode.
fn assert_binary_unchanged(fx: &Fixture, before: &Snapshot) {
    assert_eq!(content(&fx.exe), before.bytes, "the binary's bytes changed");
    assert_eq!(
        std::fs::metadata(&fx.exe).unwrap().permissions(),
        before.permissions,
        "the binary's mode changed"
    );
}

/// A runtime whose variable `bad` is set but not valid UTF-8, and whose other variables point
/// at the fixture.
fn runtime_with_bad_var(fx: &Fixture, bad: &'static str, server: Arc<Server>) -> Runtime {
    let cfg = fx.dir.path().join("cfg").display().to_string();
    let lookup = Box::new(move |k: &str| {
        if k == bad {
            Err(std::env::VarError::NotUnicode(std::ffi::OsString::from(
                "x",
            )))
        } else if k == CONFIG_HOME_VAR {
            Ok(cfg.clone())
        } else if k == "HOME" {
            Ok("/home/u".to_owned())
        } else {
            Err(std::env::VarError::NotPresent)
        }
    });
    let mut rt = Runtime::with_lookup(false, "3.0.0", None, lookup);
    rt.exe.clone_from(&fx.exe);
    rt.fetcher = server;
    rt.verifier = Box::new(Fixed(Ok(())));
    BASE.clone_into(&mut rt.download_base);
    rt.target = Some(TARGET);
    rt
}

#[cfg(not(windows))]
#[rstest::rstest]
#[case("SLOPVAC_CACHE_DIR")]
#[case("XDG_CACHE_HOME")]
#[case("HOME")]
fn self_update_refuses_a_cache_variable_that_is_not_utf8(#[case] bad: &'static str) {
    let fx = installed();
    let before = snapshot(&fx);
    let server = server("3.1.0");
    let err = update(&runtime_with_bad_var(&fx, bad, Arc::clone(&server))).unwrap_err();
    assert_eq!(err.code, "self-update-failed");
    assert!(err.message.contains(bad), "{}", err.message);
    assert_eq!(
        server.hits.load(Ordering::SeqCst),
        0,
        "the refusal came after a fetch"
    );
    assert_binary_unchanged(&fx, &before);
}

/// A cache entry that says 99.0.0 is out, stamped far ahead so it counts as fresh.
#[cfg(not(windows))]
fn seed_fallback_cache(dir: &Path) {
    std::fs::create_dir_all(dir.join("slopvac")).unwrap();
    std::fs::write(
        dir.join("slopvac/update-check.json"),
        r#"{"checked_at":4102444800,"latest":"99.0.0"}"#,
    )
    .unwrap();
}

/// A runtime whose `SLOPVAC_CACHE_DIR` is not UTF-8 and whose `XDG_CACHE_HOME` holds a fresh
/// entry, or a runtime that reads that same entry when `bad` is false.
#[cfg(not(windows))]
fn notice_runtime(fallback: &Path, bad: bool, server: Arc<Server>) -> Runtime {
    let fallback = fallback.display().to_string();
    let lookup = Box::new(move |k: &str| match k {
        "SLOPVAC_CACHE_DIR" if bad => Err(std::env::VarError::NotUnicode(
            std::ffi::OsString::from("x"),
        )),
        "XDG_CACHE_HOME" => Ok(fallback.clone()),
        _ => Err(std::env::VarError::NotPresent),
    });
    let mut rt = Runtime::with_lookup(false, "3.0.0", None, lookup);
    rt.fetcher = server;
    rt
}

#[cfg(not(windows))]
#[test]
fn the_notice_stays_silent_and_reads_no_fallback_for_a_cache_variable_that_is_not_utf8() {
    let dir = tempfile::tempdir().unwrap();
    seed_fallback_cache(dir.path());
    // Control: without the bad variable the seeded entry is read and noticed.
    let control = server("3.1.0");
    let noticed = notice_runtime(dir.path(), false, Arc::clone(&control)).notice(Some("lint"));
    assert!(noticed.is_some(), "the seeded cache must produce a notice");
    let server = server("3.1.0");
    let rt = notice_runtime(dir.path(), true, Arc::clone(&server));
    assert!(rt.notice(Some("lint")).is_none());
    assert_eq!(server.hits.load(Ordering::SeqCst), 0);
}

#[test]
fn installer_install_updates_after_verification() {
    let fx = installed();
    let rt = runtime(&fx, server("3.1.0"), Box::new(Fixed(Ok(()))));
    let out = update(&rt).unwrap();
    assert_eq!(out, "Updated slopvac 3.0.0 to 3.1.0.\n");
    assert_eq!(content(&fx.exe), b"new binary");
    // The answer is cached, so the next notice needs no request.
    assert_eq!(rt.cache.as_ref().unwrap().read().unwrap().latest, "3.1.0");
}

/// A receipt that names the install prefix through a symlink owns the resolved binary for both
/// `self update` and the upgrade advice, which names `self update` only for a binary that
/// `self update` accepts.
#[cfg(unix)]
#[test]
fn a_receipt_with_a_symlinked_prefix_updates_and_gets_the_self_update_advice() {
    let fx = installed_under(true);
    let cfg = fx.dir.path().join("cfg").display().to_string();
    let path = fx.dir.path().join("link/bin").display().to_string();
    let var = move |k: &str| match k {
        k if k == CONFIG_HOME_VAR => Some(cfg.clone()),
        "PATH" => Some(path.clone()),
        _ => None,
    };
    assert_eq!(
        install::upgrade_advice(&fx.exe, fx.dir.path(), &var),
        install::UpgradeAdvice::Command("slopvac self update".to_owned())
    );
    let rt = runtime(&fx, server("3.1.0"), Box::new(Fixed(Ok(()))));
    assert_eq!(update(&rt).unwrap(), "Updated slopvac 3.0.0 to 3.1.0.\n");
    assert_eq!(content(&fx.exe), b"new binary");
}

#[test]
fn tm32_verifier_rejection_leaves_the_binary_untouched() {
    let fx = installed();
    let before = snapshot(&fx);
    let rt = runtime(
        &fx,
        server("3.1.0"),
        Box::new(Fixed(Err(VerifyError::Rejected))),
    );
    let err = update(&rt).unwrap_err();
    assert_eq!(err.code, "update-verification-failed");
    assert_binary_unchanged(&fx, &before);
}

/// A server whose archive carries `payload`, with `signature` as its `.minisig`.
fn signed_server(payload: &[u8], signature: &str) -> Arc<Server> {
    signed_server_bytes(&archive(payload), signature)
}

/// A server whose archive is `archive_bytes` verbatim (already a finished `.tar.gz`, not a
/// payload to wrap), with `signature` as its `.minisig`.
fn signed_server_bytes(archive_bytes: &[u8], signature: &str) -> Arc<Server> {
    let url = format!("{BASE}/v3.1.0/slopvac-{TARGET}.tar.gz");
    Arc::new(Server {
        files: HashMap::from([
            (
                LATEST.to_owned(),
                br#"{"tag_name":"v3.1.0","draft":false,"prerelease":false}"#.to_vec(),
            ),
            (format!("{url}.minisig"), signature.as_bytes().to_vec()),
            (url, archive_bytes.to_vec()),
        ]),
        hits: AtomicUsize::new(0),
    })
}

/// Sign like release CI: prehashed, with `comment` as the trusted comment.
fn sign_with(keys: &minisign::KeyPair, bytes: &[u8], comment: Option<&str>) -> String {
    minisign::sign(None, &keys.sk, std::io::Cursor::new(bytes), comment, None)
        .unwrap()
        .to_string()
}

fn comment(target: &str, version: &str) -> String {
    ReleaseFile {
        name: &format!("slopvac-{target}.tar.gz"),
        version,
    }
    .trusted_comment()
}

/// The comment release CI writes for the archive this test requests.
fn sign(keys: &minisign::KeyPair, bytes: &[u8]) -> String {
    sign_with(keys, bytes, Some(&comment(TARGET, "3.1.0")))
}

/// Run `self update` against a verifier with `keys` and a server that serves `signature`.
fn update_with_signature(keys: &minisign::KeyPair, signature: &str) -> (Fixture, Snapshot, String) {
    let fx = installed();
    let before = snapshot(&fx);
    let verifier = MinisignVerifier::from_base64(&keys.pk.to_base64()).unwrap();
    let rt = runtime(
        &fx,
        signed_server(b"new binary", signature),
        Box::new(verifier),
    );
    let code = update(&rt).map_or_else(|f| f.code.to_owned(), |_| "ok".to_owned());
    (fx, before, code)
}

#[test]
fn archive_signed_by_the_verifier_key_is_installed() {
    let keys = minisign::KeyPair::generate_unencrypted_keypair().unwrap();
    let fx = installed();
    let sig = sign(&keys, &archive(b"new binary"));
    let verifier = MinisignVerifier::from_base64(&keys.pk.to_base64()).unwrap();
    let rt = runtime(&fx, signed_server(b"new binary", &sig), Box::new(verifier));
    update(&rt).unwrap();
    assert_eq!(content(&fx.exe), b"new binary");
}

#[test]
fn tm32_tampered_archive_fails_closed() {
    let keys = minisign::KeyPair::generate_unencrypted_keypair().unwrap();
    let fx = installed();
    let before = snapshot(&fx);
    // The signature covers the honest archive; the server delivers different bytes.
    let sig = sign(&keys, &archive(b"new binary"));
    let verifier = MinisignVerifier::from_base64(&keys.pk.to_base64()).unwrap();
    let rt = runtime(&fx, signed_server(b"evil binary", &sig), Box::new(verifier));
    let err = update(&rt).unwrap_err();
    assert_eq!(err.code, "update-verification-failed");
    assert_binary_unchanged(&fx, &before);
}

#[test]
fn tm32_an_older_signed_release_served_at_the_new_url_fails_closed() {
    let keys = minisign::KeyPair::generate_unencrypted_keypair().unwrap();
    // Genuine bytes, genuine key, but signed as the 3.0.9 release.
    let sig = sign_with(
        &keys,
        &archive(b"new binary"),
        Some(&comment(TARGET, "3.0.9")),
    );
    let (fx, before, code) = update_with_signature(&keys, &sig);
    assert_eq!(code, "update-verification-failed");
    assert_binary_unchanged(&fx, &before);
}

#[test]
fn tm32_another_targets_signed_archive_served_for_this_target_fails_closed() {
    let keys = minisign::KeyPair::generate_unencrypted_keypair().unwrap();
    let sig = sign_with(
        &keys,
        &archive(b"new binary"),
        Some(&comment("x86_64-unknown-linux-gnu", "3.1.0")),
    );
    let (fx, before, code) = update_with_signature(&keys, &sig);
    assert_eq!(code, "update-verification-failed");
    assert_binary_unchanged(&fx, &before);
}

#[test]
fn tm32_a_signature_without_the_release_trusted_comment_fails_closed() {
    let keys = minisign::KeyPair::generate_unencrypted_keypair().unwrap();
    let sig = sign_with(&keys, &archive(b"new binary"), None);
    let (fx, before, code) = update_with_signature(&keys, &sig);
    assert_eq!(code, "update-verification-failed");
    assert_binary_unchanged(&fx, &before);
}

#[test]
fn tm32_release_key_rejects_an_archive_signed_by_another_key() {
    let other = minisign::KeyPair::generate_unencrypted_keypair().unwrap();
    let fx = installed();
    let before = snapshot(&fx);
    let sig = sign(&other, &archive(b"new binary"));
    let rt = runtime(
        &fx,
        signed_server(b"new binary", &sig),
        Box::new(ReleaseVerifier::default()),
    );
    let err = update(&rt).unwrap_err();
    assert_eq!(err.code, "update-verification-failed");
    assert_binary_unchanged(&fx, &before);
}

/// All entries directly beside `exe`, sorted.
fn sibling_entries(exe: &Path) -> Vec<std::ffi::OsString> {
    let mut names: Vec<_> = std::fs::read_dir(exe.parent().unwrap())
        .unwrap()
        .map(|entry| entry.unwrap().file_name())
        .collect();
    names.sort();
    names
}

/// Serves a bad signature that would still pass the release-identity checks (the trusted
/// comment's name and version), so only the hash check can catch it. Returns the bytes the
/// server serves as the archive, and the `.minisig` text served beside it.
type BadSignature = fn(&minisign::KeyPair) -> (Vec<u8>, String);

/// TM-32, case one: a signature the release key made over the honest archive, with a different
/// archive served under it. The trusted comment is genuine; only the served bytes are not what
/// it covers.
fn signature_over_different_bytes(keys: &minisign::KeyPair) -> (Vec<u8>, String) {
    let sig = sign(keys, &archive(b"new binary"));
    (archive(b"evil binary"), sig)
}

/// TM-32, case two: the exact archive the signature covers, with its last byte flipped. The
/// signature is genuine for the untampered bytes; only the one changed byte is wrong.
fn right_archive_one_tampered_byte(keys: &minisign::KeyPair) -> (Vec<u8>, String) {
    let signed = archive(b"new binary");
    let sig = sign(keys, &signed);
    let mut served = signed;
    let last = served.len() - 1;
    served[last] ^= 0x01;
    (served, sig)
}

/// TM-32 (`docs/contract/threat-model.md`): a release archive with a bad signature leaves
/// `self update` failing closed on the verification code, the installed binary byte for byte as
/// it was, and no temporary or backup file beside it (only the ever-present update lock, which
/// every attempt leaves whether it succeeds or fails).
#[rstest::rstest]
#[case::signature_over_different_bytes(signature_over_different_bytes)]
#[case::right_archive_one_tampered_byte(right_archive_one_tampered_byte)]
fn tm32_bad_signature_leaves_binary_and_its_directory_untouched(#[case] build: BadSignature) {
    let keys = minisign::KeyPair::generate_unencrypted_keypair().unwrap();
    let fx = installed();
    let before = sibling_entries(&fx.exe);
    let binary = snapshot(&fx);
    let (served, sig) = build(&keys);
    let verifier = MinisignVerifier::from_base64(&keys.pk.to_base64()).unwrap();
    let rt = runtime(&fx, signed_server_bytes(&served, &sig), Box::new(verifier));

    let err = update(&rt).unwrap_err();

    assert_eq!(err.code, "update-verification-failed");
    assert_binary_unchanged(&fx, &binary);
    let mut expected = before;
    expected.push(std::ffi::OsString::from("slopvac.update.lock"));
    expected.sort();
    assert_eq!(sibling_entries(&fx.exe), expected);
}

#[test]
fn a_validly_signed_next_minor_candidate_as_latest_is_skipped_before_any_download() {
    const LINUX: &str = "x86_64-unknown-linux-gnu";
    let name = format!("slopvac-{LINUX}.tar.gz");
    let archive_bytes = include_bytes!("fixtures/slopvac-x86_64-unknown-linux-gnu.tar.gz");
    let rc_sig =
        include_bytes!("fixtures/slopvac-x86_64-unknown-linux-gnu.tar.gz.3.2.0-rc.1.minisig");
    let verifier = MinisignVerifier::from_pub_file(include_str!("fixtures/test-only.pub")).unwrap();
    // Precondition: the candidate is genuine, so only the stable-only rule can stop it.
    let rc = ReleaseFile {
        name: &name,
        version: "3.2.0-rc.1",
    };
    verifier
        .verify(archive_bytes, rc_sig, &rc)
        .expect("the fixture is a valid signed candidate");

    let url = format!("{BASE}/v3.2.0-rc.1/{name}");
    let srv = Arc::new(Server {
        files: HashMap::from([
            // Not marked as a draft or prerelease, so only its version keeps it out.
            (
                LATEST.to_owned(),
                br#"{"tag_name":"v3.2.0-rc.1","draft":false,"prerelease":false}"#.to_vec(),
            ),
            (
                RELEASES.to_owned(),
                br#"[{"tag_name":"v3.2.0-rc.1","draft":false,"prerelease":false},
                     {"tag_name":"v3.0.0","draft":false,"prerelease":false}]"#
                    .to_vec(),
            ),
            (format!("{url}.minisig"), rc_sig.to_vec()),
            (url, archive_bytes.to_vec()),
        ]),
        hits: AtomicUsize::new(0),
    });
    let fx = installed();
    let mut rt = runtime(&fx, Arc::clone(&srv), Box::new(verifier));
    rt.target = Some(LINUX);
    assert_eq!(update(&rt).unwrap(), "slopvac 3.0.0 is up to date.\n");
    assert_eq!(
        srv.hits.load(Ordering::SeqCst),
        2,
        "only the version lookup and the release list"
    );
    assert_eq!(content(&fx.exe), b"old binary");
}

/// An incomplete `/releases/latest` reply is no evidence that `v9.0.0` is published and stable,
/// so the lookup lists the releases and selects the valid `v3.0.0` there.
#[test]
fn a_latest_reply_without_two_boolean_flags_falls_back_to_the_release_list() {
    let bad_flags = [
        r#""x":0"#,
        r#""draft":false"#,
        r#""prerelease":false"#,
        r#""draft":null,"prerelease":false"#,
        r#""draft":false,"prerelease":null"#,
        r#""draft":"false","prerelease":false"#,
        r#""draft":false,"prerelease":"false""#,
    ];
    for flags in bad_flags {
        let srv = Arc::new(Server {
            files: HashMap::from([
                (
                    LATEST.to_owned(),
                    format!(r#"{{"tag_name":"v9.0.0",{flags}}}"#).into_bytes(),
                ),
                (
                    RELEASES.to_owned(),
                    br#"[{"tag_name":"v3.0.0","draft":false,"prerelease":false}]"#.to_vec(),
                ),
            ]),
            hits: AtomicUsize::new(0),
        });
        let fx = installed();
        let rt = runtime(&fx, Arc::clone(&srv), Box::new(Fixed(Ok(()))));
        assert_eq!(
            update(&rt).unwrap(),
            "slopvac 3.0.0 is up to date.\n",
            "{flags}"
        );
        assert_eq!(srv.hits.load(Ordering::SeqCst), 2, "{flags}: list lookup");
    }
}

#[test]
fn already_current_downloads_nothing() {
    let fx = installed();
    let srv = server("3.0.0");
    let rt = runtime(&fx, Arc::clone(&srv), Box::new(Fixed(Ok(()))));
    assert_eq!(update(&rt).unwrap(), "slopvac 3.0.0 is up to date.\n");
    assert_eq!(
        srv.hits.load(Ordering::SeqCst),
        1,
        "only the version lookup"
    );
    assert_eq!(content(&fx.exe), b"old binary");
}

#[test]
fn offline_makes_no_request() {
    let fx = installed();
    let srv = server("3.1.0");
    let mut rt = runtime(&fx, Arc::clone(&srv), Box::new(Fixed(Ok(()))));
    rt.offline = true;
    let err = update(&rt).unwrap_err();
    assert_eq!(err.code, "offline-network-needed");
    assert_eq!(err.message, "offline: self update needs the network");
    assert_eq!(srv.hits.load(Ordering::SeqCst), 0);
}

#[test]
fn other_installs_print_their_upgrade_command_and_change_nothing() {
    let dir = tempfile::tempdir().unwrap();
    let exe = dir
        .path()
        .join("opt/homebrew/Cellar/slopvac/3.0.0/bin/slopvac");
    std::fs::create_dir_all(exe.parent().unwrap()).unwrap();
    std::fs::write(&exe, b"old binary").unwrap();
    let fx = Fixture { dir, exe };
    let srv = server("3.1.0");
    let rt = runtime(&fx, Arc::clone(&srv), Box::new(Fixed(Ok(()))));
    let err = update(&rt).unwrap_err();
    assert_eq!(err.code, "self-update-unmanaged");
    assert!(err.message.contains("homebrew"), "{}", err.message);
    assert!(
        err.message.contains("brew upgrade slopvac/tap/slopvac"),
        "{}",
        err.message
    );
    assert_eq!(srv.hits.load(Ordering::SeqCst), 0);
    assert_eq!(content(&fx.exe), b"old binary");
}

#[test]
fn version_json_reports_method_and_a_cached_notice() {
    let fx = installed();
    let rt = runtime(&fx, server("3.1.0"), Box::new(Fixed(Ok(()))));
    rt.cache
        .as_ref()
        .unwrap()
        .write(&slopvac_update::notice::Entry {
            checked_at: 5_000,
            latest: "4.0.0".into(),
        })
        .unwrap();
    let doc: serde_json::Value =
        serde_json::from_str(&command::version_json(&rt, &Supported::default())).unwrap();
    assert_eq!(doc["name"], "slopvac");
    assert_eq!(doc["version"], "3.0.0");
    assert_eq!(doc["install_method"], "installer");
    let n = &doc["notices"][0];
    assert_eq!(n["code"], "update-available");
    assert_eq!(n["x-latest"], "4.0.0");
    assert_eq!(n["x-upgrade-command"], "slopvac self update");
    assert!(
        n["x-migrate-hint"]
            .as_str()
            .unwrap()
            .contains("slopvac migrate")
    );
}

#[test]
fn version_json_lists_supported_versions_per_artifact() {
    let fx = installed();
    let rt = runtime(&fx, server("3.1.0"), Box::new(Fixed(Ok(()))));
    let supported = Supported {
        schema_versions: BTreeMap::from([("alpha", vec![3]), ("beta", vec![2, 3])]),
        slopvac_api: vec![1, 2],
    };
    let doc: serde_json::Value =
        serde_json::from_str(&command::version_json(&rt, &supported)).unwrap();
    assert_eq!(
        doc["schema_versions"],
        serde_json::json!({"alpha": [3], "beta": [2, 3]})
    );
    assert_eq!(doc["slopvac_api"], serde_json::json!([1, 2]));
}

/// The document with a cached notice, byte for byte: keys in alphabetical order, no spaces, one
/// trailing newline. The text is worked out from the message catalog, not read back from the
/// writer: 3.0.0 to 4.0.0 is a new major version on an installer install.
const WITH_NOTICE: &str = concat!(
    r#"{"install_method":"installer","name":"slopvac","notices":[{"code":"update-available","#,
    r#""level":"info","message":"slopvac 4.0.0 is available (you have 3.0.0). Upgrade with "#,
    r#"`slopvac self update`. This is a new major version. Run `slopvac migrate` to update "#,
    r#"your configuration.","x-current":"3.0.0","x-latest":"4.0.0","#,
    r#""x-migrate-hint":"This is a new major version. Run `slopvac migrate` to update your "#,
    r#"configuration.","x-upgrade-command":"slopvac self update"}],"#,
    r#""schema_version":3,"schema_versions":{"alpha":[3],"beta":[2,3]},"slopvac_api":[1,2],"#,
    r#""version":"3.0.0"}"#,
    "\n"
);

#[rstest::rstest]
#[case::online(false)]
#[case::offline(true)]
fn version_json_bytes_with_a_cached_notice(#[case] offline: bool) {
    let fx = installed();
    let mut rt = runtime(&fx, server("3.1.0"), Box::new(Fixed(Ok(()))));
    rt.offline = offline;
    rt.cache
        .as_ref()
        .unwrap()
        .write(&slopvac_update::notice::Entry {
            checked_at: 5_000,
            latest: "4.0.0".into(),
        })
        .unwrap();
    let supported = Supported {
        schema_versions: BTreeMap::from([("alpha", vec![3]), ("beta", vec![2, 3])]),
        slopvac_api: vec![1, 2],
    };
    assert_eq!(command::version_json(&rt, &supported), WITH_NOTICE);
}

#[rstest::rstest]
#[case::online(false)]
#[case::offline(true)]
fn version_json_bytes_without_a_notice(#[case] offline: bool) {
    let fx = installed();
    let mut rt = runtime(&fx, server("3.1.0"), Box::new(Fixed(Ok(()))));
    rt.offline = offline;
    assert_eq!(
        command::version_json(&rt, &Supported::default()),
        concat!(
            r#"{"install_method":"installer","name":"slopvac","notices":[],"#,
            r#""schema_version":3,"schema_versions":{},"slopvac_api":[],"version":"3.0.0"}"#,
            "\n"
        )
    );
}

#[test]
fn version_json_never_starts_a_refresh() {
    let fx = installed();
    let srv = server("3.1.0");
    let rt = runtime(&fx, Arc::clone(&srv), Box::new(Fixed(Ok(()))));
    let doc: serde_json::Value =
        serde_json::from_str(&command::version_json(&rt, &Supported::default())).unwrap();
    assert_eq!(doc["notices"], serde_json::json!([]));
    assert_eq!(srv.hits.load(Ordering::SeqCst), 0);
}

#[test]
fn unknown_installs_point_to_the_slopvac_org_releases() {
    let dir = tempfile::tempdir().unwrap();
    let exe = dir.path().join("somewhere/else/slopvac");
    std::fs::create_dir_all(exe.parent().unwrap()).unwrap();
    std::fs::write(&exe, b"old binary").unwrap();
    let fx = Fixture { dir, exe };
    let srv = server("3.1.0");
    let rt = runtime(&fx, Arc::clone(&srv), Box::new(Fixed(Ok(()))));
    let err = update(&rt).unwrap_err();
    assert_eq!(err.code, "self-update-unmanaged");
    assert!(
        err.message
            .contains("download a release from https://github.com/slopvac/slopvac/releases"),
        "{}",
        err.message
    );
    assert_eq!(srv.hits.load(Ordering::SeqCst), 0);
}

/// A release server for `version`, signed like release CI signs it.
fn signed_release(keys: &minisign::KeyPair, version: &str, binary: &[u8]) -> Server {
    let url = format!("{BASE}/v{version}/slopvac-{TARGET}.tar.gz");
    let bytes = archive(binary);
    let sig = sign_with(keys, &bytes, Some(&comment(TARGET, version)));
    Server {
        files: HashMap::from([
            (
                LATEST.to_owned(),
                format!(r#"{{"tag_name":"v{version}","draft":false,"prerelease":false}}"#)
                    .into_bytes(),
            ),
            (format!("{url}.minisig"), sig.into_bytes()),
            (url, bytes),
        ]),
        hits: AtomicUsize::new(0),
    }
}

/// Serves `inner`, and stops the first archive download until the test lets it go.
///
/// The download happens while the update holds the lock, so the test controls exactly when the
/// holder finishes without any sleep.
struct Gate {
    inner: Server,
    entered: std::sync::Mutex<std::sync::mpsc::Sender<()>>,
    release: std::sync::Mutex<std::sync::mpsc::Receiver<()>>,
    held: std::sync::atomic::AtomicBool,
}

impl Fetcher for Gate {
    fn get(&self, url: &str, limit: u64) -> Result<Vec<u8>, FetchError> {
        if url != LATEST && !self.held.swap(true, Ordering::SeqCst) {
            self.entered.lock().unwrap().send(()).unwrap();
            self.release.lock().unwrap().recv().unwrap();
        }
        self.inner.get(url, limit)
    }
}

type Outcome = Result<String, command::Failure>;

/// What the second update of a [`race`] reports to the test.
enum Event {
    /// It found the lock held and is waiting for it.
    Waiting,
    /// It ended, which is only possible without a lock to wait for.
    Finished,
}

/// Two `self update` runs on one installed binary. The first stops inside its download, so it
/// holds the lock. The second starts then. The test lets the first go only after the second
/// reports that it is waiting for the lock, or has finished because nothing made it wait, so the
/// order of the two runs never depends on timing. Returns the install and each run's outcome,
/// first then second.
fn race(first: (&str, &[u8]), second: (&str, &[u8])) -> (Fixture, Outcome, Outcome) {
    use std::sync::mpsc::channel;

    let keys = minisign::KeyPair::generate_unencrypted_keypair().unwrap();
    let fx = installed();
    let build = |version: &str, fetcher: Arc<dyn Fetcher + Send + Sync>| {
        let verifier = MinisignVerifier::from_base64(&keys.pk.to_base64()).unwrap();
        let mut rt = runtime(&fx, server(version), Box::new(verifier));
        rt.fetcher = fetcher;
        rt
    };
    let (entered_tx, entered_rx) = channel();
    let (release_tx, release_rx) = channel();
    let (event_tx, event_rx) = channel();
    let (first_out, second_out) = std::thread::scope(|scope| {
        let first_run = scope.spawn(|| {
            // `Runtime` is not `Send`, so each thread builds its own.
            let gate = Gate {
                inner: signed_release(&keys, first.0, first.1),
                entered: std::sync::Mutex::new(entered_tx),
                release: std::sync::Mutex::new(release_rx),
                held: false.into(),
            };
            update(&build(first.0, Arc::new(gate)))
        });
        entered_rx.recv().unwrap();
        let second_run = scope.spawn(|| {
            let plain = signed_release(&keys, second.0, second.1);
            let mut rt = build(second.0, Arc::new(plain));
            let waiting = std::sync::Mutex::new(event_tx.clone());
            rt.on_lock_wait = Some(Arc::new(move || {
                let _ = waiting.lock().unwrap().send(Event::Waiting); // The test may be past it.
            }));
            let outcome = update(&rt);
            let _ = event_tx.send(Event::Finished); // The test may be past it.
            outcome
        });
        event_rx.recv().unwrap();
        release_tx.send(()).unwrap();
        (first_run.join().unwrap(), second_run.join().unwrap())
    });
    (fx, first_out, second_out)
}

#[test]
fn racing_updates_end_on_the_newer_release_when_the_older_holds_the_lock_first() {
    let (fx, older, newer) = race(("3.1.0", b"binary 3.1.0"), ("3.2.0", b"binary 3.2.0"));
    assert_eq!(older.unwrap(), "Updated slopvac 3.0.0 to 3.1.0.\n");
    assert_eq!(newer.unwrap(), "Updated slopvac 3.0.0 to 3.2.0.\n");
    assert_eq!(content(&fx.exe), b"binary 3.2.0");
}

#[test]
fn a_waiting_older_update_does_not_roll_back_a_newer_install() {
    let (fx, newer, older) = race(("3.2.0", b"binary 3.2.0"), ("3.1.0", b"binary 3.1.0"));
    assert_eq!(newer.unwrap(), "Updated slopvac 3.0.0 to 3.2.0.\n");
    let refused = older.unwrap_err();
    assert_eq!(refused.code, "self-update-failed");
    assert!(
        refused
            .message
            .contains("refusing to install 3.1.0: it is not newer than the running 3.2.0"),
        "{}",
        refused.message
    );
    assert_eq!(content(&fx.exe), b"binary 3.2.0");
}

#[cfg(unix)]
#[test]
fn a_planted_lock_symlink_fails_with_its_own_code_and_leaves_the_target_alone() {
    let fx = installed();
    let victim = fx.dir.path().join("victim");
    std::fs::write(&victim, b"precious").unwrap();
    let lock = fx.exe.with_file_name("slopvac.update.lock");
    std::os::unix::fs::symlink(&victim, lock).unwrap();
    let rt = runtime(&fx, server("3.1.0"), Box::new(Fixed(Ok(()))));
    let failure = update(&rt).unwrap_err();
    assert_eq!(failure.code, "update-lock-unsafe");
    assert_eq!(content(&victim), b"precious");
    assert_eq!(content(&fx.exe), b"old binary");
}

/// Another installer puts a script at the install path that prints `body`. Returns the
/// fingerprint of the binary that this process "started" as.
#[cfg(unix)]
fn replaced_by_other_installer(fx: &Fixture, body: &str) -> String {
    use std::os::unix::fs::PermissionsExt;
    let started_as = slopvac_update::pipeline::running_fingerprint(&fx.exe).unwrap();
    std::fs::write(&fx.exe, format!("#!/bin/sh\n{body}\n")).unwrap();
    std::fs::set_permissions(&fx.exe, std::fs::Permissions::from_mode(0o755)).unwrap();
    started_as
}

#[cfg(unix)]
#[test]
fn an_installed_binary_with_an_unknown_version_fails_with_its_own_code() {
    let fx = installed();
    let started_as = replaced_by_other_installer(&fx, "echo not json");
    let before = content(&fx.exe);
    let mut rt = runtime(&fx, server("3.2.0"), Box::new(Fixed(Ok(()))));
    rt.running_sha = Some(started_as);
    let failure = update(&rt).unwrap_err();
    assert_eq!(failure.code, "update-version-unknown");
    assert_eq!(content(&fx.exe), before);
}

/// Serves `inner`, and runs `during_lookup` when the latest version is asked for, which is the
/// first network call `self update` makes.
#[cfg(unix)]
struct SwapDuringLookup<F: Fn() + Send + Sync> {
    inner: Arc<Server>,
    during_lookup: F,
}

#[cfg(unix)]
impl<F: Fn() + Send + Sync> Fetcher for SwapDuringLookup<F> {
    fn get(&self, url: &str, limit: u64) -> Result<Vec<u8>, FetchError> {
        if url == LATEST {
            (self.during_lookup)();
        }
        self.inner.get(url, limit)
    }
}

// The runtime takes no fingerprint up front here (`running_sha` is `None`, as in the real
// process). Another installer swaps in 3.3.0 while the update asks for the latest version. The
// update must not credit that new file to the running 3.0.0 and install 3.2.0 over it.
#[cfg(unix)]
#[test]
fn a_binary_swapped_during_the_version_lookup_is_not_taken_for_the_running_one() {
    use std::os::unix::fs::PermissionsExt;
    let fx = installed();
    let exe = fx.exe.clone();
    let mut rt = runtime(&fx, server("3.2.0"), Box::new(Fixed(Ok(()))));
    assert!(rt.running_sha.is_none());
    rt.fetcher = Arc::new(SwapDuringLookup {
        inner: server("3.2.0"),
        during_lookup: move || {
            std::fs::write(
                &exe,
                "#!/bin/sh\necho '{\"name\":\"slopvac\",\"version\":\"3.3.0\"}'\n",
            )
            .unwrap();
            std::fs::set_permissions(&exe, std::fs::Permissions::from_mode(0o755)).unwrap();
        },
    });
    let failure = update(&rt).unwrap_err();
    assert_eq!(failure.code, "self-update-failed");
    assert!(
        failure
            .message
            .contains("refusing to install 3.2.0: it is not newer than the running 3.3.0"),
        "{}",
        failure.message
    );
    assert_ne!(content(&fx.exe), b"new binary");
}
