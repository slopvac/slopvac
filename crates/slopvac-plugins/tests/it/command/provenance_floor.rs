//! The lock provenance floor: `sync` and `trust` refuse a lock entry that drops the verified
//! signature of an id or changes its source kind, registry or namespace, unless the user passes
//! `--allow-provenance-downgrade` (plugins.md, section 7; threat model TM-95 and TM-96).

use super::*;
use slopvac_plugins::provenance::{DowngradeCause, Floor, ProvenanceError, ProvenanceStore};
use std::sync::atomic::{AtomicBool, Ordering};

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
    cached_signed(f, "style")
}

/// The data plugin `id` 1.0.0, signed in the first-party namespace and cached as a sync leaves
/// it, and its lock entry.
fn cached_signed(f: &Fixture, id: &str) -> String {
    let manifest = common::plugin_manifest(id, "1.0.0", "data");
    let p = signed_fixture::publish(
        &signed_fixture::Key::primary(),
        "slopvac",
        id,
        "1.0.0",
        NOT_BEFORE,
        &[
            ("slopvac-plugin.toml", manifest.as_bytes()),
            ("rules.yml", b"a: b\n"),
        ],
    );
    p.cache_into(&f.cache());
    format!(
        "\n[[plugins]]\nid = \"{id}\"\nkind = \"data\"\nversion = \"1.0.0\"\nslopvac_api = 1\n\
         source = \"oci://r.example/slopvac/{id}:1.0.0\"\ndigest = \"{}\"\n\n\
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
    // The flag cannot help here, as the second run shows, so the refusal sends the user to
    // restore the signed entry and never tells them to pass it.
    assert!(
        err.to_string()
            .contains("restore the lock entry that records the verified signature"),
        "{err}"
    );
    assert!(!err.to_string().contains("then pass"), "{err}");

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
        .check(&other, lock.plugins(), false)
        .unwrap();
}

/// The floor names a registry host as the pin scope does: in ASCII lowercase, with the HTTPS
/// port 443 implied. Another spelling of the same host meets the floor in the check of `sync`,
/// `trust` and the load, and in the check of `update`; another port is another origin.
#[rstest::rstest]
#[case::upper_case("R.Example", true)]
#[case::explicit_https_port("r.example:443", true)]
#[case::both("R.EXAMPLE:443", true)]
#[case::another_port("r.example:8443", false)]
fn a_floor_compares_the_registry_host_as_the_pin_scope_does(
    #[case] host: &str,
    #[case] meets: bool,
) {
    let f = Fixture::new();
    floor_for_style_from(&f, "r.example", "slopvac");
    let lock = slopvac_plugins::lock::Lockfile::parse(&format!(
        "schema_version = 3\n{}",
        style_entry_from(host, "slopvac")
    ))
    .unwrap();
    let store = ProvenanceStore::open(f.state());

    let checked = store.check(&f.project(), lock.plugins(), false);
    let held = store.hold().unwrap();
    let updated = held.check_update(&f.project(), lock.plugins(), false);

    // Meeting the floor is no error; another origin is a downgrade that names the change.
    let refused = |e: ProvenanceError| {
        matches!(
            e,
            ProvenanceError::Downgrade {
                cause: DowngradeCause::Changed,
                ..
            }
        )
    };
    assert_eq!(
        checked.map_err(refused),
        if meets { Ok(()) } else { Err(true) }
    );
    assert_eq!(
        updated.map(|deferred| deferred.len()).map_err(refused),
        if meets { Ok(0) } else { Err(true) }
    );
}

/// Record the floor that the signed code plugin `fake` sets in the fixture's project, as a
/// verified sync of it does.
pub(super) fn floor_for_signed_fake(f: &Fixture) {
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
        .record(&f.project(), lock.plugins(), false)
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
fn a_record_that_is_not_json_stops_sync_with_the_store_code_and_quotes_nothing_from_it() {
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

#[test]
fn a_record_with_no_floors_field_is_refused_as_incomplete() {
    let f = Fixture::new();
    let path = f.state().join("provenance.json");
    fs::create_dir_all(f.state()).unwrap();
    fs::write(&path, b"{\"schema_version\": 1}").unwrap();
    let digest = in_place_project(&f);
    f.write_lock(&[path_entry("style", "1.0.0", "plugins/style", &digest)]);
    let err = f.run(&["sync"], false, |s| s).result.unwrap_err();
    assert_eq!(err.code(), "plugins-store-failed");
    assert_eq!(
        err.to_string(),
        "the provenance record <external>/provenance.json is damaged: it does not hold a valid \
         provenance record"
    );
    assert_eq!(fs::read(&path).unwrap(), b"{\"schema_version\": 1}");
}

/// Write a record that does not parse, so any read of it fails.
fn damage_record(f: &Fixture) {
    fs::create_dir_all(f.state()).unwrap();
    fs::write(f.state().join("provenance.json"), b"[").unwrap();
}

#[test]
fn sync_with_the_flag_still_refuses_a_damaged_record_before_it_installs_anything() {
    let f = Fixture::new();
    let signed = cached_signed_style(&f);
    f.write_lock(&[signed]);
    damage_record(&f);
    let err = f
        .run(&["sync", "--allow-provenance-downgrade"], false, |s| {
            s.policy(first_party())
        })
        .result
        .unwrap_err();
    assert_eq!(err.code(), "plugins-store-failed");
    let status = f.run(&["status"], false, |s| s.policy(first_party()));
    assert!(
        status.out.contains("style 1.0.0 (data): not installed"),
        "{}",
        status.out
    );
}

#[test]
fn trust_with_the_flag_still_refuses_a_damaged_record_and_records_nothing() {
    let f = Fixture::new();
    f.write_lock(&[code_path_entry("fake", "plugins/fake", OTHER_HASH)]);
    damage_record(&f);
    let err = f
        .run(
            &["trust", "fake", "--allow-provenance-downgrade"],
            false,
            with_loader(&f),
        )
        .result
        .unwrap_err();
    assert_eq!(err.code(), "plugins-store-failed");
    assert_eq!(TrustStore::open(f.state()).records().unwrap().len(), 0);
}

/// A registry with the signed `acme/style` 1.2.0 and 1.3.0, the lock entry of 1.2.0 from it, and
/// the key policy that pins the signing key for it.
struct AcmeStyle {
    server: Server,
    entry: String,
    policy: KeyPolicy,
}

impl AcmeStyle {
    fn new(f: &Fixture) -> Self {
        Self::with_130_signed_at(f, "2026-11-05T00:00:00Z")
    }

    /// As [`Self::new`], with the `notBefore` of release 1.3.0 at `not_before_130`.
    fn with_130_signed_at(f: &Fixture, not_before_130: &str) -> Self {
        let key = signed_fixture::Key::primary();
        let plugin: &[u8] = b"id = \"style\"\n";
        let release = |version: &str, not_before: &str| {
            let manifest = common::plugin_manifest("style", version, "data");
            signed_fixture::publish(
                &key,
                "acme",
                "style",
                version,
                not_before,
                &[
                    ("pack.toml", plugin),
                    ("slopvac-plugin.toml", manifest.as_bytes()),
                ],
            )
        };
        let v120 = release("1.2.0", NOT_BEFORE);
        let v130 = release("1.3.0", not_before_130);
        let entry = format!(
            "\n[[plugins]]\nid = \"style\"\nkind = \"data\"\nversion = \"1.2.0\"\nslopvac_api = 1\n\
             source = \"oci://{{reg}}/acme/style:1.2.0\"\ndigest = \"{}\"\n\n\
             [plugins.signature]\nkey_id = \"{}\"\nnot_before = \"{NOT_BEFORE}\"\n",
            v120.digest, v120.key_id
        );
        let server = signed_registry(vec![("1.2.0", v120), ("1.3.0", v130)]);
        let reg = server.registry();
        let file = f.key_file(
            "acme.pub",
            &format!(
                "untrusted comment: test key\n{}\n",
                key.public().to_base64()
            ),
        );
        let fp = key.public().fingerprint();
        let pinned = f.run(
            &["pin", "acme", &fp, "--key", &file, "--registry", &reg],
            false,
            |s| s,
        );
        assert_eq!(pinned.result.unwrap(), 0, "{}", pinned.out);
        let policy = KeyPolicy {
            pinned: TrustStore::open(f.state()).pinned_map().unwrap(),
            ..KeyPolicy::default()
        };
        Self {
            entry: entry.replace("{reg}", &reg),
            server,
            policy,
        }
    }

    fn registry(&self) -> String {
        self.server.registry()
    }

    fn run_update(&self, f: &Fixture, args: &[&str], fault: bool) -> Ran {
        let policy = self.policy.clone();
        f.run(args, true, move |s| {
            let s = s.range("style", "^1.2").policy(policy);
            if fault { s.lock_write_fault() } else { s }
        })
    }
}

/// Record a floor for `style` in the fixture's project from `namespace` on `registry`, as an
/// earlier verified sync of an entry from there would.
fn floor_for_style_from(f: &Fixture, registry: &str, namespace: &str) {
    let text = format!(
        "schema_version = 3\n{}",
        style_entry_from(registry, namespace)
    );
    let lock = slopvac_plugins::lock::Lockfile::parse(&text).unwrap();
    ProvenanceStore::open(f.state())
        .record(&f.project(), lock.plugins(), false)
        .unwrap();
}

/// A signed lock entry of `style` from `namespace` on `registry`.
fn style_entry_from(registry: &str, namespace: &str) -> String {
    format!(
        "\n[[plugins]]\nid = \"style\"\nkind = \"data\"\nversion = \"1.0.0\"\n\
         slopvac_api = 1\nsource = \"oci://{registry}/{namespace}/style:1.0.0\"\n\
         digest = \"{OTHER_HASH}\"\n\n\
         [plugins.signature]\nkey_id = \"ABCDEF0123456789\"\nnot_before = \"{NOT_BEFORE}\"\n"
    )
}

fn origins(f: &Fixture) -> Vec<(String, String, String)> {
    floors(f)
        .into_iter()
        .map(|fl| (fl.id, fl.registry, fl.namespace))
        .collect()
}

fn lock_bytes(f: &Fixture) -> Vec<u8> {
    fs::read(f.project().join(".slopvac/plugins.lock")).unwrap()
}

#[test]
fn update_refuses_a_lock_whose_origin_differs_from_the_floor_and_changes_nothing() {
    let f = Fixture::new();
    let acme = AcmeStyle::new(&f);
    let reg = acme.registry();
    floor_for_style_from(&f, &reg, "slopvac");
    f.write_lock(std::slice::from_ref(&acme.entry));
    let lock = lock_bytes(&f);

    let err = acme.run_update(&f, &["update"], false).result.unwrap_err();

    assert_eq!(err.code(), "lock-provenance-downgrade");
    assert!(
        err.to_string()
            .contains(&format!("and the lock entry now names `{reg}/acme`;")),
        "{err}"
    );
    assert_eq!(lock_bytes(&f), lock);
    assert_eq!(
        origins(&f),
        [("style".to_owned(), reg, "slopvac".to_owned())]
    );
}

#[test]
fn update_with_the_flag_moves_the_lock_and_the_floor_to_the_new_origin() {
    let f = Fixture::new();
    let acme = AcmeStyle::new(&f);
    let reg = acme.registry();
    floor_for_style_from(&f, &reg, "slopvac");
    f.write_lock(std::slice::from_ref(&acme.entry));

    let ran = acme.run_update(&f, &["update", "--allow-provenance-downgrade"], false);

    assert_eq!(ran.result.unwrap(), 0, "{}", ran.out);
    let lock = slopvac_plugins::lock::read_project_lock(&f.project(), false).unwrap();
    let style = lock.get(&"style".parse().unwrap()).unwrap();
    assert_eq!(style.version.to_string(), "1.3.0");
    assert_eq!(origins(&f), [("style".to_owned(), reg, "acme".to_owned())]);
}

/// `--allow-provenance-downgrade` waives the floor comparison only: an update to a release
/// signed with an older `notBefore` than the lock records is refused with the flag too, and the
/// lock stays as it was (threat-model.md, section 5.3, Rollback).
#[test]
fn update_with_the_flag_still_refuses_a_release_signed_before_the_locked_one() {
    let f = Fixture::new();
    let acme = AcmeStyle::with_130_signed_at(&f, "2026-10-01T00:00:00Z");
    f.write_lock(std::slice::from_ref(&acme.entry));
    let lock = lock_bytes(&f);

    let ran = acme.run_update(&f, &["update", "--allow-provenance-downgrade"], false);

    // The refusal withholds its cause. The control is
    // `update_with_the_flag_moves_the_lock_and_the_floor_to_the_new_origin`, whose 1.3.0 differs
    // only in a later `notBefore` and is accepted.
    assert_eq!(ran.result.unwrap(), 2, "{}", ran.out);
    assert_eq!(ran.out, "style: refused: signature-invalid\n");
    assert_eq!(lock_bytes(&f), lock);
}

#[test]
fn update_records_the_floor_before_it_writes_the_lock() {
    let f = Fixture::new();
    let acme = AcmeStyle::new(&f);
    let reg = acme.registry();
    f.write_lock(std::slice::from_ref(&acme.entry));
    let lock = lock_bytes(&f);

    let err = acme.run_update(&f, &["update"], true).result.unwrap_err();

    assert_eq!(err.code(), "update-failed");
    assert_eq!(lock_bytes(&f), lock);
    assert_eq!(
        origins(&f),
        [("style".to_owned(), reg.clone(), "acme".to_owned())]
    );

    // A retry writes the lock, and the floor stays.
    let ran = acme.run_update(&f, &["update"], false);
    assert_eq!(ran.result.unwrap(), 0, "{}", ran.out);
    assert_eq!(origins(&f), [("style".to_owned(), reg, "acme".to_owned())]);
    assert_eq!(pending(&f), [false]);
}

/// Whether each floor still marks a successor that update recorded before its lock write.
fn pending(f: &Fixture) -> Vec<bool> {
    floors(f).iter().map(|fl| fl.pending.is_some()).collect()
}

impl AcmeStyle {
    /// The lock entry of 1.2.0 with no signature, as a lock that predates signing holds it.
    fn unsigned_entry(&self) -> String {
        let (unsigned, _) = self.entry.split_once("\n[plugins.signature]").unwrap();
        format!("{unsigned}\n")
    }
}

/// A lock with an access ACL is refused before the record names a successor, and the refusal
/// says why, with the lock's project-relative path.
#[cfg(any(target_os = "linux", target_os = "android"))]
#[test]
fn an_update_of_a_lock_with_an_access_acl_is_refused_before_the_record_changes() {
    let f = Fixture::new();
    let acme = AcmeStyle::new(&f);
    f.write_lock(&[acme.unsigned_entry()]);
    let lock = lock_bytes(&f);
    let lock_path = f.project().join(".slopvac/plugins.lock");
    support::give_access_acl(&lock_path);
    let acl = support::access_acl(&lock_path);
    let before = origins(&f);
    let err = acme.run_update(&f, &["update"], false).result.unwrap_err();
    assert_eq!(err.code(), "update-failed", "{err}");
    let shown = err.to_string();
    assert!(
        shown.contains("`.slopvac/plugins.lock` has an access control list"),
        "{shown}"
    );
    assert!(!shown.contains(f.project().to_str().unwrap()), "{shown}");
    assert_eq!(lock_bytes(&f), lock);
    assert_eq!(support::access_acl(&lock_path), acl);
    assert_eq!(origins(&f), before);
    assert_eq!(pending(&f), Vec::<bool>::new());
}
#[test]
fn an_update_from_an_unsigned_entry_whose_lock_write_failed_completes_on_a_plain_retry() {
    let f = Fixture::new();
    let acme = AcmeStyle::new(&f);
    let reg = acme.registry();
    f.write_lock(&[acme.unsigned_entry()]);
    let lock = lock_bytes(&f);

    let err = acme.run_update(&f, &["update"], true).result.unwrap_err();

    assert_eq!(err.code(), "update-failed");
    assert_eq!(lock_bytes(&f), lock);
    assert_eq!(
        origins(&f),
        [("style".to_owned(), reg.clone(), "acme".to_owned())]
    );
    assert_eq!(pending(&f), [true]);

    // The retry resolves to the successor that the floor marks, so it completes.
    let ran = acme.run_update(&f, &["update"], false);
    assert_eq!(ran.result.unwrap(), 0, "{}", ran.out);
    let lock = slopvac_plugins::lock::read_project_lock(&f.project(), false).unwrap();
    let style = lock.get(&"style".parse().unwrap()).unwrap();
    assert_eq!(style.version.to_string(), "1.3.0");
    assert!(style.signature.is_some());
    assert_eq!(origins(&f), [("style".to_owned(), reg, "acme".to_owned())]);
    assert_eq!(pending(&f), [false]);
}

#[test]
fn a_retry_that_resolves_to_another_entry_than_the_pending_successor_is_refused() {
    let f = Fixture::new();
    let acme = AcmeStyle::new(&f);
    f.write_lock(&[acme.unsigned_entry()]);
    let err = acme.run_update(&f, &["update"], true).result.unwrap_err();
    assert_eq!(err.code(), "update-failed");

    // The lock now names another namespace, so the retry cannot land on the marked successor.
    let elsewhere = acme
        .unsigned_entry()
        .replace("/acme/style:", "/other/style:");
    f.write_lock(std::slice::from_ref(&elsewhere));
    let lock = lock_bytes(&f);
    let err = acme.run_update(&f, &["update"], false).result.unwrap_err();

    assert_eq!(err.code(), "lock-provenance-downgrade");
    assert_eq!(lock_bytes(&f), lock);
    assert_eq!(pending(&f), [true]);
}

#[test]
fn a_sync_waits_for_another_sync_from_its_check_to_its_record_and_then_meets_its_floor() {
    use slopvac_plugins::provenance::ProvenanceHooks;
    use std::sync::{Arc, Mutex, mpsc};
    use std::time::Duration;

    let f = Fixture::new();
    let signed = cached_signed_style(&f);
    f.write_lock(std::slice::from_ref(&signed));
    let moved = signed.replace("/slopvac/style:", "/acme/style:");
    let (checked_tx, checked_rx) = mpsc::channel::<()>();
    let (waiting_tx, waiting_rx) = mpsc::channel::<()>();
    let waiting_rx = Mutex::new(waiting_rx);
    // The first sync stops after its check until the second sync finds the guard held. The
    // timeout only ends the wait when no guard spans the check and the record.
    let first = ProvenanceHooks {
        checked: Some(Arc::new(move || {
            checked_tx.send(()).unwrap();
            let _ = waiting_rx
                .lock()
                .unwrap()
                .recv_timeout(Duration::from_secs(10));
        })),
        ..ProvenanceHooks::default()
    };
    let second = ProvenanceHooks {
        waiting: Some(Arc::new(move || {
            let _ = waiting_tx.send(());
        })),
        ..ProvenanceHooks::default()
    };

    let (a, b) = std::thread::scope(|s| {
        let a = s.spawn(|| {
            f.run(&["sync"], false, |st| {
                st.policy(first_party()).provenance_hooks(first)
            })
        });
        checked_rx.recv_timeout(Duration::from_secs(60)).unwrap();
        f.write_lock(std::slice::from_ref(&moved));
        let b = s.spawn(|| {
            f.run(&["sync"], false, |st| {
                st.policy(first_party()).provenance_hooks(second)
            })
        });
        (a.join().unwrap(), b.join().unwrap())
    });

    assert_eq!(a.result.unwrap(), 0, "{}", a.out);
    assert_eq!(b.result.unwrap_err().code(), "lock-provenance-downgrade");
    assert_eq!(
        origins(&f),
        [(
            "style".to_owned(),
            "r.example".to_owned(),
            "slopvac".to_owned()
        )]
    );
}

#[test]
fn a_sync_json_whose_record_fails_keeps_the_revocation_notice_it_raised() {
    use slopvac_plugins::provenance::ProvenanceHooks;
    use std::os::unix::fs::PermissionsExt;
    use std::sync::Arc;

    let f = Fixture::uncached();
    let signed = cached_signed_style(&f);
    f.write_lock(std::slice::from_ref(&signed));
    // The check passes, then the state directory turns read-only, so only the record fails.
    let state = f.state();
    let hooks = ProvenanceHooks {
        checked: Some(Arc::new(move || {
            fs::set_permissions(&state, fs::Permissions::from_mode(0o500)).unwrap();
        })),
        ..ProvenanceHooks::default()
    };

    let ran = f.run_json(&["sync"], false, |st| {
        st.policy(first_party()).provenance_hooks(hooks)
    });
    fs::set_permissions(f.state(), fs::Permissions::from_mode(0o700)).unwrap();

    let err = ran.result.unwrap_err();
    let doc = plugins_output::document(&ran.out);
    assert_eq!(doc["error"]["code"], err.code(), "{}", ran.out);
    assert!(doc.get("result").is_none(), "{}", ran.out);
    assert_eq!(
        plugins_output::notice_codes(&doc),
        ["revocation-list-missing"],
        "{}",
        ran.out
    );
}

/// Sync records the floor of each verified entry before it publishes the entry's tree, so a
/// floor that cannot be recorded leaves no installed tree without it (threat model K15).
#[test]
fn a_sync_whose_floor_record_fails_publishes_no_tree() {
    use slopvac_plugins::provenance::ProvenanceHooks;
    use std::os::unix::fs::PermissionsExt;
    use std::sync::Arc;

    let f = Fixture::uncached();
    let signed = cached_signed_style(&f);
    f.write_lock(std::slice::from_ref(&signed));
    // The check passes, then the state directory turns read-only, so only the record fails.
    let state = f.state();
    let hooks = ProvenanceHooks {
        checked: Some(Arc::new(move || {
            fs::set_permissions(&state, fs::Permissions::from_mode(0o500)).unwrap();
        })),
        ..ProvenanceHooks::default()
    };

    let ran = f.run(&["sync"], false, |st| {
        st.policy(first_party()).provenance_hooks(hooks)
    });
    fs::set_permissions(f.state(), fs::Permissions::from_mode(0o700)).unwrap();

    assert_eq!(ran.result.unwrap_err().code(), "plugins-store-failed");
    assert_eq!(floors(&f), Vec::<Floor>::new());
    assert_eq!(
        published_trees(&f),
        Vec::<String>::new(),
        "a tree was published without its floor"
    );
}

/// The names in the store's tree directory other than its staging directory. An absent
/// directory holds none; any other failure to read it fails the test.
fn published_trees(f: &Fixture) -> Vec<String> {
    let trees = match fs::read_dir(f.cache().join("trees")) {
        Ok(dir) => dir,
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => return Vec::new(),
        Err(e) => panic!("the tree directory cannot be read: {e}"),
    };
    trees
        .map(|e| e.unwrap().file_name().into_string().unwrap())
        .filter(|n| n != ".staging")
        .collect()
}

/// The lock entry of `style` from the project directory that [`in_place_project`] writes, as a
/// code plugin. The tree's manifest names a data plugin, so the install refuses it.
fn in_place_style_of_the_wrong_kind(f: &Fixture) -> String {
    let digest = in_place_project(f);
    path_entry("style", "1.0.0", "plugins/style", &digest)
        .replace("kind = \"data\"", "kind = \"code\"")
}

/// The floor of an entry moves only once its replacement is installed: a sync with the flag
/// whose replacement fails at its install leaves the floor that the earlier sync recorded.
#[test]
fn a_sync_with_the_flag_whose_replacement_fails_its_install_keeps_the_previous_floor() {
    let (f, _) = synced_signed_style();
    let before = floors(&f);
    f.write_lock(&[in_place_style_of_the_wrong_kind(&f)]);

    let ran = f.run(&["sync", "--allow-provenance-downgrade"], false, |s| {
        s.policy(first_party())
    });

    let err = ran.result.unwrap_err();
    assert_eq!(err.exit_code(), 2, "{err}");
    assert_eq!(err.code(), "plugin-manifest-mismatch", "{err}");
    assert_eq!(floors(&f), before);
}

/// A sync that stops after its first write of the record leaves the floor of each entry whose
/// replacement it has not installed, and the next sync still meets that floor. The entry that
/// the sync installs first, `accent`, has no floor, so the sync records one before it installs
/// that entry; the floor of `style` moves only after its replacement is installed.
#[test]
fn a_sync_interrupted_after_its_first_record_write_keeps_the_floor_of_the_replacement_it_has_not_installed()
 {
    use slopvac_plugins::provenance::ProvenanceHooks;
    use std::sync::Arc;

    let (f, _) = synced_signed_style();
    let before = floors(&f);
    let accent = cached_signed(&f, "accent");
    let digest = in_place_project(&f);
    f.write_lock(&[
        accent,
        path_entry("style", "1.0.0", "plugins/style", &digest),
    ]);
    // The process stops right after the write, as an interrupted sync does: no code of the sync
    // runs after it.
    let hooks = ProvenanceHooks {
        written: Some(Arc::new(|| panic!("interrupted after a record write"))),
        ..ProvenanceHooks::default()
    };

    let interrupted = std::thread::scope(|s| {
        s.spawn(|| {
            f.run(&["sync", "--allow-provenance-downgrade"], false, |st| {
                st.policy(first_party()).provenance_hooks(hooks)
            })
        })
        .join()
    });

    assert!(interrupted.is_err(), "the sync was not interrupted");
    let style: Vec<Floor> = floors(&f)
        .into_iter()
        .filter(|fl| fl.id == "style")
        .collect();
    assert_eq!(style, before);
    // Recovery: the floor of `style` still stands, so a plain sync of the replacement is refused.
    let err = f
        .run(&["sync"], false, |s| s.policy(first_party()))
        .result
        .unwrap_err();
    assert_eq!(err.code(), "lock-provenance-downgrade", "{err}");
    assert_eq!(
        floors(&f)
            .into_iter()
            .filter(|fl| fl.id == "style")
            .collect::<Vec<_>>(),
        before
    );
}

/// The rotation of `acme` from the primary to the secondary test key, signed by both.
struct AcmeRotation {
    statement: String,
    old_signature: String,
    new_signature: String,
    new_key: slopvac_plugins::sign::PublicKey,
}

impl AcmeRotation {
    fn new() -> Self {
        let (old, new) = (
            signed_fixture::Key::primary(),
            signed_fixture::Key::secondary(),
        );
        let (old_pk, new_key) = (old.public(), new.public());
        let statement = format!(
            "{{\"namespace\":\"acme\",\"newKey\":\"{}\",\"newKeyId\":\"{}\",\"notBefore\":\"2026-11-10T00:00:00Z\",\"oldKeyId\":\"{}\",\"schema_version\":1,\"type\":\"rotation\"}}",
            new_key.to_base64(),
            new_key.key_id(),
            old_pk.key_id()
        );
        Self {
            old_signature: old.sign(statement.as_bytes()),
            new_signature: new.sign(statement.as_bytes()),
            statement,
            new_key,
        }
    }

    /// Write the three files of the rotation and return the `rotate` arguments for the pin of
    /// `acme` on `registry`.
    fn command(&self, f: &Fixture, registry: &str) -> Vec<String> {
        let file = |name: &str, text: &str| {
            let path = f.base.path().join(name);
            fs::write(&path, text).unwrap();
            path.to_string_lossy().into_owned()
        };
        vec![
            "rotate".into(),
            "acme".into(),
            self.new_key.fingerprint(),
            "--registry".into(),
            registry.into(),
            "--statement".into(),
            file("rotation.json", &self.statement),
            "--old-signature".into(),
            file("old.minisig", &self.old_signature),
            "--new-signature".into(),
            file("new.minisig", &self.new_signature),
        ]
    }
}

/// A hook that, the first time the provenance check of a run passes, rotates the pin of `acme` on
/// `registry` from the primary to the secondary test key, as a `plugins rotate` that returns
/// while the run is between its policy snapshot and its signature check.
fn rotation_after_the_check(
    state: PathBuf,
    registry: String,
) -> slopvac_plugins::provenance::ProvenanceHooks {
    use slopvac_plugins::revoke::RevocationList;
    use slopvac_plugins::sign::RotationProof;
    use std::sync::Arc;

    let done = AtomicBool::new(false);
    slopvac_plugins::provenance::ProvenanceHooks {
        checked: Some(Arc::new(move || {
            if done.swap(true, Ordering::SeqCst) {
                return;
            }
            let rotation = AcmeRotation::new();
            TrustStore::open(&state)
                .rotate_key(
                    &PinScope::new(&registry, "acme"),
                    &RotationProof {
                        statement: rotation.statement.as_bytes(),
                        old_signature: &rotation.old_signature,
                        new_signature: &rotation.new_signature,
                        new_key: &rotation.new_key,
                    },
                    &RevocationList::default(),
                    "2026-11-14T00:00:00Z",
                )
                .unwrap();
        })),
        ..slopvac_plugins::provenance::ProvenanceHooks::default()
    }
}

/// A rotation that returns while `sync` runs takes effect at once: the sync verified the entry
/// against the pin it read at its start, but it checks the pins again before it publishes, so
/// the entry that the old key signed installs nothing (threat model section 5.3, plugins K16).
#[test]
fn a_rotation_that_returns_during_a_sync_stops_it_before_it_publishes() {
    let f = Fixture::new();
    let acme = AcmeStyle::new(&f);
    f.write_lock(std::slice::from_ref(&acme.entry));
    let hooks = rotation_after_the_check(f.state(), acme.registry());
    let policy = acme.policy.clone();

    let ran = f.run(&["sync"], true, |s| {
        s.policy(policy).provenance_hooks(hooks)
    });

    assert_eq!(ran.result.unwrap_err().code(), "signature-invalid");
    assert_eq!(
        published_trees(&f),
        Vec::<String>::new(),
        "a tree the old key signed was published"
    );
    assert_eq!(floors(&f), Vec::<Floor>::new());
}

/// A rotation that returns while `update` runs takes effect at once: the update verified the
/// new release against the pin it read at its start, but it checks the pins again before it
/// writes the lock, so the lock does not move to a release that the old key signed.
#[test]
fn a_rotation_that_returns_during_an_update_leaves_the_lock_as_it_was() {
    let f = Fixture::new();
    let acme = AcmeStyle::new(&f);
    f.write_lock(std::slice::from_ref(&acme.entry));
    let lock = lock_bytes(&f);
    let hooks = rotation_after_the_check(f.state(), acme.registry());
    let policy = acme.policy.clone();

    let ran = f.run(&["update"], true, |s| {
        s.range("style", "^1.2")
            .policy(policy)
            .provenance_hooks(hooks)
    });

    assert_eq!(ran.result.unwrap_err().code(), "signature-invalid");
    assert_eq!(lock_bytes(&f), lock);
}

/// Make the trust store's lock file of the fixture impossible to open for writing, and return
/// what puts it back.
fn block_the_trust_lock(f: &Fixture) -> impl FnOnce() {
    use std::os::unix::fs::PermissionsExt;
    let lock = f.state().join("trust.lock");
    fs::create_dir_all(f.state()).unwrap();
    fs::write(&lock, b"").unwrap();
    fs::set_permissions(&lock, fs::Permissions::from_mode(0o000)).unwrap();
    move || fs::set_permissions(&lock, fs::Permissions::from_mode(0o600)).unwrap()
}

/// Only an entry that a pinned key verified needs the trust store's lock before it is
/// published, since only a pin can change under the run: a sync of a first-party entry and a
/// path entry runs while that lock cannot be taken.
#[test]
fn a_sync_that_publishes_no_entry_verified_by_a_pin_takes_no_trust_store_lock() {
    let f = Fixture::new();
    let accent = cached_signed(&f, "accent");
    let digest = in_place_project(&f);
    f.write_lock(&[
        accent,
        path_entry("style", "1.0.0", "plugins/style", &digest),
    ]);
    let unblock = block_the_trust_lock(&f);

    let ran = f.run(&["sync"], false, |s| s.policy(first_party()));
    unblock();

    assert_eq!(ran.result.unwrap(), 0, "{}", ran.out);
    assert_eq!(published_trees(&f).len(), 1, "{}", ran.out);
}

/// An update that moves no entry publishes nothing that a pin verified, so it runs while the
/// trust store's lock cannot be taken.
#[test]
fn an_update_that_moves_nothing_takes_no_trust_store_lock() {
    let f = Fixture::new();
    let acme = AcmeStyle::new(&f);
    f.write_lock(std::slice::from_ref(&acme.entry));
    let lock = lock_bytes(&f);
    let policy = acme.policy.clone();
    let unblock = block_the_trust_lock(&f);

    let ran = f.run(&["update"], true, |s| {
        s.range("style", "=1.2.0").policy(policy)
    });
    unblock();

    assert_eq!(ran.result.unwrap(), 0, "{}", ran.out);
    assert_eq!(lock_bytes(&f), lock);
}

/// A rotation that returns while `trust` runs on a data plugin takes effect at once: the
/// command read the pins at its start, but it checks the signature again under the trust
/// store's lock, against the pins as they are then, and records under that same lock. So the
/// entry that the old key signed gets no approval, and the store is as the rotation left it.
#[test]
fn a_rotation_that_returns_during_a_data_trust_leaves_no_approval() {
    use slopvac_plugins::provenance::ProvenanceHooks;
    use std::sync::{Arc, Mutex};
    let f = Fixture::new();
    let acme = AcmeStyle::new(&f);
    f.write_lock(std::slice::from_ref(&acme.entry));
    let policy = acme.policy.clone();
    let synced = f.run(&["sync"], true, |s| s.policy(policy.clone()));
    assert_eq!(synced.result.unwrap(), 0, "{}", synced.out);
    // The rotation runs after the command's provenance check, and the store's bytes are kept as
    // the rotation left them.
    let rotate = rotation_after_the_check(f.state(), acme.registry())
        .checked
        .unwrap();
    let rotated = Arc::new(Mutex::new(Vec::new()));
    let hooks = {
        let (rotated, state) = (Arc::clone(&rotated), f.state());
        ProvenanceHooks {
            checked: Some(Arc::new(move || {
                rotate();
                *rotated.lock().unwrap() = fs::read(state.join("trust.json")).unwrap();
            })),
            ..ProvenanceHooks::default()
        }
    };

    let ran = f.run(&["trust", "style"], false, |s| {
        s.policy(policy).provenance_hooks(hooks)
    });

    assert_eq!(ran.result.unwrap_err().code(), "signature-invalid");
    assert!(!ran.out.contains("trusted `style`"), "{}", ran.out);
    assert_eq!(
        fs::read(f.state().join("trust.json")).unwrap(),
        *rotated.lock().unwrap()
    );
}

/// What a `plugins trust` run saw when a `plugins rotate` started at its signature check.
struct RaceAtTheCheck {
    trusted: Ran,
    /// The rotation's run and the store's records when it returned, or `None` when `trust`
    /// never checked a signature, so the rotation never started.
    rotated: Option<(Ran, Vec<slopvac_plugins::trust::TrustRecord>)>,
    /// The store file when `trust` had checked the signature.
    at_check: Vec<u8>,
}

/// Run `trust` with hooks that start `plugins rotate <rotate>` in a second thread once `trust`
/// has checked a signature, and report what each saw.
///
/// If the store's lock is free at the check, or once `trust` releases it, `trust` waits there
/// until the rotation returns: a release before the write therefore always puts the whole
/// rotation before the write, on every run. A probe of the lock that fails, and a rotation that
/// has not returned within [`ROTATION_DEADLINE`], fail the test in place of a wait. The release
/// hook also runs as such a failure drops the pins, and never waits then: a second panic would
/// abort the test process.
fn rotate_at_the_trust_check(
    f: &Fixture,
    rotate: &[String],
    trust: impl FnOnce(slopvac_plugins::trust::TrustStoreHooks) -> Ran,
) -> RaceAtTheCheck {
    use slopvac_plugins::trust::TrustStoreHooks;
    use std::sync::{Arc, Mutex, mpsc};
    let (start, started) = mpsc::channel::<()>();
    let (report, returned) = mpsc::channel::<()>();
    // Returns once the rotation has, the first time only. A `trust` that never checked leaves
    // the rotation unstarted, and nothing waits for it.
    let returned = Mutex::new(Some(returned));
    let wait_for_rotation = Arc::new(move || {
        let taken = returned.lock().unwrap().take();
        if let Some(returned) = taken {
            returned
                .recv_timeout(ROTATION_DEADLINE)
                .expect("the rotation did not return while `trust` waited for it");
        }
    });
    let checked = Arc::new(AtomicBool::new(false));
    let at_check = Arc::new(Mutex::new(Vec::new()));
    let hooks = TrustStoreHooks {
        checked: Some({
            let (wait, checked, at_check) = (
                Arc::clone(&wait_for_rotation),
                Arc::clone(&checked),
                Arc::clone(&at_check),
            );
            let state = f.state();
            Arc::new(move || {
                *at_check.lock().unwrap() = fs::read(state.join("trust.json")).unwrap();
                let locked = trust_lock_held(&state);
                start.send(()).unwrap();
                // Set only now: the release hook waits only for a rotation that was started.
                checked.store(true, Ordering::SeqCst);
                if !locked {
                    wait();
                }
            })
        }),
        released: Some({
            let checked = Arc::clone(&checked);
            Arc::new(move || {
                if checked.load(Ordering::SeqCst) && !std::thread::panicking() {
                    wait_for_rotation();
                }
            })
        }),
        ..TrustStoreHooks::default()
    };

    let (trusted, rotated) = std::thread::scope(|scope| {
        let rotation = scope.spawn(move || {
            started.recv().ok()?;
            let words: Vec<&str> = rotate.iter().map(String::as_str).collect();
            let ran = f.run(&words, false, |s| s);
            // The store as the rotation found it on return.
            let records = TrustStore::open(f.state()).records().unwrap();
            // `trust` stops listening once its wait has failed the test.
            let _ = report.send(());
            Some((ran, records))
        });
        let trusted = trust(hooks);
        (trusted, rotation.join().unwrap())
    });
    let at_check = at_check.lock().unwrap().clone();
    RaceAtTheCheck {
        trusted,
        rotated,
        at_check,
    }
}

/// How long `trust` waits for the rotation to return before the test fails. Only a lock
/// regression comes near it: the rotation then waits on the lock that `trust` holds.
const ROTATION_DEADLINE: std::time::Duration = std::time::Duration::from_secs(20);

/// Whether another holder has the trust store's lock in `state` now: a second open of the file
/// cannot take the lock. `trust` has created the file by its check, so a probe that cannot open
/// or lock it fails the test rather than reading as a free lock.
fn trust_lock_held(state: &Path) -> bool {
    let path = state.join("trust.lock");
    let file = fs::OpenOptions::new()
        .write(true)
        .open(&path)
        .unwrap_or_else(|e| panic!("open {}: {e}", path.display()));
    match file.try_lock() {
        Ok(()) => false,
        Err(fs::TryLockError::WouldBlock) => true,
        Err(fs::TryLockError::Error(e)) => panic!("probe the lock {}: {e}", path.display()),
    }
}

/// The names of `records`.
fn record_names(records: &[slopvac_plugins::trust::TrustRecord]) -> Vec<String> {
    records.iter().map(|r| r.name.clone()).collect()
}

/// A `plugins rotate` that starts between the signature check of `trust` on a data plugin and
/// its approval write cannot finish before that write, so no approval is recorded for a
/// signature whose key was already rotated out (threat model section 5.3).
#[test]
fn a_rotation_started_between_the_check_and_the_record_of_a_data_trust_finishes_after_it() {
    let f = Fixture::new();
    let acme = AcmeStyle::new(&f);
    f.write_lock(std::slice::from_ref(&acme.entry));
    let policy = acme.policy.clone();
    let synced = f.run(&["sync"], true, |s| s.policy(policy.clone()));
    assert_eq!(synced.result.unwrap(), 0, "{}", synced.out);
    let rotation = AcmeRotation::new();
    let args = rotation.command(&f, &acme.registry());
    let before = fs::read(f.state().join("trust.json")).unwrap();

    let race = rotate_at_the_trust_check(&f, &args, |hooks| {
        f.run(&["trust", "style"], false, |s| {
            s.policy(policy).trust_hooks(hooks)
        })
    });

    assert_eq!(race.trusted.result.unwrap(), 0, "{}", race.trusted.out);
    let (rotated, records_at_return) = race.rotated.expect("`trust` never checked a signature");
    assert_eq!(rotated.result.unwrap(), 0, "{}", rotated.out);
    assert_eq!(
        record_names(&records_at_return),
        ["style"],
        "the rotation finished before the approval was written"
    );
    assert_eq!(
        race.at_check, before,
        "the approval was written before the signature was checked"
    );
    // The rotation then kept the approval and replaced the pin.
    let store = TrustStore::open(f.state());
    assert_eq!(store.records().unwrap(), records_at_return);
    assert_eq!(
        f.pinned(),
        [(
            acme.registry(),
            "acme".to_owned(),
            rotation.new_key.fingerprint()
        )]
    );
}

/// The registry of the signed code plugin `fake`.
const ACME_CODE_REGISTRY: &str = "r.example";

/// The code plugin `fake` 1.0.0, signed in `acme` on [`ACME_CODE_REGISTRY`] by the primary test
/// key, cached as a sync leaves it and locked, with that key pinned for the pair and a cached
/// revocation list, as `rotate` needs. Returns the key policy with that pin.
fn signed_acme_code(f: &Fixture) -> KeyPolicy {
    let key = signed_fixture::Key::primary();
    let p = signed_fixture::publish_as(
        signed_fixture::CODE_TYPE,
        &key,
        "acme",
        "fake",
        "1.0.0",
        NOT_BEFORE,
        &[("slopvac-plugin.toml", b"x")],
    );
    p.cache_into(&f.cache());
    f.write_lock(&[format!(
        "\n[[plugins]]\nid = \"fake\"\nkind = \"code\"\nversion = \"1.0.0\"\nslopvac_api = 1\n\
         source = \"oci://{ACME_CODE_REGISTRY}/acme/fake:1.0.0\"\ndigest = \"{}\"\n\n\
         [plugins.signature]\nkey_id = \"{}\"\nnot_before = \"{NOT_BEFORE}\"\n",
        p.digest, p.key_id
    )]);
    let policy = common::pinned_in_store(
        &f.state(),
        &[(PinScope::new(ACME_CODE_REGISTRY, "acme"), key.public())],
    );
    f.revoke(&[]);
    policy
}

/// A rotation that returns after `trust` on a code plugin read its key policy and before it
/// takes the store's lock refuses the trust: the signature is checked again against the pins
/// under that lock, and no approval is written for the rotated-out key (threat model section
/// 5.3).
#[test]
fn a_rotation_that_returns_during_a_code_trust_leaves_no_approval() {
    let f = Fixture::new();
    let policy = signed_acme_code(&f);
    let hooks = rotation_after_the_check(f.state(), ACME_CODE_REGISTRY.to_owned());

    let ran = f.run(&["trust", "fake"], false, |s| {
        s.loader(TreeLoader::new(f.base.path(), "fake"))
            .policy(policy)
            .provenance_hooks(hooks)
    });

    assert_eq!(ran.result.unwrap_err().code(), "signature-invalid");
    assert_eq!(
        record_names(&TrustStore::open(f.state()).records().unwrap()),
        Vec::<String>::new()
    );
}

/// The one cached blob of `f` that holds a minisign signature.
fn cached_minisig(f: &Fixture) -> PathBuf {
    let blobs = f.cache().join("blobs");
    let mut found = fs::read_dir(&blobs)
        .unwrap()
        .map(|e| e.unwrap().path())
        .filter(|p| fs::read(p).unwrap().starts_with(b"untrusted comment:"));
    let minisig = found.next().expect("no cached signature");
    assert!(found.next().is_none(), "more than one cached signature");
    minisig
}

/// A cached signature that is gone by the time `trust` on a code plugin checks it again under
/// the store's lock is a missing signature, as at load: `signature-invalid`, and no approval is
/// recorded (docs/contract/plugins.md, section 8).
#[test]
fn a_signature_removed_between_the_checks_of_a_code_trust_is_a_missing_signature() {
    use std::sync::Arc;

    let f = Fixture::new();
    let policy = signed_acme_code(&f);
    let minisig = cached_minisig(&f);
    let removed = Arc::new(AtomicBool::new(false));
    let hooks = slopvac_plugins::trust::TrustStoreHooks {
        // The check against the run's policy has read the signature by the time `trust` takes
        // the lock for its second check.
        held: Some({
            let removed = Arc::clone(&removed);
            Arc::new(move || {
                fs::remove_file(&minisig).unwrap();
                removed.store(true, Ordering::SeqCst);
            })
        }),
        ..slopvac_plugins::trust::TrustStoreHooks::default()
    };

    let ran = f.run(&["trust", "fake"], false, |s| {
        s.loader(TreeLoader::new(f.base.path(), "fake"))
            .policy(policy)
            .trust_hooks(hooks)
    });

    assert!(
        removed.load(Ordering::SeqCst),
        "`trust` never took the lock"
    );
    assert_eq!(ran.result.unwrap_err().code(), "signature-invalid");
    assert_eq!(
        record_names(&TrustStore::open(f.state()).records().unwrap()),
        Vec::<String>::new()
    );
}

/// A `plugins rotate` that starts between the signature check of `trust` on a code plugin and
/// its approval write either finishes after that write, or `trust` records nothing: no approval
/// is written for a signature whose key the store no longer pins (threat model section 5.3).
#[test]
fn a_rotation_started_between_the_check_and_the_record_of_a_code_trust_finishes_after_it() {
    let f = Fixture::new();
    let policy = signed_acme_code(&f);
    let rotation = AcmeRotation::new();
    let args = rotation.command(&f, ACME_CODE_REGISTRY);
    let before = fs::read(f.state().join("trust.json")).unwrap();

    let race = rotate_at_the_trust_check(&f, &args, |hooks| {
        f.run(&["trust", "fake"], false, |s| {
            s.loader(TreeLoader::new(f.base.path(), "fake"))
                .policy(policy)
                .trust_hooks(hooks)
        })
    });

    let (rotated, records_at_return) = race.rotated.expect("`trust` never checked a signature");
    assert_eq!(rotated.result.unwrap(), 0, "{}", rotated.out);
    let records = TrustStore::open(f.state()).records().unwrap();
    match race.trusted.result {
        // Recorded: the rotation found the approval when it returned, and kept it.
        Ok(code) => {
            assert_eq!(code, 0, "{}", race.trusted.out);
            assert_eq!(
                record_names(&records_at_return),
                ["fake"],
                "the rotation finished before the approval was written"
            );
            assert_eq!(records, records_at_return);
        }
        // Refused as a signature that the live pins do not verify, and nothing was recorded.
        Err(e) => {
            assert_eq!(e.code(), "signature-invalid", "{e}");
            assert_eq!(record_names(&records), Vec::<String>::new());
        }
    }
    assert_eq!(
        race.at_check, before,
        "the approval was written before the signature was checked"
    );
    assert_eq!(
        f.pinned(),
        [(
            ACME_CODE_REGISTRY.to_owned(),
            "acme".to_owned(),
            rotation.new_key.fingerprint()
        )]
    );
}
