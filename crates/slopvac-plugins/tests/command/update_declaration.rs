//! `plugins update` prints how the declaration of a new code plugin version differs from the
//! one the user trusted, before it writes the lock (threat model O13).

use super::*;

const FLOOR: &str = "2026-11-01T00:00:00Z";
const LATER: &str = "2026-11-10T00:00:00Z";

/// The code plugin `style` at 1.0.0, trusted with the declaration of the fixture manifest, and a
/// 1.1.0 whose declaration adds `network` and the hook `tagger/main` and the optional feature
/// `files`.
struct DriftedStyle {
    /// Serves both releases while the fixture runs.
    _server: Server,
    policy: KeyPolicy,
}

impl DriftedStyle {
    fn new(f: &Fixture) -> Self {
        let key = signed_fixture::Key::primary();
        let release = |version: &str, not_before: &str, manifest: &str| {
            signed_fixture::publish_as(
                signed_fixture::CODE_TYPE,
                &key,
                "acme",
                "style",
                version,
                not_before,
                &[
                    ("plugin", b"#!/bin/sh\n"),
                    ("slopvac-plugin.toml", manifest.as_bytes()),
                ],
            )
        };
        let old = release(
            "1.0.0",
            FLOOR,
            &common::plugin_manifest("style", "1.0.0", "code"),
        );
        let drifted = common::plugin_manifest("style", "1.1.0", "code")
            .replace("network = false", "network = true")
            .replace(
                "hooks = []",
                "hooks = [{ kind = \"tagger\", id = \"main\" }]",
            )
            .replace("optional = []", "optional = [\"files\"]");
        let new = release("1.1.0", LATER, &drifted);
        let server = conformance::style_registry(&[("1.0.0", &old), ("1.1.0", &new)]);
        let entry = format!(
            "\n[[plugins]]\nid = \"style\"\nkind = \"code\"\nversion = \"1.0.0\"\nslopvac_api = 1\n\
             source = \"oci://{}/acme/style:1.0.0\"\ndigest = \"{}\"\n\n\
             [plugins.signature]\nkey_id = \"{}\"\nnot_before = \"{FLOOR}\"\n",
            server.registry(),
            old.digest,
            old.key_id
        );
        let policy = KeyPolicy {
            pinned: BTreeMap::from([(
                PinScope::new(&server.registry(), "acme"),
                vec![key.public()],
            )]),
            ..KeyPolicy::default()
        };
        f.write_lock(&[entry]);
        Self {
            _server: server,
            policy,
        }
    }

    /// Trust `style` with no network, no hooks and no features, as the 1.0.0 manifest declares.
    fn trust_old(f: &Fixture) {
        let mut rec = record("style", HASH);
        rec.declaration = DeclSummary::of(&slopvac_plugins::PluginDeclaration {
            network: false,
            hooks: Vec::new(),
            features: slopvac_plugins::protocol::FeatureSet::default(),
        });
        TrustStore::open(f.state()).record(rec).unwrap();
    }

    fn update(&self, f: &Fixture, fault: bool) -> Ran {
        let policy = self.policy.clone();
        f.run(&["update"], true, move |s| {
            let s = s.range("style", "^1.0").policy(policy);
            if fault { s.lock_write_fault() } else { s }
        })
    }
}

const DIFF: &str = "plugin `style` 1.1.0: network: false -> true\n\
                    plugin `style` 1.1.0: hook added: tagger/main\n\
                    plugin `style` 1.1.0: optional feature added: files\n";

#[test]
fn update_prints_the_declaration_changes_against_the_trusted_record() {
    let f = Fixture::new();
    let style = DriftedStyle::new(&f);
    DriftedStyle::trust_old(&f);

    let ran = style.update(&f, false);

    assert_eq!(ran.result.unwrap(), 0, "{}", ran.out);
    assert_eq!(ran.out, format!("{DIFF}style: updated 1.0.0 to 1.1.0\n"));
    assert_eq!(TrustStore::open(f.state()).records().unwrap().len(), 1);
}

#[test]
fn update_prints_the_declaration_changes_before_the_lock_changes() {
    let f = Fixture::new();
    let style = DriftedStyle::new(&f);
    DriftedStyle::trust_old(&f);
    let lock = f.project().join(".slopvac/plugins.lock");
    let before = fs::read(&lock).unwrap();

    let ran = style.update(&f, true);

    assert_eq!(ran.result.unwrap_err().code(), "update-failed");
    assert_eq!(ran.out, DIFF);
    assert_eq!(fs::read(&lock).unwrap(), before);
}

#[test]
fn update_prints_no_declaration_lines_for_a_plugin_never_trusted() {
    let f = Fixture::new();
    let style = DriftedStyle::new(&f);

    let ran = style.update(&f, false);

    assert_eq!(ran.result.unwrap(), 0, "{}", ran.out);
    assert_eq!(ran.out, "style: updated 1.0.0 to 1.1.0\n");
}

#[test]
fn update_stops_before_the_lock_write_when_the_trust_store_is_damaged() {
    let f = Fixture::new();
    let style = DriftedStyle::new(&f);
    fs::create_dir_all(f.state()).unwrap();
    fs::write(f.state().join("trust.json"), b"not json").unwrap();
    let lock = f.project().join(".slopvac/plugins.lock");
    let before = fs::read(&lock).unwrap();

    let ran = style.update(&f, false);

    assert_eq!(ran.result.unwrap_err().code(), "plugins-store-failed");
    assert_eq!(fs::read(&lock).unwrap(), before);
    assert_eq!(ran.out, "");
}
