//! `slopvac plugins publish` through the installed binary, up to the network: the build output
//! it reads, the signature it checks the way sync checks it, and the codes of its refusals
//! (plugins.md, section 8). The push itself, its refusals and the round trip through sync run
//! against a local registry in `slopvac-plugins/tests/publish.rs`.
#![allow(
    clippy::expect_used,
    clippy::unwrap_used,
    reason = "test code: a panic is a failed test"
)]

use crate::signed_fixture;

use crate::plugins_output;

use snapbox::cmd::{Command, cargo_bin};
use std::fs;
use std::path::PathBuf;
use std::time::Duration;

use cap_std::ambient_authority;
use signed_fixture::Key;
use slopvac_plugins::author::{self, Subject};
use slopvac_plugins::sync::ARTIFACT_TYPE_DATA;

const TO: &str = "oci://ghcr.io/acme/slopvac-acme";
/// 2023-11-14T22:13:20Z.
const EPOCH: &str = "1700000000";

/// A working directory and per-user directories that belong to one test.
struct Sandbox {
    dir: tempfile::TempDir,
}

/// What one run of the binary gave.
struct Ran {
    code: Option<i32>,
    out: String,
    err: String,
}

impl Ran {
    fn code(self, want: i32) -> Self {
        assert_eq!(
            self.code,
            Some(want),
            "stdout:\n{}\nstderr:\n{}",
            self.out,
            self.err
        );
        self
    }

    fn stderr_starts(self, prefix: &str) -> Self {
        assert!(
            self.err.starts_with(prefix),
            "{prefix:?} does not start\n{}",
            self.err
        );
        self
    }

    fn stderr_has(self, needle: &str) -> Self {
        assert!(self.err.contains(needle), "{needle:?} not in\n{}", self.err);
        self
    }
}

impl Sandbox {
    fn new() -> Self {
        let dir = tempfile::tempdir().expect("tempdir");
        fs::create_dir_all(dir.path().join("work")).unwrap();
        Self { dir }
    }

    fn work(&self) -> PathBuf {
        self.dir.path().join("work")
    }

    fn slopvac(&self, args: &[&str]) -> Ran {
        self.slopvac_with(args, &[])
    }

    /// [`Self::slopvac`] with the extra variables `vars`.
    fn slopvac_with(&self, args: &[&str], vars: &[(&str, &str)]) -> Ran {
        let home = self.dir.path().join("home");
        let mut cmd = Command::new(cargo_bin!("slopvac"))
            .current_dir(self.work())
            .env("SLOPVAC_NO_UPDATE_CHECK", "1")
            .env("HOME", &home)
            .env("XDG_CACHE_HOME", home.join("cache"))
            .env("XDG_CONFIG_HOME", home.join("config"))
            .env("XDG_DATA_HOME", home.join("data"))
            .env("XDG_STATE_HOME", home.join("state"))
            .env("NO_COLOR", "1")
            .env("SOURCE_DATE_EPOCH", EPOCH)
            .timeout(Duration::from_secs(60));
        // NO_PROXY would let the client bypass a proxy listener, so no run inherits it.
        for var in [
            "SLOPVAC_OFFLINE",
            "SLOPVAC_LOG",
            "SLOPVAC_TRUST",
            "CI",
            "NO_PROXY",
            "no_proxy",
        ] {
            cmd = cmd.env_remove(var);
        }
        for (k, v) in vars {
            cmd = cmd.env(k, v);
        }
        let assert = cmd.args(args).assert();
        let output = assert.get_output();
        Ran {
            code: output.status.code(),
            out: String::from_utf8_lossy(&output.stdout).into_owned(),
            err: String::from_utf8_lossy(&output.stderr).into_owned(),
        }
    }

    /// The plugin `acme` made by `plugins new` and built for `key`, with its statement signed
    /// by `signer` into `acme.minisig` in the working directory.
    fn built_and_signed(&self, key: &Key, signer: &Key) {
        self.built_and_signed_for(TO, key, signer);
    }

    /// [`Self::built_and_signed`] with `plugins build --to <to>`.
    fn built_and_signed_for(&self, to: &str, key: &Key, signer: &Key) {
        self.slopvac(&["plugins", "new", "acme"]).code(0);
        let key_id = key.public().key_id();
        self.slopvac(&["plugins", "build", "acme", "--to", to, "--key-id", &key_id])
            .code(0);
        let statement = fs::read(self.work().join("acme/target/plugin/statement.json")).unwrap();
        fs::write(self.work().join("acme.minisig"), signer.sign(&statement)).unwrap();
    }

    /// The layout of a data plugin `acme` 1.0.0 whose manifest declares `slopvac_api = api`,
    /// signed by `key`. `plugins build` refuses such a manifest, so the layout is written with
    /// the library that builds it, as a publisher outside slopvac would write it.
    fn signed_with_api(&self, key: &Key, api: u64) {
        let manifest = format!(
            "schema_version = 3\nid = \"acme\"\nversion = \"1.0.0\"\nslopvac_api = {api}\nkind = \"data\"\n"
        );
        let files: std::collections::BTreeMap<String, Vec<u8>> = [
            ("slopvac-plugin.toml", manifest.as_bytes()),
            ("pack.toml", b"id = \"acme\"\n"),
        ]
        .into_iter()
        .map(|(path, data)| (path.to_owned(), data.to_vec()))
        .collect();
        let key_id = key.public().key_id();
        let unsigned = author::unsigned(
            &Subject::new(
                "acme",
                "1.0.0",
                "acme",
                ARTIFACT_TYPE_DATA,
                &key_id,
                "2023-11-14T22:13:20Z",
            ),
            "r.example",
            author::plugin_layer(&files).unwrap(),
        );
        fs::create_dir_all(self.work().join("acme")).unwrap();
        let plugin =
            cap_std::fs::Dir::open_ambient_dir(self.work().join("acme"), ambient_authority())
                .unwrap();
        let written = unsigned.write_layout(&plugin, "1.0.0", TO).unwrap();
        assert_eq!(written.leftover, None);
        fs::write(
            self.work().join("acme.minisig"),
            key.sign(&unsigned.statement),
        )
        .unwrap();
    }

    /// Pin `key` for the namespace `acme` on the default registry.
    fn pin(&self, key: &Key) {
        let file = self.dir.path().join("acme.pub");
        fs::write(
            &file,
            format!(
                "untrusted comment: test key\n{}\n",
                key.public().to_base64()
            ),
        )
        .unwrap();
        let fingerprint = key.public().fingerprint();
        self.slopvac(&[
            "--offline",
            "plugins",
            "pin",
            "acme",
            &fingerprint,
            "--key",
            file.to_str().unwrap(),
        ])
        .code(0);
    }

    fn publish(&self, offline: bool) -> Ran {
        self.publish_to(TO, offline)
    }

    /// `plugins publish acme --to <to> --signature acme.minisig`.
    fn publish_to(&self, to: &str, offline: bool) -> Ran {
        let mut args = vec![
            "plugins",
            "publish",
            "acme",
            "--to",
            to,
            "--signature",
            "acme.minisig",
        ];
        if offline {
            args.insert(0, "--offline");
        }
        self.slopvac(&args)
    }
}

#[test]
fn publish_without_a_build_points_at_plugins_build() {
    let sandbox = Sandbox::new();
    sandbox.slopvac(&["plugins", "new", "acme"]).code(0);
    fs::write(sandbox.work().join("acme.minisig"), "sig").unwrap();
    sandbox
        .publish(true)
        .code(2)
        .stderr_starts("error[plugin-invalid]: ")
        .stderr_has("run slopvac plugins build first");
}

#[test]
fn publish_without_the_signature_file_names_it() {
    let sandbox = Sandbox::new();
    let key = Key::primary();
    sandbox.built_and_signed(&key, &key);
    fs::remove_file(sandbox.work().join("acme.minisig")).unwrap();
    sandbox
        .publish(true)
        .code(2)
        .stderr_starts("error[plugin-invalid]: ")
        .stderr_has("acme.minisig");
}

#[test]
fn publish_refuses_a_key_the_trust_store_does_not_pin_and_names_plugins_pin() {
    let sandbox = Sandbox::new();
    let key = Key::primary();
    sandbox.built_and_signed(&key, &key);
    sandbox
        .publish(true)
        .code(2)
        .stderr_starts("error[signature-invalid]: ")
        .stderr_has("slopvac plugins pin acme");
}

#[test]
fn publish_refuses_a_signature_by_another_key_than_the_pinned_one() {
    let sandbox = Sandbox::new();
    let (key, other) = (Key::primary(), Key::secondary());
    sandbox.built_and_signed(&key, &other);
    sandbox.pin(&key);
    sandbox
        .publish(true)
        .code(2)
        .stderr_starts("error[signature-invalid]: ");
}

/// The signature checks before the network is needed, so offline mode stops a publish whose
/// signature a consumer with the same pin would accept, and only then.
#[test]
fn a_signature_that_a_consumer_accepts_gets_as_far_as_the_network() {
    let sandbox = Sandbox::new();
    let key = Key::primary();
    sandbox.built_and_signed(&key, &key);
    sandbox.pin(&key);
    let ran = sandbox
        .publish(true)
        .code(2)
        .stderr_starts("error[offline-network-needed]: ")
        .stderr_has("plugins publish");
    assert!(ran.out.is_empty(), "{}", ran.out);
}

/// A signed artifact whose manifest declares a `slopvac_api` past the largest value a lock holds
/// is refused with `plugin-api-unsupported`, whose text names the API and says that nothing was
/// published, and an online run opens no connection. The text is the publish sentence, not the
/// path-free fallback that withholds the detail behind the code.
#[test]
fn publish_of_an_api_over_the_cap_names_the_api_and_opens_no_connection() {
    let sandbox = Sandbox::new();
    let key = Key::primary();
    sandbox.signed_with_api(&key, 4_294_967_296);
    sandbox.pin(&key);
    let proxy = std::net::TcpListener::bind("127.0.0.1:0").unwrap();
    proxy.set_nonblocking(true).unwrap();
    let url = format!("http://{}", proxy.local_addr().unwrap());
    let ran = sandbox.slopvac_with(
        &[
            "plugins",
            "publish",
            "acme",
            "--to",
            TO,
            "--signature",
            "acme.minisig",
        ],
        &[
            ("HTTPS_PROXY", &url),
            ("https_proxy", &url),
            ("ALL_PROXY", &url),
        ],
    );
    let ran = ran
        .code(2)
        .stderr_starts("error[plugin-api-unsupported]: ")
        .stderr_has("extension API 4294967296")
        .stderr_has("nothing was published");
    assert!(ran.out.is_empty(), "{}", ran.out);
    assert_no_connection(&proxy);
}

/// Nothing connected to `listener`: a non-blocking `accept` finds an empty queue (`WouldBlock`),
/// not a connection and not another error.
fn assert_no_connection(listener: &std::net::TcpListener) {
    let outcome = listener.accept().map(|(_, from)| from);
    assert!(
        matches!(&outcome, Err(e) if e.kind() == std::io::ErrorKind::WouldBlock),
        "publish opened a connection or accept failed: {outcome:?}"
    );
}

/// The layout's own record of its repository is not trusted, because the signature does not
/// cover it: publish checks the layout against the `--to` that the user gave. Another repository
/// in the same namespace, whose key the trust store pins, is refused before the network is
/// needed, so an online run opens no connection.
#[test]
fn publish_refuses_another_repository_in_the_namespace_before_any_network_access() {
    let sandbox = Sandbox::new();
    let key = Key::primary();
    sandbox.built_and_signed(&key, &key);
    sandbox.pin(&key);
    let proxy = std::net::TcpListener::bind("127.0.0.1:0").unwrap();
    proxy.set_nonblocking(true).unwrap();
    let url = format!("http://{}", proxy.local_addr().unwrap());
    let ran = sandbox.slopvac_with(
        &[
            "plugins",
            "publish",
            "acme",
            "--to",
            "oci://ghcr.io/acme/slopvac-other",
            "--signature",
            "acme.minisig",
        ],
        &[
            ("HTTPS_PROXY", &url),
            ("https_proxy", &url),
            ("ALL_PROXY", &url),
        ],
    );
    let ran = ran
        .code(2)
        .stderr_starts("error[plugins-publish-destination-differs]: ");
    assert!(ran.out.is_empty(), "{}", ran.out);
    // A connection that the binary opened waits in the listen queue after it exits.
    assert_no_connection(&proxy);
}

/// `--to` is required, and one that is not a repository is refused as build refuses it.
#[test]
fn publish_refuses_a_to_that_is_not_a_repository() {
    let sandbox = Sandbox::new();
    let key = Key::primary();
    sandbox.built_and_signed(&key, &key);
    sandbox
        .publish_to("oci://ghcr.io/acme/slopvac-acme:1.0.0", true)
        .code(2)
        .stderr_starts("error[plugin-destination-invalid]: ");
    let missing = sandbox
        .slopvac(&["plugins", "publish", "acme", "--signature", "acme.minisig"])
        .code(2);
    assert!(missing.err.contains("--to"), "{}", missing.err);
}

/// A key that the trust store does not pin is refused as sync refuses it: the key id of the
/// statement, which no check verified, is not shown. The pin command names the namespace
/// and the registry host of `--to`.
#[rstest::rstest]
#[case::default_registry(TO, "slopvac plugins pin acme <fingerprint> --key <file>`")]
#[case::other_registry(
    "oci://registry.example/acme/slopvac-acme",
    "slopvac plugins pin acme <fingerprint> --key <file> --registry registry.example`"
)]
fn an_unpinned_key_is_refused_without_the_key_id_of_the_statement(
    #[case] to: &str,
    #[case] pin: &str,
) {
    let sandbox = Sandbox::new();
    let key = Key::primary();
    sandbox.built_and_signed_for(to, &key, &key);
    let ran = sandbox
        .publish_to(to, true)
        .code(2)
        .stderr_starts("error[signature-invalid]: ")
        .stderr_has(pin);
    let key_id = key.public().key_id();
    assert!(!ran.err.contains(&key_id), "{}", ran.err);
}

/// A cached revocation list that does not parse is refused with `revocation-cache-invalid`, and
/// the message names the cache by its file name only, never by its path in the state directory,
/// and quotes no text of the file.
#[test]
fn a_damaged_revocation_cache_names_no_path_and_no_text_of_the_file() {
    let sandbox = Sandbox::new();
    let key = Key::primary();
    sandbox.built_and_signed(&key, &key);
    sandbox.pin(&key);
    let cache = sandbox
        .dir
        .path()
        .join("home/state/slopvac/revocations.json");
    fs::create_dir_all(cache.parent().unwrap()).unwrap();
    fs::write(&cache, "{\"schema_version\":\"marker-from-the-cache\"").unwrap();
    let ran = sandbox
        .publish(true)
        .code(2)
        .stderr_starts("error[revocation-cache-invalid]: ");
    let root = sandbox.dir.path().to_string_lossy().into_owned();
    for leak in [root.as_str(), "state/slopvac", "marker-from-the-cache"] {
        assert!(!ran.err.contains(leak), "{leak:?} in\n{}", ran.err);
    }
    assert!(ran.err.contains("revocations.json"), "{}", ran.err);
}

/// The signature is read with the cap of sync's signature blob, in one read: one byte over it is
/// refused as unreadable before any check, and a file at the cap is read and then checked.
#[test]
fn a_signature_over_the_shared_cap_is_refused_before_it_is_checked() {
    let sandbox = Sandbox::new();
    let key = Key::primary();
    sandbox.built_and_signed(&key, &key);
    let cap = slopvac_plugins::sign::MAX_MINISIG_BYTES;
    fs::write(sandbox.work().join("acme.minisig"), "x".repeat(cap + 1)).unwrap();
    sandbox
        .publish(true)
        .code(2)
        .stderr_starts("error[plugin-invalid]: ")
        .stderr_has("larger than the cap");
    fs::write(sandbox.work().join("acme.minisig"), "x".repeat(cap)).unwrap();
    sandbox
        .publish(true)
        .code(2)
        .stderr_starts("error[signature-invalid]: ");
}

/// A file whose metadata shows no size can still hold more than the cap: the read itself stops
/// at the cap. `/proc/self/environ` reports a length of 0 and here holds a variable larger than
/// the cap.
#[cfg(target_os = "linux")]
#[test]
fn a_signature_whose_metadata_understates_its_size_is_still_capped() {
    let sandbox = Sandbox::new();
    let key = Key::primary();
    sandbox.built_and_signed(&key, &key);
    let big = "x".repeat(slopvac_plugins::sign::MAX_MINISIG_BYTES + 1);
    sandbox
        .slopvac_with(
            &[
                "--offline",
                "plugins",
                "publish",
                "acme",
                "--to",
                TO,
                "--signature",
                "/proc/self/environ",
            ],
            &[("SLOPVAC_TEST_PADDING", &big)],
        )
        .code(2)
        .stderr_starts("error[plugin-invalid]: ")
        .stderr_has("larger than the cap");
}

/// An address on which nothing listens, as the proxy of a run that must not reach the network:
/// a request that the offline check missed fails fast with a registry error instead of reaching
/// a real registry.
fn closed_proxy() -> String {
    let listener = std::net::TcpListener::bind("127.0.0.1:0").unwrap();
    let url = format!("http://{}", listener.local_addr().unwrap());
    drop(listener);
    url
}

/// `SLOPVAC_OFFLINE=1` and the project's `[network] offline = true` stop publish before the
/// push as `--offline` does: the preflight reads the config, and each source reaches the check.
#[rstest::rstest]
#[case::environment(&[("SLOPVAC_OFFLINE", "1")], None)]
#[case::project_config(&[], Some("schema_version = 3\n\n[network]\noffline = true\n"))]
fn offline_mode_from_the_environment_or_the_config_stops_the_push(
    #[case] vars: &[(&str, &str)],
    #[case] config: Option<&str>,
) {
    let sandbox = Sandbox::new();
    let key = Key::primary();
    sandbox.built_and_signed(&key, &key);
    sandbox.pin(&key);
    if let Some(text) = config {
        fs::write(sandbox.work().join("slopvac.toml"), text).unwrap();
    }
    let proxy = closed_proxy();
    let mut env = vec![
        ("HTTPS_PROXY", proxy.as_str()),
        ("ALL_PROXY", proxy.as_str()),
    ];
    env.extend_from_slice(vars);
    let ran = sandbox
        .slopvac_with(
            &[
                "plugins",
                "publish",
                "acme",
                "--to",
                TO,
                "--signature",
                "acme.minisig",
            ],
            &env,
        )
        .code(2)
        .stderr_starts("error[offline-network-needed]: ");
    assert!(ran.out.is_empty(), "{}", ran.out);
}

/// Publish reads the project config through the strict preflight, so a config that the
/// preflight refuses stops it before the plugin is read.
#[test]
fn a_project_config_that_the_preflight_refuses_stops_publish() {
    let sandbox = Sandbox::new();
    let key = Key::primary();
    sandbox.built_and_signed(&key, &key);
    fs::write(
        sandbox.work().join("slopvac.toml"),
        "[network]\noffline = true\n",
    )
    .unwrap();
    let ran = sandbox.publish(true).code(2);
    assert!(ran.err.starts_with("error[config-"), "{}", ran.err);
}

/// A statement key that no key matches gets the pin command only when the pair of `--to` has no
/// key at all. A pair with a pinned key, and the first-party namespace `slopvac`, whose key is
/// compiled in, each hold a key: the refusal names no pin command, which could not help.
#[rstest::rstest]
#[case::pinned_pair_with_another_key(TO, true)]
#[case::first_party_pair("oci://ghcr.io/slopvac/slopvac-acme", false)]
fn a_statement_key_that_a_keyed_pair_does_not_hold_gets_no_pin_hint(
    #[case] to: &str,
    #[case] pin: bool,
) {
    let sandbox = Sandbox::new();
    let (key, other) = (Key::primary(), Key::secondary());
    sandbox.built_and_signed_for(to, &other, &other);
    if pin {
        sandbox.pin(&key);
    }
    let ran = sandbox
        .publish_to(to, true)
        .code(2)
        .stderr_starts("error[signature-invalid]: ");
    assert!(!ran.err.contains("plugins pin"), "{}", ran.err);
}

/// The compiled first-party key replaces only the lookup of a pin: publish reads and validates
/// the trust store in every namespace, so a trust store that cannot be read stops a publish to
/// the first-party namespace too, before the signature check.
#[test]
fn a_damaged_trust_store_stops_a_first_party_publish() {
    let sandbox = Sandbox::new();
    let to = "oci://ghcr.io/slopvac/slopvac-acme";
    let key = Key::primary();
    sandbox.built_and_signed_for(to, &key, &key);
    let state = sandbox.dir.path().join("home/state/slopvac");
    fs::create_dir_all(&state).unwrap();
    fs::write(state.join("trust.json"), "{broken").unwrap();
    sandbox
        .publish_to(to, true)
        .code(2)
        .stderr_starts("error[plugins-store-failed]: ");
}

/// `plugins publish --json` prints the document whatever stops it, with the error code of its
/// `error[<code>]` line and exit 2: a missing build, offline mode before the push, and a push
/// that cannot reach the registry. No text line of the report goes to standard output.
#[rstest::rstest]
#[case::no_build(false, true, "plugin-invalid")]
#[case::offline(true, true, "offline-network-needed")]
#[case::unreachable(true, false, "plugin-publish-failed")]
fn a_failing_json_publish_prints_the_document_with_the_error(
    #[case] built: bool,
    #[case] offline: bool,
    #[case] code: &str,
) {
    let sandbox = Sandbox::new();
    let key = Key::primary();
    if built {
        sandbox.built_and_signed(&key, &key);
        sandbox.pin(&key);
    } else {
        sandbox.slopvac(&["plugins", "new", "acme"]).code(0);
        fs::write(sandbox.work().join("acme.minisig"), "sig").unwrap();
    }
    let proxy = closed_proxy();
    let mut args = vec![
        "plugins",
        "publish",
        "acme",
        "--to",
        TO,
        "--signature",
        "acme.minisig",
        "--json",
    ];
    if offline {
        args.insert(0, "--offline");
    }
    let ran = sandbox
        .slopvac_with(
            &args,
            &[
                ("HTTPS_PROXY", proxy.as_str()),
                ("ALL_PROXY", proxy.as_str()),
            ],
        )
        .code(2);
    let doc = plugins_output::document(&ran.out);
    assert_eq!(doc["command"], "publish");
    assert!(doc.get("result").is_none(), "{}", ran.out);
    let shown = doc["error"]["code"].as_str().unwrap();
    assert!(
        ran.err.starts_with(&format!("error[{shown}]: ")),
        "{}",
        ran.err
    );
    assert_eq!(shown, code, "{}", ran.out);
    // The text report's `publishing <id> <version> to <destination>` line.
    assert!(!ran.out.contains("publishing acme"), "{}", ran.out);
}
