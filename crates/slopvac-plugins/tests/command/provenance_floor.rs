//! The lock provenance floor: `sync` and `trust` refuse a lock entry that drops the verified
//! signature of an id or changes its source kind, registry or namespace, unless the user passes
//! `--allow-provenance-downgrade` (plugins.md, section 7; threat model TM-94 and TM-95).

use super::*;
use slopvac_plugins::provenance::{Floor, ProvenanceStore};

/// The first-party key policy that verifies artifacts signed by the primary test key.
fn first_party() -> KeyPolicy {
    KeyPolicy {
        first_party: vec![signed_fixture::Key::primary().public()],
        ..KeyPolicy::default()
    }
}

/// The data plugin `style` 1.0.0, signed in the first-party namespace and cached as a sync
/// leaves it, and its lock entry.
fn cached_signed_style(f: &Fixture) -> String {
    let manifest = common::plugin_manifest("style", "1.0.0", "data");
    let p = signed_fixture::publish(
        &signed_fixture::Key::primary(),
        "slopvac",
        "style",
        "1.0.0",
        NOT_BEFORE,
        &[
            ("slopvac-plugin.toml", manifest.as_bytes()),
            ("rules.yml", b"a: b\n"),
        ],
    );
    p.cache_into(&f.cache());
    format!(
        "\n[[plugins]]\nid = \"style\"\nkind = \"data\"\nversion = \"1.0.0\"\nslopvac_api = 1\n\
         source = \"oci://r.example/slopvac/style:1.0.0\"\ndigest = \"{}\"\n\n\
         [plugins.signature]\nkey_id = \"{}\"\nnot_before = \"{NOT_BEFORE}\"\n",
        p.digest, p.key_id
    )
}

fn floors(f: &Fixture) -> Vec<Floor> {
    ProvenanceStore::open(f.state()).floors().unwrap()
}

/// A fixture whose `style` was synced from its signed entry, which set its floor, and that
/// entry.
fn synced_signed_style() -> (Fixture, String) {
    let f = Fixture::new();
    let signed = cached_signed_style(&f);
    f.write_lock(std::slice::from_ref(&signed));
    let ran = f.run(&["sync"], false, |s| s.policy(first_party()));
    assert_eq!(ran.result.unwrap(), 0, "{}", ran.out);
    (f, signed)
}

#[test]
fn a_verified_sync_records_the_floor_of_the_signed_entry_in_a_private_file() {
    use std::os::unix::fs::PermissionsExt;
    let (f, _) = synced_signed_style();
    let floors = floors(&f);
    let key_id = signed_fixture::Key::primary().public().key_id();
    let project = fs::canonicalize(f.project()).unwrap();
    let seen: Vec<[&str; 6]> = floors
        .iter()
        .map(|fl| {
            [
                fl.project.as_str(),
                fl.id.as_str(),
                fl.source_kind.as_str(),
                fl.registry.as_str(),
                fl.namespace.as_str(),
                fl.key_id.as_str(),
            ]
        })
        .collect();
    assert_eq!(
        seen,
        [[
            project.to_str().unwrap(),
            "style",
            "oci",
            "r.example",
            "slopvac",
            key_id.as_str(),
        ]]
    );
    let mode = fs::metadata(f.state().join("provenance.json"))
        .unwrap()
        .permissions()
        .mode();
    assert_eq!(mode & 0o777, 0o600);
}

#[test]
fn sync_refuses_a_lock_that_moves_a_signed_id_to_a_path_source_and_installs_nothing() {
    let (f, _) = synced_signed_style();
    let digest = in_place_project(&f);
    f.write_lock(&[path_entry("style", "1.0.0", "plugins/style", &digest)]);
    let ran = f.run(&["sync"], false, |s| s.policy(first_party()));
    let err = ran.result.unwrap_err();
    assert_eq!(err.code(), "lock-provenance-downgrade");
    assert_eq!(err.exit_code(), 2);
    assert_eq!(
        err.to_string(),
        "`style` was locked from `r.example/slopvac` with a verified signature, and the lock \
         entry now has a path source; check who changed the lock, then pass \
         `--allow-provenance-downgrade` to accept it"
    );
    assert_eq!(ran.out, "");
    assert_eq!(floors(&f).len(), 1);
}

#[test]
fn sync_refuses_a_lock_entry_that_drops_the_signature_before_it_reports_sync_unsigned() {
    let (f, signed) = synced_signed_style();
    let unsigned = signed
        .split("\n[plugins.signature]")
        .next()
        .unwrap()
        .to_owned();
    f.write_lock(&[unsigned]);
    let err = f
        .run(&["sync"], false, |s| s.policy(first_party()))
        .result
        .unwrap_err();
    assert_eq!(err.code(), "lock-provenance-downgrade");
    assert!(
        err.to_string()
            .contains("and the lock entry now records no signature;"),
        "{err}"
    );

    // The flag waives the floor only: an OCI entry still needs its signature.
    let err = f
        .run(&["sync", "--allow-provenance-downgrade"], false, |s| {
            s.policy(first_party())
        })
        .result
        .unwrap_err();
    assert_eq!(err.code(), "sync-unsigned");
    assert_eq!(floors(&f).len(), 1);
}

#[test]
fn sync_refuses_a_lock_entry_that_names_another_namespace() {
    let (f, signed) = synced_signed_style();
    f.write_lock(&[signed.replace("r.example/slopvac/", "r.example/acme/")]);
    let err = f
        .run(&["sync"], false, |s| s.policy(first_party()))
        .result
        .unwrap_err();
    assert_eq!(err.code(), "lock-provenance-downgrade");
    assert!(
        err.to_string()
            .contains("and the lock entry now names `r.example/acme`;"),
        "{err}"
    );
}

#[test]
fn sync_with_the_flag_accepts_the_change_and_clears_the_floor() {
    let (f, _) = synced_signed_style();
    let digest = in_place_project(&f);
    f.write_lock(&[path_entry("style", "1.0.0", "plugins/style", &digest)]);
    let ran = f.run(&["sync", "--allow-provenance-downgrade"], false, |s| {
        s.policy(first_party())
    });
    assert_eq!(ran.result.unwrap(), 0, "{}", ran.out);
    assert!(
        ran.out.starts_with("style 1.0.0: in place\n"),
        "{}",
        ran.out
    );
    assert_eq!(floors(&f), Vec::<Floor>::new());

    // The floor is gone, so the next sync needs no flag.
    let ran = f.run(&["sync"], false, |s| s.policy(first_party()));
    assert_eq!(ran.result.unwrap(), 0, "{}", ran.out);
}

#[test]
fn a_floor_binds_only_the_project_that_set_it() {
    let (f, _) = synced_signed_style();
    let other = f.base.path().join("other");
    fs::create_dir_all(&other).unwrap();
    let digest = in_place_project(&f);
    let text = format!(
        "schema_version = 3\n{}",
        path_entry("style", "1.0.0", "plugins/style", &digest)
    );
    let lock = slopvac_plugins::lock::Lockfile::parse(&text).unwrap();
    ProvenanceStore::open(f.state())
        .check(&other, lock.packs())
        .unwrap();
}

/// Record the floor that the signed code plugin `fake` sets in the fixture's project, as a
/// verified sync of it does.
fn floor_for_signed_fake(f: &Fixture) {
    let p = signed_fixture::publish_as(
        signed_fixture::CODE_TYPE,
        &signed_fixture::Key::primary(),
        "slopvac",
        "fake",
        "1.0.0",
        NOT_BEFORE,
        &[("slopvac-plugin.toml", b"x")],
    );
    let text = format!("schema_version = 3\n{}", signed_oci_entry(&p));
    let lock = slopvac_plugins::lock::Lockfile::parse(&text).unwrap();
    ProvenanceStore::open(f.state())
        .record(&f.project(), lock.packs(), false)
        .unwrap();
}

#[test]
fn trust_refuses_a_lock_that_moves_a_signed_id_to_a_git_source_and_records_nothing() {
    let f = Fixture::new();
    floor_for_signed_fake(&f);
    f.write_lock(&[code_path_entry(
        "fake",
        &format!("git+https://example.invalid/acme/fake.git@{GIT_PIN}"),
        OTHER_HASH,
    )]);
    let err = f
        .run(&["trust", "fake"], false, with_loader(&f))
        .result
        .unwrap_err();
    assert_eq!(err.code(), "lock-provenance-downgrade");
    assert!(
        err.to_string()
            .contains("and the lock entry now has a git source;"),
        "{err}"
    );
    assert_eq!(TrustStore::open(f.state()).records().unwrap().len(), 0);
}

#[test]
fn trust_with_the_flag_records_trust_for_the_changed_entry_and_keeps_the_floor() {
    let f = Fixture::new();
    floor_for_signed_fake(&f);
    f.write_lock(&[code_path_entry("fake", "plugins/fake", OTHER_HASH)]);
    let ran = f.run(
        &["trust", "fake", "--allow-provenance-downgrade"],
        false,
        with_loader(&f),
    );
    assert_eq!(ran.result.unwrap(), 0, "{}", ran.out);
    assert!(
        provenance_line(&ran.out).ends_with("; unsigned"),
        "{}",
        ran.out
    );
    assert_eq!(TrustStore::open(f.state()).records().unwrap().len(), 1);
    // Only sync and update write the record.
    assert_eq!(floors(&f).len(), 1);
}

#[test]
fn a_damaged_record_stops_sync_with_the_store_code_and_quotes_nothing_from_it() {
    let f = Fixture::new();
    let path = f.state().join("provenance.json");
    fs::create_dir_all(f.state()).unwrap();
    fs::write(&path, b"{\"secret-text\": [").unwrap();
    let digest = in_place_project(&f);
    f.write_lock(&[path_entry("style", "1.0.0", "plugins/style", &digest)]);
    let err = f.run(&["sync"], false, |s| s).result.unwrap_err();
    assert_eq!(err.code(), "plugins-store-failed");
    assert_eq!(
        err.to_string(),
        "the provenance record <external>/provenance.json is damaged: it does not hold a valid \
         provenance record"
    );
    assert_eq!(fs::read(&path).unwrap(), b"{\"secret-text\": [");
}
