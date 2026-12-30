//! Extraction tests: the malicious-archive corpus (TM-43 to TM-47).
#![allow(
    clippy::expect_used,
    clippy::unwrap_used,
    reason = "test code: a panic is a failed test"
)]

#[cfg(unix)]
use slopvac_fs::fork_fence::FencedCommand as _;
use std::fs;
use std::io::Write;
use std::path::Path;
use std::time::Duration;

use crate::support;
use flate2::Compression;
use flate2::write::GzEncoder;
use slopvac_plugins::extract::{
    Evicted, ExtractError, Limits, StagedTree, TreeHash, clean_staging, evict, extract_targz,
    sweep_quarantines_at, tree_hash_as, verify_tree_as,
};

const GOLDEN: &str = "sha256:649fc82b4e4db008e801244b088e12aa52921acb707eb30efdc6d60930ecdefa";

#[test]
fn a_tree_hash_parses_only_sha256_and_64_lowercase_hex() {
    assert_eq!(TreeHash::parse(GOLDEN).unwrap().as_str(), GOLDEN);
    let hex = &GOLDEN[7..];
    let bad = [
        format!("sha512:{hex}"),
        hex.to_owned(),
        format!("sha256:{}", &hex[..63]),
        format!("sha256:{hex}0"),
        format!("sha256:{}", hex.to_uppercase()),
        format!("sha256:{}g", &hex[..63]),
        format!("sha256:{} ", &hex[..63]),
        "sha256:".to_owned(),
        String::new(),
    ];
    for s in bad {
        assert!(
            matches!(TreeHash::parse(&s), Err(ExtractError::Refused(_))),
            "{s:?}"
        );
    }
}

struct Entry<'a> {
    name: &'a str,
    typ: u8,
    data: &'a [u8],
    mode: u32,
    link: &'a str,
}

fn file<'a>(name: &'a str, data: &'a [u8]) -> Entry<'a> {
    Entry {
        name,
        typ: b'0',
        data,
        mode: 0o644,
        link: "",
    }
}

fn kind<'a>(name: &'a str, typ: u8, link: &'a str) -> Entry<'a> {
    Entry {
        name,
        typ,
        data: b"",
        mode: 0o644,
        link,
    }
}

fn header(name: &[u8], typ: u8, size: usize, mode: u32, link: &[u8]) -> [u8; 512] {
    let mut h = [0u8; 512];
    let n = name.len().min(100);
    h[..n].copy_from_slice(&name[..n]);
    h[100..107].copy_from_slice(format!("{mode:07o}").as_bytes());
    h[108..115].copy_from_slice(b"0000000");
    h[116..123].copy_from_slice(b"0000000");
    h[124..135].copy_from_slice(format!("{size:011o}").as_bytes());
    h[136..147].copy_from_slice(b"00000000000");
    h[156] = typ;
    h[157..157 + link.len().min(100)].copy_from_slice(&link[..link.len().min(100)]);
    h[257..263].copy_from_slice(b"ustar\0");
    h[263..265].copy_from_slice(b"00");
    h[148..156].copy_from_slice(b"        ");
    let sum: u32 = h.iter().map(|&b| u32::from(b)).sum();
    h[148..156].copy_from_slice(format!("{sum:06o}\0 ").as_bytes());
    h
}

fn pad(out: &mut Vec<u8>, data: &[u8]) {
    out.extend_from_slice(data);
    out.resize(out.len().div_ceil(512) * 512, 0);
}

fn tar(entries: &[Entry<'_>]) -> Vec<u8> {
    let mut out = Vec::new();
    for e in entries {
        let name = e.name.as_bytes();
        if name.len() > 100 {
            let mut long = name.to_vec();
            long.push(0);
            out.extend_from_slice(&header(b"././@LongLink", b'L', long.len(), 0o644, b""));
            pad(&mut out, &long);
        }
        out.extend_from_slice(&header(
            name,
            e.typ,
            e.data.len(),
            e.mode,
            e.link.as_bytes(),
        ));
        pad(&mut out, e.data);
    }
    out.extend_from_slice(&[0u8; 1024]);
    out
}

fn gz(bytes: &[u8]) -> Vec<u8> {
    let mut enc = GzEncoder::new(Vec::new(), Compression::default());
    enc.write_all(bytes).unwrap();
    enc.finish().unwrap()
}

fn archive(entries: &[Entry<'_>]) -> Vec<u8> {
    gz(&tar(entries))
}

struct Store(std::path::PathBuf);

impl Store {
    fn new(name: &str) -> Self {
        let p = std::env::temp_dir().join(format!("slopvac-extract-{name}-{}", std::process::id()));
        let _ = evict(&p);
        Self(p)
    }
    fn path(&self) -> &Path {
        &self.0
    }
    fn trees(&self) -> Vec<String> {
        let Ok(rd) = fs::read_dir(&self.0) else {
            return vec![];
        };
        rd.flatten()
            .map(|e| e.file_name().to_string_lossy().into_owned())
            .filter(|n| n.starts_with("tree-"))
            .collect()
    }
    fn staging_entries(&self) -> usize {
        fs::read_dir(self.0.join(".staging")).map_or(0, Iterator::count)
    }
}

impl Drop for Store {
    fn drop(&mut self) {
        let _ = evict(&self.0);
    }
}

fn extract(
    store: &Store,
    bytes: &[u8],
) -> Result<slopvac_plugins::extract::Extracted, ExtractError> {
    extract_targz(bytes, store.path(), Limits::default())
}

/// An archive made with `tar -C dir -czf out.tar.gz ./` starts with an entry for the root
/// directory itself, `./`. It names the tree's root, so it is accepted, and the archive extracts
/// as the same archive without that entry. A file entry that names the root is still refused.
#[test]
fn the_root_directory_entry_of_a_dot_archive_names_the_tree_root() {
    let with_root = Store::new("dot-root");
    let without = Store::new("dot-root-none");
    let files = [
        file("./slopvac-plugin.toml", b"kind = 'data'\n"),
        file("./docs/readme.md", b"hi"),
    ];
    let mut entries = vec![kind("./", b'5', "")];
    entries.extend(files.iter().map(|e| Entry { ..*e }));
    let a = extract(&with_root, &archive(&entries)).unwrap();
    let b = extract(&without, &archive(&files)).unwrap();
    assert_eq!((a.files, a.hash), (b.files, b.hash));
    assert_refused_cleanly("dot-root-file", &archive(&[file("./", b"x")]));
}

fn assert_refused_cleanly(name: &str, bytes: &[u8]) {
    let store = Store::new(name);
    let err = extract(&store, bytes).expect_err(name);
    assert!(
        matches!(err, ExtractError::Refused(_) | ExtractError::Malformed(_)),
        "{name}: {err:?}"
    );
    assert_eq!(store.trees(), Vec::<String>::new());
    assert_eq!(store.staging_entries(), 0, "{name}: staging left behind");
}

#[test]
fn a_good_archive_is_stored_under_its_hash_and_matches_a_recomputation() {
    let store = Store::new("good");
    let a = archive(&[
        kind("bin/", b'5', ""),
        file("bin/run", b"#!/bin/sh\n"),
        file("pack.toml", b"name = 'x'\n"),
        file("./docs/readme.md", b"hi"),
    ]);
    let out = extract_targz(a.as_slice(), store.path(), Limits::default()).unwrap();
    assert_eq!(out.files, 3);
    assert_eq!(
        out.root,
        store.path().join(format!("tree-{}", out.hash.hex()))
    );
    assert_eq!(fs::read(out.root.join("docs/readme.md")).unwrap(), b"hi");
    assert_eq!(
        tree_hash_as(&out.root, slopvac_plugins::extract::ExecSource::Listed).unwrap(),
        out.hash
    );
    verify_tree_as(
        &out.root,
        &out.hash,
        slopvac_plugins::extract::ExecSource::Listed,
    )
    .unwrap();
}

/// A run killed between the creation of `.staging` and its mode change, under a umask that
/// removes the owner's search bit, leaves `.staging` at mode 0600. The next extraction restores
/// mode 0700 through the handle it opened and checked, and succeeds (slopvac-8l4.9.185).
#[test]
fn a_staging_directory_left_at_0600_is_repaired_to_0700() {
    use std::os::unix::fs::PermissionsExt as _;
    let store = Store::new("staging-0600");
    fs::create_dir(store.path()).unwrap();
    fs::set_permissions(store.path(), fs::Permissions::from_mode(0o700)).unwrap();
    let staging = store.path().join(".staging");
    fs::create_dir(&staging).unwrap();
    fs::set_permissions(&staging, fs::Permissions::from_mode(0o600)).unwrap();

    let out = extract(&store, &archive(&[file("pack.toml", b"name = 'x'\n")]));

    assert!(out.is_ok(), "{out:?}");
    let mode = fs::symlink_metadata(&staging).unwrap().permissions().mode();
    assert_eq!(mode & 0o7777, 0o700);
}

#[test]
fn the_hash_does_not_depend_on_entry_order_or_directory_entries() {
    let a = Store::new("order-a");
    let b = Store::new("order-b");
    let one = archive(&[file("a", b"1"), file("d/b", b"2")]);
    let two = archive(&[kind("d/", b'5', ""), file("d/b", b"2"), file("a", b"1")]);
    assert_eq!(
        extract(&a, &one).unwrap().hash,
        extract(&b, &two).unwrap().hash
    );
}

#[test]
fn different_content_changes_the_hash() {
    let s = Store::new("diff");
    let plain = extract(&s, &archive(&[file("run", b"x")])).unwrap();
    let edited = extract(&s, &archive(&[file("run", b"y")])).unwrap();
    assert_ne!(plain.hash, edited.hash);
}

/// The manifest at the root of a plugin archive.
const MANIFEST: &str = "slopvac-plugin.toml";

/// A native code plugin manifest whose `[plugin]` command is `command`.
fn native(command: &str) -> String {
    format!(
        "schema_version = 3\nid = \"x\"\nversion = \"1.0.0\"\nslopvac_api = 1\nkind = \"code\"\n\
         [plugin]\ncommand = \"{command}\"\nnetwork = false\nhooks = []\n\
         features = {{ required = [], optional = [] }}\n"
    )
}

#[cfg(unix)]
#[test]
fn archive_modes_are_ignored_and_the_tree_is_read_only() {
    use std::os::unix::fs::PermissionsExt;
    let store = Store::new("modes");
    let a = archive(&[
        Entry {
            name: "f",
            typ: b'0',
            data: b"x",
            mode: 0o4777,
            link: "",
        },
        file("g", b"y"),
        file("slopvac-plugin.toml", native("g").as_bytes()),
    ]);
    let out = extract_targz(a.as_slice(), store.path(), Limits::default()).unwrap();
    let mode = |p: &str| fs::metadata(out.root.join(p)).unwrap().permissions().mode() & 0o7777;
    assert_eq!(mode("f"), 0o444, "setuid and write bits must not survive");
    assert_eq!(mode("g"), 0o555);
}

/// The manifest cap (`MAX_PLUGIN_MANIFEST_BYTES`) applies where a plugin is accepted, not to raw
/// extraction: a 262145-byte manifest still marks its native command executable, and the tree
/// hash is the one that `origin/main` gives.
#[cfg(unix)]
#[test]
fn a_manifest_over_the_cap_still_selects_its_command_at_extraction() {
    use std::os::unix::fs::PermissionsExt;
    let store = Store::new("over-cap");
    let mut manifest = native("g");
    manifest.push_str("# ");
    manifest.push_str(&"x".repeat(262_145 - manifest.len()));
    assert_eq!(manifest.len(), 262_145);
    let a = archive(&[file("g", b"y"), file(MANIFEST, manifest.as_bytes())]);
    let out = extract_targz(a.as_slice(), store.path(), Limits::default()).unwrap();
    let mode = fs::metadata(out.root.join("g"))
        .unwrap()
        .permissions()
        .mode()
        & 0o7777;
    assert_eq!(mode, 0o555, "the command stays executable");
    assert_eq!(
        out.hash.as_str(),
        "sha256:ccdafe4bdd98c5d809ec4c4be61635bacb3807b1bb58b00ea38ea4279f908037"
    );
}

#[test]
fn tm43_paths_that_escape_or_hide_are_refused() {
    let long = "a".repeat(1025);
    let deep = format!("{}f", "d/".repeat(33));
    let bad: Vec<(&str, &str)> = vec![
        ("dotdot", "../x"),
        ("dotdot-mid", "a/../../x"),
        ("absolute", "/etc/passwd"),
        ("drive", "C:/x"),
        ("backslash", "a\\b"),
        ("control", "bad\u{1}name"),
        ("reserved", "dir/con"),
        ("reserved-ext", "nul.txt"),
        ("trailing-dot", "name."),
        ("overlong", &long),
        ("depth", &deep),
        ("empty-segment", "a//b"),
        ("stream", "ab:stream"),
        ("stream-nested", "d/s:x"),
        ("sidecar-name", ".slopvac-exec"),
        ("sidecar-case", ".SlopVac-Exec"),
    ];
    for (label, name) in bad {
        assert_refused_cleanly(label, &archive(&[file(name, b"x")]));
    }
}

#[test]
fn tm43_links_devices_and_fifos_are_refused() {
    for (label, typ) in [
        ("symlink", b'2'),
        ("hardlink", b'1'),
        ("char", b'3'),
        ("block", b'4'),
        ("fifo", b'6'),
    ] {
        assert_refused_cleanly(
            label,
            &archive(&[file("ok", b"x"), kind("evil", typ, "/etc/passwd")]),
        );
    }
}

#[test]
fn tm43_duplicates_and_folded_collisions_are_refused() {
    let nfc = "\u{e9}.txt";
    let nfd = "e\u{301}.txt";
    let cases: Vec<(&str, Vec<Entry<'_>>)> = vec![
        ("duplicate", vec![file("a", b"1"), file("a", b"2")]),
        (
            "case",
            vec![file("Readme.md", b"1"), file("README.MD", b"2")],
        ),
        ("nfc", vec![file(nfc, b"1"), file(nfd, b"2")]),
        ("file-then-dir", vec![file("a", b"1"), file("a/b", b"2")]),
        ("dir-then-file", vec![file("a/b", b"2"), file("a", b"1")]),
        ("dir-case", vec![file("Dir/x", b"1"), file("dir/y", b"2")]),
    ];
    for (label, entries) in cases {
        assert_refused_cleanly(label, &archive(&entries));
    }
}

#[test]
fn tm44_limits_stop_bombs() {
    let zeros = vec![0u8; 20 << 20];
    let ratio = archive(&[file("zeros", &zeros)]);
    assert!(
        ratio.len() < 100 << 10,
        "fixture should compress far past 100 to 1"
    );
    assert_refused_cleanly("ratio", &ratio);

    let store = Store::new("limits");
    let many: Vec<Entry<'_>> = ["a", "b", "c", "d"].iter().map(|n| file(n, b"x")).collect();
    let a = archive(&many);
    let tight = Limits {
        entries: 3,
        ..Limits::default()
    };
    assert!(matches!(
        extract_targz(a.as_slice(), store.path(), tight),
        Err(ExtractError::Refused(_))
    ));

    let noise: Vec<u8> = (0..4096u32)
        .flat_map(|i| i.wrapping_mul(2_654_435_761).to_le_bytes())
        .collect();
    let a = archive(&[file("big", &noise)]);
    let small = Limits {
        expanded_bytes: 1000,
        ..Limits::default()
    };
    assert!(extract_targz(a.as_slice(), store.path(), small).is_err());
    let tiny = Limits {
        compressed_bytes: 100,
        ..Limits::default()
    };
    assert!(extract_targz(a.as_slice(), store.path(), tiny).is_err());
    assert_eq!(store.trees(), Vec::<String>::new());
    assert_eq!(store.staging_entries(), 0);
}

#[test]
fn nightly_a_raised_expanded_limit_stops_at_the_verification_ceiling_with_a_size_error() {
    // One file of 257 MiB: past the 256 MiB a stored tree may hold. Each MiB is a gzip member
    // of its own, so the archive stays small and is built once.
    const MIB: usize = 1 << 20;
    let store = Store::new("ceiling");
    let mut a = gz(&header(b"big", b'0', 257 * MIB, 0o644, b""));
    let chunk = gz(&vec![0u8; MIB]);
    for _ in 0..257 {
        a.extend_from_slice(&chunk);
    }
    a.extend(gz(&[0u8; 1024]));
    let raised = Limits {
        expanded_bytes: 1 << 30,
        max_ratio: u64::MAX,
        ..Limits::default()
    };

    let err = extract_targz(a.as_slice(), store.path(), raised).unwrap_err();

    assert!(!matches!(err, ExtractError::Tampered { .. }), "{err:?}");
    assert!(
        err.to_string()
            .contains(&format!("expanded size exceeds {} bytes", 256 * MIB)),
        "{err}"
    );
    assert_eq!(store.trees(), Vec::<String>::new());
    assert_eq!(store.staging_entries(), 0);
}

#[test]
fn tm45_a_truncated_archive_leaves_no_entry_and_old_staging_is_cleaned() {
    let store = Store::new("interrupt");
    let a = archive(&[file("a", &vec![7u8; 100_000]), file("b", b"2")]);
    let half = &a[..a.len() / 2];
    assert!(matches!(
        extract(&store, half),
        Err(ExtractError::Malformed(_) | ExtractError::Io { .. })
    ));
    assert_eq!(store.trees(), Vec::<String>::new());
    assert_eq!(store.staging_entries(), 0);

    let leftover = store.path().join(".staging/x-killed");
    fs::create_dir_all(leftover.join("tree")).unwrap();
    assert_eq!(
        clean_staging(store.path(), Duration::from_secs(3600))
            .unwrap()
            .removed,
        0,
        "fresh staging may belong to a live run"
    );
    assert_eq!(
        clean_staging(store.path(), Duration::ZERO).unwrap().removed,
        1
    );
    assert_eq!(store.staging_entries(), 0);
}

#[test]
fn extracting_the_same_archive_twice_reuses_the_stored_tree() {
    let store = Store::new("twice");
    let a = archive(&[file("a", b"1")]);
    let first = extract(&store, &a).unwrap();
    let second = extract(&store, &a).unwrap();
    assert_eq!(first.root, second.root);
    assert_eq!(store.trees().len(), 1);
}

#[cfg(unix)]
#[test]
fn tm46_any_change_to_a_stored_tree_fails_verification() {
    use std::os::unix::fs::PermissionsExt;
    let make = |label: &str| {
        let store = Store::new(label);
        let out = extract(&store, &archive(&[file("a", b"1"), file("d/b", b"2")])).unwrap();
        (store, out)
    };
    let unlock = |p: &Path| fs::set_permissions(p, fs::Permissions::from_mode(0o755)).unwrap();

    let (_s, out) = make("tamper-edit");
    unlock(&out.root.join("a"));
    fs::write(out.root.join("a"), b"changed").unwrap();
    assert!(matches!(
        verify_tree_as(
            &out.root,
            &out.hash,
            slopvac_plugins::extract::ExecSource::Listed
        ),
        Err(ExtractError::Tampered { .. })
    ));

    let (_s, out) = make("tamper-add");
    unlock(&out.root);
    fs::write(out.root.join("extra"), b"x").unwrap();
    assert!(matches!(
        verify_tree_as(
            &out.root,
            &out.hash,
            slopvac_plugins::extract::ExecSource::Listed
        ),
        Err(ExtractError::Tampered { .. })
    ));

    let (_s, out) = make("tamper-delete");
    unlock(&out.root);
    fs::remove_file(out.root.join("a")).unwrap();
    assert!(matches!(
        verify_tree_as(
            &out.root,
            &out.hash,
            slopvac_plugins::extract::ExecSource::Listed
        ),
        Err(ExtractError::Tampered { .. })
    ));

    let (_s, out) = make("tamper-symlink");
    unlock(&out.root);
    unlock(&out.root.join("d"));
    fs::remove_dir_all(out.root.join("d")).unwrap();
    std::os::unix::fs::symlink("/etc", out.root.join("d")).unwrap();
    assert!(matches!(
        verify_tree_as(
            &out.root,
            &out.hash,
            slopvac_plugins::extract::ExecSource::Listed
        ),
        Err(ExtractError::Tampered { .. })
    ));

    let (_s, out) = make("tamper-none");
    verify_tree_as(
        &out.root,
        &out.hash,
        slopvac_plugins::extract::ExecSource::Listed,
    )
    .unwrap();
    evict(&out.root).unwrap();
    assert!(!out.root.exists(), "a read-only tree can still be evicted");
}

#[cfg(unix)]
#[test]
fn tm47_the_store_and_staging_directories_are_private() {
    use std::os::unix::fs::PermissionsExt;
    let store = Store::new("perms");
    extract(&store, &archive(&[file("a", b"1")])).unwrap();
    for dir in [store.path().to_owned(), store.path().join(".staging")] {
        assert_eq!(
            fs::metadata(&dir).unwrap().permissions().mode() & 0o777,
            0o700,
            "{}",
            dir.display()
        );
    }
}
fn put(store: &Store, entries: &[Entry<'_>]) -> slopvac_plugins::extract::Extracted {
    extract_targz(archive(entries).as_slice(), store.path(), Limits::default()).unwrap()
}

#[test]
fn the_tree_hash_is_a_fixed_value_on_every_platform() {
    // Worked out apart from the code: sha256 over the sorted records
    // `F\0 path \0 exec len(be u64) sha256(content)`. The executable set is the
    // sidecar file `.slopvac-exec` ("bin/run\n"), which is itself a record.
    // The tree is staged file by file, as a git source is, so that it holds the executable
    // file and its list and nothing else.
    let store = Store::new("golden");
    let mut tree = StagedTree::new(store.path(), Limits::default()).unwrap();
    tree.write_file("bin/run", &mut &b"#!/bin/sh\n"[..], true)
        .unwrap();
    tree.write_file("pack.toml", &mut &b"n\n"[..], false)
        .unwrap();
    tree.write_file(".slopvac-exec", &mut &b"bin/run\n"[..], false)
        .unwrap();
    assert_eq!(tree.hash().unwrap().as_str(), GOLDEN);
}

/// The child half of the test below. It does nothing unless that test runs it. It sets a umask
/// that masks the owner execute bit for its own process only.
#[cfg(unix)]
#[test]
fn restrictive_umask_child() {
    use std::os::unix::fs::PermissionsExt;
    if std::env::var_os("SLOPVAC_TEST_RESTRICTIVE_UMASK_CHILD").is_none() {
        return;
    }
    let store = Store::new("umask");
    let mut tree = StagedTree::new(store.path(), Limits::default()).unwrap();
    // Made before the umask, so that the directory stays usable.
    let plain = support::scratch();
    rustix::process::umask(rustix::fs::Mode::from_raw_mode(0o177));
    tree.write_file("run.sh", &mut &b"#!/bin/sh\n"[..], true)
        .unwrap();
    let staged = tree.hash().unwrap();

    let run = plain.path().join("run.sh");
    fs::write(&run, b"#!/bin/sh\n").unwrap();
    fs::set_permissions(&run, fs::Permissions::from_mode(0o755)).unwrap();
    let (expected, _) = slopvac_plugins::extract::tree_hash_capturing_as(
        plain.path(),
        "slopvac-plugin.toml",
        slopvac_plugins::extract::ExecSource::Modes,
    )
    .unwrap();
    assert_eq!(staged, expected);
}

/// JV-0007: a git file recorded as executable keeps its owner execute bit when the umask
/// masks it, so the digest the lock pins still matches.
#[cfg(unix)]
#[test]
fn a_git_file_staged_under_a_restrictive_umask_keeps_its_execute_bit() {
    let out = std::process::Command::new(std::env::current_exe().unwrap())
        .args(["--exact", "extract::restrictive_umask_child", "--nocapture"])
        .env("SLOPVAC_TEST_RESTRICTIVE_UMASK_CHILD", "1")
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

#[cfg(unix)]
#[test]
fn tm46_flipping_the_executable_bit_on_disk_fails_verification() {
    use std::os::unix::fs::PermissionsExt;
    let store = Store::new("chmod");
    let out = put(&store, &[file("a", b"1")]);
    fs::set_permissions(&out.root, fs::Permissions::from_mode(0o755)).unwrap();
    fs::set_permissions(out.root.join("a"), fs::Permissions::from_mode(0o555)).unwrap();
    assert!(matches!(
        verify_tree_as(
            &out.root,
            &out.hash,
            slopvac_plugins::extract::ExecSource::Listed
        ),
        Err(ExtractError::Tampered { .. })
    ));
}

#[cfg(unix)]
#[test]
fn tm46_names_that_alias_in_the_hash_are_refused_during_verification() {
    use std::os::unix::ffi::OsStrExt;
    use std::os::unix::fs::PermissionsExt;
    let store = Store::new("alias");
    let out = put(&store, &[file("d/b", b"2")]);
    let honest = out.hash.clone();
    fs::set_permissions(&out.root, fs::Permissions::from_mode(0o755)).unwrap();
    fs::set_permissions(out.root.join("d"), fs::Permissions::from_mode(0o755)).unwrap();
    // `d\b` as one file name would hash like `d/b` if backslashes were rewritten.
    fs::remove_dir_all(out.root.join("d")).unwrap();
    fs::write(out.root.join("d\\b"), b"2").unwrap();
    assert!(matches!(
        tree_hash_as(&out.root, slopvac_plugins::extract::ExecSource::Listed),
        Err(ExtractError::Refused(_))
    ));
    assert!(matches!(
        verify_tree_as(
            &out.root,
            &honest,
            slopvac_plugins::extract::ExecSource::Listed
        ),
        Err(ExtractError::Tampered { .. })
    ));
    fs::remove_file(out.root.join("d\\b")).unwrap();
    let bad = std::ffi::OsStr::from_bytes(b"x\xff");
    // Some file systems (APFS) refuse non-UTF-8 names outright.
    if fs::write(out.root.join(bad), b"2").is_ok() {
        assert!(matches!(
            tree_hash_as(&out.root, slopvac_plugins::extract::ExecSource::Listed),
            Err(ExtractError::Refused(_))
        ));
        fs::remove_file(out.root.join(bad)).unwrap();
    }
    fs::write(out.root.join("s:t"), b"2").unwrap();
    assert!(matches!(
        tree_hash_as(&out.root, slopvac_plugins::extract::ExecSource::Listed),
        Err(ExtractError::Refused(_))
    ));
}

#[cfg(unix)]
#[test]
fn tm46_a_root_that_is_a_symlink_is_refused() {
    let store = Store::new("rootlink");
    let out = put(&store, &[file("a", b"1")]);
    let link = store.path().join("link");
    std::os::unix::fs::symlink(&out.root, &link).unwrap();
    assert!(matches!(
        tree_hash_as(&link, slopvac_plugins::extract::ExecSource::Listed),
        Err(ExtractError::Refused(_))
    ));
    assert!(matches!(
        verify_tree_as(
            &link,
            &out.hash,
            slopvac_plugins::extract::ExecSource::Listed
        ),
        Err(ExtractError::Tampered { .. })
    ));
    // A trailing separator must not make the lstat follow the link.
    for spelling in [
        format!("{}/", link.display()),
        format!("{}/.", link.display()),
    ] {
        assert!(
            matches!(
                tree_hash_as(
                    Path::new(&spelling),
                    slopvac_plugins::extract::ExecSource::Listed
                ),
                Err(ExtractError::Refused(_))
            ),
            "{spelling}"
        );
    }
}

#[cfg(unix)]
#[test]
fn tm46_verification_bounds_depth_and_size() {
    let store = Store::new("bounds");
    let deep = store.path().join("deep");
    let mut p = deep.clone();
    for _ in 0..40 {
        p.push("d");
    }
    fs::create_dir_all(&p).unwrap();
    fs::write(p.join("f"), b"x").unwrap();
    assert!(matches!(
        tree_hash_as(&deep, slopvac_plugins::extract::ExecSource::Listed),
        Err(ExtractError::Refused(_))
    ));

    let big = store.path().join("big");
    fs::create_dir_all(&big).unwrap();
    fs::File::create(big.join("f"))
        .unwrap()
        .set_len(300 << 20)
        .unwrap();
    assert!(matches!(
        tree_hash_as(&big, slopvac_plugins::extract::ExecSource::Listed),
        Err(ExtractError::Refused(_))
    ));
}

#[test]
fn tm44_a_second_gzip_member_counts_against_the_limits() {
    let store = Store::new("members");
    let mut a = archive(&[file("a", b"1")]);
    a.extend(gz(&vec![0u8; 20 << 20]));
    let err = extract(&store, &a).expect_err("appended member");
    assert!(
        matches!(err, ExtractError::Refused(_) | ExtractError::Malformed(_)),
        "{err:?}"
    );
    assert_eq!(store.trees(), Vec::<String>::new());
}

#[test]
fn tm44_a_large_tail_after_the_tar_end_marker_is_drained_and_limited() {
    let store = Store::new("tail");
    let mut t = tar(&[file("a", b"1")]);
    t.extend(vec![0u8; 20 << 20]);
    assert!(extract(&store, &gz(&t)).is_err());
    assert_eq!(store.trees(), Vec::<String>::new());
    assert_eq!(store.staging_entries(), 0);
}

/// A consistent GNU sparse header: `stored` data bytes in the body (the header
/// size), up to four one-byte descriptors `(offset, length)`, the real size, and
/// the extension flag as given.
fn sparse_header(
    stored: usize,
    real_size: usize,
    extents: &[(usize, usize)],
    extended: bool,
) -> [u8; 512] {
    let mut h = header(b"s", b'S', stored, 0o644, b"");
    h[257..265].copy_from_slice(b"ustar  \0");
    for (i, (off, len)) in extents.iter().enumerate() {
        let at = 386 + 24 * i;
        h[at..at + 12].copy_from_slice(format!("{off:011o}\0").as_bytes());
        h[at + 12..at + 24].copy_from_slice(format!("{len:011o}\0").as_bytes());
    }
    h[482] = u8::from(extended);
    h[483..495].copy_from_slice(format!("{real_size:011o}\0").as_bytes());
    let sum: u32 = h
        .iter()
        .enumerate()
        .map(|(i, &b)| {
            if (148..156).contains(&i) {
                32
            } else {
                u32::from(b)
            }
        })
        .sum();
    h[148..156].copy_from_slice(format!("{sum:06o}\0 ").as_bytes());
    h
}

#[test]
fn tm44_a_header_only_sparse_entry_is_refused_before_its_extension_blocks() {
    // The header promises extension blocks and two stored bytes, but the stream
    // ends. Refused, not Malformed: nothing after the header is consumed.
    let store = Store::new("sparse-header");
    let err = extract(&store, &gz(&sparse_header(2, 4, &[(0, 1)], true))).expect_err("sparse");
    assert!(matches!(err, ExtractError::Refused(_)), "{err:?}");
}

#[test]
fn tm44_a_well_formed_sparse_archive_is_refused() {
    // Four extents in the header and 100 full extension blocks of 21, so 2104
    // extents of 512 bytes each at offsets 0, 1024, 2048, ... The stored data is
    // 2104 * 512 bytes, already block-aligned, and the extents are back to back
    // in it. The last extent ends at 1024 * 2103 + 512, which is the real size.
    // Every size agrees and nothing overlaps, so only the entry type is at fault.
    const EXTENT: usize = 512;
    let extents = 4 + 100 * 21;
    let offset = |index: usize| 2 * EXTENT * index;
    let head: Vec<(usize, usize)> = (0..4).map(|i| (offset(i), EXTENT)).collect();
    let real_size = offset(extents - 1) + EXTENT;
    let mut t = sparse_header(extents * EXTENT, real_size, &head, true).to_vec();
    for block in 0..100usize {
        let mut ext = [0u8; 512];
        for slot in 0..21usize {
            let index = 4 + block * 21 + slot;
            let at = slot * 24;
            ext[at..at + 12].copy_from_slice(format!("{:011o}\0", offset(index)).as_bytes());
            ext[at + 12..at + 24].copy_from_slice(format!("{EXTENT:011o}\0").as_bytes());
        }
        ext[504] = u8::from(block + 1 < 100);
        t.extend_from_slice(&ext);
    }
    pad(&mut t, &vec![b'x'; extents * EXTENT]);
    t.extend_from_slice(&[0u8; 1024]);

    // The fixture is valid: the ordinary reader, which accepts sparse files,
    // reads it back to the real size.
    let mut reader = tar::Archive::new(t.as_slice());
    let mut entry = reader
        .entries()
        .unwrap()
        .next()
        .expect("one entry")
        .expect("a readable sparse entry");
    assert_eq!(entry.size(), real_size as u64);
    let mut content = Vec::new();
    std::io::Read::read_to_end(&mut entry, &mut content).unwrap();
    assert_eq!(content.len(), real_size);
    assert_eq!(content[..EXTENT], [b'x'; EXTENT]);
    assert!(content[EXTENT..2 * EXTENT].iter().all(|&b| b == 0));

    let store = Store::new("sparse-valid");
    let err = extract(&store, &gz(&t)).expect_err("sparse");
    assert!(matches!(err, ExtractError::Refused(_)), "{err:?}");
}

#[test]
fn tm44_oversized_pax_metadata_is_refused() {
    let store = Store::new("pax");
    let mut rec = b"1000000 comment=".to_vec();
    rec.resize(999_999, b'x');
    rec.push(b'\n');
    let mut t = Vec::new();
    t.extend_from_slice(&header(b"PaxHeader", b'x', rec.len(), 0o644, b""));
    pad(&mut t, &rec);
    t.extend_from_slice(&header(b"a", b'0', 1, 0o644, b""));
    pad(&mut t, b"1");
    t.extend_from_slice(&[0u8; 1024]);
    assert!(matches!(
        extract(&store, &gz(&t)),
        Err(ExtractError::Refused(_))
    ));
}

#[test]
fn a_pax_path_record_names_the_next_entry() {
    let store = Store::new("paxpath");
    let rec = b"11 path=ok\n";
    let mut t = Vec::new();
    t.extend_from_slice(&header(b"PaxHeader", b'x', rec.len(), 0o644, b""));
    pad(&mut t, rec);
    t.extend_from_slice(&header(b"ignored", b'0', 1, 0o644, b""));
    pad(&mut t, b"1");
    t.extend_from_slice(&[0u8; 1024]);
    let out = extract(&store, &gz(&t)).unwrap();
    assert_eq!(fs::read(out.root.join("ok")).unwrap(), b"1");
}

#[test]
fn reusing_a_stored_tree_leaves_no_staging_directory() {
    let store = Store::new("reuse");
    let a = archive(&[file("d/e/f", b"1"), file("g", b"2")]);
    extract(&store, &a).unwrap();
    extract(&store, &a).unwrap();
    assert_eq!(store.staging_entries(), 0);
}

#[cfg(unix)]
#[test]
fn a_corrupted_cached_tree_is_replaced_on_reinstall() {
    use std::os::unix::fs::PermissionsExt;
    let store = Store::new("heal");
    let a = archive(&[file("a", b"good")]);
    let first = extract(&store, &a).unwrap();
    fs::set_permissions(&first.root, fs::Permissions::from_mode(0o755)).unwrap();
    fs::set_permissions(first.root.join("a"), fs::Permissions::from_mode(0o644)).unwrap();
    fs::write(first.root.join("a"), b"evil").unwrap();
    let second = extract(&store, &a).unwrap();
    assert_eq!(fs::read(second.root.join("a")).unwrap(), b"good");
    verify_tree_as(
        &second.root,
        &second.hash,
        slopvac_plugins::extract::ExecSource::Listed,
    )
    .unwrap();
    assert_eq!(store.staging_entries(), 0);
}

fn nodes(limit: usize) -> Limits {
    Limits {
        nodes: limit,
        ..Limits::default()
    }
}

fn extract_with(
    store: &Store,
    files: &[&str],
    limits: Limits,
) -> Result<slopvac_plugins::extract::Extracted, ExtractError> {
    let entries: Vec<Entry<'_>> = files.iter().map(|n| file(n, b"x")).collect();
    extract_targz(archive(&entries).as_slice(), store.path(), limits)
}

#[test]
fn a_tree_at_the_node_limit_extracts_and_verifies() {
    // Worked out by hand: a/b/c/f (4 nodes) + d/g (2) + h (1) = 7 nodes.
    let store = Store::new("nodes-ok");
    let out = extract_with(&store, &["a/b/c/f", "d/g", "h"], nodes(7)).unwrap();
    verify_tree_as(
        &out.root,
        &out.hash,
        slopvac_plugins::extract::ExecSource::Listed,
    )
    .unwrap();
}

#[test]
fn implicit_parent_directories_count_toward_the_node_limit() {
    // Three archive entries, but seven nodes on disk: refused at 6.
    let store = Store::new("nodes-over");
    let err = extract_with(&store, &["a/b/c/f", "d/g", "h"], nodes(6))
        .expect_err("7 nodes against a limit of 6");
    assert!(matches!(err, ExtractError::Refused(_)), "{err:?}");
    assert_eq!(store.trees(), Vec::<String>::new());
    assert_eq!(store.staging_entries(), 0);
}

#[test]
fn shared_parents_are_counted_once() {
    // a, a/b, a/b/f, a/b/g: four nodes.
    let store = Store::new("nodes-shared");
    let out = extract_with(&store, &["a/b/f", "a/b/g"], nodes(4)).unwrap();
    verify_tree_as(
        &out.root,
        &out.hash,
        slopvac_plugins::extract::ExecSource::Listed,
    )
    .unwrap();
}

#[test]
fn the_sidecar_counts_as_a_node() {
    // x, the manifest, e plus the executable list: four nodes.
    let text = native("e");
    let entries = [
        file("x", b"x"),
        file("slopvac-plugin.toml", text.as_bytes()),
        file("e", b"x"),
    ];
    let store = Store::new("nodes-sidecar");
    let out = extract_targz(archive(&entries).as_slice(), store.path(), nodes(4)).unwrap();
    verify_tree_as(
        &out.root,
        &out.hash,
        slopvac_plugins::extract::ExecSource::Listed,
    )
    .unwrap();
    let store = Store::new("nodes-sidecar-over");
    let err =
        extract_targz(archive(&entries).as_slice(), store.path(), nodes(3)).expect_err("4 > 3");
    assert!(matches!(err, ExtractError::Refused(_)), "{err:?}");
}
#[cfg(unix)]
mod hostile_cache {
    use super::*;
    use std::os::unix::fs::PermissionsExt;

    fn with_sidecar(name: &str, content: &[u8]) -> (Store, std::path::PathBuf) {
        let store = Store::new(name);
        let out = put(
            &store,
            &[
                file("run", b"#!"),
                file("b", b"1"),
                file(MANIFEST, native("run").as_bytes()),
            ],
        );
        let side = out.root.join(".slopvac-exec");
        fs::set_permissions(&side, fs::Permissions::from_mode(0o644)).unwrap();
        fs::write(&side, content).unwrap();
        (store, out.root)
    }

    #[test]
    fn tm46_a_non_canonical_or_hostile_sidecar_is_refused_while_parsing() {
        let many = "run\n".repeat(2 << 20); // 8 MiB of repeated names
        let long = format!("{}\n", "a".repeat(5000));
        let cases: [(&str, &[u8]); 6] = [
            ("dup", b"run\nrun\n"),
            ("unsorted", b"run\nb\n"),
            ("blank", b"\nrun\n"),
            ("nonewline", b"run"),
            ("flood", many.as_bytes()),
            ("longline", long.as_bytes()),
        ];
        for (name, content) in cases {
            let (_store, root) = with_sidecar(&format!("hostile-{name}"), content);
            assert!(
                matches!(
                    tree_hash_as(&root, slopvac_plugins::extract::ExecSource::Listed),
                    Err(ExtractError::Refused(_))
                ),
                "{name}"
            );
        }
    }

    #[test]
    fn tm46_a_sidecar_that_names_a_missing_file_or_itself_is_refused() {
        for (name, content) in [("missing", "ghost\n"), ("self", ".slopvac-exec\n")] {
            let (_store, root) = with_sidecar(&format!("names-{name}"), content.as_bytes());
            assert!(
                matches!(
                    tree_hash_as(&root, slopvac_plugins::extract::ExecSource::Listed),
                    Err(ExtractError::Refused(_))
                ),
                "{name}"
            );
        }
    }

    #[test]
    fn tm46_a_declared_executable_that_lost_its_bit_fails_verification() {
        let store = Store::new("lostbit");
        let out = put(
            &store,
            &[
                file("run", b"#!"),
                file("b", b"1"),
                file(MANIFEST, native("run").as_bytes()),
            ],
        );
        fs::set_permissions(out.root.join("run"), fs::Permissions::from_mode(0o444)).unwrap();
        assert!(matches!(
            verify_tree_as(
                &out.root,
                &out.hash,
                slopvac_plugins::extract::ExecSource::Listed
            ),
            Err(ExtractError::Tampered { .. })
        ));
    }
}
#[test]
fn tm43_unicode_case_folding_collisions_are_refused() {
    let cases: Vec<(&str, Vec<Entry<'_>>)> = vec![
        // Final and medial sigma fold to the same letter.
        (
            "sigma-dir",
            vec![file("\u{3c3}/a", b"1"), file("\u{3c2}/b", b"2")],
        ),
        (
            "sigma-capital",
            vec![file("\u{3a3}", b"1"), file("\u{3c2}", b"2")],
        ),
        // Sharp s folds to "ss".
        (
            "sharp-s",
            vec![file("stra\u{df}e", b"1"), file("STRASSE", b"2")],
        ),
        // Capital sharp s and small sharp s both fold to "ss" under full folding.
        (
            "capital-sharp-s",
            vec![file("\u{1e9e}/a", b"1"), file("\u{df}/b", b"2")],
        ),
        // Kelvin sign folds to k.
        ("kelvin", vec![file("\u{212a}", b"1"), file("k", b"2")]),
        // NTFS uppercases dotless i to I, which default folding keeps apart.
        (
            "dotless-i",
            vec![file("I/a", b"1"), file("\u{131}/b", b"2")],
        ),
    ];
    for (label, entries) in cases {
        assert_refused_cleanly(label, &archive(&entries));
    }
}

#[test]
fn a_gnu_long_name_names_the_next_entry() {
    let store = Store::new("longname");
    let name = format!("d/{}", "n".repeat(150));
    let out = extract(&store, &archive(&[file(&name, b"long")])).unwrap();
    assert_eq!(fs::read(out.root.join(&name)).unwrap(), b"long");
}

fn pax_record(key: &str, value: &str) -> Vec<u8> {
    let body = format!(" {key}={value}\n");
    let mut total = body.len() + 1;
    while total.to_string().len() + body.len() != total {
        total = total.to_string().len() + body.len();
    }
    format!("{total}{body}").into_bytes()
}

#[test]
fn tm44_pax_size_and_sparse_overrides_are_refused() {
    // The record is well formed and the entry after it is an ordinary file, so
    // only the override itself can cause the refusal.
    let cases = [
        ("size", pax_record("size", "100")),
        ("sparse-major", pax_record("GNU.sparse.major", "1")),
        ("sparse-realsize", pax_record("GNU.sparse.realsize", "9")),
    ];
    for (label, rec) in cases {
        let store = Store::new(&format!("pax-{label}"));
        let mut t = Vec::new();
        t.extend_from_slice(&header(b"PaxHeader", b'x', rec.len(), 0o644, b""));
        pad(&mut t, &rec);
        t.extend_from_slice(&header(b"a", b'0', 1, 0o644, b""));
        pad(&mut t, b"1");
        t.extend_from_slice(&[0u8; 1024]);
        let err = extract(&store, &gz(&t)).expect_err(label);
        assert!(matches!(err, ExtractError::Refused(_)), "{label}: {err:?}");
    }
}

#[test]
fn nightly_a_node_limit_above_the_verification_ceiling_is_clamped_to_it() {
    // 20 001 one-byte files against a requested limit of usize::MAX. The
    // verification ceiling is 20 000, so extraction must stop first.
    let names: Vec<String> = (0..20_001).map(|i| format!("f{i}")).collect();
    let refs: Vec<&str> = names.iter().map(String::as_str).collect();
    let limits = Limits {
        nodes: usize::MAX,
        entries: 30_000,
        max_ratio: u64::MAX,
        ..Limits::default()
    };
    let store = Store::new("clamp");
    let err = extract_with(&store, &refs, limits).expect_err("20 001 nodes");
    assert!(matches!(err, ExtractError::Refused(_)), "{err:?}");
    assert_eq!(store.trees(), Vec::<String>::new());
}

/// `depth` nested directories below `base/name`, each named `d`.
fn nested(base: &Path, name: &str, depth: usize) -> std::path::PathBuf {
    let top = base.join(name);
    let mut p = top.clone();
    for _ in 0..depth {
        p.push("d");
    }
    fs::create_dir_all(&p).unwrap();
    top
}

fn quarantined_in(dir: &Path) -> Vec<String> {
    let mut v: Vec<String> = fs::read_dir(dir)
        .unwrap()
        .flatten()
        .map(|e| e.file_name().to_string_lossy().into_owned())
        .filter(|n| n.starts_with(".quarantine-"))
        .collect();
    v.sort();
    v
}

#[test]
fn a_staging_tree_at_the_depth_bound_is_removed_and_one_past_it_is_quarantined() {
    let store = Store::new("depth");
    let staging = store.path().join(".staging");
    // The root is depth 0; 32 nested levels reach the bound, 33 pass it.
    nested(&staging, "x-at-bound", 32);
    nested(&staging, "x-past-bound", 33);

    let report = clean_staging(store.path(), Duration::ZERO).unwrap();

    assert_eq!(report.removed, 1, "{report:?}");
    assert!(!staging.join("x-at-bound").exists());
    assert!(!staging.join("x-past-bound").exists());
    let aside = quarantined_in(&staging);
    assert_eq!(aside.len(), 1, "{aside:?}");
    assert_eq!(report.quarantined, vec![staging.join(&aside[0])]);
    // Renamed whole: the deepest directory is still there.
    let mut deepest = staging.join(&aside[0]);
    for _ in 0..33 {
        deepest.push("d");
    }
    assert!(deepest.is_dir());
}

#[test]
fn repeated_staging_cleanup_keeps_existing_quarantines() {
    let store = Store::new("keep-quarantine");
    let staging = store.path().join(".staging");
    nested(&staging, "x-deep", 33);
    clean_staging(store.path(), Duration::ZERO).unwrap();
    let first = quarantined_in(&staging);
    assert_eq!(first.len(), 1);

    let again = clean_staging(store.path(), Duration::ZERO).unwrap();

    assert_eq!(again.removed, 0);
    assert!(again.quarantined.is_empty(), "{again:?}");
    assert_eq!(
        quarantined_in(&staging),
        first,
        "the quarantine was touched"
    );
}

#[test]
fn evict_reports_whether_it_removed_or_quarantined() {
    let store = Store::new("evict-outcome");
    fs::create_dir_all(store.path()).unwrap();
    let small = nested(store.path(), "small", 2);
    let deep = nested(store.path(), "deep", 33);

    assert_eq!(evict(&small).unwrap(), Evicted::Removed);
    assert!(!small.exists());

    let Evicted::Quarantined(aside) = evict(&deep).unwrap() else {
        panic!("a tree past the depth bound must be quarantined");
    };
    assert!(!deep.exists());
    assert!(aside.is_dir());
    assert_eq!(aside.parent(), Some(store.path()));
}

#[cfg(unix)]
mod hostile_store {
    use super::*;
    use std::os::unix::fs::{PermissionsExt, symlink};

    /// An outside directory with an old child tree whose modes and content the
    /// store code must never touch.
    fn outside_with_child(label: &str) -> (Store, std::path::PathBuf) {
        let outside = Store::new(label);
        let child = outside.path().join("victim");
        fs::create_dir_all(child.join("sub")).unwrap();
        fs::write(child.join("sub/f"), b"keep").unwrap();
        fs::set_permissions(&child, fs::Permissions::from_mode(0o755)).unwrap();
        fs::set_permissions(child.join("sub"), fs::Permissions::from_mode(0o755)).unwrap();
        fs::set_permissions(outside.path(), fs::Permissions::from_mode(0o755)).unwrap();
        (outside, child)
    }

    #[test]
    fn tm47_cleaning_a_staging_directory_that_is_a_symlink_touches_nothing_outside() {
        let (outside, child) = outside_with_child("clean-outside");
        let store = Store::new("clean-linked");
        fs::create_dir_all(store.path()).unwrap();
        symlink(outside.path(), store.path().join(".staging")).unwrap();

        let err = clean_staging(store.path(), Duration::ZERO).expect_err("linked staging");

        assert!(matches!(err, ExtractError::Refused(_)), "{err:?}");
        assert_eq!(fs::read(child.join("sub/f")).unwrap(), b"keep");
        let mode = |p: &Path| fs::metadata(p).unwrap().permissions().mode() & 0o777;
        assert_eq!(mode(&child), 0o755);
        assert_eq!(mode(outside.path()), 0o755);
        assert_eq!(
            fs::read_dir(outside.path()).unwrap().count(),
            1,
            "nothing was quarantined or removed outside the store"
        );
    }

    #[test]
    fn tm47_evicting_a_symlink_removes_the_link_not_its_target() {
        // The plain path and the spellings that make lstat follow the link.
        for (label, spell) in [
            (
                "plain",
                (|p: &Path| p.to_owned()) as fn(&Path) -> std::path::PathBuf,
            ),
            ("slash", |p| format!("{}/", p.display()).into()),
            ("dot", |p| p.join(".")),
        ] {
            let (outside, child) = outside_with_child(&format!("evict-outside-{label}"));
            let store = Store::new(&format!("evict-linked-{label}"));
            fs::create_dir_all(store.path()).unwrap();
            let link = store.path().join("tree-link");
            symlink(outside.path(), &link).unwrap();

            assert_eq!(evict(&spell(&link)).unwrap(), Evicted::Removed, "{label}");

            assert!(fs::symlink_metadata(&link).is_err(), "{label}");
            assert_eq!(fs::read(child.join("sub/f")).unwrap(), b"keep", "{label}");
            let mode = |p: &Path| fs::metadata(p).unwrap().permissions().mode() & 0o777;
            assert_eq!(mode(&child), 0o755, "{label}");
            assert_eq!(mode(&child.join("sub")), 0o755, "{label}");
            assert_eq!(mode(outside.path()), 0o755, "{label}");
        }
    }

    #[test]
    fn tm47_a_staging_directory_that_is_a_symlink_is_refused_without_following_it() {
        let outside = Store::new("outside");
        fs::create_dir_all(outside.path()).unwrap();
        fs::set_permissions(outside.path(), fs::Permissions::from_mode(0o755)).unwrap();
        let store = Store::new("linked-staging");
        fs::create_dir_all(store.path()).unwrap();
        symlink(outside.path(), store.path().join(".staging")).unwrap();

        let err = extract(&store, &archive(&[file("a", b"1")])).expect_err("linked staging");
        assert!(matches!(err, ExtractError::Refused(_)), "{err:?}");
        let mode = fs::metadata(outside.path()).unwrap().permissions().mode();
        assert_eq!(mode & 0o777, 0o755, "the target's mode was changed");
        assert_eq!(fs::read_dir(outside.path()).unwrap().count(), 0);
        assert_eq!(store.trees(), Vec::<String>::new());
    }

    #[test]
    fn nightly_tm46_an_oversized_cached_tree_is_quarantined_not_walked_on_reinstall() {
        let store = Store::new("oversized");
        let a = archive(&[file("a", b"good")]);
        let first = extract(&store, &a).unwrap();
        // Grow the cached tree past the 20 000 node ceiling.
        fs::set_permissions(&first.root, fs::Permissions::from_mode(0o755)).unwrap();
        for i in 0..20_100 {
            fs::File::create(first.root.join(format!("junk{i}"))).unwrap();
        }
        let second = extract(&store, &a).unwrap();
        assert_eq!(second.root, first.root);
        verify_tree_as(
            &second.root,
            &second.hash,
            slopvac_plugins::extract::ExecSource::Listed,
        )
        .unwrap();
        assert_eq!(fs::read(second.root.join("a")).unwrap(), b"good");
        // The hostile tree was renamed aside whole, not deleted entry by entry.
        let aside: Vec<_> = fs::read_dir(store.path())
            .unwrap()
            .flatten()
            .filter(|e| e.file_name().to_string_lossy().starts_with(".quarantine-"))
            .collect();
        assert_eq!(aside.len(), 1);
        assert_eq!(
            second.quarantined.as_deref(),
            Some(aside[0].path().as_path())
        );
        assert!(aside[0].path().join("junk0").exists());
        assert!(aside[0].path().join("a").exists());
        assert_eq!(store.staging_entries(), 0);
        fs::remove_dir_all(aside[0].path()).unwrap();
    }
}

/// Names under `dir`, sorted.
fn names_in(dir: &Path) -> Vec<String> {
    let mut names: Vec<String> = fs::read_dir(dir)
        .unwrap()
        .map(|e| e.unwrap().file_name().to_string_lossy().into_owned())
        .collect();
    names.sort();
    names
}

fn write(tree: &mut StagedTree, path: &str) -> Result<(), ExtractError> {
    tree.write_file(path, &mut &b"x"[..], false)
}

#[test]
fn a_staged_tree_stops_at_the_node_limit_before_creating_the_file() {
    let store = support::scratch();
    let limits = Limits {
        nodes: 3,
        ..Limits::default()
    };
    let mut tree = StagedTree::new(&store.path().join("trees"), limits).unwrap();
    // `a`, `a/b` and the file are three nodes.
    write(&mut tree, "a/b/c.txt").unwrap();

    let err = write(&mut tree, "x.txt").unwrap_err();

    assert!(matches!(err, ExtractError::Refused(_)), "{err:?}");
    assert_eq!(names_in(tree.root()), ["a"]);
}

#[test]
fn a_staged_tree_counts_implicit_parents_once() {
    let store = support::scratch();
    let limits = Limits {
        nodes: 4,
        ..Limits::default()
    };
    let mut tree = StagedTree::new(&store.path().join("trees"), limits).unwrap();
    write(&mut tree, "a/b/one.txt").unwrap();
    write(&mut tree, "a/b/two.txt").unwrap();
    assert!(write(&mut tree, "a/b/three.txt").is_err());
}

#[test]
fn a_staged_tree_refuses_a_name_that_collides_with_a_parent_before_creating_it() {
    let store = support::scratch();
    let mut tree = StagedTree::new(&store.path().join("trees"), Limits::default()).unwrap();
    write(&mut tree, "Dir/x").unwrap();

    // Other spellings of `Dir` on a case-folding file system.
    for clash in ["dir/y", "DIR/y"] {
        let err = write(&mut tree, clash).unwrap_err();
        assert!(matches!(err, ExtractError::Refused(_)), "{clash}: {err:?}");
    }

    assert_eq!(names_in(tree.root()), ["Dir"]);
    assert_eq!(names_in(&tree.root().join("Dir")), ["x"]);
}

#[cfg(unix)]
const UMASK_CHILD: &str = "SLOPVAC_TEST_EXTRACT_UMASK_CHILD";

/// The child half of the test below. It does nothing unless that test runs it. It takes its
/// scratch directory, then sets the umask named in the environment for its own process, extracts
/// a nested archive into a store created beforehand and prints the hash of the stored tree and
/// the mode of each entry in it.
#[cfg(unix)]
#[test]
fn umask_extract_child() {
    let Some(umask) = std::env::var_os(UMASK_CHILD) else {
        return;
    };
    let umask = rustix::fs::RawMode::from_str_radix(&umask.to_string_lossy(), 8).unwrap();
    let scratch = support::scratch();
    let store_dir = scratch.path().join("store");
    std::fs::create_dir(&store_dir).unwrap();
    rustix::process::umask(rustix::fs::Mode::from_raw_mode(umask));
    let store = Store(store_dir);
    let a = archive(&[
        kind("rules/", b'5', ""),
        file("rules/deep/a.yml", b"rule: a\n"),
        file("pack.toml", b"name = 'x'\n"),
    ]);
    let out = extract(&store, &a).unwrap();
    println!("HASH={}", out.hash.as_str());
    println!("MODES={}", tree_modes(&out.root));
}

/// The mode of each entry below `root`, as sorted `<relative path>:<octal mode>` pairs.
#[cfg(unix)]
fn tree_modes(root: &Path) -> String {
    use std::os::unix::fs::PermissionsExt as _;
    let mut modes = Vec::new();
    let mut pending = vec![root.to_owned()];
    while let Some(dir) = pending.pop() {
        for entry in fs::read_dir(&dir).unwrap() {
            let path = entry.unwrap().path();
            let meta = fs::symlink_metadata(&path).unwrap();
            let rel = path.strip_prefix(root).unwrap().display().to_string();
            modes.push(format!("{rel}:{:o}", meta.permissions().mode() & 0o7777));
            if meta.is_dir() {
                pending.push(path);
            }
        }
    }
    modes.sort();
    modes.join(",")
}

/// The hash and the entry modes of the tree that [`umask_extract_child`] extracts under
/// `umask`.
#[cfg(unix)]
fn umask_extract(umask: &str) -> Result<(String, String), String> {
    let out = std::process::Command::new(std::env::current_exe().unwrap())
        .args(["--exact", "extract::umask_extract_child", "--nocapture"])
        .env(UMASK_CHILD, umask)
        .output_fenced()
        .unwrap();
    let shown = format!(
        "{}{}",
        String::from_utf8_lossy(&out.stdout),
        String::from_utf8_lossy(&out.stderr)
    );
    let field = |key: &str| {
        shown
            .lines()
            .find_map(|l| l.strip_prefix(key))
            .map(str::to_owned)
    };
    match (field("HASH="), field("MODES=")) {
        (Some(hash), Some(modes)) if out.status.success() => Ok((hash, modes)),
        _ => Err(shown),
    }
}

#[cfg(unix)]
#[test]
fn an_archive_extracted_under_umask_0177_has_the_hash_it_has_under_umask_0022() {
    let normal = umask_extract("022").unwrap_or_else(|e| panic!("umask 022: {e}"));
    let strict = umask_extract("177").unwrap_or_else(|e| panic!("umask 177: {e}"));
    assert_eq!(strict, normal);
}

/// A umask that removes the owner's read, write or every bit does not stop an extraction: each
/// file and directory gets its mode through its own handle, so the tree has the hash and the
/// sealed modes it has under umask 0022 (slopvac-8l4.9.185). A directory closed to reading gets
/// its mode through the checked procfs entry of its handle, which only Linux has.
#[cfg(any(target_os = "linux", target_os = "android"))]
#[test]
fn an_archive_extracted_under_umask_0400_has_the_hash_and_modes_it_has_under_umask_0022() {
    let normal = umask_extract("022").unwrap_or_else(|e| panic!("umask 022: {e}"));
    for umask in ["400", "200", "700"] {
        let strict = umask_extract(umask).unwrap_or_else(|e| panic!("umask {umask}: {e}"));
        assert_eq!(strict, normal, "umask {umask}");
    }
}

/// A quarantine name in the form `evict` writes, stamped `age` ago.
fn quarantine_name(tree: &str, age: Duration) -> String {
    let at = std::time::SystemTime::now().checked_sub(age).unwrap();
    let nanos = at.duration_since(std::time::UNIX_EPOCH).unwrap().as_nanos();
    format!(".quarantine-{tree}-4242-7-{nanos}")
}

/// A private store in `scratch`, with a private `.staging` when `staging` is set.
#[cfg(unix)]
fn private_store(scratch: &support::Scratch, staging: bool) -> std::path::PathBuf {
    use std::os::unix::fs::PermissionsExt;
    let store = scratch.path().join("store");
    fs::create_dir(&store).unwrap();
    fs::set_permissions(&store, fs::Permissions::from_mode(0o700)).unwrap();
    if staging {
        let staging = store.join(".staging");
        fs::create_dir(&staging).unwrap();
        fs::set_permissions(&staging, fs::Permissions::from_mode(0o700)).unwrap();
    }
    store
}

/// A tree `depth` directories deep at `dir/name`, sealed like an evicted store tree.
#[cfg(unix)]
fn sealed_quarantine(dir: &Path, name: &str, depth: usize) -> std::path::PathBuf {
    use std::os::unix::fs::PermissionsExt;
    let top = nested(dir, name, depth);
    fs::write(top.join("file"), b"x").unwrap();
    let mut p = top.clone();
    for _ in 0..=depth {
        fs::set_permissions(&p, fs::Permissions::from_mode(0o500)).unwrap();
        p.push("d");
    }
    top
}

const MINUTE: Duration = Duration::from_secs(60);

/// How long a quarantine is kept, as promised: seven days, written apart from the constant.
const RETENTION: Duration = Duration::from_hours(7 * 24);

/// The work one sweep does, as promised: 20,000 entries, written apart from the constant.
const SWEEP_ENTRIES: usize = 20_000;

/// The entries one sweep lists at most, as promised: 10,000, written apart from the constant.
const SWEEP_LISTED: usize = 10_000;

/// A quarantine is kept until exactly seven days have passed since the time in its name, read on
/// a fixed clock (#1408 review, round 3).
#[cfg(unix)]
#[test]
fn a_quarantine_is_kept_until_exactly_seven_days_have_passed() {
    let scratch = support::scratch();
    let store = private_store(&scratch, false);
    let at = std::time::UNIX_EPOCH + Duration::from_secs(1_700_000_000);
    let nanos = at.duration_since(std::time::UNIX_EPOCH).unwrap().as_nanos();
    let name = format!(".quarantine-tree-a-4242-7-{nanos}");
    sealed_quarantine(&store, &name, 1);

    let early = sweep_quarantines_at(&store, at + RETENTION - Duration::from_nanos(1));

    assert_eq!(early, 0);
    assert_eq!(quarantined_in(&store), vec![name]);

    let due = sweep_quarantines_at(&store, at + RETENTION);

    assert_eq!(due, 1);
    assert_eq!(quarantined_in(&store), Vec::<String>::new());
}

#[cfg(unix)]
#[test]
fn clean_staging_deletes_quarantines_past_the_retention_and_keeps_younger_ones() {
    let scratch = support::scratch();
    let store = private_store(&scratch, true);
    let staging = store.join(".staging");
    sealed_quarantine(&store, &quarantine_name("tree-a", RETENTION + MINUTE), 33);
    sealed_quarantine(&staging, &quarantine_name("x", RETENTION + MINUTE), 33);
    let young = quarantine_name("tree-b", RETENTION.checked_sub(60 * MINUTE).unwrap());
    sealed_quarantine(&store, &young, 33);

    let report = clean_staging(&store, Duration::from_secs(3600)).unwrap();

    assert_eq!(report.swept, 2);
    assert_eq!(quarantined_in(&store), vec![young]);
    assert_eq!(quarantined_in(&staging), Vec::<String>::new());
}

#[cfg(unix)]
#[test]
fn clean_staging_sweeps_the_store_when_staging_is_absent() {
    let scratch = support::scratch();
    let store = private_store(&scratch, false);
    sealed_quarantine(&store, &quarantine_name("tree-a", RETENTION + MINUTE), 3);

    let report = clean_staging(&store, Duration::from_secs(3600)).unwrap();

    assert_eq!(report.swept, 1);
    assert_eq!(quarantined_in(&store), Vec::<String>::new());
}

#[cfg(unix)]
#[test]
fn clean_staging_refuses_a_linked_staging_and_sweeps_nothing() {
    let scratch = support::scratch();
    let store = private_store(&scratch, false);
    let elsewhere = scratch.path().join("elsewhere");
    fs::create_dir(&elsewhere).unwrap();
    std::os::unix::fs::symlink(&elsewhere, store.join(".staging")).unwrap();
    let old = quarantine_name("tree-a", RETENTION + MINUTE);
    sealed_quarantine(&store, &old, 3);

    let err = clean_staging(&store, Duration::from_secs(3600)).unwrap_err();

    assert!(matches!(err, ExtractError::Refused(_)), "{err:?}");
    assert_eq!(quarantined_in(&store), vec![old]);
}

#[cfg(unix)]
#[test]
fn an_install_deletes_expired_quarantines_in_its_store() {
    let scratch = support::scratch();
    let store = private_store(&scratch, false);
    sealed_quarantine(&store, &quarantine_name("tree-a", RETENTION + MINUTE), 33);

    let _ = extract_targz(&b"not a gzip stream"[..], &store, Limits::default());

    assert_eq!(quarantined_in(&store), Vec::<String>::new());
}

#[cfg(unix)]
#[test]
fn only_a_quarantine_name_in_the_form_evict_writes_is_swept() {
    let scratch = support::scratch();
    let store = private_store(&scratch, true);
    // Each of these is old by its suffix or its modification time, and none is in the form
    // `.quarantine-<name>-<pid>-<serial>-<nanos>`.
    let kept = [
        ".quarantine-4242-7-1000",
        ".quarantine-plain",
        ".quarantine-tree-a-1000",
        ".quarantine-tree-a-pid-7-1000",
        ".quarantine-tree-a-4242-+7-1000",
        ".quarantine-tree-a-4242-7-",
    ];
    for name in kept {
        let top = nested(&store, name, 1);
        fs::File::open(&top)
            .unwrap()
            .set_modified(std::time::UNIX_EPOCH + Duration::from_secs(1000))
            .unwrap();
    }
    sealed_quarantine(&store, &quarantine_name("tree-a", RETENTION + MINUTE), 1);

    let report = clean_staging(&store, Duration::from_secs(3600)).unwrap();

    assert_eq!(report.swept, 1);
    let mut kept: Vec<String> = kept.iter().map(|n| (*n).to_owned()).collect();
    kept.sort();
    assert_eq!(quarantined_in(&store), kept);
}

#[cfg(unix)]
#[test]
fn nightly_a_sweep_removes_a_bounded_number_of_entries_and_the_next_one_goes_on() {
    use std::os::unix::fs::PermissionsExt;
    let scratch = support::scratch();
    let store = private_store(&scratch, false);
    let name = quarantine_name("tree-a", RETENTION + MINUTE);
    let top = store.join(&name);
    fs::create_dir(&top).unwrap();
    for i in 0..SWEEP_ENTRIES + 10 {
        fs::File::create(top.join(i.to_string())).unwrap();
    }
    fs::set_permissions(&top, fs::Permissions::from_mode(0o500)).unwrap();

    let first = clean_staging(&store, Duration::from_secs(3600)).unwrap();
    let left = fs::read_dir(&top).unwrap().count();

    assert_eq!(first.swept, 0);
    assert_eq!(quarantined_in(&store), vec![name]);
    // Listing the quarantine and starting its deletion cost two of the budget, and each file
    // removed one, so 10 + 2 files are left.
    assert_eq!(left, 12);

    let second = clean_staging(&store, Duration::from_secs(3600)).unwrap();

    assert_eq!(second.swept, 1);
    assert_eq!(quarantined_in(&store), Vec::<String>::new());
}

#[cfg(unix)]
#[test]
fn a_quarantine_far_past_the_depth_bound_is_deleted() {
    let scratch = support::scratch();
    let store = private_store(&scratch, false);
    sealed_quarantine(&store, &quarantine_name("tree-a", RETENTION + MINUTE), 200);

    let report = clean_staging(&store, Duration::from_secs(3600)).unwrap();

    assert_eq!(report.swept, 1);
    assert_eq!(quarantined_in(&store), Vec::<String>::new());
}

#[cfg(unix)]
#[test]
fn a_sweep_follows_no_link_out_of_the_store() {
    use std::os::unix::fs::PermissionsExt;
    let scratch = support::scratch();
    let store = private_store(&scratch, false);
    let outside = scratch.path().join("outside");
    fs::create_dir(&outside).unwrap();
    fs::write(outside.join("keep"), b"x").unwrap();
    fs::set_permissions(&outside, fs::Permissions::from_mode(0o500)).unwrap();
    // A link in the form of an expired quarantine, and a link inside one.
    let linked = quarantine_name("linked", RETENTION + MINUTE);
    std::os::unix::fs::symlink(&outside, store.join(&linked)).unwrap();
    let top = nested(&store, &quarantine_name("tree-a", RETENTION + MINUTE), 1);
    std::os::unix::fs::symlink(&outside, top.join("d").join("out")).unwrap();

    let report = clean_staging(&store, Duration::from_secs(3600)).unwrap();

    assert_eq!(report.swept, 1);
    assert_eq!(quarantined_in(&store), vec![linked]);
    assert!(outside.join("keep").exists());
    let mode = fs::metadata(&outside).unwrap().permissions().mode() & 0o777;
    assert_eq!(mode, 0o500);
}

#[cfg(unix)]
#[rstest::rstest]
#[case::empty_name(".quarantine--4242-7-1000")]
#[case::leading_zero_pid(".quarantine-tree-a-04242-7-1000")]
#[case::leading_zero_serial(".quarantine-tree-a-4242-07-1000")]
#[case::leading_zero_nanos(".quarantine-tree-a-4242-7-01000")]
fn a_quarantine_name_evict_never_writes_is_kept(#[case] name: &str) {
    let scratch = support::scratch();
    let store = private_store(&scratch, false);
    nested(&store, name, 1);
    sealed_quarantine(&store, &quarantine_name("tree-b", RETENTION + MINUTE), 1);

    let report = clean_staging(&store, Duration::from_secs(3600)).unwrap();

    assert_eq!(report.swept, 1);
    assert_eq!(quarantined_in(&store), vec![name.to_owned()]);
}

#[cfg(unix)]
#[test]
fn entries_a_sweep_lists_and_skips_use_up_its_listing_bound() {
    let scratch = support::scratch();
    let store = private_store(&scratch, true);
    // `.staging` is listed first, and its entries use up the listing bound, so the sweep never
    // lists the store.
    let staging = store.join(".staging");
    for i in 0..SWEEP_LISTED {
        fs::File::create(staging.join(format!("keep-{i}"))).unwrap();
    }
    let old = quarantine_name("tree-a", RETENTION + MINUTE);
    sealed_quarantine(&store, &old, 1);

    let report = clean_staging(&store, Duration::from_secs(3600)).unwrap();

    assert_eq!(report.swept, 0);
    assert_eq!(quarantined_in(&store), vec![old]);
}

/// A store whose top level nearly fills the work of a sweep still leaves deletion its share, so
/// each sweep removes part of an expired quarantine in `.staging` (#1408 review, round 3).
#[cfg(unix)]
#[test]
fn nightly_repeated_sweeps_make_progress_on_a_staging_quarantine_in_a_full_store() {
    use std::os::unix::fs::PermissionsExt;
    let scratch = support::scratch();
    let store = private_store(&scratch, true);
    for i in 0..SWEEP_ENTRIES - 2 {
        fs::File::create(store.join(format!("keep-{i}"))).unwrap();
    }
    let staging = store.join(".staging");
    let top = staging.join(quarantine_name("x", RETENTION + MINUTE));
    fs::create_dir(&top).unwrap();
    for i in 0..SWEEP_ENTRIES {
        fs::File::create(top.join(i.to_string())).unwrap();
    }
    fs::set_permissions(&top, fs::Permissions::from_mode(0o500)).unwrap();
    let count = || fs::read_dir(&top).unwrap().count();

    clean_staging(&store, Duration::from_secs(3600)).unwrap();
    let after_first = count();
    clean_staging(&store, Duration::from_secs(3600)).unwrap();
    let after_second = count();

    // Each sweep lists its bound and spends the rest, less one to start the deletion, on files.
    let removed = SWEEP_ENTRIES - SWEEP_LISTED - 1;
    assert_eq!(after_first, SWEEP_ENTRIES - removed);
    assert_eq!(after_second, SWEEP_ENTRIES - 2 * removed);
}

#[cfg(unix)]
#[test]
fn nightly_an_empty_quarantine_uses_up_budget() {
    let scratch = support::scratch();
    let store = private_store(&scratch, false);
    // A sweep lists its bound of them, and deleting each costs one of the rest.
    let count = SWEEP_ENTRIES * 3 / 4;
    for i in 0..count {
        fs::create_dir(store.join(quarantine_name(&format!("t{i}"), RETENTION + MINUTE))).unwrap();
    }

    let report = clean_staging(&store, Duration::from_secs(3600)).unwrap();

    assert_eq!(report.swept, SWEEP_LISTED);
    assert_eq!(quarantined_in(&store).len(), count - SWEEP_LISTED);
}

/// A bounded evict can quarantine a tree while a directory below the bound is still closed to
/// its owner. The sweep restores owner access to that directory through a handle that follows no
/// link before it lists it, so every later sweep no longer stops there (#1408 review, round 3).
/// Root reads any directory, so only a run as another user exercises the recovery.
#[cfg(unix)]
#[rstest::rstest]
#[case::nested_closed(&["d"], 0o000)]
#[case::nested_search_only(&["d"], 0o100)]
#[case::nested_write_and_search(&["d", "d"], 0o300)]
#[case::quarantine_itself_closed(&[], 0o000)]
fn a_quarantine_with_a_directory_closed_to_its_owner_is_deleted(
    #[case] below: &[&str],
    #[case] mode: u32,
) {
    use std::os::unix::fs::PermissionsExt;
    let scratch = support::scratch();
    let store = private_store(&scratch, false);
    let top = sealed_quarantine(&store, &quarantine_name("tree-a", RETENTION + MINUTE), 3);
    let closed = below.iter().fold(top, |p, n| p.join(n));
    fs::set_permissions(&closed, fs::Permissions::from_mode(mode)).unwrap();

    let swept = sweep_quarantines_at(&store, std::time::SystemTime::now());

    assert_eq!(swept, 1);
    assert_eq!(quarantined_in(&store), Vec::<String>::new());
}
