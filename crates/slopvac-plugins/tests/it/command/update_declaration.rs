//! `plugins update` prints how the declaration of a new code plugin version differs from the
//! one the user trusted, before it writes the lock (threat model O13).

use super::*;
use slopvac_plugins::protocol::HookDecl;

const FLOOR: &str = "2026-11-01T00:00:00Z";
const LATER: &str = "2026-11-10T00:00:00Z";

/// The code plugin `style` at 1.0.0 and 1.1.0, each with a manifest that `old` and `new` make
/// from the fixture manifest, and a lock at 1.0.0.
struct DriftedStyle {
    /// Serves both releases while the fixture runs.
    _server: Server,
    policy: KeyPolicy,
}

/// One binary-extractor hook that reads `docx`.
const OFFICE_DOCX: &str =
    "hooks = [{ kind = \"binary-extractor\", id = \"office\", formats = [\"docx\"] }]";

impl DriftedStyle {
    /// A 1.1.0 whose declaration adds `network`, the hook `tagger/main` and the optional feature
    /// `files` to the fixture manifest of 1.0.0.
    fn new(f: &Fixture) -> Self {
        Self::between(
            f,
            |m| m,
            |m| {
                m.replace("network = false", "network = true")
                    .replace(
                        "hooks = []",
                        "hooks = [{ kind = \"tagger\", id = \"main\" }]",
                    )
                    .replace("optional = []", "optional = [\"files\"]")
            },
        )
    }

    /// A 1.0.0 with the hook `binary-extractor/office` reading `docx`, and a 1.1.0 where the same
    /// hook also reads `pptx`: a change to the formats alone.
    fn with_new_format(f: &Fixture) -> Self {
        Self::between(
            f,
            |m| m.replace("hooks = []", OFFICE_DOCX),
            |m| {
                m.replace(
                    "hooks = []",
                    &OFFICE_DOCX.replace("[\"docx\"]", "[\"docx\", \"pptx\"]"),
                )
            },
        )
    }

    fn between(
        f: &Fixture,
        old: impl FnOnce(String) -> String,
        new: impl FnOnce(String) -> String,
    ) -> Self {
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
            &old(common::plugin_manifest("style", "1.0.0", "code")),
        );
        let new = release(
            "1.1.0",
            LATER,
            &new(common::plugin_manifest("style", "1.1.0", "code")),
        );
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
        Self::trust_as(f, Vec::new());
    }

    /// Trust `style` with `hooks`, no network and no features.
    fn trust_as(f: &Fixture, hooks: Vec<HookDecl>) {
        let mut rec = record("style", HASH);
        rec.declaration = DeclSummary::of(&slopvac_plugins::PluginDeclaration {
            network: false,
            hooks,
            features: slopvac_plugins::protocol::FeatureSet::default(),
        });
        TrustStore::open(f.state()).record(rec).unwrap();
    }

    fn update(&self, f: &Fixture, fault: bool) -> Ran {
        let policy = self.policy.clone();
        f.run(&["update"], true, move |s| {
            let s = s.range("style", "^1.0").policy(policy).without_live_pins();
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

/// A format added to a hook that both versions declare widens the documents the hook receives,
/// so update prints it although the hook list is the same.
#[test]
fn update_prints_a_format_added_to_a_trusted_hook() {
    let f = Fixture::new();
    let style = DriftedStyle::with_new_format(&f);
    DriftedStyle::trust_as(
        &f,
        vec![HookDecl {
            formats: vec!["docx".to_owned()],
            ..HookDecl::new("binary-extractor", "office")
        }],
    );

    let ran = style.update(&f, false);

    assert_eq!(ran.result.unwrap(), 0, "{}", ran.out);
    assert_eq!(
        ran.out,
        "plugin `style` 1.1.0: hook binary-extractor/office format added: pptx\n\
         style: updated 1.0.0 to 1.1.0\n"
    );
}

/// The hook `binary-extractor/office` listed twice, its first entry reading `first` and its
/// second `xlsx`.
fn office_twice(first: &str) -> String {
    format!(
        "hooks = [{{ kind = \"binary-extractor\", id = \"office\", formats = [{first}] }}, \
         {{ kind = \"binary-extractor\", id = \"office\", formats = [\"xlsx\"] }}]"
    )
}

/// The host accepts a hook offered within any entry of the same `kind/id`, so a format added to
/// the first of two entries widens the hook as much as one added to the last.
#[test]
fn update_prints_a_format_added_to_the_first_of_two_entries_of_a_hook() {
    let f = Fixture::new();
    let style = DriftedStyle::between(
        &f,
        |m| m.replace("hooks = []", &office_twice("\"docx\"")),
        |m| m.replace("hooks = []", &office_twice("\"docx\", \"pptx\"")),
    );
    DriftedStyle::trust_as(
        &f,
        ["docx", "xlsx"]
            .map(|format| HookDecl {
                formats: vec![format.to_owned()],
                ..HookDecl::new("binary-extractor", "office")
            })
            .into(),
    );

    let ran = style.update(&f, false);

    assert_eq!(ran.result.unwrap(), 0, "{}", ran.out);
    assert_eq!(
        ran.out,
        "plugin `style` 1.1.0: hook binary-extractor/office format added: pptx\n\
         style: updated 1.0.0 to 1.1.0\n"
    );
}

/// A trust store that a slopvac before hook formats wrote: one record of `style` whose
/// declaration has the hook `binary-extractor/office` and no `hook_formats` field.
const STORE_WITHOUT_FORMATS: &str = r#"{
  "schema_version": 2,
  "records": [
    {
      "hash": "sha256:fedcba9876543210fedcba9876543210fedcba9876543210fedcba9876543210",
      "name": "style",
      "version": "1.0.0",
      "source": "test",
      "key_fingerprint": null,
      "declaration": {
        "network": false,
        "hooks": ["binary-extractor/office"],
        "required_features": [],
        "optional_features": []
      },
      "recorded_at": "2026-11-01T00:00:00Z"
    }
  ],
  "pins": []
}"#;

/// The formats of an older record are unknown, not empty, so update says that once instead of
/// printing every format of the new version as added.
#[test]
fn update_says_once_that_a_record_without_formats_cannot_show_format_changes() {
    let f = Fixture::new();
    let style = DriftedStyle::with_new_format(&f);
    fs::create_dir_all(f.state()).unwrap();
    fs::write(f.state().join("trust.json"), STORE_WITHOUT_FORMATS).unwrap();
    let records = TrustStore::open(f.state()).records().unwrap();
    assert_eq!(records[0].declaration.hook_formats, None);

    let ran = style.update(&f, false);

    assert_eq!(ran.result.unwrap(), 0, "{}", ran.out);
    assert_eq!(
        ran.out,
        "plugin `style` 1.1.0: formats not recorded: the trusted record predates hook formats, \
         so format changes cannot be shown\n\
         style: updated 1.0.0 to 1.1.0\n"
    );
}

/// A version whose declaration does not decode is locked without declaration lines, not
/// refused: every load and `plugins trust` run the full manifest check, which refuses it, so it
/// is never trusted or started (`ManifestHead::declaration`).
#[test]
fn update_locks_a_version_whose_declaration_does_not_decode_and_prints_no_lines() {
    let f = Fixture::new();
    let style = DriftedStyle::between(
        &f,
        |m| m,
        |m| {
            m.replace(
                "hooks = []",
                "hooks = [{ kind = \"binary-extractor\", id = \"office\" }]",
            )
        },
    );
    DriftedStyle::trust_old(&f);

    let ran = style.update(&f, false);

    assert_eq!(ran.result.unwrap(), 0, "{}", ran.out);
    assert_eq!(ran.out, "style: updated 1.0.0 to 1.1.0\n");
}
