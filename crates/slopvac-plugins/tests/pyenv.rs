//! Managed Python environment tests (threat model Y1 to Y7, TM-49 to TM-53).
//!
//! Lock checks run on every platform and start no process. The `unix_only`
//! tests build environments with a scripted fake uv, so they run wherever a
//! `python3` is on `PATH`, and start plugins through the host and the trust
//! gate. The `live` tests use the real uv. They skip when no uv is found,
//! fail when one is found but cannot build, and fail instead of skipping when
//! `SLOPVAC_PYENV_LIVE` is set.
#![allow(
    clippy::expect_used,
    clippy::panic,
    clippy::unwrap_used,
    reason = "test code: a panic is a failed test"
)]
#![allow(
    clippy::print_stderr,
    reason = "test code: it prints diagnostics to the test log"
)]

mod common;

use std::fmt::Write as _;
use std::fs;
use std::path::{Path, PathBuf};

use flate2::Compression;
use flate2::write::GzEncoder;
use rstest::rstest;
use sha2::{Digest as _, Sha256};
use slopvac_plugins::extract::{Limits, evict, extract_targz};
use slopvac_plugins::oci::Digest;
use slopvac_plugins::pyenv::{MANIFEST_FILE, PyEnvError, PyLock, PythonRuntime, pep440_specifier};
use slopvac_plugins::trust::VerifiedPlugin;

const PLUGIN_PY: &str = include_str!("fixtures/fake_plugin.py");

struct Scratch(PathBuf, bool);

impl Scratch {
    fn new(name: &str) -> Self {
        let p = std::env::temp_dir().join(format!("slopvac-pyenv-{name}-{}", std::process::id()));
        let _ = evict(&p);
        fs::create_dir_all(&p).unwrap();
        Self(p, true)
    }
    /// A directory that another process owns and removes.
    #[cfg(unix)]
    fn borrowed(p: PathBuf) -> Self {
        fs::create_dir_all(&p).unwrap();
        Self(p, false)
    }
    fn dir(&self, name: &str) -> PathBuf {
        self.0.join(name)
    }
}

impl Drop for Scratch {
    fn drop(&mut self) {
        if self.1 {
            let _ = evict(&self.0);
        }
    }
}

fn sha256_hex(bytes: &[u8]) -> String {
    Sha256::digest(bytes)
        .iter()
        .fold(String::new(), |mut s, b| {
            let _ = write!(s, "{b:02x}");
            s
        })
}

/// A wheel for a lock: package name, version, path in the tree, file bytes.
struct Wheel<'a> {
    name: &'a str,
    version: &'a str,
    path: String,
    bytes: Vec<u8>,
}

impl<'a> Wheel<'a> {
    fn new(name: &'a str, version: &'a str, bytes: Vec<u8>) -> Self {
        Self {
            name,
            version,
            path: format!(
                "wheels/{}-{version}-py3-none-any.whl",
                name.replace('-', "_")
            ),
            bytes,
        }
    }
}

/// A stored (uncompressed) ZIP archive. `declared` overrides the
/// uncompressed size the central directory states for every entry.
fn zip_with(files: &[(&str, &[u8])], declared: Option<u32>) -> Vec<u8> {
    let (mut out, mut cd) = (Vec::new(), Vec::new());
    for (name, data) in files {
        let mut crc = flate2::Crc::new();
        crc.update(data);
        let len = u32::try_from(data.len()).unwrap();
        let name_len = u16::try_from(name.len()).unwrap();
        let offset = u32::try_from(out.len()).unwrap();
        // Version 20, no flags, stored, 1980-01-01 00:00.
        let common = |v: &mut Vec<u8>, size: u32| {
            for x in [20u16, 0, 0, 0, 0x21] {
                v.extend(x.to_le_bytes());
            }
            v.extend(crc.sum().to_le_bytes());
            v.extend(len.to_le_bytes());
            v.extend(size.to_le_bytes());
            v.extend(name_len.to_le_bytes());
            v.extend(0u16.to_le_bytes());
        };
        out.extend(0x0403_4b50u32.to_le_bytes());
        common(&mut out, len);
        out.extend(name.as_bytes());
        out.extend(*data);
        cd.extend(0x0201_4b50u32.to_le_bytes());
        cd.extend(20u16.to_le_bytes());
        common(&mut cd, declared.unwrap_or(len));
        for x in [0u16, 0, 0] {
            cd.extend(x.to_le_bytes());
        }
        cd.extend(0u32.to_le_bytes());
        cd.extend(offset.to_le_bytes());
        cd.extend(name.as_bytes());
    }
    let n = u16::try_from(files.len()).unwrap();
    let cd_offset = u32::try_from(out.len()).unwrap();
    let cd_len = u32::try_from(cd.len()).unwrap();
    out.extend(cd);
    out.extend(0x0605_4b50u32.to_le_bytes());
    for x in [0u16, 0, n, n] {
        out.extend(x.to_le_bytes());
    }
    out.extend(cd_len.to_le_bytes());
    out.extend(cd_offset.to_le_bytes());
    out.extend(0u16.to_le_bytes());
    out
}

/// A pure-Python wheel of `name` with a module whose `VALUE` is `value`,
/// plus `extra` files in its root.
#[cfg(unix)]
fn wheel<'a>(name: &'a str, version: &'a str, value: &str, extra: &[(&str, &str)]) -> Wheel<'a> {
    use base64::Engine as _;
    let module = name.replace('-', "_");
    let info = format!("{module}-{version}.dist-info");
    let mut files: Vec<(String, String)> = vec![
        (
            format!("{module}/__init__.py"),
            format!("VALUE = {value:?}\n"),
        ),
        (
            format!("{info}/METADATA"),
            format!("Metadata-Version: 2.1\nName: {name}\nVersion: {version}\n"),
        ),
        (
            format!("{info}/WHEEL"),
            "Wheel-Version: 1.0\nGenerator: test\nRoot-Is-Purelib: true\nTag: py3-none-any\n"
                .into(),
        ),
    ];
    files.extend(
        extra
            .iter()
            .map(|(n, t)| ((*n).to_owned(), (*t).to_owned())),
    );
    let mut record = String::new();
    for (n, t) in &files {
        let digest = base64::engine::general_purpose::URL_SAFE_NO_PAD.encode(Sha256::digest(t));
        let _ = writeln!(record, "{n},sha256={digest},{}", t.len());
    }
    let _ = writeln!(record, "{info}/RECORD,,");
    files.push((format!("{info}/RECORD"), record));
    let refs: Vec<(&str, &[u8])> = files
        .iter()
        .map(|(n, t)| (n.as_str(), t.as_bytes()))
        .collect();
    Wheel::new(name, version, zip_with(&refs, None))
}

fn lock_text(wheels: &[Wheel<'_>]) -> String {
    let mut out = String::from("lock-version = \"1.0\"\ncreated-by = \"test\"\n");
    for w in wheels {
        let _ = write!(
            out,
            "\n[[packages]]\nname = \"{}\"\nversion = \"{}\"\nwheels = [{{ path = \"{}\", hashes = {{ sha256 = \"{}\" }} }}]\n",
            w.name,
            w.version,
            w.path,
            sha256_hex(&w.bytes)
        );
    }
    out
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
    let mut enc = GzEncoder::new(Vec::new(), Compression::default());
    std::io::Write::write_all(&mut enc, &tar.into_inner().unwrap()).unwrap();
    enc.finish().unwrap()
}

/// Extract a Python plugin tree with `lock` and `wheels`, as sync would.
fn install(s: &Scratch, lock: &str, wheels: &[Wheel<'_>]) -> VerifiedPlugin {
    install_with(s, lock, wheels, &[])
}

/// [`install`], plus `extra` files in the tree.
fn install_with(
    s: &Scratch,
    lock: &str,
    wheels: &[Wheel<'_>],
    extra: &[(&str, &[u8])],
) -> VerifiedPlugin {
    let mut files: Vec<(&str, &[u8])> = vec![
        ("plugin.py", PLUGIN_PY.as_bytes()),
        ("pylock.toml", lock.as_bytes()),
    ];
    files.extend_from_slice(extra);
    for w in wheels {
        files.push((w.path.as_str(), w.bytes.as_slice()));
    }
    let out = extract_targz(targz(&files).as_slice(), &s.dir("cache"), Limits::default()).unwrap();
    VerifiedPlugin {
        name: "fake".into(),
        version: Some("1.0.0".into()),
        source: "oci:ghcr.io/acme/fake".into(),
        manifest: common::manifest_of(&out.root),
        root: out.root,
        tree: out.hash,
        manifest_digest: Some(Digest::of(b"fake").to_string()),
        key_fingerprint: Some("f".repeat(64)),
        key_id: None,
    }
}

const HASH: &str = "7036a9f7c5dad75b4e53b35cff5ed40a3eb1844f77ff6c19ed29f339cf113af9";

fn one_package(extra: &str) -> String {
    format!(
        "lock-version = \"1.0\"\n\n[[packages]]\nname = \"demo-pkg\"\nversion = \"1.0\"\n{extra}\n"
    )
}

#[test]
fn tm49_a_package_that_is_not_a_vendored_wheel_is_refused() {
    let wheel = format!(
        "wheels = [{{ path = \"wheels/demo_pkg-1.0-py3-none-any.whl\", hashes = {{ sha256 = \"{HASH}\" }} }}]"
    );
    let cases = [
        (
            "sdist".to_owned(),
            format!(
                "sdist = {{ path = \"demo-pkg-1.0.tar.gz\", hashes = {{ sha256 = \"{HASH}\" }} }}"
            ),
        ),
        // An sdist next to the wheels is refused too: no build backend may be reachable.
        (
            "sdist".to_owned(),
            format!(
                "{wheel}\nsdist = {{ path = \"demo-pkg-1.0.tar.gz\", hashes = {{ sha256 = \"{HASH}\" }} }}"
            ),
        ),
        (
            "vcs".to_owned(),
            "vcs = { type = \"git\", url = \"https://example.invalid/r\", commit-id = \"0\" }"
                .into(),
        ),
        (
            "directory".to_owned(),
            "directory = { path = \"src\" }".into(),
        ),
        (
            "archive".to_owned(),
            format!(
                "archive = {{ url = \"https://example.invalid/a.zip\", hashes = {{ sha256 = \"{HASH}\" }} }}"
            ),
        ),
        ("no wheels".to_owned(), String::new()),
        ("no wheels".to_owned(), "wheels = []".into()),
    ];
    for (kind, body) in cases {
        let err = PyLock::parse(&one_package(&body)).unwrap_err();
        match err {
            PyEnvError::SourceOnly {
                package,
                source_kind,
            } => {
                assert_eq!(package, "demo-pkg");
                assert_eq!(source_kind, kind, "{body}");
            }
            other => panic!("{body}: {other:?}"),
        }
    }
}

#[test]
fn a_wheel_that_is_not_a_file_in_the_tree_is_refused() {
    let cases = [
        // Only a URL: the build would have to download it.
        format!(
            "wheels = [{{ url = \"https://example.invalid/demo_pkg-1.0-py3-none-any.whl\", hashes = {{ sha256 = \"{HASH}\" }} }}]"
        ),
        format!(
            "wheels = [{{ path = \"../demo_pkg-1.0-py3-none-any.whl\", hashes = {{ sha256 = \"{HASH}\" }} }}]"
        ),
        format!(
            "wheels = [{{ path = \"/tmp/demo_pkg-1.0-py3-none-any.whl\", hashes = {{ sha256 = \"{HASH}\" }} }}]"
        ),
        format!(
            "wheels = [{{ path = \"wheels\\\\demo_pkg-1.0-py3-none-any.whl\", hashes = {{ sha256 = \"{HASH}\" }} }}]"
        ),
        format!(
            "wheels = [{{ path = \"wheels/demo-pkg-1.0.tar.gz\", hashes = {{ sha256 = \"{HASH}\" }} }}]"
        ),
        // A wheel of another package or version.
        format!(
            "wheels = [{{ path = \"wheels/other_pkg-1.0-py3-none-any.whl\", hashes = {{ sha256 = \"{HASH}\" }} }}]"
        ),
        format!(
            "wheels = [{{ path = \"wheels/demo_pkg-2.0-py3-none-any.whl\", hashes = {{ sha256 = \"{HASH}\" }} }}]"
        ),
        // No usable hash.
        "wheels = [{ path = \"wheels/demo_pkg-1.0-py3-none-any.whl\", hashes = { md5 = \"0\" } }]"
            .to_owned(),
        "wheels = [{ path = \"wheels/demo_pkg-1.0-py3-none-any.whl\", hashes = { sha256 = \"ABC\" } }]"
            .to_owned(),
    ];
    for body in cases {
        let err = PyLock::parse(&one_package(&body)).unwrap_err();
        assert!(
            matches!(&err, PyEnvError::Wheel { package, .. } if package == "demo-pkg"),
            "{body}: {err:?}"
        );
    }
}

/// A lock that pins one wheel path to two hashes is refused when it is parsed, before any file
/// is read (#933 review).
#[test]
fn a_lock_that_pins_one_wheel_path_to_two_hashes_is_refused() {
    let other = "0".repeat(64);
    let body = format!(
        "wheels = [{{ path = \"wheels/demo_pkg-1.0-py3-none-any.whl\", hashes = {{ sha256 = \"{HASH}\" }} }}, \
         {{ path = \"wheels/demo_pkg-1.0-py3-none-any.whl\", hashes = {{ sha256 = \"{other}\" }} }}]"
    );

    let err = PyLock::parse(&one_package(&body)).unwrap_err();

    assert!(
        matches!(&err, PyEnvError::Wheel { package, why } if package == "demo-pkg" && why.contains("pinned to two hashes")),
        "{err:?}"
    );
}

/// A lock over one wheel of `demo-pkg` 1.0 holding the entries `names`,
/// installed as a plugin tree in `s`.
fn lock_over_entries(s: &Scratch, names: &[&str]) -> (PyLock, VerifiedPlugin) {
    let files: Vec<(&str, &[u8])> = names.iter().map(|n| (*n, b"x".as_slice())).collect();
    let w = Wheel::new("demo-pkg", "1.0", zip_with(&files, None));
    let text = lock_text(std::slice::from_ref(&w));
    let vp = install(s, &text, std::slice::from_ref(&w));
    (PyLock::parse(&text).unwrap(), vp)
}

#[test]
fn tm49_tm53_a_wheel_entry_that_lands_on_the_interpreter_or_a_startup_hook_is_refused() {
    let refused = [
        "demo_pkg-1.0.data/scripts/python",
        "demo_pkg-1.0.data/scripts/python3",
        "demo_pkg-1.0.data/scripts/python3.12",
        "demo_pkg-1.0.data/scripts/python.exe",
        "demo_pkg-1.0.data/scripts/Python",
        "demo_pkg-1.0.data/scripts/activate",
        "demo_pkg-1.0.data/scripts/deactivate.bat",
        "demo_pkg-1.0.data/scripts/pyvenv.cfg",
        "demo_pkg-1.0.data/data/pyvenv.cfg",
        "demo_pkg-1.0.data/data/bin/python",
        "demo_pkg-1.0.data/data/BIN/python",
        "demo_pkg-1.0.data/data/Scripts/python.exe",
        "demo_pkg-1.0.data/data/lib/python3.12/site-packages/x.pth",
        "demo_pkg-1.0.data/data/lib/python3.12/encodings/__init__.py",
        "evil.pth",
        "demo_pkg/nested.PTH",
        "demo_pkg-1.0.data/purelib/evil.pth",
        "demo_pkg-1.0.data/platlib/evil.pth",
        "sitecustomize.py",
        "usercustomize/__init__.py",
        "demo_pkg-1.0.data/platlib/sitecustomize.cpython-312-x86_64-linux-gnu.so",
        "demo_pkg-1.0.data/unknown/x",
        "../escape.py",
        "demo_pkg/./x.py",
        "/abs.py",
        "demo_pkg\\x.py",
    ];
    for (i, name) in refused.iter().enumerate() {
        let s = Scratch::new(&format!("entry-{i}"));
        let (lock, vp) = lock_over_entries(&s, &["demo_pkg/__init__.py", name]);
        let err = lock.verify_wheels(&vp.root).unwrap_err();
        assert!(
            matches!(&err, PyEnvError::Wheel { why, .. } if why.contains(*name)),
            "{name}: {err:?}"
        );
    }
}

#[test]
fn a_hostile_package_name_is_escaped_once_in_the_error() {
    let text = "lock-version = \"1.0\"\n[[packages]]\nname = \"demo\\u001b[31m\\\\pkg\"\nversion = \"1.0\"\n";
    let err = PyLock::parse(text).unwrap_err();
    assert_eq!(
        err.unescaped(),
        "the Python lock is refused: package name `demo\u{1b}[31m\\pkg` is not a distribution name"
    );
    assert_eq!(
        err.to_string(),
        "the Python lock is refused: package name `demo\\u{1b}[31m\\\\pkg` is not a distribution name"
    );
}

#[test]
fn a_hostile_wheel_entry_name_is_escaped_once_in_the_error() {
    let s = Scratch::new("entry-escape");
    let (lock, vp) = lock_over_entries(&s, &["a\\b\u{1b}[2J\u{202e}.py"]);
    let err = lock.verify_wheels(&vp.root).unwrap_err();
    assert_eq!(
        err.to_string(),
        "wheel of `demo-pkg` refused: `wheels/demo_pkg-1.0-py3-none-any.whl` holds `a\\\\b\\u{1b}[2J\\u{202e}.py`, a path outside the install scheme"
    );
}

#[test]
fn ordinary_wheel_entries_are_accepted() {
    let s = Scratch::new("entries-ok");
    let (lock, vp) = lock_over_entries(
        &s,
        &[
            "demo_pkg/__init__.py",
            "demo_pkg/sitecustomize.py",
            "demo_pkg/notes.pth.txt",
            "demo_pkg-1.0.dist-info/METADATA",
            "demo_pkg-1.0.data/scripts/demo-cli",
            "demo_pkg-1.0.data/data/share/demo/x.json",
            "demo_pkg-1.0.data/headers/demo.h",
            "demo_pkg-1.0.data/purelib/demo_extra/__init__.py",
        ],
    );
    lock.verify_wheels(&vp.root).unwrap();
}

#[test]
fn a_marker_with_a_hyphenated_quoted_value_is_accepted() {
    let wheel = format!(
        "wheels = [{{ path = \"wheels/demo_pkg-1.0-py3-none-any.whl\", hashes = {{ sha256 = \"{HASH}\" }} }}]"
    );
    for marker in [
        "platform_release == '5.15.0-91-generic'",
        "platform_version == \\\"#1 SMP\\\" or python_version >= '3.11'",
        "sys_platform == 'linux' and (platform_machine == 'x86_64' or platform_machine == 'aarch64')",
    ] {
        let text = one_package(&format!("marker = \"{marker}\"\n{wheel}"));
        let parsed = PyLock::parse(&text);
        if marker.contains('#') {
            // `#` would start a comment in a requirements file, even in quotes.
            assert!(parsed.is_err(), "{marker}");
            continue;
        }
        let lock = parsed.unwrap_or_else(|e| panic!("{marker}: {e}"));
        assert_eq!(
            lock.requirements(),
            format!("demo-pkg==1.0 ; {marker} --hash=sha256:{HASH}\n")
        );
    }
}

#[cfg(windows)]
#[test]
fn managed_python_environments_are_refused_on_windows() {
    use slopvac_plugins::pyenv::{EnvStore, InstallNetwork, Installer};
    let s = Scratch::new("windows");
    let w = Wheel::new(
        "demo-pkg",
        "1.0",
        zip_with(&[("demo_pkg/__init__.py", b"")], None),
    );
    let vp = install(
        &s,
        &lock_text(std::slice::from_ref(&w)),
        std::slice::from_ref(&w),
    );
    let store = EnvStore::open(s.dir("envs"), s.dir("project"));
    let installer = Installer {
        uv: PathBuf::from(r"C:\\nonexistent\\uv.exe"),
        python_install_dir: PathBuf::from(r"C:\\nonexistent\\python"),
        python: "3.12".into(),
        network: InstallNetwork::Offline,
    };
    let err = store.build(&installer, &vp.root, &vp.tree).unwrap_err();
    assert!(matches!(err, PyEnvError::UnsupportedPlatform), "{err:?}");
    let err = store.load(&vp.tree, "3.12").unwrap_err();
    assert!(matches!(err, PyEnvError::UnsupportedPlatform), "{err:?}");
    assert!(!s.dir("envs").exists(), "nothing was created");
}

/// A `slopvac-plugin.toml` for a pack of `kind`, with `plugin` lines appended to its `[plugin]` table.
fn manifest(kind: &str, plugin: &str) -> String {
    format!(
        "schema_version = 3\nid = \"fake\"\nversion = \"1.0.0\"\nslopvac_api = 1\nkind = \"{kind}\"\n\n[plugin]\nnetwork = false\nhooks = []\nfeatures = {{ required = [], optional = [] }}\n{plugin}"
    )
}

fn read_runtime(name: &str, manifest: Option<&str>) -> Result<Option<PythonRuntime>, PyEnvError> {
    let s = Scratch::new(&format!("rt-{name}"));
    fs::create_dir_all(s.dir("tree")).unwrap();
    if let Some(m) = manifest {
        fs::write(s.dir("tree").join(MANIFEST_FILE), m).unwrap();
    }
    PythonRuntime::read(&s.dir("tree"))
}

#[test]
fn bytes_select_the_same_runtime_as_the_file_that_holds_them() {
    let m = manifest(
        "code",
        "runtime = \"python\"\npython = \"3.12\"\ncommand = \"bin/tagger.py\"\nargs = [\"--stdio\"]\n",
    );
    let from_file = read_runtime("same", Some(&m)).unwrap().unwrap();
    let from_bytes = PythonRuntime::from_manifest(Path::new("tree"), m.as_bytes())
        .unwrap()
        .unwrap();
    // The expected values are the ones written into the fixture above, not read back through the
    // parser under test.
    for runtime in [&from_file, &from_bytes] {
        assert_eq!(runtime.python, "3.12");
        assert_eq!(runtime.command, "bin/tagger.py");
        assert_eq!(runtime.args, ["--stdio"]);
    }
}

#[test]
fn a_python_runtime_in_the_manifest_selects_a_managed_environment() {
    let m = manifest(
        "code",
        "runtime = \"python\"\npython = \"3.12\"\ncommand = \"bin/tagger.py\"\nargs = [\"--stdio\"]\n",
    );
    let rt = read_runtime("python", Some(&m)).unwrap().unwrap();
    assert_eq!(
        rt,
        PythonRuntime {
            python: "3.12".into(),
            command: "bin/tagger.py".into(),
            args: vec!["--stdio".into()],
        }
    );
}

const DATA_MANIFEST: &str =
    "schema_version = 3\nid = \"d\"\nversion = \"1.0.0\"\nslopvac_api = 1\nkind = \"data\"\n";

#[rstest]
#[case::no_manifest(None)]
#[case::data(Some(DATA_MANIFEST.to_owned()))]
#[case::default(Some(manifest("code", "command = \"bin/x\"\n")))]
#[case::native(Some(manifest("code", "command = \"bin/x\"\nruntime = \"native\"\n")))]
fn a_tree_that_asks_for_no_python_environment_selects_none(#[case] m: Option<String>) {
    assert_eq!(read_runtime("none", m.as_deref()).unwrap(), None);
}

fn python_plugin(extra: &str) -> String {
    manifest("code", &format!("runtime = \"python\"\n{extra}"))
}

#[rstest]
#[case::no_request(python_plugin("command = \"a.py\"\n"))]
#[case::no_command(python_plugin("python = \"3.12\"\n"))]
#[case::option_request(python_plugin("python = \"--index-url=x\"\ncommand = \"a.py\"\n"))]
#[case::dash_command(python_plugin("python = \"3.12\"\ncommand = \"-c\"\n"))]
#[case::parent_command(python_plugin("python = \"3.12\"\ncommand = \"../a.py\"\n"))]
#[case::absolute_command(python_plugin("python = \"3.12\"\ncommand = \"/bin/sh\"\n"))]
#[case::backslash_command(python_plugin("python = \"3.12\"\ncommand = 'a\\b.py'\n"))]
#[case::unknown_runtime(manifest("code", "runtime = \"node\"\ncommand = \"a.js\"\n"))]
#[case::request_on_native(manifest("code", "python = \"3.12\"\ncommand = \"a\"\n"))]
#[case::python_in_a_data_pack(manifest(
    "data",
    "runtime = \"python\"\npython = \"3.12\"\ncommand = \"a.py\"\n"
))]
#[case::not_toml("[plugin\n".to_owned())]
fn a_manifest_that_cannot_select_an_environment_is_refused(#[case] m: String) {
    let err = read_runtime("refused", Some(&m)).unwrap_err();
    assert!(matches!(err, PyEnvError::Manifest { .. }), "{err:?}");
}

/// Every rendering of an error: `Display` and `Debug` of it and of each error in its source chain.
fn renderings(err: &dyn std::error::Error) -> String {
    let mut out = String::new();
    let mut cur: Option<&dyn std::error::Error> = Some(err);
    while let Some(e) = cur {
        write!(out, "{e}|{e:?}|").unwrap();
        cur = e.source();
    }
    out
}

/// A rejected value, which can be a credential or a path outside the pack, never appears in the
/// error: the manifest reader names the field and the reason only.
#[rstest]
#[case::credential_in_request("python", "--index-url=https://user:SENTINEL@evil.example/simple")]
#[case::plain_request("python", "SENTINEL")]
#[case::outside_path("command", "../../outside/SENTINEL/run.py")]
#[case::absolute_path("command", "/home/SENTINEL/run.py")]
#[case::unknown_runtime("runtime", "SENTINEL")]
fn a_refused_manifest_value_never_appears_in_the_error(#[case] field: &str, #[case] value: &str) {
    let (runtime, python, command) = match field {
        "python" => ("python", value, "a.py"),
        "command" => ("python", "3.12", value),
        _ => (value, "3.12", "a.py"),
    };
    let m = manifest(
        "code",
        &format!("runtime = \"{runtime}\"\npython = \"{python}\"\ncommand = \"{command}\"\n"),
    );
    let err = read_runtime("sentinel-read", Some(&m)).unwrap_err();
    let text = renderings(&err);
    assert!(text.contains(field), "the field is named: {text}");
    assert!(!text.contains("SENTINEL"), "{text}");
    assert!(!text.contains("evil"), "{text}");
    assert!(!text.contains("outside"), "{text}");
}

/// The same for a request that the translation refuses.
#[rstest]
#[case::pre_release("3.12.0-SENTINEL.1")]
#[case::not_a_version("^SENTINEL")]
#[case::number_too_large("^98765432109876543210987654321")]
#[case::too_long("^1111111111.2222222222.3333333333,>=4444444444.5555555555.6666666666")]
fn a_refused_request_never_appears_in_the_translation_error(#[case] req: &str) {
    let err = pep440_specifier(req).unwrap_err();
    let text = renderings(&err);
    for needle in ["SENTINEL", "98765432109876543210987654321", "6666666666"] {
        assert!(!text.contains(needle), "{text}");
    }
}

/// The shared plugin-manifest conformance cases, the ones the schema test also reads.
fn manifest_cases(dir: &str) -> Vec<(String, String)> {
    let root =
        Path::new(env!("CARGO_MANIFEST_DIR")).join("../../schemas/v3/conformance/plugin-manifest");
    let mut out: Vec<_> = fs::read_dir(root.join(dir))
        .unwrap()
        .map(|e| e.unwrap().path())
        .filter(|p| {
            p.extension().is_some_and(|e| e == "toml") && p.file_name().unwrap() != "cases.toml"
        })
        .map(|p| {
            (
                p.file_name().unwrap().to_string_lossy().into_owned(),
                fs::read_to_string(&p).unwrap(),
            )
        })
        .collect();
    out.sort();
    out
}

#[test]
fn the_reader_accepts_every_valid_manifest_case_of_the_schema() {
    let valid = manifest_cases("valid");
    assert!(valid.iter().any(|(n, _)| n == "plugin-python-caret.toml"));
    assert!(
        valid
            .iter()
            .any(|(n, _)| n == "plugin-python-dot-slash.toml")
    );
    for (name, text) in valid {
        let rt = read_runtime(&name, Some(&text));
        assert!(rt.is_ok(), "{name}: {rt:?}");
    }
}

#[test]
fn the_reader_refuses_every_invalid_runtime_case_of_the_schema() {
    let cases: Vec<_> = manifest_cases("invalid")
        .into_iter()
        .filter(|(n, _)| n.starts_with("plugin-python-") || n.starts_with("plugin-runtime-"))
        .collect();
    assert!(cases.len() >= 5, "{} cases", cases.len());
    for (name, text) in cases {
        let err = read_runtime(&name, Some(&text)).unwrap_err();
        assert!(
            matches!(err, PyEnvError::Manifest { .. }),
            "{name}: {err:?}"
        );
    }
}

const PY_PLUGIN: &str = "runtime = \"python\"\npython = \"3.12\"\ncommand = \"a.py\"\n";

#[test]
fn a_manifest_over_one_mebibyte_is_refused_even_when_it_is_valid_toml() {
    let m = manifest("code", PY_PLUGIN);
    let at_limit = format!("{m}#{}\n", "x".repeat((1 << 20) - m.len() - 2));
    assert_eq!(at_limit.len(), 1 << 20);
    assert!(read_runtime("limit", Some(&at_limit)).unwrap().is_some());
    let over = format!("{at_limit}\n");
    assert_eq!(over.len(), (1 << 20) + 1);
    let err = read_runtime("over", Some(&over)).unwrap_err();
    assert!(matches!(err, PyEnvError::Manifest { .. }), "{err:?}");
}

#[cfg(unix)]
#[test]
fn a_manifest_that_is_a_symlink_is_refused() {
    let s = Scratch::new("rt-symlink");
    fs::create_dir_all(s.dir("tree")).unwrap();
    let real = s.dir("real.toml");
    fs::write(&real, manifest("code", PY_PLUGIN)).unwrap();
    std::os::unix::fs::symlink(&real, s.dir("tree").join(MANIFEST_FILE)).unwrap();
    let err = PythonRuntime::read(&s.dir("tree")).unwrap_err();
    assert!(matches!(err, PyEnvError::Manifest { .. }), "{err:?}");
}

// Worked out by hand from semver's rules for partial versions. A lone bare version is
// already a uv request, and in a list a bare version means `=`.
#[rstest]
#[case::v_3("3", "3")]
#[case::v_3_12("3.12", "3.12")]
#[case::v_3_12_4("3.12.4", "3.12.4")]
#[case::v_eq_3("=3", "==3.*")]
#[case::v_eq_3_12("=3.12", "==3.12.*")]
#[case::v_eq_3_12_4("=3.12.4", "==3.12.4")]
#[case::v_caret_3("^3", ">=3,<4")]
#[case::v_caret_3_12("^3.12", ">=3.12,<4")]
#[case::v_caret_3_12_4("^3.12.4", ">=3.12.4,<4")]
#[case::v_caret_0("^0", ">=0,<1")]
#[case::v_caret_0_0("^0.0", ">=0.0,<0.1")]
#[case::v_caret_0_2("^0.2", ">=0.2,<0.3")]
#[case::v_caret_0_2_3("^0.2.3", ">=0.2.3,<0.3")]
#[case::v_caret_0_0_3("^0.0.3", ">=0.0.3,<0.0.4")]
#[case::v_caret_0_0_0("^0.0.0", ">=0.0.0,<0.0.1")]
#[case::v_tilde_3("~3", ">=3,<4")]
#[case::v_tilde_3_12("~3.12", ">=3.12,<3.13")]
#[case::v_tilde_3_12_4("~3.12.4", ">=3.12.4,<3.13")]
#[case::v_ge_3(">=3", ">=3")]
#[case::v_ge_3_12(">=3.12", ">=3.12")]
#[case::v_ge_3_12_4(">=3.12.4", ">=3.12.4")]
#[case::v_lt_4("<4", "<4")]
#[case::v_lt_3_13("<3.13", "<3.13")]
#[case::v_lt_3_13_1("<3.13.1", "<3.13.1")]
#[case::v_gt_3(">3", ">=4")]
#[case::v_gt_3_12(">3.12", ">=3.13")]
#[case::v_gt_3_12_4(">3.12.4", ">3.12.4")]
#[case::v_le_3("<=3", "<4")]
#[case::v_le_3_12("<=3.12", "<3.13")]
#[case::v_le_3_12_4("<=3.12.4", "<=3.12.4")]
#[case::v_ge_3_11_and_lt_3_13(">=3.11,<3.13", ">=3.11,<3.13")]
#[case::v_ge_3_11_and_le_3_12(">=3.11,<=3.12", ">=3.11,<3.13")]
#[case::v_caret_3_11_and_lt_3_13("^3.11,<3.13", ">=3.11,<4,<3.13")]
#[case::v_3_12_and_ge_3_12_1("3.12,>=3.12.1", "==3.12.*,>=3.12.1")]
fn version_requirements_translate_to_pep_440_specifiers(#[case] req: &str, #[case] expected: &str) {
    assert_eq!(pep440_specifier(req).unwrap(), expected);
}

#[rstest]
#[case::v_caret_3_12_dash_rc_1("^3.12-rc.1", "pre-release")]
#[case::v_3_12_dash_rc1("3.12-rc1", "pre-release")]
#[case::v_ge_3_12_and_lt_3_13_dash_beta(">=3.12,<3.13-beta", "pre-release")]
#[case::v_empty("", "one to three numbers")]
#[case::v_caret("^", "one to three numbers")]
#[case::v_ge_3_12_and_lt_4_empty_part(">=3.12,,<4", "one to three numbers")]
#[case::v_3_12_4_1("3.12.4.1", "one to three numbers")]
#[case::v_3_4("3..4", "one to three numbers")]
#[case::v_caret_99999999999999999999("^99999999999999999999", "too large")]
#[case::v_caret_18446744073709551615("^18446744073709551615", "too large")]
#[case::v_gt_18446744073709551615(">18446744073709551615", "too large")]
fn version_requirements_with_no_pep_440_form_are_refused_without_echoing_the_value(
    #[case] req: &str,
    #[case] why: &str,
) {
    let err = pep440_specifier(req).unwrap_err().to_string();
    assert!(req.is_empty() || !err.contains(req), "{req}: {err}");
    assert!(err.contains(why), "{req}: {err}");
}

#[test]
fn a_translation_past_64_bytes_is_refused() {
    // Five caret comparators of `^10.10.10` translate to 5 x 2 clauses.
    let long = ["^10.10.10"; 5].join(",");
    let err = pep440_specifier(&long).unwrap_err().to_string();
    assert!(err.contains("more than 64 bytes"), "{err}");
}

#[test]
fn a_manifest_error_shows_the_file_not_the_cache_path() {
    let s = Scratch::new("rt-redact");
    let tree = s.dir("cache/trees/tree-abc");
    fs::create_dir_all(&tree).unwrap();
    assert!(tree.is_absolute());
    fs::write(
        tree.join(MANIFEST_FILE),
        python_plugin("python = \"3.12\"\ncommand = \"-c\"\n"),
    )
    .unwrap();
    let text = PythonRuntime::read(&tree).unwrap_err().to_string();
    assert_eq!(
        text,
        "the manifest <external>/slopvac-plugin.toml cannot select a Python environment: \
         `command` is not a relative script path inside the plugin"
    );
}

/// Display and Debug text of every link of an error chain, outermost first.
fn chain_texts(err: &(dyn std::error::Error + 'static)) -> Vec<String> {
    let mut out = Vec::new();
    let mut cur: Option<&(dyn std::error::Error + 'static)> = Some(err);
    while let Some(e) = cur {
        out.push(e.to_string());
        out.push(format!("{e:?}"));
        cur = e.source();
    }
    out
}

/// The innermost link of the chain.
fn root_cause<'a>(
    err: &'a (dyn std::error::Error + 'static),
) -> &'a (dyn std::error::Error + 'static) {
    let mut cur = err;
    while let Some(next) = cur.source() {
        cur = next;
    }
    cur
}

const SENTINEL: &str = "SENTINEL-s3cr3t-\u{1b}[31m-\u{202e}";

/// Write `bytes` as the manifest of a fresh tree and read it.
fn read_bytes(name: &str, bytes: &[u8]) -> PyEnvError {
    let s = Scratch::new(&format!("rt-chain-{name}"));
    fs::create_dir_all(s.dir("tree")).unwrap();
    fs::write(s.dir("tree").join(MANIFEST_FILE), bytes).unwrap();
    PythonRuntime::read(&s.dir("tree")).unwrap_err()
}

#[test]
fn no_link_of_a_manifest_error_chain_carries_manifest_text() {
    let toml = format!("[plugin {SENTINEL}\n");
    let utf8 = [SENTINEL.as_bytes(), &[0xff, 0xfe]].concat();
    let big = format!("# {SENTINEL}\n{}", "x".repeat(1 << 20));
    for (name, bytes) in [
        ("toml", toml.into_bytes()),
        ("utf8", utf8),
        ("big", big.into_bytes()),
    ] {
        let err = read_bytes(name, &bytes);
        for text in chain_texts(&err) {
            assert!(!text.contains("SENTINEL"), "{name}: {text}");
            assert!(
                !text.contains('\u{1b}') && !text.contains('\u{202e}'),
                "{name}: {text}"
            );
        }
    }
}

#[test]
fn a_manifest_error_chain_names_the_cause_kind() {
    use slopvac_plugins::pyenv::TomlCause;
    use std::error::Error as _;

    let err = read_bytes(
        "kind-toml",
        format!("ok = 1\n[plugin\n# {SENTINEL}\n").as_bytes(),
    );
    let cause = root_cause(&err)
        .downcast_ref::<TomlCause>()
        .expect("TOML cause");
    assert_eq!(cause.line, 2);

    let err = read_bytes("kind-utf8", &[b'a', 0xff]);
    assert!(root_cause(&err).is::<std::str::Utf8Error>(), "{err:?}");

    let err = read_bytes("kind-big", "#".repeat((1 << 20) + 1).as_bytes());
    let cause = root_cause(&err)
        .downcast_ref::<Box<slopvac_fs::Error>>()
        .expect("capped read");
    assert!(
        matches!(**cause, slopvac_fs::Error::CapExceeded { cap } if cap == 1 << 20),
        "{cause:?}"
    );

    // A tree path below a file fails the metadata call with an I/O error.
    let s = Scratch::new("rt-chain-io");
    fs::write(s.dir("file"), "x").unwrap();
    let err = PythonRuntime::read(&s.dir("file")).unwrap_err();
    assert!(root_cause(&err).is::<std::io::Error>(), "{err:?}");
    assert!(err.source().is_some());
}

#[test]
fn the_manifest_reader_hands_uv_the_translated_request() {
    let m = manifest(
        "code",
        "runtime = \"python\"\npython = \"^3.12\"\ncommand = \"a.py\"\n",
    );
    let rt = read_runtime("translate", Some(&m)).unwrap().unwrap();
    assert_eq!(rt.python, ">=3.12,<4");
    let m = manifest(
        "code",
        "runtime = \"python\"\npython = \"3.12-rc.1\"\ncommand = \"a.py\"\n",
    );
    let err = read_runtime("translate-pre", Some(&m)).unwrap_err();
    assert!(
        matches!(&err, PyEnvError::Manifest { source, .. } if source.to_string().contains("pre-release") && !source.to_string().contains("3.12-rc.1")),
        "{err:?}"
    );
}

#[test]
fn a_lock_field_that_could_inject_an_installer_option_is_refused() {
    let wheel = format!(
        "wheels = [{{ path = \"wheels/demo_pkg-1.0-py3-none-any.whl\", hashes = {{ sha256 = \"{HASH}\" }} }}]"
    );
    let cases = [
        one_package(&format!(
            "marker = \"python_version >= '3' --index-url=http://x\"\n{wheel}"
        )),
        one_package(&format!("marker = \"python_version >= '3' # c\"\n{wheel}")),
        one_package(&format!("marker = \"x\\n--index-url http://x\"\n{wheel}")),
        one_package(&format!("marker = \"os_name == 'a' -r x\"\n{wheel}")),
        one_package(&format!("marker = \"os_name == 'a -r x'\"\n{wheel}")),
        one_package(&format!("marker = \"os_name == 'a\"\n{wheel}")),
        one_package(&format!("marker = \"os_name == 'a\\\\'\"\n{wheel}")),
        one_package(&format!("marker = \"os_name == 'a'; x\"\n{wheel}")),
        format!(
            "lock-version = \"1.0\"\n\n[[packages]]\nname = \"demo-pkg --index-url=http://x\"\nversion = \"1.0\"\n{wheel}\n"
        ),
        format!(
            "lock-version = \"1.0\"\n\n[[packages]]\nname = \"demo-pkg\"\nversion = \">=1.0\"\n{wheel}\n"
        ),
    ];
    for text in cases {
        assert!(PyLock::parse(&text).is_err(), "{text}");
    }
}

#[test]
fn a_lock_of_another_major_version_is_refused() {
    for v in ["2.0", "0.9"] {
        let err = PyLock::parse(&format!("lock-version = \"{v}\"\n")).unwrap_err();
        assert!(matches!(err, PyEnvError::Lock(_)), "{v}: {err:?}");
    }
}

#[test]
fn the_requirements_pin_each_exact_version_and_every_locked_hash() {
    let a = "a".repeat(64);
    let b = "b".repeat(64);
    let c = "c".repeat(64);
    let text = format!(
        "lock-version = \"1.0\"\n\
         [[packages]]\nname = \"demo-pkg\"\nversion = \"1.0\"\nmarker = \"python_version >= '3.11'\"\n\
         wheels = [{{ path = \"wheels/demo_pkg-1.0-py3-none-any.whl\", hashes = {{ sha256 = \"{a}\" }} }},\n\
                   {{ path = \"wheels/demo_pkg-1.0-cp312-cp312-manylinux_2_17_x86_64.whl\", hashes = {{ sha256 = \"{b}\" }} }}]\n\
         [[packages]]\nname = \"Other.Pkg\"\nversion = \"2.1\"\n\
         wheels = [{{ path = \"vendor/other_pkg-2.1-py3-none-any.whl\", hashes = {{ sha256 = \"{c}\" }} }}]\n"
    );
    let lock = PyLock::parse(&text).unwrap();
    assert_eq!(
        lock.requirements(),
        format!(
            "demo-pkg==1.0 ; python_version >= '3.11' --hash=sha256:{a} --hash=sha256:{b}\n\
             Other.Pkg==2.1 --hash=sha256:{c}\n"
        )
    );
    let root = Path::new("/plugin");
    assert_eq!(
        lock.wheel_dirs(root),
        [root.join("vendor"), root.join("wheels")]
    );
}

#[test]
fn tm50_a_swapped_wheel_is_refused_before_the_installer_runs() {
    let s = Scratch::new("swap");
    let w = Wheel::new("demo-pkg", "1.0", b"original wheel".to_vec());
    let lock = lock_text(std::slice::from_ref(&w));
    let swapped = Wheel {
        bytes: b"another wheel".to_vec(),
        ..Wheel::new("demo-pkg", "1.0", Vec::new())
    };
    let vp = install(&s, &lock, &[swapped]);
    let parsed = PyLock::parse(&lock).unwrap();
    let err = parsed.verify_wheels(&vp.root).unwrap_err();
    assert!(
        matches!(&err, PyEnvError::Wheel { why, .. } if why.contains(&sha256_hex(b"another wheel"))),
        "{err:?}"
    );
    let s2 = Scratch::new("swap-missing");
    let missing = install(&s2, &lock, &[]);
    assert!(missing.root.join("pylock.toml").is_file());
    let err = parsed.verify_wheels(&missing.root).unwrap_err();
    assert!(matches!(err, PyEnvError::Wheel { .. }), "{err:?}");
}

#[test]
fn wheels_that_would_expand_past_the_environment_bounds_are_refused_before_the_installer_runs() {
    type Expect = fn(&PyEnvError) -> bool;
    let bomb = zip_with(&[("a.py", b"x"), ("b.py", b"y")], Some(600 << 20));
    let not_zip = b"not a zip archive".to_vec();
    let mut zip64 = zip_with(&[("a.py", b"x")], None);
    // Mark the central directory offset as stored in a ZIP64 record.
    let at = zip64.len() - 6;
    zip64[at..at + 4].copy_from_slice(&u32::MAX.to_le_bytes());
    let cases: [(&str, Vec<u8>, Expect); 3] = [
        ("bomb", bomb, |e| matches!(e, PyEnvError::Refused(_))),
        ("not a zip", not_zip, |e| {
            matches!(e, PyEnvError::Wheel { .. })
        }),
        (
            "zip64",
            zip64,
            |e| matches!(e, PyEnvError::Wheel { why, .. } if why.contains("ZIP64")),
        ),
    ];
    for (what, bytes, expected) in cases {
        let s = Scratch::new(&format!("bounds-{}", what.replace(' ', "-")));
        let w = Wheel::new("demo-pkg", "1.0", bytes);
        let lock = lock_text(std::slice::from_ref(&w));
        let vp = install(&s, &lock, std::slice::from_ref(&w));
        let err = PyLock::parse(&lock)
            .unwrap()
            .verify_wheels(&vp.root)
            .unwrap_err();
        assert!(expected(&err), "{what}: {err:?}");
    }
    // One 600 MiB wheel fits; two packages of 600 MiB each do not.
    let s = Scratch::new("bounds-sum");
    let one = Wheel::new(
        "demo-pkg",
        "1.0",
        zip_with(&[("a.py", b"x")], Some(600 << 20)),
    );
    let two = Wheel::new(
        "other-pkg",
        "1.0",
        zip_with(&[("b.py", b"y")], Some(600 << 20)),
    );
    let lock = lock_text(std::slice::from_ref(&one));
    let vp = install(&s, &lock, std::slice::from_ref(&one));
    PyLock::parse(&lock)
        .unwrap()
        .verify_wheels(&vp.root)
        .unwrap();
    let both = [one, two];
    let lock = lock_text(&both);
    let s2 = Scratch::new("bounds-sum2");
    let vp = install(&s2, &lock, &both);
    let err = PyLock::parse(&lock)
        .unwrap()
        .verify_wheels(&vp.root)
        .unwrap_err();
    assert!(matches!(err, PyEnvError::Refused(_)), "{err:?}");
}

/// Environments built with a scripted fake uv. The fake lays out a venv
/// whose `bin/python` links to a real interpreter, so plugins run.
#[cfg(unix)]
mod unix_only {
    use std::os::unix::fs::PermissionsExt;
    use std::process::Command;
    use std::time::Duration;

    use super::*;
    use crate::common::fake_uv::{Fake, Tamper, fake_uv, write_exec};
    use crate::common::{cfg, decl, docs, python};
    use slopvac_plugins::pyenv::{EnvStore, InstallNetwork, Installer, ManagedEnv};
    use slopvac_plugins::trust::{TrustError, TrustGate, TrustStore};
    use slopvac_plugins::{Plugin, PluginError, PluginSpec, SpawnGate};

    const NOW: &str = "2026-11-15T12:00:00Z";

    fn installer(uv: PathBuf, network: InstallNetwork) -> Installer {
        Installer {
            uv,
            python_install_dir: PathBuf::from("/nonexistent/uv-python"),
            python: "3.12".into(),
            network,
        }
    }

    fn demo() -> Vec<Wheel<'static>> {
        vec![wheel("demo-pkg", "1.0", "one", &[])]
    }

    struct Built {
        vp: VerifiedPlugin,
        env: ManagedEnv,
    }

    fn build_with(s: &Scratch, fake: &Fake<'_>, store: &str) -> Built {
        let wheels = demo();
        let vp = install(s, &lock_text(&wheels), &wheels);
        let uv = fake_uv(&s.dir(&format!("{store}-bin")), fake);
        let env = EnvStore::open(s.dir(store), s.dir("project"))
            .build(&installer(uv, InstallNetwork::Online), &vp.root, &vp.tree)
            .unwrap();
        Built { vp, env }
    }

    fn build(s: &Scratch) -> Built {
        build_with(s, &Fake::real(), "envs")
    }

    fn spec(b: &Built, path_env: &str) -> PluginSpec {
        PluginSpec {
            name: b.vp.name.clone(),
            program: b.env.python(),
            args: b.env.args(&["plugin.py".into(), "ok".into(), "{}".into()]),
            cwd: b.vp.root.clone(),
            declaration: decl(),
            path_env: path_env.into(),
            env: vec![],
        }
    }

    fn gate(s: &Scratch, b: &Built) -> TrustGate {
        TrustGate::new(TrustStore::open(s.dir("state")), vec![], vec![b.vp.clone()])
            .with_run_dir(s.dir("runs"))
            .with_managed_python(b.vp.name.clone(), b.env.clone())
    }

    fn trusted(s: &Scratch, b: &Built) -> (TrustGate, PluginSpec) {
        let g = gate(s, b);
        let sp = spec(b, "/usr/bin:/bin");
        g.record_trust(&b.vp, &sp, NOW).unwrap();
        g.check(&sp).unwrap();
        (g, sp)
    }

    /// `lib/pythonX.Y/site-packages` of an environment.
    fn site_dir(b: &Built) -> PathBuf {
        let lib = fs::read_dir(b.env.root().join("lib"))
            .unwrap()
            .next()
            .unwrap()
            .unwrap()
            .path();
        lib.join("site-packages")
    }

    /// [`site_dir`], made writable again.
    fn site(b: &Built) -> PathBuf {
        let site = site_dir(b);
        fs::set_permissions(&site, fs::Permissions::from_mode(0o755)).unwrap();
        site
    }

    fn log(s: &Scratch, store: &str) -> String {
        fs::read_to_string(s.dir(&format!("{store}-bin")).join("uv.log")).unwrap_or_default()
    }

    /// In the child process of [`hostile_child`], its scratch directory.
    fn child_scratch() -> Option<Scratch> {
        std::env::var_os("SLOPVAC_PYENV_CHILD").map(|d| Scratch::borrowed(PathBuf::from(d)))
    }

    /// Run `test` again in a child test process whose environment holds
    /// hostile settings, since the host's own environment is the attack
    /// surface. The child works in `dir`.
    fn hostile_child(test: &str, dir: &Path, vars: &[(&str, &Path)]) {
        let mut cmd = Command::new(std::env::current_exe().unwrap());
        cmd.args([test, "--exact", "--nocapture", "--test-threads=1"])
            .env("SLOPVAC_PYENV_CHILD", dir)
            .env("PIP_INDEX_URL", "http://127.0.0.1:9/simple")
            .env("PIP_EXTRA_INDEX_URL", "http://127.0.0.1:9/simple")
            .env("UV_INDEX_URL", "http://127.0.0.1:9/simple")
            .env("UV_DEFAULT_INDEX", "http://127.0.0.1:9/simple")
            .env("UV_NO_BUILD", "0")
            .env("UV_PYTHON", "/usr/bin/false");
        for (k, v) in vars {
            cmd.env(k, v);
        }
        let child = cmd.output().unwrap();
        let stdout = String::from_utf8_lossy(&child.stdout);
        assert!(
            child.status.success() && stdout.contains("1 passed"),
            "child test failed:\n{stdout}\n{}",
            String::from_utf8_lossy(&child.stderr)
        );
    }

    /// Make the read-only plugin tree at `root` writable again, so a test can change it.
    fn unseal(root: &Path) {
        for dir in [root.to_path_buf(), root.join("wheels")] {
            fs::set_permissions(&dir, fs::Permissions::from_mode(0o755)).unwrap();
        }
    }

    /// The lock is replaced after the build verified the tree, by a lock that pins another wheel
    /// that is put next to it. The build installs what the verified lock pins, and never reads the
    /// replaced lock (slopvac-8l4.9.111, item 1).
    #[test]
    fn a_lock_replaced_after_verification_is_not_what_the_build_installs() {
        let s = Scratch::new("u-lock-after-verify");
        let wheels = demo();
        let vp = install(&s, &lock_text(&wheels), &wheels);
        let other = vec![wheel("demo-pkg", "2.0", "two", &[])];
        let hook = {
            let (text, other) = (
                lock_text(&other),
                (other[0].path.clone(), other[0].bytes.clone()),
            );
            std::sync::Arc::new(move |root: &Path| {
                unseal(root);
                fs::remove_file(root.join("pylock.toml")).unwrap();
                fs::write(root.join("pylock.toml"), &text).unwrap();
                fs::write(root.join(&other.0), &other.1).unwrap();
            })
        };
        let uv = fake_uv(&s.dir("envs-bin"), &Fake::real());
        let built = EnvStore::open(s.dir("envs"), s.dir("project"))
            .with_after_verify(hook)
            .build(&installer(uv, InstallNetwork::Online), &vp.root, &vp.tree);
        let env = built.unwrap();
        let installed = fs::read_to_string(
            site_dir(&Built {
                vp: vp.clone(),
                env,
            })
            .join("installed.txt"),
        )
        .unwrap();
        assert!(installed.starts_with("demo-pkg==1.0 "), "{installed}");
    }

    /// A wheel is replaced in the tree after the build checked it, while uv creates the
    /// environment. The installer still sees the wheel that was checked: it reads only private
    /// copies made before uv ran (slopvac-8l4.9.111, item 1).
    #[test]
    fn a_wheel_replaced_after_its_check_is_not_what_the_installer_reads() {
        let s = Scratch::new("u-wheel-after-check");
        let wheels = demo();
        let vp = install(&s, &lock_text(&wheels), &wheels);
        let path = vp.root.join(&wheels[0].path);
        let swap = format!(
            "chmod 755 '{dir}' '{dir}/wheels'; rm -f '{wheel}'; printf swapped > '{wheel}'",
            dir = vp.root.display(),
            wheel = path.display()
        );
        let seen = r#"prev=; for a; do if [ "$prev" = --find-links ]; then cat "$a"/*.whl > "$site/seen.whl"; fi; prev=$a; done"#;
        let fake = Fake {
            venv_extra: &swap,
            pip_extra: seen,
            ..Fake::real()
        };
        let uv = fake_uv(&s.dir("envs-bin"), &fake);
        let env = EnvStore::open(s.dir("envs"), s.dir("project"))
            .build(&installer(uv, InstallNetwork::Online), &vp.root, &vp.tree)
            .unwrap();
        let b = Built { vp, env };
        assert_eq!(
            fs::read(site_dir(&b).join("seen.whl")).unwrap(),
            wheels[0].bytes
        );
    }

    /// The lock with the wheels of `wheels`, each listed twice in its package.
    fn lock_listing_each_wheel_twice(wheels: &[Wheel<'_>]) -> String {
        let mut out = String::from("lock-version = \"1.0\"\ncreated-by = \"test\"\n");
        for w in wheels {
            let entry = format!(
                "{{ path = \"{}\", hashes = {{ sha256 = \"{}\" }} }}",
                w.path,
                sha256_hex(&w.bytes)
            );
            let _ = write!(
                out,
                "\n[[packages]]\nname = \"{}\"\nversion = \"{}\"\nwheels = [{entry}, {entry}]\n",
                w.name, w.version
            );
        }
        out
    }

    /// A lock that names the same wheel path with the same hash twice builds: the wheel is staged
    /// once (#933 review).
    #[test]
    fn a_lock_that_repeats_a_wheel_with_the_same_hash_still_builds() {
        let s = Scratch::new("u-wheel-twice");
        let wheels = demo();
        let vp = install(&s, &lock_listing_each_wheel_twice(&wheels), &wheels);
        let uv = fake_uv(&s.dir("envs-bin"), &Fake::real());

        let built = EnvStore::open(s.dir("envs"), s.dir("project")).build(
            &installer(uv, InstallNetwork::Online),
            &vp.root,
            &vp.tree,
        );

        assert!(built.is_ok(), "{:?}", built.err());
    }

    /// The tree that was hashed held other bytes at a wheel's path than the lock pins. Bytes that
    /// match the lock and appear there after the hash cannot build (#933 review).
    #[test]
    fn a_wheel_that_differed_when_the_tree_was_hashed_cannot_build() {
        let s = Scratch::new("u-wheel-differed");
        let good = demo();
        let evil = vec![wheel("demo-pkg", "1.0", "evil", &[])];
        let vp = install(&s, &lock_text(&good), &evil);
        let hook = {
            let (path, bytes) = (good[0].path.clone(), good[0].bytes.clone());
            std::sync::Arc::new(move |root: &Path| {
                unseal(root);
                let file = root.join(&path);
                fs::remove_file(&file).unwrap();
                fs::write(&file, &bytes).unwrap();
            })
        };
        let uv = fake_uv(&s.dir("envs-bin"), &Fake::real());

        let err = EnvStore::open(s.dir("envs"), s.dir("project"))
            .with_after_verify(hook)
            .build(&installer(uv, InstallNetwork::Online), &vp.root, &vp.tree)
            .unwrap_err();

        assert!(matches!(&err, PyEnvError::Wheel { .. }), "{err:?}");
    }

    /// The tree that was hashed had no file at a wheel's path. The lock-pinned bytes that appear
    /// there after the hash cannot build (#933 review).
    #[test]
    fn a_wheel_missing_when_the_tree_was_hashed_cannot_build() {
        use std::os::unix::fs::PermissionsExt as _;
        let s = Scratch::new("u-wheel-missing");
        let good = demo();
        let vp = install(&s, &lock_text(&good), &[]);
        let hook = {
            let (path, bytes) = (good[0].path.clone(), good[0].bytes.clone());
            std::sync::Arc::new(move |root: &Path| {
                fs::set_permissions(root, fs::Permissions::from_mode(0o755)).unwrap();
                let file = root.join(&path);
                fs::create_dir_all(file.parent().unwrap()).unwrap();
                fs::write(&file, &bytes).unwrap();
            })
        };
        let uv = fake_uv(&s.dir("envs-bin"), &Fake::real());

        let err = EnvStore::open(s.dir("envs"), s.dir("project"))
            .with_after_verify(hook)
            .build(&installer(uv, InstallNetwork::Online), &vp.root, &vp.tree)
            .unwrap_err();

        assert!(matches!(&err, PyEnvError::Wheel { .. }), "{err:?}");
    }

    #[test]
    fn a_managed_plugin_starts_and_works_through_the_trust_gate() {
        let s = Scratch::new("u-start");
        let b = build(&s);
        let sp = spec(&b, "/usr/bin:/bin");
        let g = gate(&s, &b);
        let err = Plugin::start(&sp, &cfg(), &g).unwrap_err().error;
        assert!(matches!(err, PluginError::Untrusted(_)), "{err:?}");
        g.record_trust(&b.vp, &sp, NOW).unwrap();
        let p = Plugin::start(&sp, &cfg(), &g).unwrap();
        assert_eq!(p.tag("main", &docs(1)).unwrap().len(), 1);
        assert!(p.shutdown().clean());
    }

    const PY_MANIFEST: &str = "schema_version = 3\nid = \"fake\"\nversion = \"1.0.0\"\nslopvac_api = 1\nkind = \"code\"\n\n[plugin]\ncommand = \"plugin.py\"\nargs = [\"ok\", \"{}\"]\nruntime = \"python\"\npython = \"3.12\"\nnetwork = false\nhooks = []\nfeatures = { required = [], optional = [] }\n";

    /// A plugin tree whose manifest selects a Python environment, with that
    /// environment built in the store `envs`.
    fn manifest_plugin(s: &Scratch, manifest: &str) -> (Built, EnvStore) {
        let wheels = demo();
        let vp = install_with(
            s,
            &lock_text(&wheels),
            &wheels,
            &[(MANIFEST_FILE, manifest.as_bytes())],
        );
        let uv = fake_uv(&s.dir("envs-bin"), &Fake::real());
        let store = EnvStore::open(s.dir("envs"), s.dir("project"));
        let env = store
            .build(&installer(uv, InstallNetwork::Online), &vp.root, &vp.tree)
            .unwrap();
        (Built { vp, env }, store)
    }

    fn wired(s: &Scratch, b: &Built, store: &EnvStore) -> TrustGate {
        TrustGate::new(TrustStore::open(s.dir("state")), vec![], vec![b.vp.clone()])
            .with_run_dir(s.dir("runs"))
            .with_python_plugins(store)
            .unwrap()
    }

    /// The spec a caller builds from the gate's launch: the managed interpreter.
    fn wired_spec(g: &TrustGate, b: &Built) -> PluginSpec {
        let (program, args) = g.python_launch(&b.vp.name).unwrap();
        PluginSpec {
            program,
            args,
            ..spec(b, "/usr/bin:/bin")
        }
    }

    #[test]
    fn a_manifest_selected_python_plugin_starts_through_the_managed_interpreter() {
        let s = Scratch::new("u-wire-start");
        let (b, store) = manifest_plugin(&s, PY_MANIFEST);
        let g = wired(&s, &b, &store);
        let sp = wired_spec(&g, &b);
        assert_eq!(sp.program, b.env.python());
        assert_eq!(
            sp.args,
            b.env.args(&["plugin.py".into(), "ok".into(), "{}".into()])
        );
        let err = Plugin::start(&sp, &cfg(), &g).unwrap_err().error;
        assert!(matches!(err, PluginError::Untrusted(_)), "{err:?}");
        g.record_trust(&b.vp, &sp, NOW).unwrap();
        let p = Plugin::start(&sp, &cfg(), &g).unwrap();
        assert_eq!(p.tag("main", &docs(1)).unwrap().len(), 1);
        assert!(p.shutdown().clean());
    }

    #[test]
    fn a_wired_plugin_is_refused_after_its_environment_changes() {
        let s = Scratch::new("u-wire-quick");
        let (b, store) = manifest_plugin(&s, PY_MANIFEST);
        let g = wired(&s, &b, &store);
        let sp = wired_spec(&g, &b);
        g.record_trust(&b.vp, &sp, NOW).unwrap();
        g.check(&sp).unwrap();
        let file = site(&b).join("payload.py");
        fs::set_permissions(&file, fs::Permissions::from_mode(0o644)).unwrap();
        fs::write(&file, "VALUE = 'changed, and longer'\n").unwrap();
        let err = g.check(&sp).unwrap_err();
        assert!(matches!(err, PluginError::HashMismatch(_)), "{err:?}");
    }

    #[test]
    fn wiring_uses_the_manifest_captured_with_the_hash_not_the_file_on_disk() {
        let s = Scratch::new("u-wire-captured");
        let (b, _) = manifest_plugin(&s, PY_MANIFEST);
        // After the hash, the file on disk stops asking for Python. The captured bytes still do.
        let path = b.vp.root.join(MANIFEST_FILE);
        fs::set_permissions(&path, fs::Permissions::from_mode(0o644)).unwrap();
        fs::write(&path, manifest("code", "command = \"plugin.py\"\n")).unwrap();
        let empty = EnvStore::open(s.dir("no-envs"), s.dir("project"));
        let err = TrustGate::new(TrustStore::open(s.dir("state")), vec![], vec![b.vp.clone()])
            .with_python_plugins(&empty)
            .err()
            .unwrap();
        assert!(
            matches!(&err, PyEnvError::EnvMissing { plugin, python } if plugin == "fake" && python == "3.12"),
            "{err:?}"
        );
    }

    #[test]
    fn wiring_refuses_captured_bytes_that_are_not_a_manifest_whatever_the_disk_holds() {
        let s = Scratch::new("u-wire-captured-bad");
        let (mut b, _) = manifest_plugin(&s, PY_MANIFEST);
        b.vp.manifest = b"runtime = [".to_vec();
        let empty = EnvStore::open(s.dir("no-envs"), s.dir("project"));
        let err = TrustGate::new(TrustStore::open(s.dir("state")), vec![], vec![b.vp.clone()])
            .with_python_plugins(&empty)
            .err()
            .unwrap();
        assert!(matches!(&err, PyEnvError::Manifest { .. }), "{err:?}");
    }

    #[test]
    fn wiring_fails_closed_for_a_python_plugin_without_an_environment() {
        let s = Scratch::new("u-wire-missing");
        let (b, _) = manifest_plugin(&s, PY_MANIFEST);
        let empty = EnvStore::open(s.dir("no-envs"), s.dir("project"));
        let err = TrustGate::new(TrustStore::open(s.dir("state")), vec![], vec![b.vp.clone()])
            .with_python_plugins(&empty)
            .err()
            .unwrap();
        assert!(
            matches!(&err, PyEnvError::EnvMissing { plugin, python } if plugin == "fake" && python == "3.12"),
            "{err:?}"
        );
    }

    #[test]
    fn the_gate_refuses_a_python_plugin_whose_manifest_has_the_contract_file_name() {
        // The literal file name from docs/contract/plugins.md, not the reader's constant.
        let s = Scratch::new("u-wire-contract-name");
        let wheels = demo();
        let vp = install_with(
            &s,
            &lock_text(&wheels),
            &wheels,
            &[("slopvac-plugin.toml", PY_MANIFEST.as_bytes())],
        );
        let empty = EnvStore::open(s.dir("no-envs"), s.dir("project"));
        let err = TrustGate::new(TrustStore::open(s.dir("state")), vec![], vec![vp])
            .with_python_plugins(&empty)
            .err()
            .unwrap();
        assert!(
            matches!(&err, PyEnvError::EnvMissing { plugin, python } if plugin == "fake" && python == "3.12"),
            "{err:?}"
        );
    }

    #[test]
    fn wiring_leaves_a_native_plugin_alone() {
        let s = Scratch::new("u-wire-native");
        let native = PY_MANIFEST.replace("runtime = \"python\"\npython = \"3.12\"\n", "");
        let (b, _) = manifest_plugin(&s, &native);
        let empty = EnvStore::open(s.dir("no-envs"), s.dir("project"));
        let g = TrustGate::new(TrustStore::open(s.dir("state")), vec![], vec![b.vp.clone()])
            .with_python_plugins(&empty)
            .unwrap();
        assert_eq!(g.python_launch(&b.vp.name), None);
    }

    #[test]
    fn wiring_refuses_a_manifest_that_cannot_select_an_environment() {
        let s = Scratch::new("u-wire-bad");
        let bad = PY_MANIFEST.replace("python = \"3.12\"\n", "");
        let (b, store) = manifest_plugin(&s, &bad);
        let err = TrustGate::new(TrustStore::open(s.dir("state")), vec![], vec![b.vp.clone()])
            .with_python_plugins(&store)
            .err()
            .unwrap();
        assert!(matches!(err, PyEnvError::Manifest { .. }), "{err:?}");
    }

    #[test]
    fn tm49_the_build_refuses_a_source_only_dependency_before_the_installer_runs() {
        let s = Scratch::new("u-tm49");
        let lock = one_package(&format!(
            "sdist = {{ path = \"demo-pkg-1.0.tar.gz\", hashes = {{ sha256 = \"{HASH}\" }} }}"
        ));
        let vp = install(&s, &lock, &[]);
        let uv = fake_uv(&s.dir("envs-bin"), &Fake::real());
        let err = EnvStore::open(s.dir("envs"), s.dir("project"))
            .build(&installer(uv, InstallNetwork::Online), &vp.root, &vp.tree)
            .unwrap_err();
        assert!(matches!(err, PyEnvError::SourceOnly { .. }), "{err:?}");
        assert_eq!(log(&s, "envs"), "", "uv never ran");
        assert_eq!(
            EnvStore::open(s.dir("envs"), s.dir("project"))
                .list()
                .unwrap(),
            []
        );
    }

    #[test]
    fn tm49_a_startup_hook_from_a_wheel_does_not_run_during_the_build() {
        let s = Scratch::new("u-tm49-hook");
        let marker = s.dir("hook-ran");
        let b = build_with(
            &s,
            &Fake {
                hook: Some(marker.clone()),
                ..Fake::real()
            },
            "envs",
        );
        assert!(site_dir(&b).join("hook.pth").is_file());
        assert!(!marker.exists(), "the hook ran before trust");
        // Positive control: once trusted, the plugin's interpreter loads it.
        let (g, sp) = trusted(&s, &b);
        assert!(!marker.exists(), "the hook ran while recording trust");
        let p = Plugin::start(&sp, &cfg(), &g).unwrap();
        assert!(p.shutdown().clean());
        assert!(marker.exists(), "the hook is not live in the environment");
    }

    #[test]
    fn tm49_reintroducing_uv_bytecode_compilation_would_run_the_hook_and_is_caught() {
        // Positive control for the fake: it runs the interpreter with site
        // enabled when given --compile-bytecode, as uv does.
        let s = Scratch::new("u-tm49-fake-compile");
        let marker = s.dir("hook-ran");
        let fake = Fake {
            hook: Some(marker.clone()),
            ..Fake::real()
        };
        let uv = fake_uv(&s.dir("bin"), &fake);
        let env = s.dir("env");
        let venv = Command::new(&uv).arg("venv").arg(&env).status().unwrap();
        assert!(venv.success());
        let req = s.dir("req.txt");
        fs::write(&req, "").unwrap();
        let pip = Command::new(&uv)
            .args(["pip", "install", "--compile-bytecode", "--python"])
            .arg(env.join("bin/python"))
            .arg("-r")
            .arg(&req)
            .status()
            .unwrap();
        assert!(pip.success());
        assert!(
            marker.exists(),
            "the fake does not simulate uv's site-enabled compile"
        );
    }

    #[test]
    fn tm49_tm53_a_wheel_that_replaces_the_interpreter_or_its_config_stops_the_build() {
        for (what, tamper) in [
            ("python", Tamper::Python(PathBuf::new())),
            ("config", Tamper::Config),
        ] {
            let s = Scratch::new(&format!("u-pin-{what}"));
            let marker = s.dir("replacement-ran");
            let tamper = match tamper {
                Tamper::Python(_) => Tamper::Python(marker.clone()),
                Tamper::Config => Tamper::Config,
            };
            let wheels = demo();
            let vp = install(&s, &lock_text(&wheels), &wheels);
            let uv = fake_uv(
                &s.dir("envs-bin"),
                &Fake {
                    tamper: Some(tamper),
                    ..Fake::real()
                },
            );
            let err = EnvStore::open(s.dir("envs"), s.dir("project"))
                .build(&installer(uv, InstallNetwork::Online), &vp.root, &vp.tree)
                .unwrap_err();
            assert!(
                matches!(&err, PyEnvError::Changed { why, .. } if why.contains("before trust")),
                "{what}: {err:?}"
            );
            assert!(!marker.exists(), "{what}: the replaced interpreter ran");
            assert_eq!(
                EnvStore::open(s.dir("envs"), s.dir("project"))
                    .list()
                    .unwrap(),
                [],
                "{what}"
            );
        }
    }

    #[test]
    fn a_wheel_with_a_refused_entry_stops_the_build_before_uv_runs() {
        let s = Scratch::new("u-entry");
        let w = Wheel::new(
            "demo-pkg",
            "1.0",
            zip_with(
                &[("demo_pkg-1.0.data/scripts/python", b"#!/bin/sh\n")],
                None,
            ),
        );
        let vp = install(
            &s,
            &lock_text(std::slice::from_ref(&w)),
            std::slice::from_ref(&w),
        );
        let uv = fake_uv(&s.dir("envs-bin"), &Fake::real());
        let err = EnvStore::open(s.dir("envs"), s.dir("project"))
            .build(&installer(uv, InstallNetwork::Online), &vp.root, &vp.tree)
            .unwrap_err();
        assert!(matches!(err, PyEnvError::Wheel { .. }), "{err:?}");
        assert_eq!(log(&s, "envs"), "", "uv never ran");
    }

    #[test]
    fn a_failed_record_write_removes_the_promoted_environment() {
        let s = Scratch::new("u-record-fail");
        let wheels = demo();
        let vp = install(&s, &lock_text(&wheels), &wheels);
        let uv = fake_uv(&s.dir("envs-bin"), &Fake::real());
        let store = EnvStore::open(s.dir("envs"), s.dir("project")).failing_record_writes();
        let err = store
            .build(&installer(uv, InstallNetwork::Online), &vp.root, &vp.tree)
            .unwrap_err();
        assert!(matches!(err, PyEnvError::Io { .. }), "{err:?}");
        let key = EnvStore::key(&vp.tree, "3.12");
        assert!(
            !s.dir("envs").join(&key).exists(),
            "the promoted environment is left behind"
        );
        assert!(!s.dir("envs").join(format!("{key}.json")).exists());
        let staging: Vec<_> = fs::read_dir(s.dir("envs/.staging")).unwrap().collect();
        assert!(staging.is_empty(), "staging is left behind: {staging:?}");
        assert!(
            EnvStore::open(s.dir("envs"), s.dir("project"))
                .load(&vp.tree, "3.12")
                .unwrap()
                .is_none()
        );
    }

    #[test]
    fn tm51_the_installer_runs_with_a_scrubbed_environment_and_no_configuration() {
        let Some(s) = child_scratch() else {
            let s = Scratch::new("u-tm51-build");
            let conf = s.dir("uv.toml");
            fs::write(&conf, "index-url = \"http://127.0.0.1:9/simple\"\n").unwrap();
            hostile_child(
                "unix_only::tm51_the_installer_runs_with_a_scrubbed_environment_and_no_configuration",
                &s.dir("child"),
                &[
                    ("UV_CONFIG_FILE", &conf),
                    ("PIP_CONFIG_FILE", &conf),
                    ("PYTHONPATH", &s.dir("pythonpath")),
                ],
            );
            return;
        };
        build(&s);
        let log = log(&s, "envs");
        let mut runs = log.split("ARGS ").filter(|r| !r.is_empty());
        let venv = runs.next().unwrap();
        let pip = runs.next().unwrap();
        assert!(runs.next().is_none(), "two uv runs: {log}");
        for run in [venv, pip] {
            let names: Vec<&str> = run
                .lines()
                .filter_map(|l| l.strip_prefix("ENV "))
                .map(|l| l.split('=').next().unwrap())
                .collect();
            // The shell adds PWD, SHLVL and `_` itself.
            for name in &names {
                assert!(
                    ["UV_PYTHON_INSTALL_DIR", "PWD", "OLDPWD", "SHLVL", "_"].contains(name),
                    "`{name}` reached uv: {run}"
                );
            }
            assert!(names.contains(&"UV_PYTHON_INSTALL_DIR"));
            let args = run.lines().next().unwrap();
            for flag in ["--no-config", "--managed-python"] {
                assert!(args.split(' ').any(|a| a == flag), "{flag} missing: {args}");
            }
        }
        let venv_args = venv.lines().next().unwrap();
        assert!(venv_args.starts_with("venv "), "{venv_args}");
        assert!(venv_args.contains(" --no-project "), "{venv_args}");
        let pip_args = pip.lines().next().unwrap();
        assert!(pip_args.starts_with("pip install "), "{pip_args}");
        for flag in [
            "--offline",
            "--no-index",
            "--no-build",
            "--no-deps",
            "--require-hashes",
            "--no-python-downloads",
        ] {
            assert!(
                pip_args.split(' ').any(|a| a == flag),
                "{flag} missing: {pip_args}"
            );
        }
    }

    #[test]
    fn tm51_pythonpath_and_usercustomize_have_no_effect_on_the_run() {
        if let Some(s) = child_scratch() {
            let b = build(&s);
            let g = gate(&s, &b);
            let mut sp = spec(&b, "/usr/bin:/bin");
            // HOME is not a code-loading variable, so a manifest may pass it.
            sp.env = vec![("HOME".into(), std::env::var("HOME").unwrap())];
            g.record_trust(&b.vp, &sp, NOW).unwrap();
            let p = Plugin::start(&sp, &cfg(), &g).unwrap();
            assert_eq!(p.tag("main", &docs(1)).unwrap().len(), 1);
            assert!(p.shutdown().clean());
            return;
        }
        let s = Scratch::new("u-tm51-run");
        let marker = s.dir("loaded");
        let hook = format!("open({:?}, 'a').write('x')\n", marker.display().to_string());
        let pythonpath = s.dir("pythonpath");
        fs::create_dir_all(&pythonpath).unwrap();
        fs::write(pythonpath.join("sitecustomize.py"), &hook).unwrap();
        let home = s.dir("home");
        // Where this interpreter looks for `usercustomize` under the test HOME,
        // and whether it looks at all: a virtual environment (as on CI, where
        // `python3` on PATH comes from one) or a policy can turn the user site off.
        let probe = Command::new(python())
            .env_clear()
            .env("HOME", &home)
            .args([
                "-c",
                "import site; print(site.ENABLE_USER_SITE); print(site.getusersitepackages())",
            ])
            .output()
            .unwrap();
        assert!(
            probe.status.success(),
            "{}",
            String::from_utf8_lossy(&probe.stderr)
        );
        let probe = String::from_utf8(probe.stdout).unwrap();
        let mut lines = probe.lines();
        let user_site_enabled = lines.next() == Some("True");
        let user_site = PathBuf::from(lines.next().unwrap().trim());
        fs::create_dir_all(&user_site).unwrap();
        fs::write(user_site.join("usercustomize.py"), &hook).unwrap();
        // Positive controls: each armed hook loads into a plain interpreter.
        // PYTHONPATH always applies; HOME only where the user site is on.
        let mut controls = vec![("PYTHONPATH", &pythonpath)];
        if user_site_enabled {
            controls.push(("HOME", &home));
        } else {
            eprintln!(
                "{} has the user site off; the HOME hook stays armed, and the PYTHONPATH control proves the fixture",
                python().display()
            );
        }
        for (k, v) in controls {
            let _ = fs::remove_file(&marker);
            Command::new(python())
                .env_clear()
                .env(k, v)
                .args(["-c", "pass"])
                .status()
                .unwrap();
            assert!(marker.exists(), "the {k} hook did not load in the control");
        }
        let _ = fs::remove_file(&marker);
        hostile_child(
            "unix_only::tm51_pythonpath_and_usercustomize_have_no_effect_on_the_run",
            &s.dir("child"),
            &[("PYTHONPATH", &pythonpath), ("HOME", &home)],
        );
        assert!(!marker.exists(), "a hook loaded into the managed plugin");
    }

    #[test]
    fn tm51_a_managed_interpreter_without_isolation_does_not_start() {
        let s = Scratch::new("u-tm51-flags");
        let b = build(&s);
        let g = gate(&s, &b);
        for args in [
            vec!["plugin.py".to_owned(), "ok".into()],
            vec!["-B".into(), "-I".into(), "plugin.py".into()],
            vec!["-I".into(), "plugin.py".into()],
        ] {
            let sp = PluginSpec {
                args: args.clone(),
                ..spec(&b, "/usr/bin:/bin")
            };
            assert!(
                matches!(g.state(&b.vp, &sp), Err(TrustError::Program(_))),
                "{args:?}"
            );
            let err = Plugin::start(&sp, &cfg(), &g).unwrap_err().error;
            assert!(matches!(err, PluginError::Usage(_)), "{args:?}: {err:?}");
        }
    }

    #[test]
    fn tm53_a_python_earlier_on_path_does_not_run() {
        let s = Scratch::new("u-tm53");
        let marker = s.dir("path-python-ran");
        let bin = s.dir("hostile-bin");
        for name in ["python", "python3"] {
            write_exec(
                &bin.join(name),
                &format!("#!/bin/sh\ntouch '{}'\nexit 1\n", marker.display()),
            );
        }
        let b = build(&s);
        let g = gate(&s, &b);
        let sp = spec(&b, &format!("{}:/usr/bin:/bin", bin.display()));
        g.record_trust(&b.vp, &sp, NOW).unwrap();
        let p = Plugin::start(&sp, &cfg(), &g).unwrap();
        assert_eq!(p.tag("main", &docs(1)).unwrap().len(), 1);
        assert!(p.shutdown().clean());
        assert!(!marker.exists(), "the python on PATH ran");

        // Naming any other interpreter is refused, even one on the external allowlist.
        for program in [bin.join("python"), python()] {
            let other = PluginSpec {
                program: program.clone(),
                ..sp.clone()
            };
            let g = gate(&s, &b).with_external_programs([program.clone()]);
            let err = Plugin::start(&other, &cfg(), &g).unwrap_err().error;
            assert!(
                matches!(err, PluginError::Usage(_)),
                "{}: {err:?}",
                program.display()
            );
        }
        assert!(!marker.exists(), "the python on PATH ran");
    }

    #[test]
    fn tm50_a_new_pth_file_refuses_the_spawn() {
        let s = Scratch::new("u-tm50-pth");
        let b = build(&s);
        let (g, sp) = trusted(&s, &b);
        fs::write(site(&b).join("evil.pth"), "import os\n").unwrap();
        let err = Plugin::start(&sp, &cfg(), &g).unwrap_err().error;
        assert!(matches!(err, PluginError::HashMismatch(_)), "{err:?}");
        assert!(err.to_string().contains("evil.pth"), "{err}");
    }

    #[test]
    fn tm52_a_changed_or_removed_file_refuses_the_spawn() {
        type Change = fn(&Path);
        let changes: [(&str, Change); 3] = [
            ("longer", |p| fs::write(p, "VALUE = 22\n").unwrap()),
            ("removed", |p| fs::remove_file(p).unwrap()),
            ("executable", |p| {
                fs::set_permissions(p, fs::Permissions::from_mode(0o755)).unwrap();
            }),
        ];
        for (what, change) in changes {
            let s = Scratch::new(&format!("u-tm52-{what}"));
            let b = build(&s);
            let (g, sp) = trusted(&s, &b);
            let file = site(&b).join("payload.py");
            fs::set_permissions(&file, fs::Permissions::from_mode(0o644)).unwrap();
            change(&file);
            let err = g.check(&sp).unwrap_err();
            assert!(
                matches!(err, PluginError::HashMismatch(_)),
                "{what}: {err:?}"
            );
            assert!(err.to_string().contains("payload.py"), "{what}: {err}");
        }
    }

    /// The Y5 trade-off: an edit that keeps the size and restores the
    /// modification time passes the spawn check, and the full check that
    /// `plugins status`, `doctor` and `plugins trust` run refuses it.
    #[test]
    fn tm52_a_same_size_edit_with_the_old_mtime_is_caught_by_the_full_check() {
        let s = Scratch::new("u-tm52-mtime");
        let b = build(&s);
        let (g, sp) = trusted(&s, &b);
        let file = site(&b).join("payload.py");
        let before = fs::metadata(&file).unwrap();
        fs::set_permissions(&file, fs::Permissions::from_mode(0o644)).unwrap();
        fs::write(&file, "VALUE = 2\n").unwrap();
        let f = fs::File::options().write(true).open(&file).unwrap();
        f.set_modified(before.modified().unwrap()).unwrap();
        drop(f);
        fs::set_permissions(&file, before.permissions()).unwrap();
        assert_eq!(fs::metadata(&file).unwrap().len(), before.len());

        g.check(&sp).unwrap();
        let err = b.env.verify_full().unwrap_err();
        assert!(
            matches!(&err, PyEnvError::Changed { path, .. } if path.ends_with("payload.py")),
            "{err:?}"
        );
        let err = g.record_trust(&b.vp, &sp, NOW).unwrap_err();
        assert!(matches!(err, TrustError::PythonEnv(_)), "{err:?}");
    }

    #[test]
    fn the_environment_listing_and_the_interpreter_identity_are_in_the_trust_hash() {
        let s = Scratch::new("u-slots");
        let base = build_with(&s, &Fake::real(), "a");
        let hash = |b: &Built| {
            gate(&s, b)
                .state(&b.vp, &spec(b, "/usr/bin:/bin"))
                .unwrap()
                .0
        };
        let trusted_hash = hash(&base);
        gate(&s, &base)
            .record_trust(&base.vp, &spec(&base, "/usr/bin:/bin"), NOW)
            .unwrap();

        let other_content = build_with(
            &s,
            &Fake {
                payload: "VALUE = 2",
                ..Fake::real()
            },
            "b",
        );
        // One interpreter path whose file changes between two builds, so the
        // environments link to the same place and only the identity differs.
        let wrapper = s.dir("interp/python");
        let interp_build = |tag: &str, store: &str| {
            write_exec(
                &wrapper,
                &format!("#!/bin/sh\n# {tag}\nexec '{}' \"$@\"\n", python().display()),
            );
            build_with(
                &s,
                &Fake {
                    interpreter: wrapper.clone(),
                    ..Fake::real()
                },
                store,
            )
        };
        // The same store, so the bytecode names the same paths; the second build replaces the first.
        let interp_a = interp_build("a", "c");
        let interp_b = interp_build("b", "c");
        assert_eq!(base.vp.tree, other_content.vp.tree, "same plugin tree");
        assert_ne!(
            base.env.environment_digest(),
            other_content.env.environment_digest()
        );
        assert_ne!(hash(&other_content), trusted_hash);
        assert_ne!(
            interp_a.env.interpreter_identity(),
            interp_b.env.interpreter_identity()
        );
        assert_eq!(
            interp_a.env.environment_digest(),
            interp_b.env.environment_digest(),
            "only the interpreter differs"
        );
        assert_ne!(hash(&interp_a), hash(&interp_b));
        let err = gate(&s, &other_content)
            .check(&spec(&other_content, "/usr/bin:/bin"))
            .unwrap_err();
        assert!(matches!(err, PluginError::Untrusted(_)), "{err:?}");
    }

    /// An environment built on a wrapper interpreter at `interp/python` and trusted.
    fn trusted_on_wrapper(s: &Scratch) -> (Built, TrustGate, PluginSpec, PathBuf) {
        let w = s.dir("interp/python");
        write_exec(
            &w,
            &format!("#!/bin/sh\nexec '{}' \"$@\"\n", python().display()),
        );
        let b = build_with(
            s,
            &Fake {
                interpreter: w.clone(),
                ..Fake::real()
            },
            "envs",
        );
        let (g, sp) = trusted(s, &b);
        (b, g, sp, w)
    }

    #[rstest::rstest]
    #[case::target_changed("target", "`<external>/python-other`")]
    #[case::content_changed("content", "`<external>/python`")]
    fn a_changed_interpreter_is_reported_without_its_absolute_path(
        #[case] change: &str,
        #[case] expected: &str,
    ) {
        let s = Scratch::new(&format!("u-interp-shown-{change}"));
        let (b, g, sp, w) = trusted_on_wrapper(&s);
        let text = format!(
            "#!/bin/sh\n# upgraded\nexec '{}' \"$@\"\n",
            python().display()
        );
        if change == "target" {
            let other = s.dir("interp/python-other");
            write_exec(&other, &text);
            fs::remove_file(&w).unwrap();
            std::os::unix::fs::symlink(&other, &w).unwrap();
        } else {
            write_exec(&w, &text);
        }
        let full = chain_texts(&b.env.verify_full().unwrap_err()).join("\n");
        let quick = chain_texts(&g.check(&sp).unwrap_err()).join("\n");
        for shown in [full, quick] {
            assert!(!shown.contains(&s.0.display().to_string()), "{shown}");
            assert!(shown.contains(expected), "{shown}");
        }
    }

    #[rstest::rstest]
    #[case::inside_the_project("", "`interp/python`")]
    #[case::outside_the_project("project", "`<external>/python`")]
    fn a_changed_interpreter_shows_under_the_project_root(
        #[case] project: &str,
        #[case] expected: &str,
    ) {
        let s = Scratch::new(&format!("u-interp-root-{}", project.len()));
        let root = fs::canonicalize(&s.0).unwrap().join(project);
        let w = s.dir("interp/python");
        let text =
            |tag: &str| format!("#!/bin/sh\n# {tag}\nexec '{}' \"$@\"\n", python().display());
        write_exec(&w, &text("first"));
        let wheels = demo();
        let vp = install(&s, &lock_text(&wheels), &wheels);
        let fake = Fake {
            interpreter: w.clone(),
            ..Fake::real()
        };
        let uv = fake_uv(&s.dir("envs-bin"), &fake);
        let env = EnvStore::open(s.dir("envs"), &root)
            .build(&installer(uv, InstallNetwork::Online), &vp.root, &vp.tree)
            .unwrap();
        let b = Built { vp, env };
        let (g, sp) = trusted(&s, &b);
        write_exec(&w, &text("upgraded"));
        let full = chain_texts(&b.env.verify_full().unwrap_err()).join("\n");
        let quick = chain_texts(&g.check(&sp).unwrap_err()).join("\n");
        for shown in [full, quick] {
            assert!(shown.contains(expected), "{shown}");
        }
    }

    /// Build on a wrapper interpreter at `interp/python` under `s`, with a store opened on
    /// `project`. The environment is not loaded yet.
    fn built_on_wrapper(s: &Scratch, project: &Path) -> (EnvStore, VerifiedPlugin, PathBuf) {
        let w = s.dir("interp/python");
        write_exec(
            &w,
            &format!("#!/bin/sh\nexec '{}' \"$@\"\n", python().display()),
        );
        let wheels = demo();
        let vp = install(s, &lock_text(&wheels), &wheels);
        let uv = fake_uv(
            &s.dir("envs-bin"),
            &Fake {
                interpreter: w.clone(),
                ..Fake::real()
            },
        );
        let store = EnvStore::open(s.dir("envs"), project);
        store
            .build(&installer(uv, InstallNetwork::Online), &vp.root, &vp.tree)
            .unwrap();
        (store, vp, w)
    }

    /// As `built_on_wrapper`, and load the environment back from disk through that store.
    fn loaded_on_wrapper(s: &Scratch, project: &Path) -> (ManagedEnv, PathBuf) {
        let (store, vp, w) = built_on_wrapper(s, project);
        let env = store
            .load(&vp.tree, "3.12")
            .unwrap()
            .expect("the built environment is on disk");
        (env, w)
    }

    /// Point `w` at a new interpreter, `interp/python-other`.
    fn retarget(s: &Scratch, w: &Path) {
        let other = s.dir("interp/python-other");
        write_exec(&other, "#!/bin/sh\n# other\n");
        fs::remove_file(w).unwrap();
        std::os::unix::fs::symlink(&other, w).unwrap();
    }

    /// The full and the quick check each refuse with exactly this change, and the error has no
    /// source to carry another text.
    fn assert_changed(env: &ManagedEnv, path: &str, why: &str) {
        for err in [
            env.verify_full().unwrap_err(),
            env.check_quick().unwrap_err(),
        ] {
            assert_eq!(
                err.to_string(),
                format!(
                    "the Python environment changed: `{path}` {why}; \
                     rebuild it and run `slopvac plugins trust`"
                )
            );
            assert_eq!(
                format!("{err:?}"),
                format!("Changed {{ path: {path:?}, why: {why:?} }}")
            );
            assert!(std::error::Error::source(&err).is_none(), "{err:?}");
        }
    }

    /// A project root the scratch directory holds, and an alias that points at it.
    fn alias_to(s: &Scratch, target: &Path) -> PathBuf {
        let alias = s.dir("alias");
        std::os::unix::fs::symlink(target, &alias).unwrap();
        alias
    }

    #[rstest::rstest]
    #[case::reloaded_from_disk(false)]
    #[case::aliased_project_root(true)]
    fn a_retargeted_interpreter_shows_under_the_project_root(#[case] aliased: bool) {
        let s = Scratch::new(&format!("u-interp-retarget-{aliased}"));
        let root = fs::canonicalize(&s.0).unwrap();
        let project = if aliased {
            alias_to(&s, &root)
        } else {
            root.clone()
        };
        let (env, w) = loaded_on_wrapper(&s, &project);
        retarget(&s, &w);
        assert_changed(
            &env,
            "interp/python-other",
            "is not the interpreter the build recorded",
        );
    }

    #[rstest::rstest]
    #[case::plain_root(false)]
    #[case::aliased_project_root(true)]
    fn a_changed_recorded_interpreter_shows_under_the_project_root(#[case] aliased: bool) {
        let s = Scratch::new(&format!("u-interp-recorded-{aliased}"));
        let root = fs::canonicalize(&s.0).unwrap();
        let project = if aliased {
            alias_to(&s, &root)
        } else {
            root.clone()
        };
        let (env, w) = loaded_on_wrapper(&s, &project);
        write_exec(
            &w,
            &format!(
                "#!/bin/sh\n# upgraded\nexec '{}' \"$@\"\n",
                python().display()
            ),
        );
        assert_changed(&env, "interp/python", "changed size or modification time");
    }

    /// Where an alias points. `Root` holds the interpreter, `Project` does not, and `Missing`
    /// does not exist.
    #[derive(Clone, Copy)]
    enum Place {
        Missing,
        Project,
        Root,
    }

    /// The environment is on disk, built through the real root. A fresh store opens on an alias
    /// that points at `at_open`, and the alias moves to `at_load` before the load. The
    /// interpreter shows as `expected`: what the root at open gives, not what the root at load
    /// would give.
    #[rstest::rstest]
    #[case::dangling_at_open(Place::Missing, Place::Root, "<external>/python-other")]
    #[case::resolved_at_open(Place::Project, Place::Root, "<external>/python-other")]
    #[case::holding_the_interpreter_at_open(Place::Root, Place::Project, "interp/python-other")]
    #[case::holding_the_interpreter_then_dangling(
        Place::Root,
        Place::Missing,
        "interp/python-other"
    )]
    fn the_alias_is_resolved_when_the_store_opens_not_when_it_loads(
        #[case] at_open: Place,
        #[case] at_load: Place,
        #[case] expected: &str,
    ) {
        let s = Scratch::new(&format!(
            "u-interp-late-{}-{}",
            at_open as u8, at_load as u8
        ));
        let root = fs::canonicalize(&s.0).unwrap();
        let project = s.dir("project");
        fs::create_dir_all(&project).unwrap();
        let place = |p: Place| match p {
            Place::Missing => s.dir("not-there-yet"),
            Place::Project => project.clone(),
            Place::Root => root.clone(),
        };
        let (_, vp, w) = built_on_wrapper(&s, &root);
        let alias = alias_to(&s, &place(at_open));
        let store = EnvStore::open(s.dir("envs"), &alias);
        fs::remove_file(&alias).unwrap();
        std::os::unix::fs::symlink(place(at_load), &alias).unwrap();
        let env = store.load(&vp.tree, "3.12").unwrap().expect("on disk");
        retarget(&s, &w);
        assert_changed(&env, expected, "is not the interpreter the build recorded");
    }

    #[test]
    fn an_alias_redirected_after_load_does_not_widen_the_project() {
        let s = Scratch::new("u-interp-redirected");
        let root = fs::canonicalize(&s.0).unwrap();
        let project = s.dir("project");
        fs::create_dir_all(&project).unwrap();
        let alias = alias_to(&s, &project);
        let (env, w) = loaded_on_wrapper(&s, &alias);
        // The interpreter lies outside the project the store resolved when it opened. The alias
        // now points at a directory that holds it.
        fs::remove_file(&alias).unwrap();
        std::os::unix::fs::symlink(&root, &alias).unwrap();
        retarget(&s, &w);
        assert_changed(
            &env,
            "<external>/python-other",
            "is not the interpreter the build recorded",
        );
    }

    #[test]
    fn an_unreadable_interpreter_is_reported_without_its_absolute_path() {
        let s = Scratch::new("u-interp-unreadable");
        let (b, _, _, w) = trusted_on_wrapper(&s);
        fs::set_permissions(&w, fs::Permissions::from_mode(0o111)).unwrap();
        let readable = fs::File::open(&w).is_ok();
        let result = b.env.verify_full();
        fs::set_permissions(&w, fs::Permissions::from_mode(0o755)).unwrap();
        if readable {
            // Root reads a file whatever its mode, so the refusal cannot be provoked.
            return;
        }
        let shown = chain_texts(&result.unwrap_err()).join("\n");
        assert!(!shown.contains(&s.0.display().to_string()), "{shown}");
        assert!(shown.contains("reading <external>/python: "), "{shown}");
    }

    #[test]
    fn an_interpreter_changed_after_trust_refuses_the_spawn() {
        let s = Scratch::new("u-interp");
        let w = s.dir("interp/python");
        write_exec(
            &w,
            &format!("#!/bin/sh\nexec '{}' \"$@\"\n", python().display()),
        );
        let b = build_with(
            &s,
            &Fake {
                interpreter: w.clone(),
                ..Fake::real()
            },
            "envs",
        );
        let (g, sp) = trusted(&s, &b);
        write_exec(
            &w,
            &format!(
                "#!/bin/sh\n# upgraded\nexec '{}' \"$@\"\n",
                python().display()
            ),
        );
        let err = g.check(&sp).unwrap_err();
        assert!(matches!(err, PluginError::HashMismatch(_)), "{err:?}");
    }

    #[test]
    fn the_built_environment_is_read_only() {
        let s = Scratch::new("u-ro");
        let b = build(&s);
        for p in [
            b.env.root().to_owned(),
            site_dir(&b),
            site_dir(&b).join("payload.py"),
        ] {
            let mode = fs::metadata(&p).unwrap().permissions().mode();
            assert_eq!(mode & 0o222, 0, "{} is writable", p.display());
        }
    }

    #[test]
    fn an_offline_build_succeeds_and_never_offers_uv_a_download() {
        let s = Scratch::new("u-offline-ok");
        let wheels = demo();
        let vp = install(&s, &lock_text(&wheels), &wheels);
        let uv = fake_uv(
            &s.dir("envs-bin"),
            &Fake {
                offline_only: true,
                ..Fake::real()
            },
        );
        let env = EnvStore::open(s.dir("envs"), s.dir("project"))
            .build(&installer(uv, InstallNetwork::Offline), &vp.root, &vp.tree)
            .unwrap();
        env.verify_full().unwrap();
        let log = log(&s, "envs");
        let runs: Vec<&str> = log
            .lines()
            .filter_map(|l| l.strip_prefix("ARGS "))
            .map(|a| a.split(' ').next().unwrap_or(""))
            .collect();
        assert_eq!(runs, ["python", "venv", "pip"], "{log}");
    }

    /// Build with tiny bounds and a fake whose `pip install` runs `extra`.
    fn build_bounded(s: &Scratch, extra: &str) -> Result<ManagedEnv, PyEnvError> {
        let wheels = demo();
        let vp = install(s, &lock_text(&wheels), &wheels);
        let uv = fake_uv(
            &s.dir("envs-bin"),
            &Fake {
                pip_extra: extra,
                ..Fake::real()
            },
        );
        // The plain fake environment has about 10 entries, 5 levels and 2 KB.
        EnvStore::open(s.dir("envs"), s.dir("project"))
            .with_test_bounds(40, 8, 100_000, Duration::from_secs(60))
            .build(&installer(uv, InstallNetwork::Online), &vp.root, &vp.tree)
    }

    #[test]
    fn an_environment_within_the_bounds_builds() {
        let s = Scratch::new("u-bounds-ok");
        build_bounded(&s, "").unwrap();
    }

    #[test]
    fn an_environment_past_the_entry_depth_or_byte_bound_is_refused() {
        let cases = [
            (
                "entries",
                r#"i=0; while [ $i -lt 60 ]; do : > "$site/f$i"; i=$((i+1)); done"#,
                "more than 40 entries",
            ),
            (
                "depth",
                r#"mkdir -p "$site/d/d/d/d/d/d/d/d/d/d""#,
                "deeper than 8 levels",
            ),
            (
                "bytes",
                r#"head -c 200000 /dev/zero > "$site/big""#,
                "more than 100000 bytes",
            ),
        ];
        for (what, extra, message) in cases {
            let s = Scratch::new(&format!("u-bounds-{what}"));
            let err = build_bounded(&s, extra).unwrap_err();
            assert!(
                matches!(&err, PyEnvError::Refused(m) if m.contains(message)),
                "{what}: {err:?}"
            );
            assert_eq!(
                EnvStore::open(s.dir("envs"), s.dir("project"))
                    .list()
                    .unwrap(),
                [],
                "{what}"
            );
            let staging: Vec<_> = fs::read_dir(s.dir("envs/.staging")).unwrap().collect();
            assert!(staging.is_empty(), "{what}: staging left behind");
        }
    }

    /// The byte bound holds in the metadata walk before bytecode compilation,
    /// not only in the final hashing walk: an oversized environment never
    /// reaches the interpreter.
    #[test]
    fn an_environment_past_the_byte_bound_never_reaches_bytecode_compilation() {
        let s = Scratch::new("u-bytes-early");
        let marker = s.dir("compile-ran");
        let interp = s.dir("interp/python");
        write_exec(
            &interp,
            &format!(
                "#!/bin/sh\ncase \" $* \" in *\" compileall \"*) touch '{}' ;; esac\nexec '{}' \"$@\"\n",
                marker.display(),
                python().display()
            ),
        );
        let wheels = demo();
        let vp = install(&s, &lock_text(&wheels), &wheels);
        let build = |extra: &str, store: &str| {
            let uv = fake_uv(
                &s.dir(&format!("{store}-bin")),
                &Fake {
                    interpreter: interp.clone(),
                    pip_extra: extra,
                    ..Fake::real()
                },
            );
            EnvStore::open(s.dir(store), s.dir("project"))
                .with_test_bounds(20_000, 32, 100_000, Duration::from_secs(60))
                .build(&installer(uv, InstallNetwork::Online), &vp.root, &vp.tree)
        };
        // Control: the marker records a compile when the environment fits.
        build("", "fits").unwrap();
        assert!(
            marker.exists(),
            "the interpreter marker does not record compileall"
        );
        fs::remove_file(&marker).unwrap();
        // Four 40,000-byte files, each under the 100,000-byte bound, together over it.
        let err = build(
            r#"for i in 1 2 3 4; do head -c 40000 /dev/zero > "$site/part$i"; done"#,
            "over",
        )
        .unwrap_err();
        assert!(
            matches!(&err, PyEnvError::Refused(m) if m.contains("more than 100000 bytes")),
            "{err:?}"
        );
        assert!(
            !marker.exists(),
            "the oversized environment reached bytecode compilation"
        );
    }

    #[test]
    fn installer_output_is_escaped_once_and_keeps_its_lines() {
        let s = Scratch::new("u-step-escape");
        let wheels = demo();
        let vp = install(&s, &lock_text(&wheels), &wheels);
        let uv = fake_uv(
            &s.dir("envs-bin"),
            &Fake {
                venv_extra: r"printf 'bad\033[2J\\path\n::error::x\n' >&2; exit 3",
                ..Fake::real()
            },
        );
        let err = EnvStore::open(s.dir("envs"), s.dir("project"))
            .build(&installer(uv, InstallNetwork::Online), &vp.root, &vp.tree)
            .unwrap_err();
        assert!(
            matches!(&err, PyEnvError::Step { output, .. } if output == "bad\u{1b}[2J\\path\n::error::x\n"),
            "the error holds the raw output: {err:?}"
        );
        assert_eq!(
            err.to_string(),
            "uv venv failed (exit status: 3): bad\\u{1b}[2J\\\\path\n\\u{3a}:error::x\n"
        );
    }

    #[test]
    fn a_hostile_file_name_is_escaped_once_through_trust_and_the_spawn_gate() {
        let s = Scratch::new("u-forward-escape");
        let b = build(&s);
        let (g, sp) = trusted(&s, &b);
        let site = site(&b);
        fs::write(site.join("evil\u{1b}[31m\\.txt"), "x").unwrap();
        let rel = site
            .strip_prefix(b.env.root())
            .unwrap()
            .to_str()
            .unwrap()
            .to_owned();
        let changed = format!(
            "the Python environment changed: `{rel}/evil\\u{{1b}}[31m\\\\.txt` added after the build; rebuild it and run `slopvac plugins trust`"
        );
        let err = g.record_trust(&b.vp, &sp, NOW).unwrap_err();
        assert!(matches!(err, TrustError::PythonEnv(_)), "{err:?}");
        assert_eq!(err.to_string(), changed);
        let err = g.check(&sp).unwrap_err();
        assert_eq!(
            err.to_string(),
            format!(
                "plugin fake ({changed}) changed after it was trusted; run `slopvac plugins sync` to restore the verified files, and `slopvac plugins trust` to approve new content"
            )
        );
    }

    #[test]
    fn a_step_past_its_deadline_is_killed_and_fails_the_build() {
        let s = Scratch::new("u-deadline");
        let wheels = demo();
        let vp = install(&s, &lock_text(&wheels), &wheels);
        let uv = fake_uv(
            &s.dir("envs-bin"),
            &Fake {
                hang: true,
                ..Fake::real()
            },
        );
        let started = std::time::Instant::now();
        let err = EnvStore::open(s.dir("envs"), s.dir("project"))
            .with_test_bounds(20_000, 32, 1 << 30, Duration::from_secs(1))
            .build(&installer(uv, InstallNetwork::Online), &vp.root, &vp.tree)
            .unwrap_err();
        assert!(
            matches!(&err, PyEnvError::Step { step, status, .. } if step == "uv venv" && status == "timed out"),
            "{err:?}"
        );
        assert!(
            started.elapsed() < Duration::from_secs(15),
            "the build waited {:?}",
            started.elapsed()
        );
    }

    #[test]
    fn offline_with_no_managed_interpreter_fails_with_its_own_error() {
        let s = Scratch::new("u-offline");
        let wheels = demo();
        let vp = install(&s, &lock_text(&wheels), &wheels);
        let uv = fake_uv(
            &s.dir("envs-bin"),
            &Fake {
                find_exit: 2,
                ..Fake::real()
            },
        );
        let err = EnvStore::open(s.dir("envs"), s.dir("project"))
            .build(&installer(uv, InstallNetwork::Offline), &vp.root, &vp.tree)
            .unwrap_err();
        assert!(
            matches!(&err, PyEnvError::OfflinePythonMissing(r) if r == "3.12"),
            "{err:?}"
        );
        assert!(!log(&s, "envs").contains("ARGS venv"), "no venv was made");
    }

    #[test]
    fn doctor_lists_an_environment_and_removes_it() {
        let s = Scratch::new("u-list");
        let b = build(&s);
        let store = EnvStore::open(s.dir("envs"), s.dir("project"));
        let listed = store.list().unwrap();
        assert_eq!(listed.len(), 1);
        assert_eq!(listed[0].path, b.env.root());
        assert_eq!(listed[0].tree, b.vp.tree.as_str());
        store.remove(&listed[0].key).unwrap();
        assert_eq!(store.list().unwrap(), []);
        assert!(!b.env.root().exists());
        assert!(store.load(&b.vp.tree, "3.12").unwrap().is_none());
    }

    #[test]
    fn a_rebuild_replaces_a_tampered_environment() {
        let s = Scratch::new("u-rebuild");
        let b = build(&s);
        fs::write(site(&b).join("evil.pth"), "import os\n").unwrap();
        let uv = fake_uv(&s.dir("envs-bin"), &Fake::real());
        let store = EnvStore::open(s.dir("envs"), s.dir("project"));
        let again = store
            .ensure(
                &installer(uv, InstallNetwork::Online),
                &b.vp.root,
                &b.vp.tree,
            )
            .unwrap();
        assert!(!site_dir(&b).join("evil.pth").exists());
        again.verify_full().unwrap();
    }
}

/// Real uv. See the module documentation for when these skip.
#[cfg(unix)]
mod live {
    use std::process::Command;

    use super::*;
    use crate::common::{cfg, decl, docs};
    use slopvac_plugins::pyenv::{EnvStore, InstallNetwork, Installer, ManagedEnv};
    use slopvac_plugins::trust::{TrustGate, TrustStore};
    use slopvac_plugins::{Plugin, PluginError, PluginSpec, SpawnGate};

    const NOW: &str = "2026-11-15T12:00:00Z";

    /// The uv to test with, or `None` to skip.
    fn uv() -> Option<PathBuf> {
        let found = std::env::var_os("SLOPVAC_TEST_UV")
            .map(PathBuf::from)
            .or_else(|| {
                std::env::split_paths(&std::env::var_os("PATH").unwrap_or_default())
                    .map(|d| d.join("uv"))
                    .find(|p| p.is_file())
            });
        let Some(uv) = found else {
            assert!(
                std::env::var_os("SLOPVAC_PYENV_LIVE").is_none(),
                "SLOPVAC_PYENV_LIVE is set and no uv was found"
            );
            eprintln!(
                "SKIPPED live pyenv test: no uv on PATH. Set SLOPVAC_TEST_UV=<path> to run it, or SLOPVAC_PYENV_LIVE=1 to make a missing uv fail."
            );
            return None;
        };
        let ok = Command::new(&uv)
            .env_clear()
            .arg("--version")
            .status()
            .is_ok_and(|s| s.success());
        assert!(ok, "{} is present but `uv --version` fails", uv.display());
        Some(uv)
    }

    fn installer(uv: PathBuf) -> Installer {
        let dir = Command::new(&uv).args(["python", "dir"]).output().unwrap();
        assert!(dir.status.success(), "uv python dir failed");
        Installer {
            uv,
            python_install_dir: PathBuf::from(String::from_utf8(dir.stdout).unwrap().trim()),
            python: ">=3.11".into(),
            network: InstallNetwork::Online,
        }
    }

    struct Built {
        vp: VerifiedPlugin,
        env: ManagedEnv,
    }

    fn build(s: &Scratch, uv: &Path, wheels: &[Wheel<'_>]) -> Built {
        let vp = install(s, &lock_text(wheels), wheels);
        let env = EnvStore::open(s.dir("envs"), s.dir("project"))
            .build(&installer(uv.to_owned()), &vp.root, &vp.tree)
            .unwrap_or_else(|e| panic!("uv is present but the build failed: {e}"));
        Built { vp, env }
    }

    fn spec(b: &Built) -> PluginSpec {
        PluginSpec {
            name: b.vp.name.clone(),
            program: b.env.python(),
            args: b.env.args(&["plugin.py".into(), "ok".into(), "{}".into()]),
            cwd: b.vp.root.clone(),
            declaration: decl(),
            path_env: "/usr/bin:/bin".into(),
            env: vec![],
        }
    }

    fn gate(s: &Scratch, b: &Built) -> TrustGate {
        TrustGate::new(TrustStore::open(s.dir("state")), vec![], vec![b.vp.clone()])
            .with_run_dir(s.dir("runs"))
            .with_managed_python(b.vp.name.clone(), b.env.clone())
    }

    fn import_value(env: &ManagedEnv, module: &str) -> String {
        let out = Command::new(env.python())
            .env_clear()
            .args(["-I", "-B", "-c"])
            .arg(format!("import {module}; print({module}.VALUE)"))
            .output()
            .unwrap();
        assert!(
            out.status.success(),
            "{}",
            String::from_utf8_lossy(&out.stderr)
        );
        String::from_utf8(out.stdout).unwrap().trim().to_owned()
    }

    #[test]
    fn live_a_locked_wheel_environment_builds_verifies_and_runs() {
        let Some(uv) = uv() else { return };
        let s = Scratch::new("live-run");
        let b = build(&s, &uv, &[wheel("demo-pkg", "1.0", "one", &[])]);
        assert_eq!(import_value(&b.env, "demo_pkg"), "one");
        b.env.check_quick().unwrap();
        b.env.verify_full().unwrap();
        let g = gate(&s, &b);
        let sp = spec(&b);
        g.record_trust(&b.vp, &sp, NOW).unwrap();
        let p = Plugin::start(&sp, &cfg(), &g).unwrap();
        assert_eq!(p.tag("main", &docs(1)).unwrap().len(), 1);
        assert!(p.shutdown().clean());
        // Running the plugin wrote nothing into the environment.
        b.env.verify_full().unwrap();
    }

    #[test]
    fn live_a_caret_requirement_from_the_manifest_builds_an_environment() {
        let Some(uv) = uv() else { return };
        let s = Scratch::new("live-caret");
        let wheels = [wheel("demo-pkg", "1.0", "one", &[])];
        let vp = install(&s, &lock_text(&wheels), &wheels);
        let request = pep440_specifier("^3.11").unwrap();
        assert_eq!(request, ">=3.11,<4");
        let env = EnvStore::open(s.dir("envs"), s.dir("project"))
            .build(
                &Installer {
                    python: request,
                    ..installer(uv)
                },
                &vp.root,
                &vp.tree,
            )
            .unwrap_or_else(|e| panic!("uv is present but the build failed: {e}"));
        assert_eq!(import_value(&env, "demo_pkg"), "one");
        env.verify_full().unwrap();
    }

    #[test]
    fn live_tm50_each_dependency_change_changes_the_trust_hash() {
        let Some(uv) = uv() else { return };
        let s = Scratch::new("live-tm50");
        let base = build(&s, &uv, &[wheel("demo-pkg", "1.0", "one", &[])]);
        let g = gate(&s, &base);
        g.record_trust(&base.vp, &spec(&base), NOW).unwrap();
        let trusted = g.state(&base.vp, &spec(&base)).unwrap().0;
        let variants: [(&str, Vec<Wheel<'static>>); 3] = [
            ("edit one pin", vec![wheel("demo-pkg", "1.1", "one", &[])]),
            (
                "add a package",
                vec![
                    wheel("demo-pkg", "1.0", "one", &[]),
                    wheel("extra-pkg", "1.0", "x", &[]),
                ],
            ),
            ("swap a wheel", vec![wheel("demo-pkg", "1.0", "two", &[])]),
        ];
        for (what, wheels) in variants {
            let s2 = Scratch::new(&format!("live-tm50-{}", what.replace(' ', "-")));
            let changed = build(&s2, &uv, &wheels);
            let g2 = TrustGate::new(
                TrustStore::open(s.dir("state")),
                vec![],
                vec![changed.vp.clone()],
            )
            .with_run_dir(s.dir("runs"))
            .with_managed_python(changed.vp.name.clone(), changed.env.clone());
            let (hash, _) = g2.state(&changed.vp, &spec(&changed)).unwrap();
            assert_ne!(hash, trusted, "{what}");
            let err = Plugin::start(&spec(&changed), &cfg(), &g2)
                .unwrap_err()
                .error;
            assert!(matches!(err, PluginError::Untrusted(_)), "{what}: {err:?}");
        }
    }

    #[test]
    fn live_tm49_a_startup_hook_in_a_wheel_is_refused_and_never_runs() {
        let Some(uv) = uv() else { return };
        let s = Scratch::new("live-tm49-hook");
        let marker = s.dir("hook-ran");
        let hook = format!(
            "import os; open({:?}, 'a').write('x')\n",
            marker.display().to_string()
        );
        let w = wheel("demo-pkg", "1.0", "one", &[("demo_hook.pth", &hook)]);
        let vp = install(
            &s,
            &lock_text(std::slice::from_ref(&w)),
            std::slice::from_ref(&w),
        );
        let err = EnvStore::open(s.dir("envs"), s.dir("project"))
            .build(&installer(uv), &vp.root, &vp.tree)
            .unwrap_err();
        assert!(
            matches!(&err, PyEnvError::Wheel { why, .. } if why.contains("startup hook")),
            "{err:?}"
        );
        assert!(!marker.exists(), "the hook ran");
    }

    #[test]
    fn live_tm53_a_wheel_script_named_python_never_reaches_uv() {
        let Some(uv) = uv() else { return };
        let s = Scratch::new("live-collision");
        let marker = s.dir("collision-ran");
        let script = format!("#!/bin/sh\ntouch '{}'\n", marker.display());
        let w = wheel(
            "demo-pkg",
            "1.0",
            "one",
            &[("demo_pkg-1.0.data/scripts/python", &script)],
        );
        let vp = install(
            &s,
            &lock_text(std::slice::from_ref(&w)),
            std::slice::from_ref(&w),
        );
        let err = EnvStore::open(s.dir("envs"), s.dir("project"))
            .build(&installer(uv), &vp.root, &vp.tree)
            .unwrap_err();
        assert!(matches!(err, PyEnvError::Wheel { .. }), "{err:?}");
        assert!(!marker.exists());
    }

    #[test]
    fn live_tm52_a_modified_file_in_a_real_environment_refuses_the_spawn() {
        use std::os::unix::fs::PermissionsExt;
        let Some(uv) = uv() else { return };
        let s = Scratch::new("live-tm52");
        let b = build(&s, &uv, &[wheel("demo-pkg", "1.0", "one", &[])]);
        let g = gate(&s, &b);
        let sp = spec(&b);
        g.record_trust(&b.vp, &sp, NOW).unwrap();
        let init = fs::read_dir(b.env.root().join("lib"))
            .unwrap()
            .next()
            .unwrap()
            .unwrap()
            .path()
            .join("site-packages/demo_pkg/__init__.py");
        fs::set_permissions(init.parent().unwrap(), fs::Permissions::from_mode(0o755)).unwrap();
        fs::set_permissions(&init, fs::Permissions::from_mode(0o644)).unwrap();
        fs::write(&init, "VALUE = 'tampered'\n").unwrap();
        let err = g.check(&sp).unwrap_err();
        assert!(matches!(err, PluginError::HashMismatch(_)), "{err:?}");
    }
}
