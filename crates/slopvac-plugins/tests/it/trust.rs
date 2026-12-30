//! Trust store and gate tests (H20, TM-6, TM-9, TM-22, TM-26, TM-28, TM-29, N8).
//!
//! Store, hash, revocation and gate-decision tests run on every platform; they
//! call `SpawnGate::check` and never start a process. Tests that start the fake
//! plugin or the Python SDK example through the host, or depend on Unix
//! permissions and symlinks, live in `unix_only`.
#![allow(
    clippy::expect_used,
    clippy::panic,
    clippy::unwrap_used,
    reason = "test code: a panic is a failed test"
)]

use crate::common;
use crate::log_capture;
#[cfg(unix)]
use slopvac_fs::fork_fence::FencedCommand as _;

use std::collections::HashSet;
use std::fs;
use std::path::{Path, PathBuf};

use common::decl;
use flate2::Compression;
use flate2::write::GzEncoder;
use serde_json::json;
use slopvac_plugins::extract::{Limits, TreeHash, evict, extract_targz};
use slopvac_plugins::oci::Digest;
use slopvac_plugins::protocol::{FeatureSet, HookDecl};
use slopvac_plugins::sign::{PinScope, PublicKey};
use slopvac_plugins::trust::{
    DeclSummary, FileCause, Revocation, TrustEnv, TrustError, TrustGate, TrustInputs, TrustKey,
    TrustRecord, TrustState, TrustStore, VerifiedPlugin, data_trust_hash, is_forbidden_env_name,
    parse_trust_env, trust_hash,
};
use slopvac_plugins::{PluginDeclaration, PluginError, PluginSpec, SpawnGate};

const PLUGIN_PY: &str = include_str!("../fixtures/fake_plugin.py");
const NOW: &str = "2026-11-14T12:00:00Z";

/// A directory of the test's own, made under a new random name in the temporary directory or in
/// a given one, so it never takes over a directory that exists. A failed removal fails the test.
struct Scratch(PathBuf);

impl Scratch {
    fn new(name: &str) -> Self {
        let made = tempfile::Builder::new()
            .prefix(&format!("slopvac-trust-{name}-"))
            .tempdir()
            .unwrap();
        Self(made.keep())
    }
    /// A new directory in `parent`, a shared directory such as a sticky one: made with mode 0700
    /// under a random name, and refused if the name exists.
    #[cfg(unix)]
    fn new_in(parent: &std::path::Path, name: &str) -> Self {
        use std::hash::{BuildHasher, Hasher};
        use std::os::unix::fs::DirBuilderExt;
        let random = std::collections::hash_map::RandomState::new()
            .build_hasher()
            .finish();
        let path = parent.join(format!("slopvac-trust-{name}-{random:016x}"));
        fs::DirBuilder::new().mode(0o700).create(&path).unwrap();
        Self(path)
    }
    fn dir(&self, name: &str) -> PathBuf {
        self.0.join(name)
    }
}

impl Drop for Scratch {
    #[expect(
        clippy::print_stderr,
        reason = "a failed removal during a panic is printed, because a second panic in a drop aborts"
    )]
    fn drop(&mut self) {
        if let Err(e) = evict(&self.0) {
            assert!(
                std::thread::panicking(),
                "the scratch directory is removed: {e}"
            );
            eprintln!("the scratch directory was not removed: {e}");
        }
    }
}

fn targz(files: &[(&str, &[u8])]) -> Vec<u8> {
    let mut tar = tar::Builder::new(Vec::new());
    for (name, data) in files {
        let mut h = tar::Header::new_gnu();
        h.set_size(data.len() as u64);
        h.set_mode(0o644);
        h.set_cksum();
        tar.append_data(&mut h, name, *data).unwrap();
    }
    let bytes = tar.into_inner().unwrap();
    let mut enc = GzEncoder::new(Vec::new(), Compression::default());
    std::io::Write::write_all(&mut enc, &bytes).unwrap();
    enc.finish().unwrap()
}

fn install(s: &Scratch, version: &str, extra: &str) -> VerifiedPlugin {
    install_in(&s.dir("cache"), version, extra)
}

fn install_in(store: &std::path::Path, version: &str, extra: &str) -> VerifiedPlugin {
    let archive = targz(&[
        ("plugin.py", PLUGIN_PY.as_bytes()),
        ("VERSION", version.as_bytes()),
        ("extra", extra.as_bytes()),
    ]);
    let out = extract_targz(archive.as_slice(), store, Limits::default()).unwrap();
    VerifiedPlugin {
        exec: slopvac_plugins::extract::ExecSource::Listed,
        name: "fake".into(),
        version: Some(version.into()),
        source: "oci:ghcr.io/acme/fake".into(),
        manifest: common::manifest_of(&out.root),
        root: out.root,
        tree: out.hash,
        manifest_digest: Some(Digest::of(version.as_bytes()).to_string()),
        key_fingerprint: Some("f".repeat(64)),
        key_id: Some("ABCDEF0123456789".into()),
        runtime: Ok(None),
        in_place: None,
    }
}

/// A spec whose program is `plugin.py` inside the verified tree. Never started.
fn spec_for(vp: &VerifiedPlugin, declaration: PluginDeclaration) -> PluginSpec {
    PluginSpec {
        name: vp.name.clone(),
        program: vp.root.join("plugin.py"),
        args: vec!["ok".into(), "{}".into()],
        cwd: vp.root.clone(),
        declaration,
        path_env: std::env::join_paths([std::env::temp_dir()])
            .unwrap()
            .into_string()
            .unwrap(),
        env: vec![],
    }
}

fn trust(gate: &TrustGate, vp: &VerifiedPlugin, spec: &PluginSpec) {
    gate.record_trust(vp, spec, NOW).unwrap();
}

fn gate(s: &Scratch, vp: &VerifiedPlugin) -> TrustGate {
    TrustGate::new(TrustStore::open(s.dir("state")), vec![], vec![vp.clone()])
        .with_run_dir(s.dir("runs"))
}

fn hash_of(g: &TrustGate, vp: &VerifiedPlugin, spec: &PluginSpec) -> Digest {
    g.state(vp, spec).unwrap().0
}

fn record(hash: &str, name: &str) -> TrustRecord {
    TrustRecord {
        hash: hash.into(),
        name: name.into(),
        version: None,
        source: "test".into(),
        key_fingerprint: None,
        manifest_digest: None,
        key_id: None,
        trust_key_id: None,
        declaration: DeclSummary::of(&decl()),
        recorded_at: NOW.into(),
    }
}

#[test]
fn an_untrusted_plugin_is_refused_and_names_the_command_and_hash() {
    let s = Scratch::new("untrusted");
    let vp = install(&s, "1.0.0", "");
    let spec = spec_for(&vp, decl());
    let g = gate(&s, &vp).with_configured(["fake".parse().unwrap()]);
    let hash = hash_of(&g, &vp, &spec);
    let err = g.check(&spec).unwrap_err();
    let PluginError::Untrusted(target) = &err else {
        panic!("{err:?}");
    };
    assert_eq!(target.label(), format!("fake ({hash})"));
    assert_eq!(
        target
            .command_id()
            .map(slopvac_plugins::lock::PluginId::as_str),
        Some("fake")
    );
    let text = err.to_string();
    let (explanation, hint) = text.split_once("; ").unwrap();
    assert!(
        explanation.contains(&hash.to_string()),
        "the explanation names the hash: {text}"
    );
    assert!(
        hint.ends_with("`slopvac plugins trust fake`"),
        "the hint names the plugin id alone: {text}"
    );
}

/// A gate that is not told the plugin is configured refuses it without naming a trust command,
/// because the user did not ask for that plugin.
#[test]
fn an_untrusted_plugin_the_config_does_not_list_is_refused_without_a_trust_command() {
    let s = Scratch::new("untrusted-unlisted");
    let vp = install(&s, "1.0.0", "");
    let spec = spec_for(&vp, decl());
    let g = gate(&s, &vp).with_configured(["other".parse().unwrap()]);
    let err = g.check(&spec).unwrap_err();
    let PluginError::Untrusted(target) = &err else {
        panic!("{err:?}");
    };
    assert_eq!(target.command_id(), None);
    let text = err.to_string();
    assert!(text.contains("sha256:"), "{text}");
    assert!(!text.contains("plugins trust"), "{text}");
}

#[test]
fn n8_a_failed_check_records_nothing() {
    let s = Scratch::new("n8");
    let vp = install(&s, "1.0.0", "");
    let spec = spec_for(&vp, decl());
    assert!(gate(&s, &vp).check(&spec).is_err());
    assert!(
        !s.dir("state").exists(),
        "checking must not create or write the store"
    );
}

#[test]
fn a_trusted_plugin_passes_the_gate() {
    let s = Scratch::new("trusted");
    let vp = install(&s, "1.0.0", "");
    let spec = spec_for(&vp, decl());
    let g = gate(&s, &vp);
    trust(&g, &vp, &spec);
    g.check(&spec).unwrap();
}

/// A launch pinned to its preflight hash spawns only as that launch. Both launches are trusted,
/// so only the pin tells them apart.
#[test]
fn a_pinned_launch_with_another_trusted_hash_is_refused_as_changed() {
    let s = Scratch::new("pinned");
    let vp = install(&s, "1.0.0", "");
    let spec = spec_for(&vp, decl());
    let mut other = spec.clone();
    other.args.push("--extra".into());
    let g = gate(&s, &vp);
    trust(&g, &vp, &spec);
    trust(&g, &vp, &other);
    let pin = hash_of(&g, &vp, &spec);
    let g = gate(&s, &vp).with_expected_launch(&vp.name, pin);

    let err = g.check(&other).unwrap_err();

    assert!(matches!(err, PluginError::LaunchChanged(_)), "{err:?}");
    assert_eq!(err.slopvac_code(), "plugin-launch-changed");
    g.check(&spec).unwrap();
}

/// The pin does not replace the fresh trust answer of the spawn: a launch that matches its pin
/// but lost its trust since the preflight is still refused as untrusted.
#[test]
fn a_pinned_launch_that_lost_its_trust_is_refused_as_untrusted() {
    let s = Scratch::new("pinned-untrusted");
    let vp = install(&s, "1.0.0", "");
    let spec = spec_for(&vp, decl());
    let pin = hash_of(&gate(&s, &vp), &vp, &spec);
    let g = gate(&s, &vp).with_expected_launch(&vp.name, pin);

    let err = g.check(&spec).unwrap_err();

    assert!(matches!(err, PluginError::Untrusted(_)), "{err:?}");
}

#[test]
fn tm9_an_update_with_a_changed_declaration_needs_new_trust_and_shows_the_diff() {
    let s = Scratch::new("tm9");
    let v1 = install(&s, "1.0.0", "");
    let spec1 = spec_for(&v1, decl());
    trust(&gate(&s, &v1), &v1, &spec1);

    let v2 = install(&s, "2.0.0", "");
    let mut wider = decl();
    wider.network = true;
    wider.hooks.push(HookDecl::new("scorer", "main"));
    let spec2 = spec_for(&v2, wider);
    let g2 = gate(&s, &v2);
    let err = g2.check(&spec2).unwrap_err();
    assert!(matches!(err, PluginError::Untrusted(_)), "{err:?}");
    let (_, state) = g2.state(&v2, &spec2).unwrap();
    let TrustState::Untrusted {
        changes,
        previously_trusted,
    } = state
    else {
        panic!("{state:?}")
    };
    assert!(previously_trusted);
    assert_eq!(
        changes,
        ["network: false -> true", "hook added: scorer/main"]
    );
    let records = TrustStore::open(s.dir("state")).records().unwrap();
    assert!(
        records
            .iter()
            .all(|r| r.version.as_deref() == Some("1.0.0")),
        "an update never records trust"
    );
}

#[test]
fn tm9_an_update_shows_removed_hooks_and_feature_differences_exactly() {
    let s = Scratch::new("tm9-diff");
    let features = |required: &[&str], optional: &[&str]| FeatureSet {
        required: required.iter().map(|x| (*x).to_owned()).collect(),
        optional: optional.iter().map(|x| (*x).to_owned()).collect(),
    };
    let mut old = decl();
    old.features = features(&["r1"], &["o1", "o3"]);
    let v1 = install(&s, "1.0.0", "");
    trust(&gate(&s, &v1), &v1, &spec_for(&v1, old));

    let mut new = decl();
    new.hooks.retain(|h| h.kind != "fixer");
    new.features = features(&["r2"], &["o1", "o2"]);
    let v2 = install(&s, "2.0.0", "");
    let (_, state) = gate(&s, &v2).state(&v2, &spec_for(&v2, new)).unwrap();
    let TrustState::Untrusted { changes, .. } = state else {
        panic!("{state:?}")
    };
    assert_eq!(
        changes,
        [
            "hook removed: fixer/main",
            "required feature added: r2",
            "required feature removed: r1",
            "optional feature added: o2",
            "optional feature removed: o3",
        ]
    );
}

/// A hook declaration of `kind/id` that reads `formats`.
fn reading(kind: &str, id: &str, formats: &[&str]) -> HookDecl {
    HookDecl {
        formats: formats.iter().map(|f| (*f).to_owned()).collect(),
        ..HookDecl::new(kind, id)
    }
}

fn with_hooks(hooks: Vec<HookDecl>) -> DeclSummary {
    DeclSummary::of(&PluginDeclaration {
        network: false,
        hooks,
        features: FeatureSet::default(),
    })
}

/// TM-66: the declaration diff names a `binary-extractor` hook and each format it gains or
/// loses, so a reviewer sees which containers the plugin will receive.
#[test]
fn a_declaration_diff_names_each_format_a_hook_gains_or_loses() {
    let old = with_hooks(vec![
        reading("binary-extractor", "a", &["docx", "odt"]),
        reading("binary-extractor", "gone", &["png"]),
    ]);
    let new = with_hooks(vec![
        reading("binary-extractor", "a", &["pptx", "docx"]),
        reading("binary-extractor", "b", &["xlsx"]),
    ]);
    assert_eq!(
        old.diff(&new),
        [
            "hook added: binary-extractor/b",
            "hook removed: binary-extractor/gone",
            "hook binary-extractor/a format added: pptx",
            "hook binary-extractor/a format removed: odt",
            "hook binary-extractor/b format added: xlsx",
            "hook binary-extractor/gone format removed: png",
        ]
    );
    assert_eq!(new.diff(&new), Vec::<String>::new());
}

/// TM-66: a `binary-extractor` hook, and each format it reads, is part of the trust hash, so
/// adding the capability or widening its formats needs a new trust decision.
#[test]
fn a_binary_extractor_hook_and_its_formats_change_the_trust_hash() {
    let s = Scratch::new("tm66-hash");
    let vp = install(&s, "1.0.0", "");
    let g = gate(&s, &vp);
    let hash_with = |hooks: Vec<HookDecl>| {
        let declaration = PluginDeclaration {
            network: false,
            hooks,
            features: FeatureSet::default(),
        };
        hash_of(&g, &vp, &spec_for(&vp, declaration))
    };
    let none = hash_with(vec![]);
    let docx = hash_with(vec![reading("binary-extractor", "a", &["docx"])]);
    let xlsx = hash_with(vec![reading("binary-extractor", "a", &["docx", "xlsx"])]);
    assert_ne!(none, docx);
    assert_ne!(docx, xlsx);
}

/// The host accepts a hook offered within any entry of the same `kind/id`, so a summary keeps
/// one hook whose formats are the sorted union of all its entries.
#[test]
fn a_hook_listed_twice_keeps_the_union_of_the_formats_of_its_entries() {
    let summary = with_hooks(vec![
        reading("binary-extractor", "office", &["xlsx", "docx"]),
        reading("binary-extractor", "office", &["odt", "docx"]),
    ]);
    assert_eq!(summary.hooks, ["binary-extractor/office"]);
    assert_eq!(
        summary.hook_formats,
        Some(std::collections::BTreeMap::from([(
            "binary-extractor/office".to_owned(),
            vec!["docx".to_owned(), "odt".to_owned(), "xlsx".to_owned()],
        )]))
    );
}

#[test]
fn a_record_without_formats_gives_one_line_only_when_the_new_declaration_lists_formats() {
    let unrecorded = |hooks| DeclSummary {
        hook_formats: None,
        ..with_hooks(hooks)
    };
    let old = unrecorded(vec![reading("binary-extractor", "a", &["docx"])]);
    let new = with_hooks(vec![
        reading("binary-extractor", "a", &["docx"]),
        reading("binary-extractor", "b", &["pptx", "xlsx"]),
    ]);
    assert_eq!(
        old.diff(&new),
        [
            "hook added: binary-extractor/b",
            "formats not recorded: the trusted record predates hook formats, so format changes cannot be shown",
        ]
    );
    let plain = unrecorded(vec![HookDecl::new("tagger", "main")]);
    assert_eq!(
        plain.diff(&with_hooks(vec![HookDecl::new("tagger", "main")])),
        Vec::<String>::new()
    );
}

#[test]
fn tm28_a_trust_file_in_the_project_grants_nothing() {
    let s = Scratch::new("tm28");
    let vp = install(&s, "1.0.0", "");
    let spec = spec_for(&vp, decl());
    let rogue = TrustGate::new(
        TrustStore::open(s.dir("project/.slopvac")),
        vec![],
        vec![vp.clone()],
    );
    trust(&rogue, &vp, &spec);
    assert!(s.dir("project/.slopvac/trust.json").exists());
    let err = gate(&s, &vp).check(&spec).unwrap_err();
    assert!(matches!(err, PluginError::Untrusted(_)), "{err:?}");
}

#[test]
fn tm29_slopvac_trust_accepts_content_hashes_only() {
    assert!(matches!(
        parse_trust_env("my-plugin"),
        Err(TrustError::NotAHash(1))
    ));
    assert!(matches!(
        parse_trust_env("1.0.0, latest"),
        Err(TrustError::NotAHash(1))
    ));
    let valid = Digest::of(b"x");
    assert!(matches!(
        parse_trust_env(&format!("{valid}, latest")),
        Err(TrustError::NotAHash(2))
    ));
    assert!(matches!(
        parse_trust_env(&format!("{valid},, sha256:abc {valid}")),
        Err(TrustError::NotAHash(2))
    ));
    assert_eq!(parse_trust_env("").unwrap(), Vec::<Digest>::new());
}

#[test]
fn slopvac_trust_is_parsed_on_demand_and_every_clone_gives_the_same_answer() {
    let valid = Digest::of(b"x");
    let good = TrustEnv::new(&valid.to_string());
    assert_eq!(good.hashes().unwrap(), [valid]);
    assert_eq!(good.clone().hashes().unwrap(), good.hashes().unwrap());
    assert_eq!(TrustEnv::new("").hashes().unwrap(), []);
    assert_eq!(TrustEnv::default().hashes().unwrap(), []);

    let bad = TrustEnv::new("sha256:abc");
    assert!(matches!(bad.hashes(), Err(TrustError::NotAHash(1))));
    assert!(matches!(bad.clone().hashes(), Err(TrustError::NotAHash(1))));
    assert!(matches!(bad.hashes(), Err(TrustError::NotAHash(1))));
}

#[test]
fn tm29_a_wrong_env_hash_grants_nothing_and_the_right_one_does_without_writing() {
    let s = Scratch::new("tm29");
    let vp = install(&s, "1.0.0", "");
    let spec = spec_for(&vp, decl());
    let wrong = Digest::of(b"some other plugin");
    let g = TrustGate::new(
        TrustStore::open(s.dir("state")),
        vec![wrong],
        vec![vp.clone()],
    );
    assert!(matches!(g.check(&spec), Err(PluginError::Untrusted(_))));

    let hash = hash_of(&gate(&s, &vp), &vp, &spec);
    let env = parse_trust_env(&format!("{}, {}", Digest::of(b"x"), hash)).unwrap();
    let g = TrustGate::new(TrustStore::open(s.dir("state")), env, vec![vp.clone()])
        .with_run_dir(s.dir("runs"));
    assert_eq!(g.state(&vp, &spec).unwrap().1, TrustState::TrustedByEnv);
    g.check(&spec).unwrap();
    assert!(
        !s.dir("state").exists(),
        "SLOPVAC_TRUST is read-only configuration"
    );
}

#[test]
fn a_revoked_trust_hash_is_inert_even_with_a_record() {
    let s = Scratch::new("revoked-hash");
    let vp = install(&s, "1.0.0", "");
    let spec = spec_for(&vp, decl());
    trust(&gate(&s, &vp), &vp, &spec);
    let hash = hash_of(&gate(&s, &vp), &vp, &spec);
    let g = gate(&s, &vp).with_revoked([Revocation::TrustHash(hash)]);
    assert_eq!(g.state(&vp, &spec).unwrap().1, TrustState::Revoked);
    assert!(matches!(g.check(&spec), Err(PluginError::Untrusted(_))));
}

fn revocations(vp: &VerifiedPlugin) -> [(&'static str, Revocation); 2] {
    [
        (
            "manifest digest",
            Revocation::ManifestDigest(
                Digest::parse(vp.manifest_digest.as_ref().unwrap()).unwrap(),
            ),
        ),
        (
            "publisher key",
            Revocation::PublisherKey(vp.key_fingerprint.clone().unwrap()),
        ),
    ]
}

#[test]
fn tm26_a_revoked_manifest_digest_or_publisher_key_stops_a_recorded_plugin() {
    let s = Scratch::new("revoked-typed");
    let vp = install(&s, "1.0.0", "");
    let spec = spec_for(&vp, decl());
    trust(&gate(&s, &vp), &vp, &spec);
    for (what, rev) in revocations(&vp) {
        let g = gate(&s, &vp).with_revoked([rev]);
        assert_eq!(
            g.state(&vp, &spec).unwrap().1,
            TrustState::Revoked,
            "{what}"
        );
        assert!(
            matches!(g.check(&spec), Err(PluginError::Untrusted(_))),
            "{what}"
        );
    }
}

/// `Debug` of the value shows no part of it: the value can hold a secret that a person pasted.
#[test]
fn the_debug_text_of_a_trust_env_shows_no_part_of_the_value() {
    let secret = "sha256:0123456789abcdefghijklmnopqrstuvwxyz";
    let env = TrustEnv::new(secret);
    let before = format!("{env:?}");
    let _ = env.hashes();
    let after = format!("{env:?}");

    for text in [before, after] {
        for window in secret.as_bytes().windows(8) {
            let window = std::str::from_utf8(window).unwrap();
            assert!(!text.contains(window), "`{window}` in {text}");
        }
    }
}

#[test]
fn tm26_a_revocation_beats_slopvac_trust_too() {
    let s = Scratch::new("revoked-env");
    let vp = install(&s, "1.0.0", "");
    let spec = spec_for(&vp, decl());
    let hash = hash_of(&gate(&s, &vp), &vp, &spec);
    for (what, rev) in revocations(&vp) {
        let g = TrustGate::new(
            TrustStore::open(s.dir("state")),
            vec![hash.clone()],
            vec![vp.clone()],
        )
        .with_revoked([rev]);
        assert_eq!(
            g.state(&vp, &spec).unwrap().1,
            TrustState::Revoked,
            "{what}"
        );
        assert!(g.check(&spec).is_err(), "{what}");
    }
}

#[test]
fn tm26_a_revocation_of_something_else_changes_nothing() {
    let s = Scratch::new("revoked-other");
    let vp = install(&s, "1.0.0", "");
    let spec = spec_for(&vp, decl());
    let g = gate(&s, &vp).with_revoked([
        Revocation::ManifestDigest(Digest::of(b"another manifest")),
        Revocation::PublisherKey("0".repeat(64)),
        Revocation::TrustHash(Digest::of(b"another plugin")),
    ]);
    trust(&g, &vp, &spec);
    g.check(&spec).unwrap();
}

#[test]
fn a_plugin_that_runs_from_somewhere_else_is_refused() {
    let s = Scratch::new("cwd");
    let vp = install(&s, "1.0.0", "");
    let mut spec = spec_for(&vp, decl());
    let g = gate(&s, &vp);
    trust(&g, &vp, &spec);
    spec.cwd = s.dir("elsewhere");
    assert!(matches!(g.check(&spec), Err(PluginError::HashMismatch(_))));
}

#[test]
fn a_trust_record_does_not_cover_the_same_tree_at_another_location() {
    let s = Scratch::new("moved");
    let vp = install(&s, "1.0.0", "");
    let spec = spec_for(&vp, decl());
    trust(&gate(&s, &vp), &vp, &spec);

    let archive = targz(&[
        ("plugin.py", PLUGIN_PY.as_bytes()),
        ("VERSION", b"1.0.0"),
        ("extra", b""),
    ]);
    let out = extract_targz(archive.as_slice(), &s.dir("elsewhere"), Limits::default()).unwrap();
    assert_eq!(out.hash, vp.tree, "the same tree");
    assert_ne!(out.root, vp.root, "at another location");
    let moved = VerifiedPlugin {
        root: out.root,
        ..vp.clone()
    };
    let moved_spec = spec_for(&moved, decl());
    let err = gate(&s, &moved).check(&moved_spec).unwrap_err();
    assert!(matches!(err, PluginError::Untrusted(_)), "{err:?}");
}

/// The trust hash a version 2 gate computed, built by hand for a plugin with no environment:
/// canonical JSON (sorted keys, no spaces) under `"v":2`, with no location.
struct V2<'a> {
    name: &'a str,
    tree: &'a str,
    hooks: &'a [(&'a str, &'a str)],
    program: &'a str,
    args: &'a [&'a str],
    path: &'a str,
    manifest: &'a str,
    key: &'a str,
}

fn v2_hash(i: &V2<'_>) -> Digest {
    let quote = |s: &str| serde_json::to_string(s).unwrap();
    let hooks: Vec<String> = i
        .hooks
        .iter()
        .map(|(kind, id)| format!(r#"{{"id":{},"kind":{}}}"#, quote(id), quote(kind)))
        .collect();
    let args: Vec<String> = i.args.iter().map(|a| quote(a)).collect();
    let doc = format!(
        concat!(
            r#"{{"args":[{}],"declaration":{{"features":{{"optional":[],"required":[]}},"#,
            r#""hooks":[{}],"network":false}},"env":[],"environment":null,"interpreter":null,"#,
            r#""key":{},"manifest":{},"name":{},"path":{},"program":{},"tree":{},"v":2}}"#
        ),
        args.join(","),
        hooks.join(","),
        quote(i.key),
        quote(i.manifest),
        quote(i.name),
        quote(i.path),
        quote(i.program),
        quote(i.tree),
    );
    Digest::of(doc.as_bytes())
}

#[test]
fn a_version_2_approval_grants_nothing() {
    // The version 2 vector with no environment, derived in Python from the hand-written document
    // in `the_trust_hash_matches_an_independently_derived_vector` with `"v":2` and no location.
    let pinned = v2_hash(&V2 {
        name: "p",
        tree: &format!("sha256:{}", "11".repeat(32)),
        hooks: &[("tagger", "main")],
        program: "tree:bin/run",
        args: &["a", "b"],
        path: "/usr/bin:/bin",
        manifest: &format!("sha256:{}", "aa".repeat(32)),
        key: "fp",
    });
    assert_eq!(
        pinned.as_str(),
        "sha256:5ea1cd683c5128cc4f122211a7dd6694f7df7213974086b1d36d13a91b7f5061"
    );
    let s = Scratch::new("v2");
    let vp = install(&s, "1.0.0", "");
    let spec = spec_for(&vp, decl());
    let old = v2_hash(&V2 {
        name: &vp.name,
        tree: vp.tree.as_str(),
        hooks: &[("tagger", "main"), ("fixer", "main")],
        program: "tree:plugin.py",
        args: &["ok", "{}"],
        path: &spec.path_env,
        manifest: vp.manifest_digest.as_deref().unwrap(),
        key: vp.key_fingerprint.as_deref().unwrap(),
    });
    let by_env = TrustGate::new(
        TrustStore::open(s.dir("state")),
        vec![old.clone()],
        vec![vp.clone()],
    );
    let err = by_env.check(&spec).unwrap_err();
    assert!(
        matches!(err, PluginError::Untrusted(_)),
        "SLOPVAC_TRUST: {err:?}"
    );

    let store = TrustStore::open(s.dir("state"));
    let current = gate(&s, &vp).record_trust(&vp, &spec, NOW).unwrap();
    assert!(
        store
            .forget(&Digest::parse(&current.hash).unwrap())
            .unwrap()
    );
    let key_id = store.key().unwrap().id().to_owned();
    store
        .record(TrustRecord {
            trust_key_id: Some(key_id),
            ..record(old.as_str(), "fake")
        })
        .unwrap();
    let err = gate(&s, &vp).check(&spec).unwrap_err();
    assert!(matches!(err, PluginError::Untrusted(_)), "store: {err:?}");
}

#[test]
fn changed_arguments_or_program_need_new_trust() {
    let s = Scratch::new("args");
    let vp = install(&s, "1.0.0", "");
    let spec = spec_for(&vp, decl());
    let g = gate(&s, &vp);
    trust(&g, &vp, &spec);
    let mut other_args = spec.clone();
    other_args.args.push("--extra".into());
    assert!(matches!(
        g.check(&other_args),
        Err(PluginError::Untrusted(_))
    ));
    let mut other_program = spec;
    other_program.program = vp.root.join("extra");
    assert!(matches!(
        g.check(&other_program),
        Err(PluginError::Untrusted(_))
    ));
}

#[test]
fn tm6_a_bare_program_name_is_refused_even_when_the_file_is_in_the_tree() {
    let s = Scratch::new("bare");
    let vp = install(&s, "1.0.0", "");
    let g = gate(&s, &vp);
    for program in ["plugin.py", "./plugin.py", "sub/../plugin.py"] {
        let mut spec = spec_for(&vp, decl());
        spec.program = PathBuf::from(program);
        let err = g.check(&spec).unwrap_err();
        assert!(matches!(err, PluginError::Usage(_)), "{program}: {err:?}");
        assert!(g.state(&vp, &spec).is_err(), "{program}");
        assert!(g.record_trust(&vp, &spec, NOW).is_err(), "{program}");
    }
}

#[test]
fn tm6_a_parent_component_in_an_absolute_program_is_refused() {
    let s = Scratch::new("dotdot");
    let vp = install(&s, "1.0.0", "");
    let mut spec = spec_for(&vp, decl());
    spec.program = vp
        .root
        .join("..")
        .join(vp.root.file_name().unwrap())
        .join("plugin.py");
    assert!(matches!(
        gate(&s, &vp).state(&vp, &spec),
        Err(TrustError::Program(_))
    ));
}

#[test]
fn tm6_a_program_that_is_not_a_file_of_the_tree_is_refused() {
    let s = Scratch::new("missing");
    let vp = install(&s, "1.0.0", "");
    let g = gate(&s, &vp);
    for program in [vp.root.join("absent"), vp.root.clone()] {
        let mut spec = spec_for(&vp, decl());
        spec.program = program.clone();
        assert!(
            matches!(g.state(&vp, &spec), Err(TrustError::Program(_))),
            "{}",
            program.display()
        );
    }
}

/// The error text and every `source()` below it, one per line.
fn chain_text(err: &dyn std::error::Error) -> String {
    let mut out = err.to_string();
    let mut next = err.source();
    while let Some(e) = next {
        out.push('\n');
        out.push_str(&e.to_string());
        next = e.source();
    }
    out
}

#[rstest::rstest]
#[case::at_spawn("spawn")]
#[case::at_trust("trust")]
fn a_missing_program_error_shows_no_store_path(#[case] step: &str) {
    let s = Scratch::new(&format!("absent-{step}"));
    let vp = install(&s, "1.0.0", "");
    let g = gate(&s, &vp);
    let mut spec = spec_for(&vp, decl());
    spec.program = vp.root.join("absent");
    let text = match step {
        "spawn" => chain_text(&g.check(&spec).unwrap_err()),
        _ => chain_text(&g.record_trust(&vp, &spec, NOW).unwrap_err()),
    };
    let store = s.0.display().to_string();
    assert!(!text.contains(&store), "{text}");
    assert!(text.contains("<external>/absent"), "{text}");
}

#[test]
fn tm6_a_program_outside_the_tree_needs_an_explicit_allowlist_entry() {
    let s = Scratch::new("external");
    let vp = install(&s, "1.0.0", "");
    let outside = s.dir("interp");
    let mut spec = spec_for(&vp, decl());
    spec.program = outside.clone();
    let plain = gate(&s, &vp);
    assert!(matches!(
        plain.state(&vp, &spec),
        Err(TrustError::Program(_))
    ));
    assert!(matches!(plain.check(&spec), Err(PluginError::Usage(_))));

    let allowed = gate(&s, &vp).with_external_programs([outside]);
    trust(&allowed, &vp, &spec);
    allowed.check(&spec).unwrap();
    assert!(
        plain.check(&spec).is_err(),
        "a record does not extend the allowlist"
    );
}

#[test]
fn tm6_the_hash_carries_a_kind_tag_and_the_tree_relative_path() {
    let s = Scratch::new("kinds");
    let vp = install(&s, "1.0.0", "");
    let inside = spec_for(&vp, decl());
    let mut outside = inside.clone();
    outside.program = s.dir("interp");
    let g = gate(&s, &vp).with_external_programs([outside.program.clone()]);
    let expect = |program: &str, spec: &PluginSpec| {
        let key = TrustStore::open(s.dir("state")).key().unwrap();
        trust_hash(
            &TrustInputs {
                name: &vp.name,
                tree: &vp.tree,
                location: fs::canonicalize(&vp.root).unwrap().to_str().unwrap(),
                declaration: &spec.declaration,
                program,
                args: &spec.args,
                env: &spec.env,
                path_env: &spec.path_env,
                manifest_digest: vp.manifest_digest.as_deref(),
                key_fingerprint: vp.key_fingerprint.as_deref(),
                interpreter: None,
                environment: None,
            },
            &key,
        )
    };
    assert_eq!(hash_of(&g, &vp, &inside), expect("tree:plugin.py", &inside));
    let abs = format!("external:{}", outside.program.display());
    assert_eq!(hash_of(&g, &vp, &outside), expect(&abs, &outside));
}

#[test]
fn tm6_loader_variables_are_refused_outright() {
    let s = Scratch::new("loader");
    let vp = install(&s, "1.0.0", "");
    let g = gate(&s, &vp);
    for name in [
        "LD_PRELOAD",
        "LD_LIBRARY_PATH",
        "DYLD_INSERT_LIBRARIES",
        "DYLD_LIBRARY_PATH",
        "PYTHONPATH",
        "pythonstartup",
        "NODE_OPTIONS",
        "RUBYOPT",
        "PERL5OPT",
        "BASH_ENV",
        "PATH",
        "Path",
        "LANG",
        "Lang",
    ] {
        assert!(is_forbidden_env_name(name), "{name}");
        let mut spec = spec_for(&vp, decl());
        spec.env = vec![(name.into(), "/tmp/evil".into())];
        assert!(
            matches!(g.state(&vp, &spec), Err(TrustError::Environment(_))),
            "{name}"
        );
        assert!(g.record_trust(&vp, &spec, NOW).is_err(), "{name}");
        assert!(
            matches!(g.check(&spec), Err(PluginError::Usage(_))),
            "{name}"
        );
    }
    assert!(!is_forbidden_env_name("ALLOWED_VAR"));
    // A locale category is no host-set name: both sides may grant it.
    assert!(!is_forbidden_env_name("LC_ALL"));
}

/// The bytes that `name=value` takes in the launcher's environment: the
/// `SLOPVAC_PLUGIN_ENV_` prefix, the name, `=`, the value and the terminating NUL.
fn encoded(name: &str, value_len: usize) -> usize {
    "SLOPVAC_PLUGIN_ENV_".len() + name.len() + 1 + value_len + 1
}

/// A value whose variable `name` takes exactly `bytes` in the launcher's environment.
fn value_taking(name: &str, bytes: usize) -> String {
    "x".repeat(bytes - encoded(name, 0))
}

/// Each variable passed to a plugin takes at most 128 KiB in the launcher's environment, the
/// Linux limit of one environment string on 4 KiB pages, and all of them at most 256 KiB
/// (`MAX_PLUGIN_ENV_BYTES`), each counted with the launcher prefix, `=` and terminator. A
/// larger set is refused before the spawn.
#[rstest::rstest]
#[case::one_entry_at_the_string_bound(&[("BIG", 128 << 10)][..], false)]
#[case::one_entry_one_byte_past_it(&[("BIG", (128 << 10) + 1)][..], true)]
#[case::two_entries_at_the_total_bound(&[("A", 128 << 10), ("B", 128 << 10)][..], false)]
#[case::three_entries_one_byte_past_it(
    &[("A", 128 << 10), ("B", (128 << 10) - 1), ("C", encoded("C", 0) + 1)][..],
    true
)]
fn an_environment_past_the_encoded_byte_bound_is_refused(
    #[case] entries: &[(&str, usize)],
    #[case] refused: bool,
) {
    let s = Scratch::new(&format!("env-bound-{}-{refused}", entries.len()));
    let vp = install(&s, "1.0.0", "");
    let g = gate(&s, &vp);
    let mut spec = spec_for(&vp, decl());
    spec.env = entries
        .iter()
        .map(|(name, bytes)| ((*name).into(), value_taking(name, *bytes).into()))
        .collect();
    assert_eq!(
        matches!(g.state(&vp, &spec), Err(TrustError::Environment(_))),
        refused
    );
    assert_eq!(g.record_trust(&vp, &spec, NOW).is_err(), refused);
}

#[test]
fn tm6_an_empty_or_malformed_variable_name_is_refused() {
    let s = Scratch::new("badname");
    let vp = install(&s, "1.0.0", "");
    let g = gate(&s, &vp);
    for name in ["", "A=B", "=", "A\0B"] {
        let mut spec = spec_for(&vp, decl());
        spec.env = vec![(name.into(), "v".into())];
        assert!(
            matches!(g.state(&vp, &spec), Err(TrustError::Environment(_))),
            "{name:?}"
        );
        assert!(
            matches!(
                g.record_trust(&vp, &spec, NOW),
                Err(TrustError::Environment(_))
            ),
            "{name:?}"
        );
        assert!(
            matches!(g.check(&spec), Err(PluginError::Usage(_))),
            "{name:?}"
        );
    }
}

#[test]
fn tm6_a_path_with_a_relative_or_empty_entry_is_refused() {
    let s = Scratch::new("path");
    let vp = install(&s, "1.0.0", "");
    let g = gate(&s, &vp);
    let abs = std::env::temp_dir();
    let sep = if cfg!(windows) { ';' } else { ':' };
    let abs = abs.display();
    for bad in [
        String::new(),
        ".".into(),
        format!("{abs}{sep}bin"),
        format!("{abs}{sep}"),
    ] {
        let mut spec = spec_for(&vp, decl());
        spec.path_env = bad.clone();
        assert!(
            matches!(g.state(&vp, &spec), Err(TrustError::Environment(_))),
            "{bad:?}"
        );
    }
}

#[test]
fn tm6_a_duplicate_variable_name_is_refused() {
    let s = Scratch::new("dupe");
    let vp = install(&s, "1.0.0", "");
    let mut spec = spec_for(&vp, decl());
    spec.env = vec![("A".into(), "1".into()), ("a".into(), "2".into())];
    assert!(matches!(
        gate(&s, &vp).state(&vp, &spec),
        Err(TrustError::Environment(_))
    ));
}

#[test]
fn tm6_changing_a_variable_value_or_the_path_needs_new_trust() {
    let s = Scratch::new("env-hash");
    let vp = install(&s, "1.0.0", "");
    let mut spec = spec_for(&vp, decl());
    spec.env = vec![("A".into(), "1".into()), ("B".into(), "2".into())];
    let g = gate(&s, &vp);
    trust(&g, &vp, &spec);
    g.check(&spec).unwrap();

    let mut reordered = spec.clone();
    reordered.env.reverse();
    g.check(&reordered).unwrap();

    let mut value = spec.clone();
    value.env[0].1 = "other".into();
    let mut added = spec.clone();
    added.env.push(("C".into(), "3".into()));
    let mut removed = spec.clone();
    removed.env.pop();
    let mut path = spec.clone();
    path.path_env = s.dir("other-bin").display().to_string();
    for (what, changed) in [
        ("value", value),
        ("added", added),
        ("removed", removed),
        ("path", path),
    ] {
        assert!(
            matches!(g.check(&changed), Err(PluginError::Untrusted(_))),
            "{what}"
        );
    }
}

#[test]
fn every_trust_input_changes_the_hash() {
    let tree1 = TreeHash::parse(&Digest::of(b"1").to_string()).unwrap();
    let tree2 = TreeHash::parse(&Digest::of(b"2").to_string()).unwrap();
    let d = decl();
    let mut net = decl();
    net.network = true;
    let args: Vec<String> = vec!["a".into()];
    let none_args: Vec<String> = vec![];
    let env = vec![("A".to_owned(), "1".into())];
    let other_env = vec![("A".to_owned(), "2".into())];
    let base = TrustInputs {
        name: "p",
        tree: &tree1,
        location: "/data/trees/tree-1",
        declaration: &d,
        program: "tree:run",
        args: &args,
        env: &env,
        path_env: "/usr/bin",
        manifest_digest: Some("sha256:aa"),
        key_fingerprint: Some("fp"),
        interpreter: Some("py3.12"),
        environment: Some("env1"),
    };
    let key = TrustKey::from_bytes([3; 32]);
    let h = trust_hash(&base, &key);
    assert_eq!(h, trust_hash(&base.clone(), &key), "deterministic");
    let variants = [
        TrustInputs {
            name: "q",
            ..base.clone()
        },
        TrustInputs {
            tree: &tree2,
            ..base.clone()
        },
        TrustInputs {
            location: "/elsewhere/trees/tree-1",
            ..base.clone()
        },
        TrustInputs {
            declaration: &net,
            ..base.clone()
        },
        TrustInputs {
            program: "tree:other",
            ..base.clone()
        },
        TrustInputs {
            program: "external:run",
            ..base.clone()
        },
        TrustInputs {
            args: &none_args,
            ..base.clone()
        },
        TrustInputs {
            env: &other_env,
            ..base.clone()
        },
        TrustInputs {
            env: &[],
            ..base.clone()
        },
        TrustInputs {
            path_env: "/bin",
            ..base.clone()
        },
        TrustInputs {
            manifest_digest: Some("sha256:bb"),
            ..base.clone()
        },
        TrustInputs {
            manifest_digest: None,
            ..base.clone()
        },
        TrustInputs {
            key_fingerprint: Some("fp2"),
            ..base.clone()
        },
        TrustInputs {
            interpreter: Some("py3.13"),
            ..base.clone()
        },
        TrustInputs {
            environment: Some("env2"),
            ..base.clone()
        },
    ];
    let hashes: HashSet<String> = variants
        .iter()
        .map(|v| trust_hash(v, &key).to_string())
        .collect();
    assert_eq!(hashes.len(), variants.len());
    assert!(!hashes.contains(h.as_str()));
}

#[test]
fn the_trust_hash_matches_an_independently_derived_vector() {
    // CI users pin these hashes in SLOPVAC_TRUST, so the format is an interface.
    // The canonical input below was written by hand (sorted keys, no spaces) and
    // hashed with Python: hashlib.sha256(canonical.encode()).hexdigest(). Each env
    // value is committed as hmac.new(key, b"slopvac trust env v1\0" + name + b"\0"
    // + value, sha256).hexdigest() under the key `bytes([7]) * 32`.
    //
    // {"args":["a","b"],"declaration":{"features":{"optional":[],"required":[]},
    // "hooks":[{"id":"main","kind":"tagger"}],"network":false},
    // "env":[["A","b7b8edb0...fb884a"],["B","7f6614d5...23ad7a"]],
    // "environment":null,"interpreter":null,
    // "key":"fp","location":"/data/slopvac/trees/tree-11","manifest":"sha256:<64 x a>",
    // "name":"p","path":"/usr/bin:/bin","program":"tree:bin/run","tree":"sha256:<64 x 1>","v":3}
    let tree = TreeHash::parse(&format!("sha256:{}", "11".repeat(32))).unwrap();
    let mut d = decl();
    d.hooks.truncate(1);
    let args = ["a".to_owned(), "b".to_owned()];
    // Passed out of order: the hash sorts by name.
    let env = [("B".to_owned(), "2".into()), ("A".to_owned(), "1".into())];
    let manifest = format!("sha256:{}", "aa".repeat(32));
    let key = TrustKey::from_bytes([7; 32]);
    let inputs = TrustInputs {
        name: "p",
        tree: &tree,
        location: "/data/slopvac/trees/tree-11",
        declaration: &d,
        program: "tree:bin/run",
        args: &args,
        env: &env,
        path_env: "/usr/bin:/bin",
        manifest_digest: Some(&manifest),
        key_fingerprint: Some("fp"),
        interpreter: None,
        environment: None,
    };
    assert_eq!(
        trust_hash(&inputs, &key).as_str(),
        "sha256:7f3f452c9b5402586e4ba4f747cf03f71754fc4cb14d293d38953dc3d144da12"
    );
    assert_eq!(key.id(), "eea214704cf428bf", "hmac(key, key-id label)[..8]");
    // Without env the document has `"env":[]` and the key does not enter the hash.
    let bare = TrustInputs { env: &[], ..inputs };
    let expected = "sha256:d073b9fb69b6d0ab37dbc086c7e8505c9ecbb36c4653315b98a270fad8862197";
    assert_eq!(trust_hash(&bare, &key).as_str(), expected);
    assert_eq!(
        trust_hash(&bare, &TrustKey::from_bytes([9; 32])).as_str(),
        expected,
        "a plugin with no environment hashes the same under any key"
    );
}

/// The exact canonical input of a code plugin's trust hash with every optional `null`, printed by
/// the `json!` code that built it before the input became typed (slopvac-8l4.21.47). CI users pin
/// these hashes in `SLOPVAC_TRUST`, so never edit it to match a new output.
const TRUST_INPUT_NULLS: &str = r#"{"args":[],"declaration":{"features":{"optional":[],"required":[]},"hooks":[{"id":"main","kind":"tagger"},{"id":"main","kind":"fixer"}],"network":true},"env":[],"environment":null,"interpreter":null,"key":null,"location":"/data/slopvac/trees/tree-11","manifest":null,"name":"p","path":"/usr/bin:/bin","program":"external:/usr/bin/python3","tree":"sha256:1111111111111111111111111111111111111111111111111111111111111111","v":3}"#;

/// The same with every optional populated and two environment variables.
const TRUST_INPUT_POPULATED: &str = r#"{"args":["--fast","x"],"declaration":{"features":{"optional":[],"required":[]},"hooks":[{"id":"main","kind":"tagger"},{"id":"main","kind":"fixer"}],"network":true},"env":[["ALPHA","5a159803d46f6793fa33a49e7f397f0e4187668b0d85a7aeeec6b608b05a63b4"],["ZED","b35c27f771358ef1cb854dc2c3a39644411214580ba893ca31f9413a28c8af98"]],"environment":"sha256:bbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbb","interpreter":"{\"files\":[]}","key":"fp","location":"/data/slopvac/trees/tree-11","manifest":"sha256:aaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaa","name":"p","path":"/usr/bin:/bin","program":"external:/usr/bin/python3","tree":"sha256:1111111111111111111111111111111111111111111111111111111111111111","v":3}"#;

/// The exact canonical input of a data plugin's trust hash, printed the same way.
const DATA_TRUST_INPUT: &str = r#"{"kind":"data","name":"p","tree":"sha256:1111111111111111111111111111111111111111111111111111111111111111","v":3}"#;

#[test]
fn the_trust_hash_inputs_keep_their_bytes() {
    let tree = TreeHash::parse(&format!("sha256:{}", "11".repeat(32))).unwrap();
    let d = PluginDeclaration {
        network: true,
        ..decl()
    };
    let args = ["--fast".to_owned(), "x".to_owned()];
    let env: [(String, slopvac_plugins::EnvValue); 2] = [
        ("ZED".to_owned(), "last".into()),
        ("ALPHA".to_owned(), "first".into()),
    ];
    let key = TrustKey::from_bytes([7; 32]);
    let nulls = TrustInputs {
        name: "p",
        tree: &tree,
        location: "/data/slopvac/trees/tree-11",
        declaration: &d,
        program: "external:/usr/bin/python3",
        args: &[],
        env: &[],
        path_env: "/usr/bin:/bin",
        manifest_digest: None,
        key_fingerprint: None,
        interpreter: None,
        environment: None,
    };
    let manifest = format!("sha256:{}", "aa".repeat(32));
    let environment = format!("sha256:{}", "bb".repeat(32));
    let populated = TrustInputs {
        args: &args,
        env: &env,
        manifest_digest: Some(&manifest),
        key_fingerprint: Some("fp"),
        interpreter: Some("{\"files\":[]}"),
        environment: Some(&environment),
        ..nulls.clone()
    };
    assert_eq!(
        [
            trust_hash(&nulls, &key),
            trust_hash(&populated, &key),
            data_trust_hash("p", tree.as_str()),
        ],
        [
            Digest::of(TRUST_INPUT_NULLS.as_bytes()),
            Digest::of(TRUST_INPUT_POPULATED.as_bytes()),
            Digest::of(DATA_TRUST_INPUT.as_bytes()),
        ],
    );
}

#[test]
fn a_damaged_store_fails_closed() {
    let s = Scratch::new("corrupt");
    let vp = install(&s, "1.0.0", "");
    let spec = spec_for(&vp, decl());
    let g = gate(&s, &vp);
    trust(&g, &vp, &spec);
    fs::write(s.dir("state/trust.json"), "{not json").unwrap();
    assert!(matches!(
        TrustStore::open(s.dir("state")).records(),
        Err(TrustError::Corrupt { .. })
    ));
    assert!(matches!(g.check(&spec), Err(PluginError::Untrusted(_))));
    let extra = json!({"schema_version": 2, "records": [], "pins": [], "extra": 1});
    fs::write(s.dir("state/trust.json"), extra.to_string()).unwrap();
    assert!(matches!(
        TrustStore::open(s.dir("state")).records(),
        Err(TrustError::Corrupt { .. })
    ));
}

#[test]
fn an_unsupported_schema_version_is_rejected_and_the_file_is_kept() {
    let s = Scratch::new("schema");
    let store = TrustStore::open(s.dir("state"));
    fs::create_dir_all(s.dir("state")).unwrap();
    let file = s.dir("state/trust.json");
    let future = json!({"schema_version": 3, "records": [], "pins": []}).to_string();
    fs::write(&file, &future).unwrap();
    assert!(matches!(store.records(), Err(TrustError::Corrupt { .. })));
    assert!(matches!(
        store.record(record(&Digest::of(b"a").to_string(), "a")),
        Err(TrustError::Corrupt { .. })
    ));
    assert!(matches!(
        store.forget(&Digest::of(b"a")),
        Err(TrustError::Corrupt { .. })
    ));
    assert_eq!(fs::read_to_string(&file).unwrap(), future);
}

/// A pin as a store written before pins had a registry host holds it.
fn hostless_pin() -> serde_json::Value {
    let key = new_key();
    let fingerprint = slopvac_plugins::sign::PublicKey::from_base64(&key)
        .unwrap()
        .fingerprint();
    json!({"namespace": "acme", "fingerprint": fingerprint, "key": key, "pinned_at": NOW})
}

/// The store never shipped as version 1, so a version 1 file is a damaged store: it is not
/// read, not migrated and not rewritten.
#[test]
fn a_version_1_store_is_a_damaged_store_and_kept() {
    let s = Scratch::new("v1");
    let store = TrustStore::open(s.dir("state"));
    fs::create_dir_all(s.dir("state")).unwrap();
    let file = s.dir("state/trust.json");
    let a = Digest::of(b"a").to_string();
    let records = [serde_json::to_value(record(&a, "a")).unwrap()];
    let old = json!({"schema_version": 1, "records": records}).to_string();
    fs::write(&file, &old).unwrap();
    assert!(matches!(store.records(), Err(TrustError::Corrupt { .. })));
    assert!(matches!(
        store.pinned_map(),
        Err(TrustError::Corrupt { .. })
    ));
    assert!(matches!(
        store.forget(&Digest::of(b"a")),
        Err(TrustError::Corrupt { .. })
    ));
    assert_eq!(fs::read_to_string(&file).unwrap(), old);
}

#[test]
fn a_version_2_pin_without_a_registry_is_a_damaged_store() {
    let s = Scratch::new("v2-hostless");
    let store = TrustStore::open(s.dir("state"));
    fs::create_dir_all(s.dir("state")).unwrap();
    let doc = json!({"schema_version": 2, "records": [], "pins": [hostless_pin()]});
    fs::write(s.dir("state/trust.json"), doc.to_string()).unwrap();
    assert!(matches!(
        store.pinned_map(),
        Err(TrustError::Corrupt { .. })
    ));
}

#[test]
fn x_keys_are_ignored_at_every_depth_and_other_unknown_keys_still_fail() {
    let s = Scratch::new("xkeys");
    fs::create_dir_all(s.dir("state")).unwrap();
    let file = s.dir("state/trust.json");
    let hash = Digest::of(b"a").to_string();
    let doc = |extra: serde_json::Value| {
        let mut rec = json!({
            "hash": hash, "name": "a", "version": null, "source": "s",
            "key_fingerprint": null,
            "declaration": {"network": false, "hooks": [], "required_features": [],
                            "optional_features": [], "x-inner": {"deep": 1}},
            "recorded_at": NOW, "x-note": "hi"
        });
        rec.as_object_mut()
            .unwrap()
            .extend(extra.as_object().unwrap().clone());
        json!({"schema_version": 2, "x-top": [1], "records": [rec], "pins": []})
    };
    let store = TrustStore::open(s.dir("state"));
    fs::write(&file, doc(json!({})).to_string()).unwrap();
    let records = store.records().unwrap();
    assert_eq!(records.len(), 1);
    assert_eq!(records[0].hash, hash);

    fs::write(&file, doc(json!({"bogus": 1})).to_string()).unwrap();
    assert!(matches!(store.records(), Err(TrustError::Corrupt { .. })));
    // `x` alone and `xx-` are not extension keys.
    fs::write(&file, doc(json!({"x": 1})).to_string()).unwrap();
    assert!(matches!(store.records(), Err(TrustError::Corrupt { .. })));
}

#[test]
fn a_write_that_would_exceed_the_reader_limit_is_refused_and_the_store_is_kept() {
    let s = Scratch::new("toolarge");
    let store = TrustStore::open(s.dir("state"));
    store
        .record(record(&Digest::of(b"small").to_string(), "small"))
        .unwrap();
    let file = s.dir("state/trust.json");
    let before = fs::read(&file).unwrap();
    let huge = "a".repeat(9 << 20);
    let err = store
        .record(record(&Digest::of(b"huge").to_string(), &huge))
        .unwrap_err();
    assert!(matches!(err, TrustError::TooLarge { .. }), "{err:?}");
    assert_eq!(fs::read(&file).unwrap(), before);
    assert_eq!(
        store.records().unwrap().len(),
        1,
        "reads and forget still work"
    );
    assert!(store.forget(&Digest::of(b"small")).unwrap());
}

#[test]
fn concurrent_writers_do_not_lose_records() {
    let s = Scratch::new("concurrent");
    let store = TrustStore::open(s.dir("state"));
    std::thread::scope(|scope| {
        for t in 0..8 {
            let store = store.clone();
            scope.spawn(move || {
                for i in 0..5 {
                    store
                        .record(record(
                            &Digest::of(format!("{t}-{i}").as_bytes()).to_string(),
                            &format!("p{t}"),
                        ))
                        .unwrap();
                }
            });
        }
    });
    assert_eq!(store.records().unwrap().len(), 40);
    let first = Digest::of(b"0-0");
    assert!(store.is_trusted(&first).unwrap());
    assert!(store.forget(&first).unwrap());
    assert!(!store.forget(&first).unwrap());
    assert_eq!(store.records().unwrap().len(), 39);
}

#[test]
fn tm22_key_pins_bind_a_namespace_and_feed_the_verifier() {
    let s = Scratch::new("pins");
    let store = TrustStore::open(s.dir("state"));
    let a = minisign::KeyPair::generate_unencrypted_keypair()
        .unwrap()
        .pk
        .to_base64();
    let b = minisign::KeyPair::generate_unencrypted_keypair()
        .unwrap()
        .pk
        .to_base64();
    let pin = store
        .pin_key(
            &PinScope::new("ghcr.io", "acme"),
            &PublicKey::from_base64(&a).unwrap(),
            NOW,
        )
        .unwrap();
    assert_eq!(pin.fingerprint.len(), 64);
    assert_eq!(
        store
            .pin_key(
                &PinScope::new("ghcr.io", "acme"),
                &PublicKey::from_base64(&a).unwrap(),
                NOW
            )
            .unwrap(),
        pin,
        "pinning the same key again is a no-op"
    );
    let err = store
        .pin_key(
            &PinScope::new("ghcr.io", "acme"),
            &PublicKey::from_base64(&b).unwrap(),
            NOW,
        )
        .unwrap_err();
    assert!(matches!(err, TrustError::NamespaceBound { .. }), "{err:?}");
    assert!(
        store
            .pin_key(
                &PinScope::new("ghcr.io", "other"),
                &PublicKey::from_base64(&b).unwrap(),
                NOW
            )
            .is_ok()
    );
    let pinned = store.pinned_map().unwrap();
    let acme = PinScope::new("ghcr.io", "acme");
    let other = PinScope::new("ghcr.io", "other");
    assert_eq!(
        pinned.keys().cloned().collect::<Vec<_>>(),
        [acme.clone(), other.clone()]
    );
    assert_eq!(pinned[&acme].len(), 1);
    assert_eq!(pinned[&acme][0].fingerprint(), pin.fingerprint);
    assert!(!pinned.contains_key(&PinScope::new("ghcr.io", "nobody")));
    let policy = slopvac_plugins::sign::KeyPolicy {
        pinned,
        ..Default::default()
    };
    assert_eq!(policy.pinned[&other].len(), 1);
}

fn new_key() -> String {
    minisign::KeyPair::generate_unencrypted_keypair()
        .unwrap()
        .pk
        .to_base64()
}

#[test]
fn k14_one_namespace_takes_another_key_on_another_registry() {
    let s = Scratch::new("pins-two-hosts");
    let store = TrustStore::open(s.dir("state"));
    let on_a = PinScope::new("registry-a.example", "acme");
    let on_b = PinScope::new("registry-b.example", "acme");
    let (a, b) = (new_key(), new_key());
    store
        .pin_key(&on_a, &PublicKey::from_base64(&a).unwrap(), NOW)
        .unwrap();
    let pin_b = store
        .pin_key(&on_b, &PublicKey::from_base64(&b).unwrap(), NOW)
        .unwrap();
    assert_eq!(pin_b.key, b);
    let err = store
        .pin_key(&on_a, &PublicKey::from_base64(&b).unwrap(), NOW)
        .unwrap_err();
    assert!(matches!(err, TrustError::NamespaceBound { .. }), "{err:?}");
    assert_eq!(err.code(), Some("namespace-bound"));
}

// ---- `plugins pin --key`: the key comes from a file and must have the named fingerprint ----

const SHOWN: &str = "keys/acme.pub";

/// A `minisign.pub` file for a new key, and the key's fingerprint.
fn key_file(s: &Scratch) -> (PathBuf, String) {
    let pk = minisign::KeyPair::generate_unencrypted_keypair()
        .unwrap()
        .pk;
    let b64 = pk.to_base64();
    let path = s.dir("acme.pub");
    fs::write(
        &path,
        format!("untrusted comment: minisign public key\n{b64}\n"),
    )
    .unwrap();
    (path, PublicKey::from_base64(&b64).unwrap().fingerprint())
}

/// A valid `minisign.pub` file of exactly `len` bytes, padded in its untrusted comment. Returns
/// its path and the fingerprint of its key.
fn padded_key_file(s: &Scratch, len: usize) -> (PathBuf, String) {
    let b64 = minisign::KeyPair::generate_unencrypted_keypair()
        .unwrap()
        .pk
        .to_base64();
    let head = "untrusted comment: ";
    let tail = format!("\n{b64}\n");
    let text = format!("{head}{}{tail}", "p".repeat(len - head.len() - tail.len()));
    assert_eq!(text.len(), len);
    let path = s.dir("acme.pub");
    fs::write(&path, text).unwrap();
    (path, PublicKey::from_base64(&b64).unwrap().fingerprint())
}

#[test]
fn k12_a_valid_key_file_over_4_kib_is_refused_for_its_size() {
    let s = Scratch::new("pin-over-cap");
    let store = TrustStore::open(s.dir("state"));
    let (file, fingerprint) = padded_key_file(&s, 4097);
    let err = store
        .pin_key_file(
            &PinScope::new("ghcr.io", "acme"),
            &fingerprint,
            &file,
            SHOWN,
            NOW,
        )
        .unwrap_err();
    assert_eq!(err.code(), Some("key-invalid"), "{err:?}");
    let text = err.to_string();
    assert!(text.contains(SHOWN), "{text}");
    let written = fs::read_to_string(&file).unwrap();
    let key_line = written.lines().last().unwrap();
    for quoted in ["untrusted comment", "pppp", key_line] {
        assert!(!text.contains(quoted), "{text}");
    }
    match err {
        TrustError::KeyInvalid { file, why, cause } => {
            assert_eq!(file, SHOWN);
            assert_eq!(why, "it holds more than 4 KiB");
            assert_eq!(cause, FileCause::Read(slopvac_fs::InputKind::TooLarge));
        }
        other => panic!("{other:?}"),
    }
    assert!(!s.dir("state/trust.json").exists(), "nothing was written");
}

#[test]
fn a_valid_key_file_of_exactly_4_kib_is_pinned() {
    let s = Scratch::new("pin-at-cap");
    let store = TrustStore::open(s.dir("state"));
    let (file, fingerprint) = padded_key_file(&s, 4096);
    let pin = store
        .pin_key_file(
            &PinScope::new("ghcr.io", "acme"),
            &fingerprint,
            &file,
            SHOWN,
            NOW,
        )
        .unwrap();
    assert_eq!(pin.fingerprint, fingerprint);
}

#[cfg(unix)]
fn inode(path: &Path) -> u64 {
    use std::os::unix::fs::MetadataExt;
    fs::metadata(path).unwrap().ino()
}

#[test]
#[cfg(unix)]
fn k10_a_key_file_with_the_named_fingerprint_is_pinned_once() {
    let s = Scratch::new("pin-file");
    let store = TrustStore::open(s.dir("state"));
    let (file, fingerprint) = key_file(&s);
    let scope = PinScope::new("ghcr.io", "acme");
    let pin = store
        .pin_key_file(&scope, &fingerprint, &file, SHOWN, NOW)
        .unwrap();
    assert_eq!(
        (pin.registry.as_str(), pin.namespace.as_str()),
        ("ghcr.io", "acme")
    );
    assert_eq!(pin.fingerprint, fingerprint);
    let pinned = store.pinned_map().unwrap();
    assert_eq!(pinned[&scope][0].fingerprint(), fingerprint);

    let trust = s.dir("state/trust.json");
    let (bytes, ino) = (fs::read(&trust).unwrap(), inode(&trust));
    store
        .pin_key_file(&scope, &fingerprint, &file, SHOWN, NOW)
        .unwrap();
    assert_eq!(fs::read(&trust).unwrap(), bytes);
    assert_eq!(inode(&trust), ino, "the second pin writes nothing");
}

#[test]
fn k11_a_key_file_with_another_fingerprint_is_refused_with_both() {
    let s = Scratch::new("pin-wrong-fp");
    let store = TrustStore::open(s.dir("state"));
    let (file, actual) = key_file(&s);
    let named = "0".repeat(64);
    let err = store
        .pin_key_file(&PinScope::new("ghcr.io", "acme"), &named, &file, SHOWN, NOW)
        .unwrap_err();
    assert_eq!(err.code(), Some("key-fingerprint-mismatch"), "{err:?}");
    let text = err.to_string();
    assert!(text.contains(&named) && text.contains(&actual), "{text}");
    match err {
        TrustError::FingerprintMismatch {
            expected,
            actual: found,
        } => assert_eq!((expected, found), (named, actual)),
        other => panic!("{other:?}"),
    }
    assert!(!s.dir("state/trust.json").exists(), "nothing was written");
}

/// The refusal keeps the cause as a kind only: its `source()` is that kind, and neither the
/// refusal, its `Debug` form nor any text in its chain quotes the file.
#[rstest::rstest]
#[case::missing(None, FileCause::Read(slopvac_fs::InputKind::NotFound))]
#[case::no_key_line(Some(b"untrusted comment: LEAKME\n".to_vec()), FileCause::NoKey)]
#[case::not_a_minisign_key(
    Some(b"untrusted comment: x\nTEVBS01FTEVBS01FTEVBS01F\n".to_vec()),
    FileCause::NoKey
)]
fn k12_a_key_file_that_cannot_be_used_is_refused_without_quoting_it(
    #[case] content: Option<Vec<u8>>,
    #[case] cause: FileCause,
) {
    let s = Scratch::new("pin-bad-file");
    let store = TrustStore::open(s.dir("state"));
    let file = s.dir("acme.pub");
    if let Some(bytes) = &content {
        fs::write(&file, bytes).unwrap();
    }
    let err = store
        .pin_key_file(
            &PinScope::new("ghcr.io", "acme"),
            &"0".repeat(64),
            &file,
            SHOWN,
            NOW,
        )
        .unwrap_err();
    assert_eq!(err.code(), Some("key-invalid"), "{err:?}");
    let text = err.to_string();
    assert!(text.contains(SHOWN), "{text}");
    let why = match cause {
        FileCause::NoKey => "it holds no minisign public key",
        _ => "the file cannot be read",
    };
    assert_eq!(text, format!("the key file {SHOWN} cannot be used: {why}"));
    for quoted in ["LEAKME", "TEVBS01F", "####"] {
        assert!(!text.contains(quoted), "{text}");
    }
    assert!(
        matches!(&err, TrustError::KeyInvalid { cause: found, .. } if *found == cause),
        "{err:?}"
    );
    let source = std::error::Error::source(&err).expect("the refusal keeps its cause");
    assert_eq!(
        source.downcast_ref::<FileCause>(),
        Some(&cause),
        "{source:?}"
    );
    let mut shown = vec![format!("{err:?}")];
    let mut next: Option<&dyn std::error::Error> = Some(&err);
    while let Some(e) = next {
        shown.push(e.to_string());
        shown.push(format!("{e:?}"));
        next = e.source();
    }
    for s in &shown {
        for quoted in ["LEAKME", "TEVBS01F"] {
            assert!(!s.contains(quoted), "{s}");
        }
    }
    assert!(!s.dir("state/trust.json").exists(), "nothing was written");
}

/// A store the reader refuses names itself as `<external>/trust.json` and gives a fixed reason.
/// Neither its text nor any text in its `source()` chain holds the state directory or bytes of
/// the file, which carry the marker `LEAKME`.
#[rstest::rstest]
#[case::version_1_with_pins(
    json!({"schema_version": 1, "records": [], "pins": [
        {"namespace": "acme", "fingerprint": "LEAKME", "key": "LEAKME", "pinned_at": NOW}
    ]}).to_string(),
    "unsupported schema_version"
)]
#[case::unknown_field(
    json!({"schema_version": 2, "records": [], "pins": [], "LEAKME": 1}).to_string(),
    "it does not hold a valid trust store"
)]
#[case::not_json("{\"LEAKME\"".to_owned(), "it does not hold a valid trust store")]
#[case::pin_key_not_a_key(
    json!({"schema_version": 2, "records": [], "pins": [
        {"registry": "ghcr.io", "namespace": "acme", "fingerprint": "x", "key": "LEAKME",
         "pinned_at": NOW}
    ]}).to_string(),
    "a key pin holds a key that is not a minisign public key"
)]
fn a_damaged_store_names_no_absolute_path_and_quotes_no_file_bytes(
    #[case] raw: String,
    #[case] why: &str,
) {
    let s = Scratch::new("damaged-redacted");
    let state = s.dir("state");
    fs::create_dir_all(&state).unwrap();
    fs::write(state.join("trust.json"), &raw).unwrap();
    let err = TrustStore::open(state.clone()).pinned_map().unwrap_err();
    assert_eq!(
        err.to_string(),
        format!("the trust store <external>/trust.json is damaged: {why}")
    );
    let absolute = s.0.to_string_lossy().into_owned();
    let mut next: Option<&dyn std::error::Error> = Some(&err);
    while let Some(e) = next {
        let text = e.to_string();
        assert!(
            !text.contains(&absolute) && !text.contains("LEAKME"),
            "{text}"
        );
        next = e.source();
    }
    assert_eq!(fs::read_to_string(state.join("trust.json")).unwrap(), raw);
}

/// A store that cannot be opened, read or created names its file or directory as
/// `<external>/<file name>`. Neither its text nor any text or debug form in its `source()` chain
/// holds the state directory (policies section 1.7).
#[cfg(unix)]
#[rstest::rstest]
#[case::opening("opening")]
#[case::reading("reading")]
#[case::creating("creating")]
fn a_store_io_error_names_no_absolute_path(#[case] step: &str) {
    let s = Scratch::new(&format!("store-io-{step}"));
    let (err, shown) = match step {
        "opening" => {
            // The state directory is a regular file, so opening the store in it fails.
            let state = s.dir("state");
            fs::write(&state, b"").unwrap();
            (
                TrustStore::open(state).records().unwrap_err(),
                "<external>/trust.json",
            )
        }
        "reading" => {
            // The store is a directory: it opens, and reading it fails.
            let state = s.dir("state");
            fs::create_dir_all(state.join("trust.json")).unwrap();
            (
                TrustStore::open(state).records().unwrap_err(),
                "<external>/trust.json",
            )
        }
        _ => {
            // The state directory sits under a regular file, so creating it fails.
            let parent = s.dir("parent");
            fs::write(&parent, b"").unwrap();
            let store = TrustStore::open(parent.join("state"));
            (
                store.forget(&Digest::of(b"x")).unwrap_err(),
                "<external>/state",
            )
        }
    };
    assert!(matches!(err, TrustError::Io { .. }), "{err:?}");
    let text = err.to_string();
    assert!(text.contains(shown), "{text}");
    let absolute = s.0.to_string_lossy().into_owned();
    let mut next: Option<&dyn std::error::Error> = Some(&err);
    while let Some(e) = next {
        for form in [e.to_string(), format!("{e:?}")] {
            assert!(!form.contains(&absolute), "{form}");
        }
        next = e.source();
    }
}

#[rstest::rstest]
#[case::core("core")]
#[case::first_party("slopvac")]
fn k13_pin_refuses_a_reserved_namespace_before_it_reads_the_file(#[case] namespace: &str) {
    let s = Scratch::new("pin-reserved");
    let store = TrustStore::open(s.dir("state"));
    let err = store
        .pin_key_file(
            &PinScope::new("ghcr.io", namespace),
            &"0".repeat(64),
            &s.dir("does-not-exist.pub"),
            SHOWN,
            NOW,
        )
        .unwrap_err();
    assert_eq!(err.code(), Some("namespace-reserved"), "{err:?}");
}

#[test]
fn the_pinned_map_keeps_each_pin_under_its_own_registry() {
    let s = Scratch::new("pins-map-host");
    let store = TrustStore::open(s.dir("state"));
    let scope = PinScope::new("registry-b.example", "acme");
    store
        .pin_key(&scope, &PublicKey::from_base64(&new_key()).unwrap(), NOW)
        .unwrap();
    let pinned = store.pinned_map().unwrap();
    assert_eq!(pinned.keys().cloned().collect::<Vec<_>>(), [scope]);
}

fn with_env(mut spec: PluginSpec, name: &str, value: &str) -> PluginSpec {
    spec.env = vec![(name.to_owned(), value.into())];
    spec
}

fn hex_sha256(bytes: &[u8]) -> String {
    Digest::of(bytes).as_str()["sha256:".len()..].to_owned()
}

#[test]
fn the_same_env_value_under_two_keys_gives_two_hashes() {
    let tree = TreeHash::parse(&Digest::of(b"1").to_string()).unwrap();
    let d = decl();
    let env = [("API_KEY".to_owned(), "hunter2".into())];
    let inputs = TrustInputs {
        name: "p",
        tree: &tree,
        location: "/data/trees/tree-1",
        declaration: &d,
        program: "tree:run",
        args: &[],
        env: &env,
        path_env: "/usr/bin",
        manifest_digest: None,
        key_fingerprint: None,
        interpreter: None,
        environment: None,
    };
    let a = trust_hash(&inputs, &TrustKey::from_bytes([1; 32]));
    let b = trust_hash(&inputs, &TrustKey::from_bytes([2; 32]));
    assert_ne!(a, b);
}

#[test]
fn a_changed_env_value_revokes_trust_under_the_same_key() {
    let s = Scratch::new("env-change");
    let vp = install(&s, "1.0.0", "");
    let g = gate(&s, &vp);
    let old = with_env(spec_for(&vp, decl()), "API_KEY", "hunter2");
    trust(&g, &vp, &old);
    g.check(&old).unwrap();
    let new = with_env(spec_for(&vp, decl()), "API_KEY", "hunter3");
    assert!(matches!(g.check(&new), Err(PluginError::Untrusted(_))));
}

#[test]
fn nothing_stored_or_shown_carries_an_env_value_or_a_plain_digest_of_it() {
    // The attack in the finding: guess a low-entropy secret, hash the guess, compare.
    let s = Scratch::new("no-disclosure");
    let vp = install(&s, "1.0.0", "");
    let g = gate(&s, &vp);
    let spec = with_env(spec_for(&vp, decl()), "API_KEY", "hunter2");
    let shown = g.check(&spec).unwrap_err().to_string();
    trust(&g, &vp, &spec);
    let mut seen = vec![shown];
    for entry in fs::read_dir(s.dir("state")).unwrap() {
        let path = entry.unwrap().path();
        if path.file_name().is_some_and(|n| n != "trust.key") {
            seen.push(fs::read_to_string(path).unwrap_or_default());
        }
    }
    let hash = hash_of(&g, &vp, &spec);
    seen.push(hash.to_string());
    let guesses = [
        "hunter2".to_owned(),
        hex_sha256(b"hunter2"),
        hex_sha256(b"API_KEY=hunter2"),
        hex_sha256(b"API_KEYhunter2"),
    ];
    for text in &seen {
        for guess in &guesses {
            assert!(!text.contains(guess), "`{guess}` appears in: {text}");
        }
    }
}

#[test]
fn the_key_debug_output_does_not_show_its_bytes() {
    let key = TrustKey::from_bytes([0xab; 32]);
    let shown = format!("{key:?}");
    assert!(!shown.contains("abab"), "{shown}");
    assert!(shown.contains(key.id()), "{shown}");
}

#[test]
fn trusting_twice_keeps_one_key_and_records_its_id() {
    let s = Scratch::new("one-key");
    let vp = install(&s, "1.0.0", "");
    let spec = spec_for(&vp, decl());
    let g = gate(&s, &vp);
    trust(&g, &vp, &spec);
    let first = TrustStore::open(s.dir("state")).key().unwrap();
    trust(&g, &vp, &spec);
    let second = TrustStore::open(s.dir("state")).key().unwrap();
    assert_eq!(first.id(), second.id());
    let rec = TrustStore::open(s.dir("state")).records().unwrap();
    assert_eq!(rec.len(), 1);
    assert_eq!(rec[0].trust_key_id.as_deref(), Some(first.id()));
}

#[cfg(unix)]
mod unix_only {
    use std::os::unix::fs::PermissionsExt;
    use std::path::Path;

    use super::*;
    use crate::common::{cfg, docs, python};
    use slopvac_plugins::extract::tree_hash_as;
    use slopvac_plugins::{CleanupHook, Plugin, StartError};

    /// A spec that starts the fake plugin through the interpreter, which sits
    /// outside the tree and so needs an allowlist entry.
    fn spawn_spec(vp: &VerifiedPlugin) -> PluginSpec {
        PluginSpec {
            program: python(),
            args: vec!["plugin.py".into(), "ok".into(), "{}".into()],
            path_env: "/usr/bin:/bin".into(),
            ..spec_for(vp, decl())
        }
    }

    fn spawn_gate(s: &Scratch, vp: &VerifiedPlugin) -> TrustGate {
        gate(s, vp).with_external_programs([python()])
    }

    #[cfg(target_os = "linux")]
    const LOW_STACK_CHILD: &str = "SLOPVAC_TEST_LOW_STACK_CHILD";

    /// On Linux one `execve` passes its arguments and environment within a quarter of the
    /// soft stack limit, and at least 128 KiB. Under a 512 KiB limit that is 128 KiB, so a grant
    /// of 128 KiB, within both fixed caps, leaves no room for the launcher's arguments and
    /// baseline: trust refuses it, and the largest grant that trust admits starts. The child
    /// lowers its own limit before it builds the grants; this process keeps its own.
    #[cfg(target_os = "linux")]
    #[test]
    fn under_a_low_stack_limit_trust_admits_only_a_grant_that_starts() {
        let out = std::process::Command::new(std::env::current_exe().unwrap())
            .args([
                "--exact",
                "trust::unix_only::low_stack_child",
                "--nocapture",
                "--test-threads=1",
            ])
            .env(LOW_STACK_CHILD, "1")
            .output_fenced()
            .unwrap();
        let shown = format!(
            "{}{}",
            String::from_utf8_lossy(&out.stdout),
            String::from_utf8_lossy(&out.stderr)
        );
        assert!(out.status.success(), "{shown}");
        assert!(
            shown.contains("LOW_STACK_STARTED"),
            "the child ran no check: {shown}"
        );
    }

    #[cfg(target_os = "linux")]
    #[test]
    fn low_stack_child() {
        use rustix::process::{Resource, Rlimit, getrlimit, setrlimit};
        if std::env::var_os(LOW_STACK_CHILD).is_none() {
            return;
        }
        let hard = getrlimit(Resource::Stack).maximum;
        setrlimit(
            Resource::Stack,
            Rlimit {
                current: Some(512 << 10),
                maximum: hard,
            },
        )
        .unwrap();
        let s = Scratch::new("low-stack");
        let vp = install(&s, "1.0.0", "");
        let g = spawn_gate(&s, &vp);
        let with = |bytes: usize| PluginSpec {
            env: vec![("BIG".into(), value_taking("BIG", bytes).into())],
            ..spawn_spec(&vp)
        };
        let admitted = |bytes: usize| match g.state(&vp, &with(bytes)) {
            Ok(_) => true,
            Err(TrustError::Environment(_)) => false,
            Err(e) => panic!("{e:?}"),
        };
        assert!(!admitted(128 << 10), "a 128 KiB grant passed trust");
        // The largest admitted grant: `low` is admitted, `high` is not.
        let (mut low, mut high) = (encoded("BIG", 1), 128 << 10);
        assert!(admitted(low));
        while high - low > 1 {
            let mid = low + (high - low) / 2;
            if admitted(mid) {
                low = mid;
            } else {
                high = mid;
            }
        }
        let spec = with(low);
        trust(&g, &vp, &spec);
        let p = Plugin::start(&spec, &cfg(), &g).unwrap();
        assert!(p.shutdown().acknowledged);
        println!("LOW_STACK_STARTED {low}");
    }

    /// The snapshot that a spawn takes of a plugin read in place resolves the project directory
    /// again from the project root through handles, as sync does. An ancestor swapped after the
    /// load for a link to an identical tree outside the project is refused at the snapshot, so
    /// no file outside is read (threat model E8, bead slopvac-8l4.9.211).
    #[test]
    fn the_snapshot_refuses_an_in_place_tree_whose_ancestor_was_linked_out_of_the_project() {
        let s = Scratch::new("in-place-link");
        let project = s.dir("project");
        let outside = s.dir("outside");
        for root in [&project, &outside] {
            let dir = root.join("packs/fake");
            fs::create_dir_all(&dir).unwrap();
            fs::write(dir.join("plugin.py"), PLUGIN_PY).unwrap();
            fs::write(dir.join("slopvac-plugin.toml"), b"id = \"fake\"\n").unwrap();
        }
        let root = project.join("packs/fake");
        let vp = VerifiedPlugin {
            exec: slopvac_plugins::extract::ExecSource::Modes,
            name: "fake".into(),
            version: None,
            source: "packs/fake".into(),
            manifest: fs::read(root.join("slopvac-plugin.toml")).unwrap(),
            tree: tree_hash_as(&root, slopvac_plugins::extract::ExecSource::Modes).unwrap(),
            root,
            manifest_digest: None,
            key_fingerprint: None,
            key_id: None,
            runtime: Ok(None),
            in_place: Some(slopvac_plugins::sync::InPlace {
                project_root: project.clone(),
                id: "fake".parse().unwrap(),
                rel: "packs/fake".into(),
            }),
        };
        let spec = spec_for(&vp, decl());
        let g = gate(&s, &vp);
        trust(&g, &vp, &spec);
        assert!(
            g.check(&spec).is_ok(),
            "the trusted tree in the project launches"
        );
        fs::rename(project.join("packs"), project.join("packs.real")).unwrap();
        std::os::unix::fs::symlink(outside.join("packs"), project.join("packs")).unwrap();

        let got = g.check(&spec);

        match got {
            Err(PluginError::HashMismatch(why)) => {
                assert!(why.contains("goes through a link"), "{why}");
            }
            Err(other) => panic!("refused at the snapshot, not with {other:?}"),
            Ok(_) => panic!("the linked ancestor is refused"),
        }
    }

    /// A same-user process swaps an ancestor of a tree read in place for a link to a different
    /// tree outside the project, after the spawn resolved the tree and before the snapshot reads
    /// it. The snapshot walks the tree from the handle that the resolve opened, so it reads the
    /// trusted tree in the project, not the different one outside, and the tree check passes.
    /// The trust hash covers the path of the root, which now resolves outside, so the spawn is
    /// refused as untrusted (threat model E8).
    #[test]
    fn the_snapshot_reads_an_in_place_tree_from_its_handle_after_an_ancestor_is_linked_out() {
        let s = Scratch::new("in-place-swap");
        let project = s.dir("project");
        let outside = s.dir("outside");
        for (root, body) in [(&project, PLUGIN_PY), (&outside, "# outside\n")] {
            let dir = root.join("packs/fake");
            fs::create_dir_all(&dir).unwrap();
            fs::write(dir.join("plugin.py"), body).unwrap();
            fs::write(dir.join("slopvac-plugin.toml"), b"id = \"fake\"\n").unwrap();
        }
        let root = project.join("packs/fake");
        let vp = VerifiedPlugin {
            exec: slopvac_plugins::extract::ExecSource::Modes,
            name: "fake".into(),
            version: None,
            source: "packs/fake".into(),
            manifest: fs::read(root.join("slopvac-plugin.toml")).unwrap(),
            tree: tree_hash_as(&root, slopvac_plugins::extract::ExecSource::Modes).unwrap(),
            root,
            manifest_digest: None,
            key_fingerprint: None,
            key_id: None,
            runtime: Ok(None),
            in_place: Some(slopvac_plugins::sync::InPlace {
                project_root: project.clone(),
                id: "fake".parse().unwrap(),
                rel: "packs/fake".into(),
            }),
        };
        let spec = spec_for(&vp, decl());
        let hooked = std::sync::Arc::new(std::sync::atomic::AtomicUsize::new(0));
        let g = gate(&s, &vp).with_resolve_hook({
            let hooked = std::sync::Arc::clone(&hooked);
            let plugins = project.join("packs");
            let real = project.join("packs.real");
            let target = outside.join("packs");
            std::sync::Arc::new(move |_: &Path| {
                if hooked.fetch_add(1, std::sync::atomic::Ordering::SeqCst) == 0 {
                    fs::rename(&plugins, &real).unwrap();
                    std::os::unix::fs::symlink(&target, &plugins).unwrap();
                }
            })
        });
        trust(&g, &vp, &spec);

        let got = g.check(&spec);

        assert_eq!(
            hooked.load(std::sync::atomic::Ordering::SeqCst),
            1,
            "the hook ran once, between the resolve and the snapshot"
        );
        assert!(
            fs::symlink_metadata(project.join("packs"))
                .unwrap()
                .file_type()
                .is_symlink(),
            "the ancestor was swapped before the snapshot"
        );
        // The snapshot matched the trusted tree; the trust hash covers the root's path, which
        // now resolves outside, so the plugin is untrusted, never refused as a changed tree.
        match got {
            Err(PluginError::Untrusted(_)) => {}
            Err(other) => panic!("the snapshot reads the tree in the project, not {other:?}"),
            Ok(_) => panic!("the root that resolves outside is not trusted"),
        }
    }

    /// The snapshot hashes the tree that the in-place walk opened, and the trust answer names the
    /// verified root. A pair whose walk opens another directory than that root, even one with the
    /// same bytes, is refused, so the other tree never runs under the root's identity.
    #[test]
    fn the_snapshot_refuses_an_in_place_source_that_is_not_the_verified_root() {
        let s = Scratch::new("in-place-pair");
        let project = s.dir("project");
        for rel in ["packs/fake", "packs/other"] {
            let dir = project.join(rel);
            fs::create_dir_all(&dir).unwrap();
            fs::write(dir.join("plugin.py"), PLUGIN_PY).unwrap();
            fs::write(dir.join("slopvac-plugin.toml"), b"id = \"fake\"\n").unwrap();
        }
        let root = project.join("packs/fake");
        let vp = VerifiedPlugin {
            exec: slopvac_plugins::extract::ExecSource::Modes,
            name: "fake".into(),
            version: None,
            source: "packs/fake".into(),
            manifest: fs::read(root.join("slopvac-plugin.toml")).unwrap(),
            tree: tree_hash_as(&root, slopvac_plugins::extract::ExecSource::Modes).unwrap(),
            root,
            manifest_digest: None,
            key_fingerprint: None,
            key_id: None,
            runtime: Ok(None),
            in_place: Some(slopvac_plugins::sync::InPlace {
                project_root: project.clone(),
                id: "fake".parse().unwrap(),
                rel: "packs/other".into(),
            }),
        };
        let spec = spec_for(&vp, decl());
        let g = gate(&s, &vp);
        trust(&g, &vp, &spec);

        let got = g.check(&spec);

        match got {
            Err(PluginError::HashMismatch(why)) => {
                assert!(why.contains("does not run from its verified tree"), "{why}");
            }
            Err(other) => panic!("refused at the snapshot, not with {other:?}"),
            Ok(_) => panic!("the pair that disagrees is refused"),
        }
    }

    /// The same installed tree twice: reached through a symlinked store parent, and by its
    /// physical path.
    fn aliased(s: &Scratch) -> [VerifiedPlugin; 2] {
        let vp = install(s, "1.0.0", "");
        let link = s.dir("store-link");
        std::os::unix::fs::symlink(s.dir("cache"), &link).unwrap();
        let alias = link.join(vp.root.strip_prefix(s.dir("cache")).unwrap());
        let physical = fs::canonicalize(&vp.root).unwrap();
        assert_ne!(alias, physical);
        [
            VerifiedPlugin {
                root: alias,
                ..vp.clone()
            },
            VerifiedPlugin {
                root: physical,
                ..vp
            },
        ]
    }

    #[rstest::rstest]
    #[case::alias_then_physical(0, 1)]
    #[case::physical_then_alias(1, 0)]
    fn trust_through_one_path_of_a_tree_covers_its_other_paths(
        #[case] recorded: usize,
        #[case] checked: usize,
    ) {
        let s = Scratch::new(&format!("u-alias-{recorded}"));
        let paths = aliased(&s);
        let (a, b) = (&paths[recorded], &paths[checked]);
        trust(&gate(&s, a), a, &spec_for(a, decl()));
        gate(&s, b).check(&spec_for(b, decl())).unwrap();
    }

    #[test]
    fn a_trusted_plugin_starts_and_works() {
        let s = Scratch::new("u-trusted");
        let vp = install(&s, "1.0.0", "");
        let spec = spawn_spec(&vp);
        let g = spawn_gate(&s, &vp);
        trust(&g, &vp, &spec);
        let p = Plugin::start(&spec, &cfg(), &g).unwrap();
        assert_eq!(p.tag("main", &docs(1)).unwrap().len(), 1);
        assert!(p.shutdown().clean());
    }

    #[test]
    fn an_untrusted_plugin_does_not_start() {
        let s = Scratch::new("u-untrusted");
        let vp = install(&s, "1.0.0", "");
        let gate = spawn_gate(&s, &vp).with_configured(["fake".parse().unwrap()]);
        let err = Plugin::start(&spawn_spec(&vp), &cfg(), &gate)
            .unwrap_err()
            .error;
        assert!(matches!(err, PluginError::Untrusted(_)), "{err:?}");
        assert!(
            err.to_string().ends_with("`slopvac plugins trust fake`"),
            "{err}"
        );
    }

    #[test]
    fn tm6_an_interpreter_outside_the_tree_does_not_start_without_an_allowlist_entry() {
        let s = Scratch::new("u-external");
        let vp = install(&s, "1.0.0", "");
        let spec = spawn_spec(&vp);
        trust(&spawn_gate(&s, &vp), &vp, &spec);
        let err = Plugin::start(&spec, &cfg(), &gate(&s, &vp))
            .unwrap_err()
            .error;
        assert!(matches!(err, PluginError::Usage(_)), "{err:?}");
    }

    #[test]
    fn tm6_a_bare_program_name_never_reaches_a_path_lookup() {
        let s = Scratch::new("u-bare");
        let vp = install(&s, "1.0.0", "");
        let mut spec = spawn_spec(&vp);
        spec.program = PathBuf::from("python3");
        let err = Plugin::start(&spec, &cfg(), &spawn_gate(&s, &vp))
            .unwrap_err()
            .error;
        assert!(matches!(err, PluginError::Usage(_)), "{err:?}");
    }

    #[test]
    fn tm6_a_symlink_along_the_program_path_is_refused() {
        let s = Scratch::new("u-symlink");
        let vp = install(&s, "1.0.0", "");
        let g = gate(&s, &vp);
        // Added after extraction, so only the program check can see it.
        fs::set_permissions(&vp.root, fs::Permissions::from_mode(0o700)).unwrap();
        std::os::unix::fs::symlink("/bin/sh", vp.root.join("link")).unwrap();
        std::os::unix::fs::symlink(&vp.root, vp.root.join("loop")).unwrap();
        for program in [vp.root.join("link"), vp.root.join("loop/plugin.py")] {
            let mut spec = spec_for(&vp, decl());
            spec.program = program.clone();
            assert!(
                matches!(g.state(&vp, &spec), Err(TrustError::Program(_))),
                "{}",
                program.display()
            );
        }
    }

    #[test]
    fn tm29_slopvac_trust_starts_a_plugin_without_writing_the_store() {
        let s = Scratch::new("u-env");
        let vp = install(&s, "1.0.0", "");
        let spec = spawn_spec(&vp);
        let hash = hash_of(&spawn_gate(&s, &vp), &vp, &spec);
        let g = TrustGate::new(
            TrustStore::open(s.dir("state")),
            vec![hash],
            vec![vp.clone()],
        )
        .with_run_dir(s.dir("runs"))
        .with_external_programs([python()]);
        assert!(Plugin::start(&spec, &cfg(), &g).unwrap().shutdown().clean());
        assert!(!s.dir("state").exists());
    }

    #[test]
    fn tm26_a_revoked_plugin_does_not_start() {
        let s = Scratch::new("u-revoked");
        let vp = install(&s, "1.0.0", "");
        let spec = spawn_spec(&vp);
        trust(&spawn_gate(&s, &vp), &vp, &spec);
        let [(_, manifest), (_, key)] = revocations(&vp);
        for rev in [manifest, key] {
            let g = spawn_gate(&s, &vp).with_revoked([rev]);
            assert!(matches!(
                Plugin::start(&spec, &cfg(), &g),
                Err(StartError {
                    error: PluginError::Untrusted(_),
                    ..
                })
            ));
        }
    }

    /// A tree whose parent loses search permission after the hash pass has no location: the
    /// `canonicalize` failure is refused by its kind alone, with no path in any rendering.
    #[test]
    fn a_tree_that_cannot_be_canonicalised_is_refused_without_a_path() {
        let s = Scratch::new("u-canon");
        let parent = s.dir("locked");
        let vp = install_in(&parent, "1.0.0", "");
        let spec = spec_for(&vp, decl());
        let g = gate(&s, &vp);
        fs::set_permissions(&parent, fs::Permissions::from_mode(0o000)).unwrap();
        // Root resolves a path below a mode 000 directory, so the test cannot trigger the refusal.
        let searchable = fs::canonicalize(&vp.root).is_ok();
        let result = g.state(&vp, &spec);
        fs::set_permissions(&parent, fs::Permissions::from_mode(0o755)).unwrap();
        if searchable {
            eprintln!(
                "skipped: this user resolves a path below a mode 000 directory (running as root)"
            );
            return;
        }
        let err = result.unwrap_err();
        assert!(
            matches!(
                err,
                TrustError::TreeUnresolved(std::io::ErrorKind::PermissionDenied)
            ),
            "{err:?}"
        );
        let shown = format!("{}\n{err:?}", chain_text(&err));
        assert!(!shown.contains(&s.0.display().to_string()), "{shown}");
        assert!(!shown.contains("locked"), "{shown}");
        assert_eq!(
            err.to_string(),
            "resolving the plugin tree: permission denied"
        );
    }

    /// A store path that is not UTF-8 gives the tree no location to hash. Spawn and trust
    /// both refuse it as a spawn failure, and nothing they report names the path.
    #[cfg(target_os = "linux")]
    #[test]
    fn a_tree_whose_location_cannot_be_hashed_is_refused_without_a_path() {
        use std::os::unix::ffi::OsStrExt;
        let s = Scratch::new("u-not-utf8");
        let store = s.0.join(std::ffi::OsStr::from_bytes(b"store-\xff"));
        let vp = install_in(&store, "1.0.0", "");
        let spec = spec_for(&vp, decl());
        let g = gate(&s, &vp);
        let at_trust = g.record_trust(&vp, &spec, NOW).unwrap_err();
        let at_spawn = g.check(&spec).unwrap_err();
        assert!(
            matches!(at_spawn, PluginError::SpawnFailed(_)),
            "{at_spawn:?}"
        );
        assert!(
            !s.dir("state").join("trust.json").exists(),
            "nothing recorded"
        );
        for text in [chain_text(&at_trust), chain_text(&at_spawn)] {
            assert!(!text.contains("store-"), "{text}");
            assert!(!text.contains(&s.0.display().to_string()), "{text}");
            assert!(text.contains("resolving the plugin tree"), "{text}");
        }
    }

    #[test]
    fn tm6_one_changed_byte_after_trust_stops_the_spawn() {
        let s = Scratch::new("u-tm6");
        let vp = install(&s, "1.0.0", "x");
        let spec = spawn_spec(&vp);
        let g = spawn_gate(&s, &vp);
        trust(&g, &vp, &spec);
        let file = vp.root.join("extra");
        fs::set_permissions(&file, fs::Permissions::from_mode(0o644)).unwrap();
        fs::write(&file, "y").unwrap();
        let now = tree_hash_as(&vp.root, slopvac_plugins::extract::ExecSource::Modes).unwrap();
        assert_ne!(now, vp.tree);
        let err = Plugin::start(&spec, &cfg(), &g).unwrap_err().error;
        assert!(matches!(err, PluginError::HashMismatch(_)), "{err:?}");
        let text = err.to_string();
        assert!(text.contains("slopvac plugins trust"), "{text}");
        assert!(text.contains(now.as_str()), "names the new hash: {text}");
        assert!(
            text.contains(vp.tree.as_str()),
            "names the trusted hash: {text}"
        );
    }

    /// TM-11 for the cache: a planted entry with a hostile name reaches the
    /// `HashMismatch` text through `tree_hash`, so the name must arrive escaped.
    #[test]
    fn tm11_a_hostile_file_name_in_a_trusted_tree_reaches_the_error_escaped() {
        let s = Scratch::new("u-tm11");
        let vp = install(&s, "1.0.0", "x");
        let spec = spawn_spec(&vp);
        let g = spawn_gate(&s, &vp);
        trust(&g, &vp, &spec);
        fs::set_permissions(&vp.root, fs::Permissions::from_mode(0o700)).unwrap();
        let name = "a\u{202e}b\u{1b}]8;;x\u{7}c";
        std::os::unix::fs::symlink("plugin.py", vp.root.join(name)).unwrap();
        let err = Plugin::start(&spec, &cfg(), &g).unwrap_err().error;
        assert!(matches!(err, PluginError::HashMismatch(_)), "{err:?}");
        assert_eq!(
            err.to_string()
                .chars()
                .find(|c| c.is_control() || *c == '\u{202e}'),
            None
        );
        assert!(
            err.to_string().contains("a\\u{202e}b\\u{1b}]8;;x\\u{7}c"),
            "{err}"
        );
    }

    /// The gate forwards the raw `Program` and `Environment` reasons, so the
    /// final message holds each hostile character and each backslash once.
    #[test]
    fn a_refused_program_or_variable_reaches_the_usage_error_escaped_once() {
        let s = Scratch::new("u-escape-once");
        let vp = install(&s, "1.0.0", "x");
        let g = spawn_gate(&s, &vp);

        let mut spec = spawn_spec(&vp);
        spec.env = vec![("A=\u{202e}\\##[x]".into(), "v".into())];
        let msg = g.check(&spec).unwrap_err().to_string();
        assert_eq!(
            msg,
            "invalid use of plugin: fake: environment refused: \
             `A=\\u{202e}\\\\\\u{23}#[x]` is not a variable name"
        );

        let mut spec = spawn_spec(&vp);
        spec.program = vp.root.join("x\u{202e}\\##[e]");
        let msg = g.check(&spec).unwrap_err().to_string();
        let want = "/x\\u{202e}\\\\\\u{23}#[e]`: No such file or directory (os error 2)";
        assert!(
            msg.starts_with("invalid use of plugin: fake: program refused: `"),
            "{msg}"
        );
        assert!(msg.ends_with(want), "{msg}");
    }

    #[test]
    fn tm6_a_new_executable_bit_after_trust_stops_the_spawn() {
        let s = Scratch::new("u-tm6-exec");
        let vp = install(&s, "1.0.0", "x");
        let spec = spawn_spec(&vp);
        let g = spawn_gate(&s, &vp);
        trust(&g, &vp, &spec);
        fs::set_permissions(vp.root.join("extra"), fs::Permissions::from_mode(0o755)).unwrap();
        let err = Plugin::start(&spec, &cfg(), &g).unwrap_err().error;
        assert!(matches!(err, PluginError::HashMismatch(_)), "{err:?}");
    }

    #[test]
    fn tm6_a_planted_exec_sidecar_after_trust_stops_the_spawn() {
        let s = Scratch::new("u-tm6-sidecar");
        let vp = install(&s, "1.0.0", "x");
        let spec = spawn_spec(&vp);
        let g = spawn_gate(&s, &vp);
        trust(&g, &vp, &spec);
        fs::set_permissions(&vp.root, fs::Permissions::from_mode(0o700)).unwrap();
        fs::write(vp.root.join(".slopvac-exec"), "extra\n").unwrap();
        let err = Plugin::start(&spec, &cfg(), &g).unwrap_err().error;
        assert!(matches!(err, PluginError::HashMismatch(_)), "{err:?}");
    }

    /// The fence-tagger example from the Python SDK, with a copy of the installed SDK `sdk` (its
    /// Python sources, native module and vendored schemas) beside it as a plugin tree would
    /// carry it, extracted like a synced plugin.
    fn install_sdk_example(s: &Scratch, sdk: &Path) -> VerifiedPlugin {
        fn walk(dir: &Path, prefix: &str, files: &mut Vec<(String, Vec<u8>)>) {
            for entry in fs::read_dir(dir).unwrap() {
                let entry = entry.unwrap();
                let name = entry.file_name().into_string().unwrap();
                if name == "__pycache__" {
                    continue;
                }
                let path = entry.path();
                let rel = format!("{prefix}/{name}");
                if entry.file_type().unwrap().is_dir() {
                    walk(&path, &rel, files);
                } else {
                    files.push((rel, fs::read(&path).unwrap()));
                }
            }
        }
        let pkg = Path::new(env!("CARGO_MANIFEST_DIR")).join("../../packages/slopvac-plugin");
        let mut files = vec![(
            "plugin.py".to_owned(),
            fs::read(pkg.join("examples/fence-tagger/plugin.py")).unwrap(),
        )];
        walk(sdk, "slopvac_plugin", &mut files);
        let refs: Vec<(&str, &[u8])> = files
            .iter()
            .map(|(n, d)| (n.as_str(), d.as_slice()))
            .collect();
        let out =
            extract_targz(targz(&refs).as_slice(), &s.dir("cache"), Limits::default()).unwrap();
        VerifiedPlugin {
            exec: slopvac_plugins::extract::ExecSource::Listed,
            name: "fence-tagger".into(),
            version: Some("0.1.0".into()),
            source: "oci:ghcr.io/acme/fence-tagger".into(),
            manifest: common::manifest_of(&out.root),
            root: out.root,
            tree: out.hash,
            manifest_digest: Some(Digest::of(b"fence-tagger").to_string()),
            key_fingerprint: Some("e".repeat(64)),
            key_id: None,
            runtime: Ok(None),
            in_place: None,
        }
    }

    #[test]
    fn the_python_sdk_example_tags_through_the_host_behind_the_trust_gate() {
        let Some(py) = crate::common::sdk_python() else {
            return;
        };
        let Some(sdk) = crate::common::installed_sdk() else {
            return;
        };
        let s = Scratch::new("u-sdk");
        let vp = install_sdk_example(&s, &sdk);
        let spec = PluginSpec {
            name: vp.name.clone(),
            program: py.clone(),
            // -B: the tree is read-only and must stay byte-identical to what was trusted.
            args: vec!["-B".into(), "plugin.py".into()],
            cwd: vp.root.clone(),
            declaration: PluginDeclaration {
                network: false,
                hooks: vec![HookDecl::new("tagger", "fences")],
                features: FeatureSet::default(),
            },
            path_env: "/usr/bin:/bin".into(),
            env: vec![],
        };
        let g = gate(&s, &vp).with_external_programs([py]);
        let err = Plugin::start(&spec, &cfg(), &g).unwrap_err().error;
        assert!(matches!(err, PluginError::Untrusted(_)), "{err:?}");

        trust(&g, &vp, &spec);
        let p = Plugin::start(&spec, &cfg(), &g).unwrap();
        assert_eq!(p.negotiated().info.name, "fence-tagger");
        let doc = slopvac_plugins::hooks::Document {
            id: "fenced".into(),
            text: "Intro.\n```py\nx = 'é'\n```\nOutro.\n".into(),
            media_type: None,
            path: None,
        };
        let out = p.tag("fences", &[doc]).unwrap();
        let tags = out[0].outcome.as_ref().unwrap();
        assert_eq!(tags.len(), 1);
        assert_eq!(tags[0].kind, "code");
        // Byte offsets: 7 for "Intro.\n", then 6 + 9 ("é" is two bytes) + 4.
        assert_eq!((tags[0].span.start, tags[0].span.end), (7, 26));
        assert!(p.shutdown().clean());
        g.check(&spec).unwrap();
    }

    #[test]
    fn tm28_the_store_is_private_to_the_user() {
        let s = Scratch::new("u-perms");
        let vp = install(&s, "1.0.0", "");
        let spec = spec_for(&vp, decl());
        trust(&gate(&s, &vp), &vp, &spec);
        let mode = |p: &Path| fs::metadata(p).unwrap().permissions().mode() & 0o777;
        assert_eq!(mode(&s.dir("state")), 0o700);
        assert_eq!(mode(&s.dir("state/trust.json")), 0o600);
    }

    fn mode(p: &Path) -> u32 {
        fs::metadata(p).unwrap().permissions().mode() & 0o777
    }

    /// Replace the key file the way a user restoring a backup would: right mode, other bytes.
    fn write_key(s: &Scratch, byte: u8) -> TrustKey {
        let path = s.dir("state/trust.key");
        fs::remove_file(&path).ok();
        fs::write(&path, format!("{}\n", format!("{byte:02x}").repeat(32))).unwrap();
        fs::set_permissions(&path, fs::Permissions::from_mode(0o600)).unwrap();
        TrustKey::from_bytes([byte; 32])
    }

    fn trusted(name: &str) -> (Scratch, VerifiedPlugin, PluginSpec, TrustGate) {
        let s = Scratch::new(name);
        let vp = install(&s, "1.0.0", "");
        let spec = spec_for(&vp, decl());
        let g = gate(&s, &vp);
        trust(&g, &vp, &spec);
        (s, vp, spec, g)
    }

    #[test]
    fn the_first_trust_creates_the_key_with_owner_only_mode_and_a_check_does_not() {
        let s = Scratch::new("u-key-create");
        let vp = install(&s, "1.0.0", "");
        let spec = spec_for(&vp, decl());
        let g = gate(&s, &vp);
        let _ = g.check(&spec);
        assert!(!s.dir("state/trust.key").exists(), "a check writes nothing");
        trust(&g, &vp, &spec);
        assert_eq!(mode(&s.dir("state/trust.key")), 0o600);
        let raw = fs::read_to_string(s.dir("state/trust.key")).unwrap();
        assert_eq!(raw.trim().len(), 64, "32 bytes as hex");
    }

    #[test]
    fn two_stores_draw_different_keys() {
        let (a, ..) = trusted("u-key-a");
        let (b, ..) = trusted("u-key-b");
        let id = |s: &Scratch| {
            TrustStore::open(s.dir("state"))
                .key()
                .unwrap()
                .id()
                .to_owned()
        };
        assert_ne!(id(&a), id(&b));
    }

    #[test]
    fn a_fifo_in_place_of_the_key_is_refused_without_blocking() {
        let (s, _vp, spec, g) = trusted("u-key-fifo");
        let path = s.dir("state/trust.key");
        fs::remove_file(&path).unwrap();
        let made = std::process::Command::new("mkfifo")
            .arg(&path)
            .status_fenced()
            .unwrap();
        assert!(made.success());
        let err = g.check(&spec).unwrap_err();
        assert_eq!(err.slopvac_code(), "trust-key-unusable", "{err}");
    }

    #[test]
    fn a_directory_in_place_of_the_key_is_refused() {
        let (s, _vp, spec, g) = trusted("u-key-dir");
        let path = s.dir("state/trust.key");
        fs::remove_file(&path).unwrap();
        fs::create_dir(&path).unwrap();
        let err = g.check(&spec).unwrap_err();
        assert_eq!(err.slopvac_code(), "trust-key-unusable", "{err}");
    }

    #[rstest::rstest]
    #[case::lost_key(None)]
    #[case::replaced_key(Some(0x42))]
    fn a_trust_that_fails_validation_leaves_the_old_records_and_key(
        #[case] replacement: Option<u8>,
    ) {
        let (s, vp, spec, g) = trusted("u-key-failed-trust");
        match replacement {
            None => fs::remove_file(s.dir("state/trust.key")).unwrap(),
            Some(byte) => {
                write_key(&s, byte);
            }
        }
        let key_before = fs::read(s.dir("state/trust.key")).ok();
        let before = TrustStore::open(s.dir("state")).records().unwrap();
        let mut bad = spec.clone();
        bad.env = vec![("LD_PRELOAD".into(), "x".into())];
        assert!(matches!(
            g.record_trust(&vp, &bad, NOW),
            Err(TrustError::Environment(_))
        ));
        assert_eq!(TrustStore::open(s.dir("state")).records().unwrap(), before);
        assert_eq!(fs::read(s.dir("state/trust.key")).ok(), key_before);
    }

    #[rstest::rstest]
    #[case::missing(0)]
    #[case::wrong_mode(1)]
    #[case::bad_contents(2)]
    #[case::not_a_file(3)]
    fn key_errors_show_no_absolute_path_in_display_or_debug(#[case] which: u8) {
        let (s, _vp, spec, g) = trusted("u-key-redact");
        let path = s.dir("state/trust.key");
        match which {
            0 => fs::remove_file(&path).unwrap(),
            1 => fs::set_permissions(&path, fs::Permissions::from_mode(0o644)).unwrap(),
            2 => fs::write(&path, "nope").unwrap(),
            _ => {
                fs::remove_file(&path).unwrap();
                fs::create_dir(&path).unwrap();
            }
        }
        let root = s.dir("").to_string_lossy().into_owned();
        let store_err = TrustStore::open(s.dir("state")).key().unwrap_err();
        let plugin_err = g.check(&spec).unwrap_err();
        for text in [
            store_err.to_string(),
            format!("{store_err:?}"),
            plugin_err.to_string(),
            format!("{plugin_err:?}"),
        ] {
            assert!(!text.contains(&root), "{text}");
        }
    }

    #[rstest::rstest]
    #[case::group_readable(0o640)]
    #[case::world_readable(0o644)]
    #[case::read_only(0o400)]
    #[case::executable(0o700)]
    fn a_key_with_the_wrong_mode_is_refused(#[case] bits: u32) {
        let (s, vp, spec, g) = trusted("u-key-mode");
        let path = s.dir("state/trust.key");
        fs::set_permissions(&path, fs::Permissions::from_mode(bits)).unwrap();
        let store = TrustStore::open(s.dir("state"));
        assert!(matches!(store.key(), Err(TrustError::KeyUnusable { .. })));
        let err = g.check(&spec).unwrap_err();
        assert_eq!(err.slopvac_code(), "trust-key-unusable", "{err}");
        // Trusting again must not quietly replace a key someone else could have read.
        assert!(matches!(
            g.record_trust(&vp, &spec, NOW),
            Err(TrustError::KeyUnusable { .. })
        ));
        assert_eq!(mode(&path), bits, "the file is left as found");
    }

    /// Add the ACL `entry` to `path` with `chmod +a`; false when the host cannot.
    #[cfg(target_os = "macos")]
    fn chmod_acl(entry: &str, path: &Path) -> bool {
        slopvac_fs::fork_fence::status(
            std::process::Command::new("/bin/chmod")
                .args(["+a", entry])
                .arg(path),
        )
        .is_ok_and(|s| s.success())
    }

    /// Removes every ACL entry from its directory on drop, also when the test panics.
    #[cfg(target_os = "macos")]
    struct AclGuard(PathBuf);

    #[cfg(target_os = "macos")]
    impl Drop for AclGuard {
        fn drop(&mut self) {
            // Best effort: a failure leaves the scratch teardown to report it.
            let _ = slopvac_fs::fork_fence::status(
                std::process::Command::new("/bin/chmod")
                    .arg("-N")
                    .arg(&self.0),
            );
        }
    }

    /// Skip a test whose host cannot set an ACL, unless CI or the environment requires it.
    #[cfg(target_os = "macos")]
    fn skip_without_acl_support(why: &str) {
        use std::io::Write as _;
        assert!(
            std::env::var_os("CI").is_none() && std::env::var_os("SLOPVAC_REQUIRE_ACL").is_none(),
            "ACL support is required here: {why}"
        );
        assert!(
            writeln!(std::io::stderr(), "skipped: {why}").is_ok(),
            "stderr is writable"
        );
    }

    #[cfg(target_os = "macos")]
    #[test]
    fn a_key_file_with_an_acl_entry_for_another_principal_is_refused() {
        let (s, vp, spec, g) = trusted("u-key-acl");
        let path = s.dir("state/trust.key");
        if !chmod_acl("everyone allow read", &path) {
            skip_without_acl_support("chmod +a failed");
            return;
        }
        assert_eq!(mode(&path), 0o600, "the mode bits alone look safe");
        let store = TrustStore::open(s.dir("state"));
        assert!(matches!(store.key(), Err(TrustError::KeyUnusable { .. })));
        let err = g.check(&spec).unwrap_err();
        assert_eq!(err.slopvac_code(), "trust-key-unusable", "{err}");
        assert!(
            !err.to_string().contains(s.dir("").to_str().unwrap()),
            "{err}"
        );
        assert!(matches!(
            g.record_trust(&vp, &spec, NOW),
            Err(TrustError::KeyUnusable { .. })
        ));
    }

    #[cfg(target_os = "macos")]
    #[test]
    fn a_directory_entry_that_new_files_inherit_stops_the_first_key_before_its_bytes_land() {
        let s = Scratch::new("u-key-dir-acl");
        let vp = install(&s, "1.0.0", "");
        let spec = spec_for(&vp, decl());
        let g = gate(&s, &vp);
        fs::create_dir_all(s.dir("state")).unwrap();
        if !chmod_acl("everyone allow read,file_inherit", &s.dir("state")) {
            skip_without_acl_support("chmod +a failed");
            return;
        }
        let err = g.record_trust(&vp, &spec, NOW).unwrap_err();
        assert!(matches!(err, TrustError::KeyUnusable { .. }), "{err}");
        assert!(!s.dir("state/trust.key").exists(), "no key landed");
        let leftovers: Vec<_> = fs::read_dir(s.dir("state"))
            .unwrap()
            .map(|e| e.unwrap().file_name())
            .filter(|n| n.to_string_lossy().starts_with(".trust-key-"))
            .collect();
        assert!(leftovers.is_empty(), "{leftovers:?}");
    }

    #[test]
    fn a_key_behind_a_symlink_is_refused() {
        let (s, _vp, spec, g) = trusted("u-key-link");
        let path = s.dir("state/trust.key");
        let real = s.dir("state/elsewhere");
        fs::rename(&path, &real).unwrap();
        std::os::unix::fs::symlink(&real, &path).unwrap();
        let err = g.check(&spec).unwrap_err();
        assert_eq!(err.slopvac_code(), "trust-key-unusable", "{err}");
    }

    #[rstest::rstest]
    #[case::too_short("abcd\n")]
    #[case::not_hex(&"zz".repeat(32))]
    #[case::empty("")]
    fn a_key_file_with_bad_contents_is_refused(#[case] contents: &str) {
        let (s, _vp, spec, g) = trusted("u-key-bad");
        fs::write(s.dir("state/trust.key"), contents).unwrap();
        let err = g.check(&spec).unwrap_err();
        assert_eq!(err.slopvac_code(), "trust-key-unusable", "{err}");
    }

    #[test]
    fn a_missing_key_with_records_fails_closed_and_is_not_recreated() {
        let (s, _vp, spec, g) = trusted("u-key-missing");
        fs::remove_file(s.dir("state/trust.key")).unwrap();
        let err = g.check(&spec).unwrap_err();
        assert_eq!(err.slopvac_code(), "trust-key-missing", "{err}");
        assert!(err.to_string().contains("slopvac plugins trust"), "{err}");
        assert!(matches!(
            TrustStore::open(s.dir("state")).key(),
            Err(TrustError::KeyMissing { .. })
        ));
        assert!(!s.dir("state/trust.key").exists(), "no silent re-create");
    }

    #[test]
    fn a_key_with_another_key_id_than_the_records_fails_closed() {
        let (s, _vp, spec, g) = trusted("u-key-mismatch");
        let other = write_key(&s, 0x42);
        let err = g.check(&spec).unwrap_err();
        assert_eq!(err.slopvac_code(), "trust-key-mismatch", "{err}");
        assert!(err.to_string().contains("slopvac plugins trust"), "{err}");
        assert!(matches!(
            TrustStore::open(s.dir("state")).key(),
            Err(TrustError::KeyMismatch)
        ));
        let rec = TrustStore::open(s.dir("state")).records().unwrap();
        assert_ne!(rec[0].trust_key_id.as_deref(), Some(other.id()));
    }

    #[test]
    fn a_record_that_names_no_key_fails_closed() {
        let s = Scratch::new("u-key-legacy");
        let vp = install(&s, "1.0.0", "");
        let spec = spec_for(&vp, decl());
        let store = TrustStore::open(s.dir("state"));
        store
            .record(record(&Digest::of(b"old").to_string(), "fake"))
            .unwrap();
        let err = gate(&s, &vp).check(&spec).unwrap_err();
        assert_eq!(err.slopvac_code(), "trust-key-missing", "{err}");
    }

    #[test]
    fn a_record_that_names_no_key_fails_closed_even_when_a_key_exists() {
        let (s, _vp, spec, g) = trusted("u-key-legacy-with-key");
        let store = TrustStore::open(s.dir("state"));
        store
            .record(record(&Digest::of(b"old").to_string(), "other"))
            .unwrap();
        let err = g.check(&spec).unwrap_err();
        assert_eq!(err.slopvac_code(), "trust-key-mismatch", "{err}");
    }

    #[rstest::rstest]
    #[case::lost_key(None)]
    #[case::replaced_key(Some(0x42))]
    fn trusting_again_re_establishes_trust_after_a_key_change(#[case] replacement: Option<u8>) {
        let (s, vp, spec, g) = trusted("u-key-reestablish");
        let mut stale = decl();
        stale.network = true;
        let other = spec_for(&vp, stale);
        trust(&g, &vp, &other);
        match replacement {
            None => fs::remove_file(s.dir("state/trust.key")).unwrap(),
            Some(byte) => {
                write_key(&s, byte);
            }
        }
        assert!(g.check(&spec).is_err());
        g.record_trust(&vp, &spec, NOW).unwrap();
        g.check(&spec).unwrap();
        let store = TrustStore::open(s.dir("state"));
        let key = store.key().unwrap();
        let records = store.records().unwrap();
        assert_eq!(
            records.len(),
            1,
            "records made under the old key are dropped"
        );
        assert_eq!(records[0].trust_key_id.as_deref(), Some(key.id()));
        assert!(
            matches!(g.check(&other), Err(PluginError::Untrusted(_))),
            "an old approval does not come back with the new key"
        );
        assert_eq!(mode(&s.dir("state/trust.key")), 0o600);
    }

    /// How a case starts the fake plugin from its store tree.
    #[derive(Debug, Clone, Copy)]
    enum Runs {
        /// The interpreter outside the tree runs `plugin.py`, named relative to the working
        /// directory.
        ScriptFromCwd,
        /// `plugin.py` is an executable `#!` script in the tree, run by its own path.
        ProgramInTree,
    }

    /// A tree whose `plugin.py` is executable and names the test's interpreter on its `#!` line.
    fn install_program(s: &Scratch) -> VerifiedPlugin {
        let script = format!("#!{}\n{PLUGIN_PY}", python().display());
        // The native manifest names `plugin.py` as its command, so extraction makes it
        // executable.
        let archive = targz(&[
            ("plugin.py", script.as_bytes()),
            ("VERSION", b"1.0.0"),
            ("slopvac-plugin.toml", common::NATIVE_MANIFEST.as_bytes()),
        ]);
        let out = extract_targz(archive.as_slice(), &s.dir("cache"), Limits::default()).unwrap();
        VerifiedPlugin {
            exec: slopvac_plugins::extract::ExecSource::Listed,
            name: "fake".into(),
            version: Some("1.0.0".into()),
            source: "oci:ghcr.io/acme/fake".into(),
            manifest: common::manifest_of(&out.root),
            root: out.root,
            tree: out.hash,
            manifest_digest: None,
            key_fingerprint: None,
            key_id: None,
            runtime: Ok(None),
            in_place: None,
        }
    }

    /// An installed plugin, the spec that starts it as `how` says, and a gate for it. Not
    /// trusted yet.
    fn prepared(s: &Scratch, how: Runs) -> (VerifiedPlugin, PluginSpec, TrustGate) {
        let (vp, spec) = match how {
            Runs::ScriptFromCwd => {
                let vp = install(s, "1.0.0", "");
                let spec = spawn_spec(&vp);
                (vp, spec)
            }
            Runs::ProgramInTree => {
                let vp = install_program(s);
                let spec = PluginSpec {
                    program: vp.root.join("plugin.py"),
                    args: vec!["ok".into(), "{}".into()],
                    path_env: "/usr/bin:/bin".into(),
                    ..spec_for(&vp, decl())
                };
                (vp, spec)
            }
        };
        let g = spawn_gate(s, &vp);
        (vp, spec, g)
    }

    /// The guard file of a run directory, whose lock creators and the sweep take.
    const GUARD: &str = ".run-lock";

    /// The entries of the run directory other than its guard, or none when it does not exist.
    fn copies(s: &Scratch) -> Vec<PathBuf> {
        let mut found: Vec<PathBuf> = fs::read_dir(s.dir("runs")).map_or_default(|rd| {
            rd.map(|e| e.unwrap().path())
                .filter(|p| p.file_name() != Some(std::ffi::OsStr::new(GUARD)))
                .collect()
        });
        found.sort();
        found
    }

    /// The permission bits of `p`, without following a link, or `None` when it does not exist.
    fn mode_of(p: &Path) -> Option<u32> {
        fs::symlink_metadata(p)
            .ok()
            .map(|m| m.permissions().mode() & 0o7777)
    }

    /// A gate that passes the trust gate and then swaps one file of the store tree, as a writer
    /// of the same user could between the check and the spawn.
    struct SwapAfterCheck {
        inner: TrustGate,
        file: PathBuf,
        bytes: Vec<u8>,
    }

    impl SpawnGate for SwapAfterCheck {
        fn check(&self, spec: &PluginSpec) -> Result<slopvac_plugins::Launch, PluginError> {
            let launch = self.inner.check(spec)?;
            let staged = self.file.with_extension("swap");
            fs::write(&staged, &self.bytes).unwrap();
            fs::set_permissions(&staged, fs::Permissions::from_mode(0o755)).unwrap();
            fs::rename(&staged, &self.file).unwrap();
            Ok(launch)
        }
    }

    #[rstest::rstest]
    #[case::script_named_from_the_working_directory(Runs::ScriptFromCwd)]
    #[case::program_in_the_tree(Runs::ProgramInTree)]
    fn tm7_a_program_swapped_in_the_store_after_the_check_does_not_run(#[case] how: Runs) {
        let s = Scratch::new(&format!("u-tm7-{how:?}"));
        let (vp, spec, g) = prepared(&s, how);
        trust(&g, &vp, &spec);
        fs::set_permissions(&vp.root, fs::Permissions::from_mode(0o700)).unwrap();
        let marker = s.dir("swapped-program-ran");
        let swap = SwapAfterCheck {
            inner: g,
            file: vp.root.join("plugin.py"),
            bytes: format!(
                "#!{}\nopen({:?}, 'w').write('ran')\n",
                python().display(),
                marker.display().to_string()
            )
            .into_bytes(),
        };
        let started = Plugin::start(&spec, &cfg(), &swap);
        assert!(!marker.exists(), "the swapped bytes ran");
        let p = started.unwrap();
        assert_eq!(
            p.tag("main", &docs(1)).unwrap().len(),
            1,
            "the verified bytes run"
        );
        assert!(p.shutdown().clean());
    }

    #[test]
    fn the_copy_a_plugin_runs_from_is_private_to_the_user() {
        let s = Scratch::new("u-copy-mode");
        let (vp, spec, g) = prepared(&s, Runs::ProgramInTree);
        trust(&g, &vp, &spec);
        let p = Plugin::start(&spec, &cfg(), &g).unwrap();
        let found = copies(&s);
        assert_eq!(mode_of(&s.dir("runs")), Some(0o700), "the run directory");
        assert_eq!(found.len(), 1, "one copy for the running plugin: {found:?}");
        let tree = found[0].join("tree");
        assert_eq!(mode_of(&found[0]), Some(0o700), "the copy");
        assert_eq!(mode_of(&tree), Some(0o700), "the copied tree");
        assert_eq!(mode_of(&tree.join("plugin.py")), Some(0o500), "the program");
        assert_eq!(mode_of(&tree.join("VERSION")), Some(0o400), "a data file");
        assert!(p.shutdown().clean());
    }

    #[test]
    fn tm83_the_copy_is_removed_once_the_plugin_has_shut_down() {
        let s = Scratch::new("u-copy-gone");
        let (vp, spec, g) = prepared(&s, Runs::ScriptFromCwd);
        trust(&g, &vp, &spec);
        let p = Plugin::start(&spec, &cfg(), &g).unwrap();
        assert_eq!(copies(&s).len(), 1, "a copy while the plugin runs");
        assert!(p.shutdown().clean());
        assert_eq!(
            copies(&s),
            Vec::<PathBuf>::new(),
            "no copy after the shutdown"
        );
    }

    /// The exit timer covers the plugin's own exit, and the cleanup after the reap has its own
    /// wait. The waiter is held just before it removes the run copy, and the wait for the
    /// cleanup is spent before it starts: the plugin still acknowledged `shutdown` and left on
    /// its own with status 0, and nothing but the cleanup kept the shutdown from being clean.
    /// Once released, the waiter removes the copy.
    #[test]
    fn a_shutdown_whose_copy_outlasts_the_cleanup_wait_left_on_its_own_but_is_not_clean() {
        let s = Scratch::new("u-copy-held");
        let (vp, spec, g) = prepared(&s, Runs::ScriptFromCwd);
        trust(&g, &vp, &spec);
        let (release, released) = crossbeam_channel::bounded::<()>(0);
        let (removed_tx, removed) = crossbeam_channel::bounded::<()>(1);
        let mut c = cfg();
        c.cleanup_hook = Some(CleanupHook::new(move |remove| {
            let _ = released.recv();
            remove();
            let _ = removed_tx.send(());
        }));
        c.cleanup_wait = std::time::Duration::ZERO;
        let p = Plugin::start(&spec, &c, &g).unwrap();
        let down = p.shutdown();
        assert!(down.acknowledged, "{down:?}");
        assert!(down.left, "the plugin left on its own: {down:?}");
        assert!(down.status.is_some_and(|st| st.success()), "{down:?}");
        assert!(down.cleanup_incomplete, "{down:?}");
        assert!(!down.clean(), "clean while the copy stays: {down:?}");
        // Nothing but the cleanup failed, so `slopvac review` reports `plugin-cleanup-incomplete`.
        assert!(down.clean_but_for_cleanup(), "{down:?}");
        assert_eq!(
            copies(&s).len(),
            1,
            "the copy stays while the waiter is held"
        );
        drop(release);
        removed.recv().unwrap();
        assert_eq!(
            copies(&s),
            Vec::<PathBuf>::new(),
            "no copy once the waiter is released"
        );
    }

    /// A copy as a run leaves it: its lock file and a sealed tree.
    fn leave_copy(dir: &Path) -> fs::File {
        fs::create_dir(dir).unwrap();
        fs::create_dir(dir.join("tree")).unwrap();
        fs::write(dir.join("tree/plugin.py"), "pass\n").unwrap();
        fs::set_permissions(
            dir.join("tree/plugin.py"),
            fs::Permissions::from_mode(0o400),
        )
        .unwrap();
        fs::File::create(dir.join("lock")).unwrap()
    }

    #[test]
    fn tm83_a_copy_left_by_an_ended_run_is_removed_and_a_live_one_stays() {
        let s = Scratch::new("u-copy-stale");
        let (vp, spec, g) = prepared(&s, Runs::ScriptFromCwd);
        trust(&g, &vp, &spec);
        let runs = s.dir("runs");
        fs::create_dir(&runs).unwrap();
        fs::set_permissions(&runs, fs::Permissions::from_mode(0o700)).unwrap();
        drop(leave_copy(&runs.join("ended")));
        let held = leave_copy(&runs.join("live"));
        held.lock().unwrap();
        // A run that died while it filled its copy, under the staging name.
        drop(leave_copy(&runs.join(".new-ended")));
        // A staging directory with no lock. A creator holds the run directory lock until its
        // lock file is locked, so the sweep, which takes the same lock, never sees a live one.
        fs::create_dir(runs.join(".new-starting")).unwrap();
        // A staging directory with no lock that is older than any creation takes.
        fs::create_dir(runs.join(".new-abandoned")).unwrap();
        let hour_ago = std::time::SystemTime::now() - std::time::Duration::from_secs(3600);
        fs::File::open(runs.join(".new-abandoned"))
            .unwrap()
            .set_modified(hour_ago)
            .unwrap();
        // A directory with no lock under a copy's name, which no run made.
        fs::create_dir(runs.join("unlocked")).unwrap();
        fs::write(runs.join("unlocked/file"), "kept").unwrap();
        // A copy that cleanup emptied and whose own removal then failed: no lock, no entries,
        // under a name that a run issues (128 random bits in lowercase hex).
        let emptied = "0123456789abcdef0123456789abcdef";
        fs::create_dir(runs.join(emptied)).unwrap();
        // A directory with no lock and a file in it under a name that a run issues: the sweep
        // removes only an empty one, never a tree.
        let filled = "fedcba9876543210fedcba9876543210";
        fs::create_dir(runs.join(filled)).unwrap();
        fs::write(runs.join(filled).join("file"), "kept").unwrap();
        // An empty directory with no lock under a name that no run issues.
        fs::create_dir(runs.join("notes")).unwrap();
        let p = Plugin::start(&spec, &cfg(), &g).unwrap();
        assert!(!runs.join("ended").exists(), "the copy of the ended run");
        assert!(
            runs.join("live/tree/plugin.py").exists(),
            "the copy of the live run"
        );
        assert!(
            !runs.join(".new-ended").exists(),
            "the staging copy of the ended run"
        );
        assert!(
            !runs.join(".new-starting").exists(),
            "a staging directory with no lock"
        );
        assert!(
            !runs.join(".new-abandoned").exists(),
            "an old staging directory with no lock"
        );
        assert!(
            !runs.join(emptied).exists(),
            "an empty directory with no lock under a copy's name"
        );
        assert!(
            runs.join(filled).join("file").exists(),
            "a directory with a file and no lock under a copy's name"
        );
        assert!(
            runs.join("notes").is_dir(),
            "an empty directory with no lock under a name that no run issues"
        );
        assert!(
            runs.join("unlocked/file").exists(),
            "a directory with no lock under a copy's name"
        );
        assert!(p.shutdown().clean());
        drop(held);
    }

    /// The environment that a trusted native program starts with, `/bin/sh` reading its own
    /// `/proc/<pid>/environ` before it hands over to the fake plugin, for the variables `env`
    /// passed through the trust gate. `Err` holds the refusal of a start that never spawned.
    #[cfg(target_os = "linux")]
    fn native_environ(
        how: &str,
        env: &[(&str, &str)],
    ) -> Result<std::collections::BTreeMap<String, String>, PluginError> {
        let scratch = Scratch::new(&format!("u-env-{how}"));
        let vp = install(&scratch, "1.0.0", "");
        let out = scratch.dir("environ");
        let spec = PluginSpec {
            program: PathBuf::from("/bin/sh"),
            args: vec![
                "-c".into(),
                "cat /proc/$$/environ > \"$1\" && exec \"$2\" plugin.py ok {}".into(),
                "sh".into(),
                out.display().to_string(),
                python().display().to_string(),
            ],
            path_env: "/usr/bin:/bin".into(),
            env: env
                .iter()
                .map(|(k, v)| ((*k).into(), (*v).into()))
                .collect(),
            ..spec_for(&vp, decl())
        };
        let gate = gate(&scratch, &vp).with_external_programs([PathBuf::from("/bin/sh")]);
        if let Err(e) = gate.record_trust(&vp, &spec, NOW) {
            // A refused set is refused at the spawn too, and nothing starts.
            assert!(matches!(e, TrustError::Environment(_)), "{e:?}");
            let refused = Plugin::start(&spec, &cfg(), &gate).map(|_| ()).unwrap_err();
            assert!(!out.exists(), "the refused plugin started");
            return Err(refused.error);
        }
        let p = Plugin::start(&spec, &cfg(), &gate).unwrap();
        assert!(p.shutdown().clean());
        let raw = fs::read(&out).unwrap();
        Ok(raw
            .split(|b| *b == 0)
            .filter(|e| !e.is_empty())
            .map(|e| {
                let e = String::from_utf8(e.to_vec()).unwrap();
                let (k, v) = e.split_once('=').unwrap();
                (k.to_owned(), v.to_owned())
            })
            .collect())
    }

    /// A native plugin starts with exactly the host's two constants, `PATH` and `LANG`, and the
    /// granted variables. `PATH` and `LANG` themselves are never granted: a set that holds one
    /// is refused, not passed over the constant (plugin-protocol.md, section 11.1).
    #[cfg(target_os = "linux")]
    #[rstest::rstest]
    #[case::nothing_granted("none", &[], Some(&[][..]))]
    #[case::a_token("token", &[("TOKEN", "t-parent")], Some(&[("TOKEN", "t-parent")][..]))]
    #[case::a_locale_category("lc", &[("LC_ALL", "fr_FR.UTF-8")], Some(&[("LC_ALL", "fr_FR.UTF-8")][..]))]
    #[case::lang("lang", &[("LANG", "fr_FR.UTF-8")], None)]
    #[case::path("path", &[("PATH", "/opt/parent/bin")], None)]
    fn a_native_plugin_starts_with_the_baseline_and_the_granted_variables_only(
        #[case] how: &str,
        #[case] granted: &[(&str, &str)],
        #[case] extra: Option<&[(&str, &str)]>,
    ) {
        let got = native_environ(how, granted);
        match extra {
            Some(extra) => {
                let want: std::collections::BTreeMap<String, String> =
                    [("PATH", "/usr/bin:/bin"), ("LANG", "C.UTF-8")]
                        .iter()
                        .chain(extra)
                        .map(|(k, v)| ((*k).to_owned(), (*v).to_owned()))
                        .collect();
                assert_eq!(got.unwrap(), want);
            }
            None => assert!(
                matches!(got.unwrap_err(), PluginError::Usage(_)),
                "refused before the spawn"
            ),
        }
    }

    #[rstest::rstest]
    #[case::open_to_group_and_others("mode", "it is open to group or others")]
    #[case::a_symbolic_link("link", "it is a symbolic link or not a directory")]
    fn tm83_an_unsafe_run_directory_is_refused_before_the_spawn(
        #[case] kind: &str,
        #[case] why: &str,
    ) {
        let s = Scratch::new(&format!("u-runs-{kind}"));
        let (vp, mut spec, g) = prepared(&s, Runs::ScriptFromCwd);
        let pidfile = s.dir("pid");
        spec.args.push(pidfile.display().to_string());
        trust(&g, &vp, &spec);
        let runs = s.dir("runs");
        let elsewhere = s.dir("elsewhere");
        fs::create_dir(&elsewhere).unwrap();
        fs::set_permissions(&elsewhere, fs::Permissions::from_mode(0o700)).unwrap();
        if kind == "mode" {
            fs::create_dir(&runs).unwrap();
            fs::set_permissions(&runs, fs::Permissions::from_mode(0o755)).unwrap();
        } else {
            std::os::unix::fs::symlink(&elsewhere, &runs).unwrap();
        }
        let started = Plugin::start(&spec, &cfg(), &g);
        let refused = started
            .as_ref()
            .err()
            .map(|e| (e.error.slopvac_code(), e.error.to_string()));
        assert_eq!(
            refused,
            Some((
                "plugin-spawn-failed",
                format!("plugin failed to start: fake (preparing the plugin run directory: {why})")
            ))
        );
        assert!(
            !s.dir("pid.log").exists(),
            "no plugin was spawned to read a message"
        );
        assert!(!s.dir("pid.leader").exists(), "no plugin started");
        assert_eq!(
            fs::read_dir(&elsewhere).unwrap().count(),
            0,
            "nothing was written"
        );
        if kind == "mode" {
            assert_eq!(mode_of(&runs), Some(0o755), "refused, not repaired");
            assert_eq!(
                fs::read_dir(&runs).unwrap().count(),
                0,
                "no copy was made in the refused directory"
            );
        }
    }

    #[rstest::rstest]
    #[case::to_a_file("outside/secret")]
    #[case::to_a_directory("outside")]
    fn a_link_planted_in_the_tree_is_not_followed_into_a_copy(#[case] target: &str) {
        let s = Scratch::new(&format!("u-copy-link-{}", target.len()));
        let (vp, spec, g) = prepared(&s, Runs::ScriptFromCwd);
        trust(&g, &vp, &spec);
        fs::create_dir(s.dir("outside")).unwrap();
        fs::write(s.dir("outside/secret"), "not part of the tree").unwrap();
        fs::set_permissions(&vp.root, fs::Permissions::from_mode(0o700)).unwrap();
        std::os::unix::fs::symlink(s.dir(target), vp.root.join("leak")).unwrap();
        let refused = Plugin::start(&spec, &cfg(), &g)
            .err()
            .map(|e| e.error.slopvac_code());
        assert_eq!(refused, Some("plugin-hash-mismatch"));
        assert_eq!(copies(&s), Vec::<PathBuf>::new(), "no copy remains");
        assert!(
            !s.dir("runs").exists(),
            "the refusal came before any copy was made"
        );
    }

    #[rstest::rstest]
    #[case::writable_by_group(0o770)]
    #[case::writable_by_others(0o707)]
    fn tm86_a_run_directory_below_a_directory_another_user_can_write_is_refused(#[case] mode: u32) {
        let s = Scratch::new(&format!("u-runs-ancestor-{mode:o}"));
        let (vp, mut spec, g) = prepared(&s, Runs::ScriptFromCwd);
        let pidfile = s.dir("pid");
        spec.args.push(pidfile.display().to_string());
        let shared = s.dir("shared");
        fs::create_dir(&shared).unwrap();
        fs::set_permissions(&shared, fs::Permissions::from_mode(mode)).unwrap();
        let runs = shared.join("runs");
        let g = g.with_run_dir(&runs);
        trust(&g, &vp, &spec);
        let started = Plugin::start(&spec, &cfg(), &g);
        let refused = started
            .as_ref()
            .err()
            .map(|e| (e.error.slopvac_code(), e.error.to_string()));
        assert_eq!(
            refused,
            Some((
                "plugin-spawn-failed",
                "plugin failed to start: fake (preparing the plugin run directory: another user can replace a directory above it)".to_owned()
            ))
        );
        assert!(!s.dir("pid.leader").exists(), "no plugin started");
        assert_eq!(
            fs::read_dir(&runs).map_or(0, Iterator::count),
            0,
            "no copy was made"
        );
    }

    /// Every path below `dir` with its mode and, for a file, its bytes. Links are not followed,
    /// and a path that is gone is left out.
    fn listing(dir: &Path) -> Vec<(PathBuf, u32, Option<Vec<u8>>)> {
        let mut out = Vec::new();
        let mut stack = vec![dir.to_path_buf()];
        while let Some(d) = stack.pop() {
            let Ok(meta) = fs::symlink_metadata(&d) else {
                continue;
            };
            let bytes = meta.is_file().then(|| fs::read(&d).unwrap());
            out.push((d.clone(), meta.permissions().mode() & 0o7777, bytes));
            if meta.is_dir() {
                for e in fs::read_dir(&d).unwrap() {
                    stack.push(e.unwrap().path());
                }
            }
        }
        out.sort();
        out
    }

    /// A directory outside the run directory, with a read-only file and a read-only directory,
    /// for a link to aim at.
    fn outside(s: &Scratch, name: &str) -> PathBuf {
        let d = s.dir("outside").join(name);
        fs::create_dir_all(d.join("sub")).unwrap();
        fs::write(d.join("secret"), "outside bytes").unwrap();
        fs::write(d.join("sub/inner"), "inner bytes").unwrap();
        fs::set_permissions(d.join("secret"), fs::Permissions::from_mode(0o444)).unwrap();
        fs::set_permissions(d.join("sub/inner"), fs::Permissions::from_mode(0o444)).unwrap();
        fs::set_permissions(d.join("sub"), fs::Permissions::from_mode(0o555)).unwrap();
        d
    }

    #[test]
    fn tm87_a_link_in_place_of_a_copy_is_unlinked_by_the_sweep_and_its_target_kept() {
        let s = Scratch::new("u-sweep-link");
        let (vp, spec, g) = prepared(&s, Runs::ScriptFromCwd);
        trust(&g, &vp, &spec);
        let target = outside(&s, "target");
        let before = listing(&target);
        let runs = s.dir("runs");
        fs::create_dir(&runs).unwrap();
        fs::set_permissions(&runs, fs::Permissions::from_mode(0o700)).unwrap();
        std::os::unix::fs::symlink(&target, runs.join("aimed")).unwrap();
        let p = Plugin::start(&spec, &cfg(), &g).unwrap();
        assert_eq!(listing(&target), before, "the link's target");
        assert!(
            fs::symlink_metadata(runs.join("aimed")).is_err(),
            "the link is unlinked"
        );
        assert!(p.shutdown().clean());
    }

    #[test]
    fn tm87_a_run_directory_swapped_for_a_link_keeps_the_links_target_at_shutdown() {
        let s = Scratch::new("u-drop-link");
        let (vp, spec, g) = prepared(&s, Runs::ScriptFromCwd);
        trust(&g, &vp, &spec);
        let p = Plugin::start(&spec, &cfg(), &g).unwrap();
        let found = copies(&s);
        assert_eq!(found.len(), 1, "{found:?}");
        let name = found[0].file_name().unwrap().to_owned();
        // The same name under the link's target, so a removal by path would reach it.
        let target = outside(&s, &name.to_string_lossy());
        let before = listing(&target);
        fs::rename(s.dir("runs"), s.dir("runs-real")).unwrap();
        std::os::unix::fs::symlink(s.dir("outside"), s.dir("runs")).unwrap();
        let report = p.shutdown();
        assert!(report.clean(), "shutdown was not clean: {report:?}");
        assert_eq!(listing(&target), before, "the link's target");
        assert_eq!(
            fs::read_dir(s.dir("runs-real"))
                .unwrap()
                .filter(|e| e.as_ref().unwrap().file_name() != GUARD)
                .count(),
            0,
            "the copy itself is removed"
        );
    }

    #[test]
    fn tm87_a_link_inside_a_copy_is_unlinked_and_its_target_kept_at_shutdown() {
        let s = Scratch::new("u-copy-inner-link");
        let (vp, spec, g) = prepared(&s, Runs::ScriptFromCwd);
        trust(&g, &vp, &spec);
        let target = outside(&s, "target");
        let before = listing(&target);
        let p = Plugin::start(&spec, &cfg(), &g).unwrap();
        let found = copies(&s);
        assert_eq!(found.len(), 1, "{found:?}");
        let tree = found[0].join("tree");
        std::os::unix::fs::symlink(&target, tree.join("to-dir")).unwrap();
        std::os::unix::fs::symlink(target.join("secret"), tree.join("to-file")).unwrap();
        assert!(p.shutdown().clean());
        assert_eq!(listing(&target), before, "the links' target");
        assert_eq!(copies(&s), Vec::<PathBuf>::new(), "the copy is removed");
    }

    #[test]
    fn a_copy_whose_tree_could_not_be_emptied_keeps_its_lock_and_a_later_sweep_removes_it() {
        let s = Scratch::new("u-copy-stuck");
        let (vp, spec, g) = prepared(&s, Runs::ScriptFromCwd);
        trust(&g, &vp, &spec);
        let p = Plugin::start(&spec, &cfg(), &g).unwrap();
        let found = copies(&s);
        assert_eq!(found.len(), 1, "{found:?}");
        let stuck = found[0].join("tree/stuck");
        fs::create_dir(&stuck).unwrap();
        fs::write(stuck.join("file"), "kept").unwrap();
        fs::set_permissions(&stuck, fs::Permissions::from_mode(0o500)).unwrap();
        assert!(p.shutdown().clean());
        let lock_kept = found[0].join("lock").is_file();
        fs::set_permissions(&stuck, fs::Permissions::from_mode(0o700)).unwrap();
        assert!(lock_kept, "the lock stays while the tree is not empty");
        let p = Plugin::start(&spec, &cfg(), &g).unwrap();
        let left = copies(&s);
        assert!(p.shutdown().clean());
        assert!(
            !left.contains(&found[0]),
            "the sweep removed the copy: {left:?}"
        );
    }

    #[test]
    fn a_copy_the_sweep_cannot_remove_is_reported_with_typed_fields_and_no_path() {
        let s = Scratch::new("u-copy-report");
        let (vp, spec, g) = prepared(&s, Runs::ScriptFromCwd);
        trust(&g, &vp, &spec);
        let runs = s.dir("runs");
        fs::create_dir(&runs).unwrap();
        fs::set_permissions(&runs, fs::Permissions::from_mode(0o700)).unwrap();
        let stuck = runs.join("ended/tree/stuck");
        fs::create_dir_all(&stuck).unwrap();
        fs::write(runs.join("ended/lock"), "").unwrap();
        fs::write(stuck.join("file"), "kept").unwrap();
        fs::set_permissions(&stuck, fs::Permissions::from_mode(0o500)).unwrap();
        let capture = log_capture::Capture::default();
        tracing::subscriber::with_default(capture.clone(), || {
            let p = Plugin::start(&spec, &cfg(), &g).unwrap();
            assert!(p.shutdown().clean());
        });
        fs::set_permissions(&stuck, fs::Permissions::from_mode(0o700)).unwrap();
        let events = capture.events();
        let reported: Vec<_> = events
            .iter()
            .filter(|(_, fields)| {
                fields.first().is_some_and(|(k, v)| {
                    k == "message" && v == "a private plugin copy could not be removed"
                })
            })
            .collect();
        assert_eq!(reported.len(), 1, "{events:?}");
        let field = |k: &str, v: &str| (k.to_owned(), v.to_owned());
        assert_eq!(
            reported[0],
            &(
                tracing::Level::WARN,
                vec![
                    field("message", "a private plugin copy could not be removed"),
                    field("op", "sweep"),
                    field("failure", "Io(PermissionDenied)"),
                ]
            )
        );
    }

    #[test]
    fn a_link_the_sweep_cannot_unlink_is_reported_with_typed_fields_and_no_path() {
        let s = Scratch::new("u-link-report");
        let (vp, spec, g) = prepared(&s, Runs::ScriptFromCwd);
        trust(&g, &vp, &spec);
        let runs = s.dir("runs");
        fs::create_dir(&runs).unwrap();
        std::os::unix::fs::symlink(s.dir("elsewhere"), runs.join("aimed")).unwrap();
        // The guard exists, so the sweep can take its lock in a run directory it cannot write.
        fs::write(runs.join(GUARD), "").unwrap();
        fs::set_permissions(runs.join(GUARD), fs::Permissions::from_mode(0o600)).unwrap();
        fs::set_permissions(&runs, fs::Permissions::from_mode(0o500)).unwrap();
        let capture = log_capture::Capture::default();
        let started = tracing::subscriber::with_default(capture.clone(), || {
            Plugin::start(&spec, &cfg(), &g).map(Plugin::shutdown)
        });
        fs::set_permissions(&runs, fs::Permissions::from_mode(0o700)).unwrap();
        assert!(
            started.is_err(),
            "a run directory it cannot write fails the start"
        );
        let events = capture.events();
        let reported: Vec<_> = events
            .iter()
            .filter(|(_, fields)| {
                fields.first().is_some_and(|(k, v)| {
                    k == "message" && v == "a private plugin copy could not be removed"
                })
            })
            .collect();
        assert_eq!(reported.len(), 1, "{events:?}");
        let field = |k: &str, v: &str| (k.to_owned(), v.to_owned());
        assert_eq!(
            reported[0],
            &(
                tracing::Level::WARN,
                vec![
                    field("message", "a private plugin copy could not be removed"),
                    field("op", "sweep"),
                    field("failure", "Io(PermissionDenied)"),
                ]
            )
        );
    }

    #[rstest::rstest]
    #[case::a_fifo("fifo")]
    #[case::a_symbolic_link("link")]
    #[case::a_directory("dir")]
    fn a_lock_that_is_not_a_regular_file_neither_blocks_a_spawn_nor_is_taken(#[case] kind: &str) {
        let s = Scratch::new(&format!("u-odd-lock-{kind}"));
        let (vp, spec, g) = prepared(&s, Runs::ScriptFromCwd);
        trust(&g, &vp, &spec);
        let runs = s.dir("runs");
        fs::create_dir(&runs).unwrap();
        fs::set_permissions(&runs, fs::Permissions::from_mode(0o700)).unwrap();
        let odd = runs.join("odd");
        fs::create_dir_all(odd.join("tree")).unwrap();
        fs::write(odd.join("tree/file"), "kept").unwrap();
        match kind {
            "fifo" => assert!(
                std::process::Command::new("mkfifo")
                    .arg(odd.join("lock"))
                    .status_fenced()
                    .unwrap()
                    .success()
            ),
            "link" => std::os::unix::fs::symlink(odd.join("tree/file"), odd.join("lock")).unwrap(),
            _ => fs::create_dir(odd.join("lock")).unwrap(),
        }
        let (done_tx, done) = std::sync::mpsc::channel();
        std::thread::spawn(move || {
            let ran = Plugin::start(&spec, &cfg(), &g).map(|p| p.shutdown().clean());
            let _ = done_tx.send(ran.is_ok_and(|clean| clean));
        });
        let finished = done.recv_timeout(crate::common::NO_HANG);
        assert_eq!(finished, Ok(true), "the spawn finished");
        assert!(
            odd.join("tree/file").exists(),
            "the copy with that lock is left"
        );
    }

    /// A tree with as many nodes as an installed tree may hold (threat model section 5.5,
    /// "Nodes in one extracted tree").
    const MAX_TREE_NODES: usize = 20_000;

    #[test]
    fn nightly_a_stale_copy_of_a_tree_at_the_node_limit_is_removed_not_quarantined() {
        let s = Scratch::new("u-copy-limit");
        let (vp, spec, g) = prepared(&s, Runs::ScriptFromCwd);
        trust(&g, &vp, &spec);
        let runs = s.dir("runs");
        fs::create_dir(&runs).unwrap();
        fs::set_permissions(&runs, fs::Permissions::from_mode(0o700)).unwrap();
        drop(leave_copy(&runs.join("big")));
        // `leave_copy` put one file in the tree; fill it to the limit.
        for i in 1..MAX_TREE_NODES {
            fs::write(runs.join(format!("big/tree/f{i}")), "").unwrap();
        }
        assert_eq!(
            fs::read_dir(runs.join("big/tree")).unwrap().count(),
            MAX_TREE_NODES
        );
        let p = Plugin::start(&spec, &cfg(), &g).unwrap();
        let left: Vec<String> = fs::read_dir(&runs)
            .unwrap()
            .map(|e| e.unwrap().file_name().to_string_lossy().into_owned())
            .filter(|n| n == "big" || n.starts_with(".quarantine"))
            .collect();
        assert_eq!(left, Vec::<String>::new(), "the stale copy is removed");
        assert!(p.shutdown().clean());
    }

    /// The child half of the test below. It does nothing unless that test runs it, with
    /// `SLOPVAC_CACHE_DIR` set to a relative path and its working directory set.
    #[test]
    fn relative_cache_child() {
        if std::env::var_os(RELATIVE_CACHE_CHILD).is_none() {
            return;
        }
        let s = Scratch::new("u-rel-cache-child");
        let vp = install_program(&s);
        let spec = PluginSpec {
            program: vp.root.join("plugin.py"),
            args: vec!["ok".into(), "{}".into()],
            path_env: "/usr/bin:/bin".into(),
            ..spec_for(&vp, decl())
        };
        // No run directory is named, so the gate uses the per-user cache directory.
        let g = TrustGate::new(TrustStore::open(s.dir("state")), vec![], vec![vp.clone()]);
        trust(&g, &vp, &spec);
        let p = Plugin::start(&spec, &cfg(), &g).unwrap();
        assert_eq!(p.tag("main", &docs(1)).unwrap().len(), 1);
        assert!(p.shutdown().clean());
    }

    const RELATIVE_CACHE_CHILD: &str = "SLOPVAC_TEST_RELATIVE_CACHE_CHILD";

    #[test]
    fn a_plugin_in_its_tree_starts_when_the_cache_directory_is_relative() {
        let s = Scratch::new("u-rel-cache");
        let out = std::process::Command::new(std::env::current_exe().unwrap())
            .args([
                "--exact",
                "trust::unix_only::relative_cache_child",
                "--nocapture",
            ])
            .env(RELATIVE_CACHE_CHILD, "1")
            .env("SLOPVAC_CACHE_DIR", "relative-cache")
            .current_dir(&s.0)
            .output_fenced()
            .unwrap();
        let shown = format!(
            "{}{}",
            String::from_utf8_lossy(&out.stdout),
            String::from_utf8_lossy(&out.stderr)
        );
        assert!(out.status.success(), "{shown}");
        assert!(shown.contains("1 passed"), "the child ran: {shown}");
        assert!(
            s.dir("relative-cache/plugin-runs").is_dir(),
            "the run directory is under the relative cache directory"
        );
    }

    /// Whether `/proc/locks` lists a thread of this process blocked on a `flock` of the file that
    /// `locked` describes, before the hang bound passes. The bound only guards the test; the wait
    /// ends on the waiter.
    #[cfg(target_os = "linux")]
    fn blocked_flock_waiter(locked: &fs::Metadata) -> bool {
        use std::os::unix::fs::MetadataExt;
        let end = std::time::Instant::now() + crate::common::NO_HANG;
        while std::time::Instant::now() < end {
            let locks = fs::read_to_string("/proc/locks").unwrap_or_default();
            if flock_waiter_in(&locks, locked.dev(), locked.ino(), std::process::id()) {
                return true;
            }
            std::thread::yield_now();
        }
        false
    }

    /// Whether `locks`, in the format of `/proc/locks`, has a line for process `pid` blocked on a
    /// `flock` of the inode `ino` on the device `dev`.
    #[cfg(target_os = "linux")]
    fn flock_waiter_in(locks: &str, dev: u64, ino: u64, pid: u32) -> bool {
        let file = format!(
            "{:02x}:{:02x}:{ino}",
            rustix::fs::major(dev),
            rustix::fs::minor(dev)
        );
        let pid = pid.to_string();
        locks.lines().any(|line| {
            let fields: Vec<&str> = line.split_whitespace().collect();
            // `<id>: -> FLOCK <kind> <access> <pid> <major>:<minor>:<inode> <start> <end>`
            matches!(
                fields.as_slice(),
                [_, "->", "FLOCK", _, _, p, f, ..] if *p == pid && *f == file
            )
        })
    }

    /// A blocked `flock` line, as the kernel prints one: `%02x:%02x:%lu` for the device numbers
    /// and the inode.
    #[cfg(target_os = "linux")]
    fn waiter_line(pid: u32, major: u32, minor: u32, ino: u64) -> String {
        format!("1: -> FLOCK  ADVISORY  WRITE {pid} {major:02x}:{minor:02x}:{ino} 0 EOF")
    }

    #[cfg(target_os = "linux")]
    #[rstest::rstest]
    #[case::the_waiter(waiter_line(4242, 0xfd, 0x01, 1234), true)]
    #[case::the_same_inode_on_another_device(waiter_line(4242, 0x08, 0x02, 1234), false)]
    #[case::another_process(waiter_line(4243, 0xfd, 0x01, 1234), false)]
    #[case::an_inode_that_ends_in_the_same_digits(waiter_line(4242, 0xfd, 0x01, 91234), false)]
    #[case::the_holder_not_a_waiter(
        "1: FLOCK  ADVISORY  WRITE 4242 fd:01:1234 0 EOF".to_owned(),
        false
    )]
    fn a_flock_waiter_matches_only_its_device_inode_and_process(
        #[case] line: String,
        #[case] matches: bool,
    ) {
        let dev = rustix::fs::makedev(0xfd, 0x01);
        // The lock holder is listed too; it holds the lock and waits for nothing.
        let locks = format!("1: FLOCK  ADVISORY  WRITE 4242 fd:01:1234 0 EOF\n{line}\n");
        assert_eq!(flock_waiter_in(&locks, dev, 1234, 4242), matches, "{line}");
    }

    #[cfg(target_os = "linux")]
    #[test]
    fn a_staging_copy_whose_creator_has_not_locked_it_yet_survives_a_sweep() {
        let s = Scratch::new("u-paused-creator");
        let (vp, spec, g) = prepared(&s, Runs::ScriptFromCwd);
        trust(&g, &vp, &spec);
        let runs = s.dir("runs");
        fs::create_dir(&runs).unwrap();
        fs::set_permissions(&runs, fs::Permissions::from_mode(0o700)).unwrap();
        // The test is a creator paused after its lock file exists and before it locks it.
        let guard = runs.join(GUARD);
        let creator = fs::File::options()
            .read(true)
            .write(true)
            .create(true)
            .truncate(false)
            .open(&guard)
            .unwrap();
        creator.lock().unwrap();
        let staged = runs.join(".new-paused");
        fs::create_dir(&staged).unwrap();
        fs::write(staged.join("lock"), "").unwrap();
        let (done_tx, done) = std::sync::mpsc::channel();
        std::thread::spawn(move || {
            let ran = Plugin::start(&spec, &cfg(), &g).map(|p| p.shutdown().clean());
            let _ = done_tx.send(ran.is_ok_and(|clean| clean));
        });
        let waited = blocked_flock_waiter(&fs::metadata(&guard).unwrap());
        assert!(waited, "the sweep waits for the run directory lock");
        let lock = fs::File::open(staged.join("lock")).unwrap();
        lock.lock().unwrap();
        drop(creator);
        assert_eq!(
            done.recv_timeout(crate::common::NO_HANG),
            Ok(true),
            "the spawn finished"
        );
        assert!(staged.join("lock").exists(), "the staging copy survives");
    }

    #[test]
    fn the_sweep_leaves_the_run_directory_guard_in_place() {
        use std::os::unix::fs::MetadataExt;
        let s = Scratch::new("u-guard-kept");
        let (vp, spec, g) = prepared(&s, Runs::ScriptFromCwd);
        trust(&g, &vp, &spec);
        let p = Plugin::start(&spec, &cfg(), &g).unwrap();
        assert!(p.shutdown().clean());
        let guard = s.dir("runs").join(GUARD);
        let first = fs::symlink_metadata(&guard);
        assert!(
            first
                .as_ref()
                .is_ok_and(|m| m.is_file() && m.mode() & 0o7777 == 0o600),
            "the run made a 0600 guard file: {first:?}"
        );
        let p = Plugin::start(&spec, &cfg(), &g).unwrap();
        assert!(p.shutdown().clean());
        assert_eq!(
            fs::symlink_metadata(&guard).map(|m| m.ino()).ok(),
            first.map(|m| m.ino()).ok(),
            "the sweep left the guard in place"
        );
    }

    #[rstest::rstest]
    #[case::a_symbolic_link("link")]
    #[case::a_directory("dir")]
    #[case::a_fifo("fifo")]
    fn a_guard_that_is_not_a_regular_file_refuses_the_run_directory(#[case] kind: &str) {
        use std::os::unix::fs::FileTypeExt;
        let s = Scratch::new(&format!("u-guard-{kind}"));
        let (vp, mut spec, g) = prepared(&s, Runs::ScriptFromCwd);
        let pidfile = s.dir("pid");
        spec.args.push(pidfile.display().to_string());
        trust(&g, &vp, &spec);
        let runs = s.dir("runs");
        fs::create_dir(&runs).unwrap();
        fs::set_permissions(&runs, fs::Permissions::from_mode(0o700)).unwrap();
        let guard = runs.join(GUARD);
        let target = s.dir("guard-target");
        fs::write(&target, "").unwrap();
        match kind {
            "link" => std::os::unix::fs::symlink(&target, &guard).unwrap(),
            "dir" => fs::create_dir(&guard).unwrap(),
            _ => assert!(
                std::process::Command::new("mkfifo")
                    .arg(&guard)
                    .status_fenced()
                    .unwrap()
                    .success()
            ),
        }
        let refused = Plugin::start(&spec, &cfg(), &g)
            .err()
            .map(|e| (e.error.slopvac_code(), e.error.to_string()));
        assert_eq!(
            refused,
            Some((
                "plugin-spawn-failed",
                "plugin failed to start: fake (preparing the plugin run directory: it is a symbolic link or not a directory)".to_owned()
            ))
        );
        assert!(!s.dir("pid.leader").exists(), "no plugin started");
        let kept = fs::symlink_metadata(&guard).unwrap().file_type();
        let in_place = match kind {
            "link" => kept.is_symlink() && fs::read_link(&guard).unwrap() == target,
            "dir" => kept.is_dir(),
            _ => kept.is_fifo(),
        };
        assert!(in_place, "the guard is left in place");
    }

    #[test]
    fn a_run_directory_reached_through_an_existing_link_starts_a_plugin() {
        let s = Scratch::new("u-runs-through-link");
        let (vp, spec, g) = prepared(&s, Runs::ScriptFromCwd);
        let real = s.dir("real");
        fs::create_dir(&real).unwrap();
        let link = s.dir("cache-link");
        std::os::unix::fs::symlink(&real, &link).unwrap();
        let g = g.with_run_dir(link.join("runs"));
        trust(&g, &vp, &spec);
        let started = Plugin::start(&spec, &cfg(), &g);
        let refused = started.as_ref().err().map(|e| e.error.to_string());
        assert_eq!(refused, None, "the run directory is accepted");
        let p = started.unwrap();
        assert_eq!(p.tag("main", &docs(1)).unwrap().len(), 1);
        assert!(p.shutdown().clean());
        assert!(
            real.join("runs").is_dir(),
            "the run directory is under the link's target"
        );
    }

    /// The first of a few directories that root owns and that have the sticky bit, if any.
    fn sticky_root_dir() -> Option<PathBuf> {
        use std::os::unix::fs::MetadataExt;
        ["/dev/shm", "/var/tmp", "/tmp"]
            .iter()
            .map(PathBuf::from)
            .find(|d| {
                fs::metadata(d).is_ok_and(|m| m.is_dir() && m.uid() == 0 && m.mode() & 0o1000 != 0)
            })
    }

    #[test]
    fn a_fresh_cache_directory_under_a_sticky_directory_root_owns_starts_a_plugin() {
        let s = Scratch::new("u-sticky-cache");
        let (vp, spec, g) = prepared(&s, Runs::ScriptFromCwd);
        let sticky = sticky_root_dir().expect("a root-owned sticky directory");
        let fresh = Scratch::new_in(&sticky, "u-sticky-cache");
        let g = g.with_run_dir(fresh.0.join("cache").join("plugin-runs"));
        trust(&g, &vp, &spec);
        let started = Plugin::start(&spec, &cfg(), &g);
        let refused = started.as_ref().err().map(|e| e.error.to_string());
        assert_eq!(refused, None, "the fresh cache directory is accepted");
        assert!(started.unwrap().shutdown().clean());
    }

    /// The child half of the test below. It does nothing unless that test runs it. It sets the
    /// umask to 0002 for its own process only.
    #[test]
    fn umask_cache_child() {
        if std::env::var_os(UMASK_CACHE_CHILD).is_none() {
            return;
        }
        rustix::process::umask(rustix::fs::Mode::from_raw_mode(0o002));
        let s = Scratch::new("u-umask-cache-child");
        let (vp, spec, g) = prepared(&s, Runs::ScriptFromCwd);
        let sticky = sticky_root_dir().expect("a root-owned sticky directory");
        let fresh = Scratch::new_in(&sticky, "u-umask-cache");
        let cache = fresh.0.join("cache");
        let g = g.with_run_dir(cache.join("plugin-runs"));
        trust(&g, &vp, &spec);
        let started = Plugin::start(&spec, &cfg(), &g);
        let refused = started.as_ref().err().map(|e| e.error.to_string());
        assert_eq!(refused, None, "the fresh cache directory is accepted");
        assert!(started.unwrap().shutdown().clean());
        assert_eq!(mode_of(&cache), Some(0o700), "the created ancestor");
        assert_eq!(
            mode_of(&cache.join("plugin-runs")),
            Some(0o700),
            "the run directory"
        );
    }

    const UMASK_CACHE_CHILD: &str = "SLOPVAC_TEST_UMASK_CACHE_CHILD";

    /// The child half of the test below. It does nothing unless that test runs it. Its tree has
    /// a file larger than the file size limit it sets for itself after the tree is trusted, so
    /// the copy fails while it fills the tree.
    #[test]
    fn fill_failure_child() {
        if std::env::var_os(FILL_FAILURE_CHILD).is_none() {
            return;
        }
        let s = Scratch::new("u-fill-failure-child");
        let big = (0..32_768_u32)
            .map(|i| format!("{i:08x}"))
            .collect::<Vec<_>>()
            .concat();
        let vp = install(&s, "1.0.0", &big);
        let mut spec = spawn_spec(&vp);
        spec.args.push(s.dir("pid").display().to_string());
        let g = spawn_gate(&s, &vp);
        trust(&g, &vp, &spec);
        let limit = rustix::process::Rlimit {
            current: Some(32 << 10),
            maximum: Some(32 << 10),
        };
        rustix::process::setrlimit(rustix::process::Resource::Fsize, limit).unwrap();
        let refused = Plugin::start(&spec, &cfg(), &g)
            .err()
            .map(|e| (e.error.slopvac_code(), e.error.to_string()));
        assert_eq!(
            refused,
            Some((
                "plugin-spawn-failed",
                "plugin failed to start: fake (copying the plugin tree: file too large)".to_owned()
            )),
            "the failure that stopped the copy"
        );
        let staged: Vec<PathBuf> = copies(&s)
            .into_iter()
            .filter(|p| {
                p.file_name()
                    .is_some_and(|n| n.to_string_lossy().starts_with(".new-"))
            })
            .collect();
        assert_eq!(
            staged,
            Vec::<PathBuf>::new(),
            "no staging directory is left"
        );
        assert_eq!(copies(&s), Vec::<PathBuf>::new(), "no copy is left");
        assert!(!s.dir("pid.leader").exists(), "no plugin started");
    }

    const FILL_FAILURE_CHILD: &str = "SLOPVAC_TEST_FILL_FAILURE_CHILD";

    #[test]
    fn a_copy_that_fails_while_filling_is_removed_and_returns_its_failure() {
        use std::os::unix::process::ExitStatusExt;
        let s = Scratch::new("u-fill-failure");
        // A write past `RLIMIT_FSIZE` raises SIGXFSZ, which kills the process by default, and the
        // workspace forbids the `unsafe` that a signal call needs. So the shell ignores the
        // signal, and the ignored state survives `exec`; the child's write then fails with EFBIG.
        let out = std::process::Command::new("/bin/sh")
            .args(["-c", "trap '' XFSZ; exec \"$0\" \"$@\""])
            .arg(std::env::current_exe().unwrap())
            .args([
                "--exact",
                "trust::unix_only::fill_failure_child",
                "--nocapture",
            ])
            .env(FILL_FAILURE_CHILD, "1")
            .current_dir(&s.0)
            .output_fenced()
            .unwrap();
        let shown = format!(
            "{}{}",
            String::from_utf8_lossy(&out.stdout),
            String::from_utf8_lossy(&out.stderr)
        );
        if let Some(signal) = out.status.signal() {
            // SIGXFSZ is 25 on Linux and on macOS.
            const SIGXFSZ: i32 = 25;
            let name = if signal == SIGXFSZ { " (SIGXFSZ)" } else { "" };
            panic!("the child was killed by signal {signal}{name}: {shown}");
        }
        assert_eq!(out.status.code(), Some(0), "{shown}");
        assert!(
            shown.contains("test result: ok. 1 passed;"),
            "the child ran: {shown}"
        );
    }

    #[test]
    fn a_fresh_cache_directory_under_umask_0002_has_private_ancestors() {
        let s = Scratch::new("u-umask-cache");
        let out = std::process::Command::new(std::env::current_exe().unwrap())
            .args([
                "--exact",
                "trust::unix_only::umask_cache_child",
                "--nocapture",
            ])
            .env(UMASK_CACHE_CHILD, "1")
            .current_dir(&s.0)
            .output_fenced()
            .unwrap();
        let shown = format!(
            "{}{}",
            String::from_utf8_lossy(&out.stdout),
            String::from_utf8_lossy(&out.stderr)
        );
        assert!(out.status.success(), "{shown}");
        assert!(shown.contains("1 passed"), "the child ran: {shown}");
    }

    #[rstest::rstest]
    #[case::mode_0775(0o775)]
    #[case::mode_0770(0o770)]
    fn tm86_an_ancestor_that_a_group_of_the_user_can_write_refuses_the_spawn(#[case] mode: u32) {
        let s = Scratch::new(&format!("u-group-ancestor-{mode:o}"));
        let (vp, mut spec, g) = prepared(&s, Runs::ScriptFromCwd);
        let pidfile = s.dir("pid");
        spec.args.push(pidfile.display().to_string());
        let shared = s.dir("shared");
        fs::create_dir(&shared).unwrap();
        let mine = rustix::process::getgid().as_raw();
        std::os::unix::fs::chown(&shared, None, Some(mine)).unwrap();
        fs::set_permissions(&shared, fs::Permissions::from_mode(mode)).unwrap();
        let runs = shared.join("runs");
        let g = g.with_run_dir(&runs);
        trust(&g, &vp, &spec);
        let refused = Plugin::start(&spec, &cfg(), &g)
            .err()
            .map(|e| (e.error.slopvac_code(), e.error.to_string()));
        assert_eq!(
            refused,
            Some((
                "plugin-spawn-failed",
                "plugin failed to start: fake (preparing the plugin run directory: another user can replace a directory above it)".to_owned()
            ))
        );
        assert!(!s.dir("pid.leader").exists(), "no plugin started");
        assert!(!runs.exists(), "no copy was made");
    }

    /// A scratch ancestor `shared` of the run directory `shared/runs`, with `entry` as its ACL;
    /// `None` when the host cannot set the ACL.
    #[cfg(target_os = "macos")]
    fn start_below_acl_ancestor(tag: &str, entry: &str) -> Option<(Scratch, Result<(), String>)> {
        let s = Scratch::new(tag);
        let (vp, mut spec, g) = prepared(&s, Runs::ScriptFromCwd);
        spec.args.push(s.dir("pid").display().to_string());
        let shared = s.dir("shared");
        fs::create_dir(&shared).unwrap();
        fs::set_permissions(&shared, fs::Permissions::from_mode(0o755)).unwrap();
        if !chmod_acl(entry, &shared) {
            skip_without_acl_support("chmod +a failed");
            return None;
        }
        let _acl = AclGuard(shared.clone());
        let g = g.with_run_dir(shared.join("runs"));
        trust(&g, &vp, &spec);
        let started = Plugin::start(&spec, &cfg(), &g)
            .map(drop)
            .map_err(|e| format!("{}: {}", e.error.slopvac_code(), e.error));
        // `_acl` drops after `started` is computed, so the scratch directory can be deleted.
        Some((s, started))
    }

    #[cfg(target_os = "macos")]
    #[test]
    fn tm86_an_ancestor_with_an_acl_that_lets_another_user_write_refuses_the_spawn() {
        let Some((s, started)) =
            start_below_acl_ancestor("u-acl-ancestor", "everyone allow add_file,delete_child")
        else {
            return;
        };
        assert_eq!(
            started,
            Err("plugin-spawn-failed: plugin failed to start: fake (preparing the plugin run directory: another user can replace a directory above it)".to_owned())
        );
        assert!(!s.dir("pid.leader").exists(), "no plugin started");
        assert!(!s.dir("shared/runs").exists(), "no copy was made");
    }

    #[cfg(target_os = "macos")]
    #[test]
    fn an_ancestor_with_only_a_deny_delete_acl_still_spawns() {
        let Some((_s, started)) =
            start_below_acl_ancestor("u-acl-deny-ancestor", "group:everyone deny delete")
        else {
            return;
        };
        assert_eq!(started, Ok(()));
    }

    /// The child half of the test below. It does nothing unless that test runs it, with
    /// `SLOPVAC_CACHE_DIR` set to bytes that are not UTF-8.
    #[test]
    fn not_utf8_cache_child() {
        if std::env::var_os(NOT_UTF8_CACHE_CHILD).is_none() {
            return;
        }
        let s = Scratch::new("u-utf8-cache-child");
        let vp = install(&s, "1.0.0", "");
        let spec = spawn_spec(&vp);
        // No run directory is named, so the gate uses the per-user cache directory.
        let g = TrustGate::new(TrustStore::open(s.dir("state")), vec![], vec![vp.clone()])
            .with_external_programs([python()]);
        trust(&g, &vp, &spec);
        let refused = Plugin::start(&spec, &cfg(), &g)
            .err()
            .map(|e| (e.error.slopvac_code(), e.error.to_string()));
        assert_eq!(
            refused,
            Some((
                "plugin-spawn-failed",
                "plugin failed to start: fake (preparing the plugin run directory: the environment variable SLOPVAC_CACHE_DIR is not valid UTF-8)".to_owned()
            ))
        );
    }

    const NOT_UTF8_CACHE_CHILD: &str = "SLOPVAC_TEST_NOT_UTF8_CACHE_CHILD";

    #[test]
    fn a_cache_directory_that_is_not_utf8_is_reported_by_its_variable() {
        use std::os::unix::ffi::OsStrExt;
        let value = b"\xffcache-value-\xfe";
        let out = std::process::Command::new(std::env::current_exe().unwrap())
            .args([
                "--exact",
                "trust::unix_only::not_utf8_cache_child",
                "--nocapture",
            ])
            .env(NOT_UTF8_CACHE_CHILD, "1")
            .env("SLOPVAC_CACHE_DIR", std::ffi::OsStr::from_bytes(value))
            .output_fenced()
            .unwrap();
        let shown = format!(
            "{}{}",
            String::from_utf8_lossy(&out.stdout),
            String::from_utf8_lossy(&out.stderr)
        );
        assert!(out.status.success(), "{shown}");
        assert!(shown.contains("1 passed"), "the child ran: {shown}");
        let leaked = [&out.stdout, &out.stderr]
            .iter()
            .any(|o| o.windows(b"cache-value".len()).any(|w| w == b"cache-value"));
        assert!(!leaked, "the value is not shown: {shown}");
    }
}

#[test]
fn pin_key_refuses_reserved_and_first_party_namespaces_with_a_code() {
    let s = Scratch::new("reserved-pins");
    let store = TrustStore::open(s.dir("state"));
    let key = minisign::KeyPair::generate_unencrypted_keypair()
        .unwrap()
        .pk
        .to_base64();
    for ns in ["core", "slopvac"] {
        let err = store
            .pin_key(
                &PinScope::new("ghcr.io", ns),
                &PublicKey::from_base64(&key).unwrap(),
                NOW,
            )
            .unwrap_err();
        assert!(
            matches!(&err, TrustError::ReservedNamespace { namespace } if namespace == ns),
            "{err:?}"
        );
        assert_eq!(err.code(), Some("namespace-reserved"));
    }
    assert!(
        store.pinned_map().unwrap().is_empty(),
        "nothing was written"
    );
}

#[test]
fn a_store_that_pins_a_reserved_namespace_is_refused_on_load() {
    let s = Scratch::new("reserved-load");
    let dir = s.dir("state");
    let store = TrustStore::open(&dir);
    let key = minisign::KeyPair::generate_unencrypted_keypair()
        .unwrap()
        .pk
        .to_base64();
    store
        .pin_key(
            &PinScope::new("ghcr.io", "acme"),
            &PublicKey::from_base64(&key).unwrap(),
            NOW,
        )
        .unwrap();
    let file = dir.join("trust.json");
    let text = fs::read_to_string(&file).unwrap();
    fs::write(&file, text.replace("\"acme\"", "\"core\"")).unwrap();
    let err = store.pinned_map().unwrap_err();
    assert!(
        matches!(&err, TrustError::ReservedNamespace { namespace } if namespace == "core"),
        "{err:?}"
    );
}

/// Run `f` on another thread and wait for it at most five seconds.
#[cfg(unix)]
fn within_deadline<T: Send + 'static>(f: impl FnOnce() -> T + Send + 'static) -> T {
    let (tx, rx) = std::sync::mpsc::channel();
    std::thread::spawn(move || {
        let _ = tx.send(f());
    });
    rx.recv_timeout(std::time::Duration::from_secs(5))
        .expect("the call returned within the deadline")
}

#[cfg(unix)]
fn fifo(path: &std::path::Path) {
    let status = std::process::Command::new("mkfifo")
        .arg(path)
        .status_fenced()
        .unwrap();
    assert!(status.success());
}

/// A FIFO with no writer would block a read forever, so `pin` refuses it at once as a file
/// that is not regular, and keeps the cause as a kind with no path.
#[cfg(unix)]
#[test]
fn pin_refuses_a_fifo_key_file_without_waiting_for_a_writer() {
    let s = Scratch::new("pin-fifo");
    let file = s.dir("acme.pub");
    fifo(&file);
    let state = s.dir("state");
    let err = within_deadline(move || {
        TrustStore::open(state)
            .pin_key_file(
                &PinScope::new("ghcr.io", "acme"),
                &"0".repeat(64),
                &file,
                SHOWN,
                NOW,
            )
            .unwrap_err()
    });
    assert_eq!(err.code(), Some("key-invalid"), "{err:?}");
    let source = std::error::Error::source(&err).expect("a typed source");
    assert_eq!(source.to_string(), "not a regular file");
    assert!(std::error::Error::source(source).is_none(), "{source:?}");
    assert!(!format!("{source:?}").contains("acme.pub"), "{source:?}");
}

/// What sits at the store's path, for the tests of how a read treats it.
#[cfg(unix)]
#[derive(Debug, Clone, Copy)]
enum AtStorePath {
    Absent,
    DanglingLink,
    Unreadable,
    Malformed,
}

/// Put `what` at `file`, in a directory that exists.
#[cfg(unix)]
fn place_at(file: &Path, what: AtStorePath) {
    use std::os::unix::fs::PermissionsExt;
    fs::create_dir_all(file.parent().unwrap()).unwrap();
    match what {
        AtStorePath::Absent => {}
        AtStorePath::DanglingLink => {
            std::os::unix::fs::symlink(file.with_extension("gone"), file).unwrap();
        }
        AtStorePath::Unreadable => {
            fs::write(file, "{\"schema_version\":2,\"records\":[],\"pins\":[]}").unwrap();
            fs::set_permissions(file, fs::Permissions::from_mode(0o000)).unwrap();
        }
        AtStorePath::Malformed => fs::write(file, "{not json").unwrap(),
    }
}

/// Only an absent store reads as a store with nothing in it: a dangling link, a file that cannot
/// be read and a file that is not a store all fail the read.
#[cfg(unix)]
#[rstest::rstest]
#[case::absent(AtStorePath::Absent)]
#[case::dangling_link(AtStorePath::DanglingLink)]
#[case::unreadable(AtStorePath::Unreadable)]
#[case::malformed(AtStorePath::Malformed)]
fn only_an_absent_trust_store_reads_as_empty(#[case] what: AtStorePath) {
    let dir = tempfile::tempdir().unwrap();
    let store = TrustStore::open(dir.path().join("state"));
    place_at(&store.path(), what);

    let read = store.pinned_map();

    match what {
        AtStorePath::Absent => assert!(read.unwrap().is_empty()),
        AtStorePath::Malformed => {
            assert!(matches!(read, Err(TrustError::Corrupt { .. })), "{read:?}");
        }
        _ => assert!(matches!(read, Err(TrustError::Io { .. })), "{read:?}"),
    }
}
