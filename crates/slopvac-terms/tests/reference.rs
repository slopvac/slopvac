//! The generated built-in terms reference page.
#![allow(
    clippy::expect_used,
    clippy::unwrap_used,
    reason = "test code: a panic is a failed test"
)]

use std::ffi::OsStr;
use std::fs::File;
use std::path::{Path, PathBuf};
use std::process::{Command, Output};

use slopvac_terms::{TermsFile, reference_pages};

fn page() -> String {
    let pages = reference_pages();
    assert_eq!(pages.len(), 1);
    assert_eq!(pages[0].0, "terms/index.md");
    pages[0].1.clone()
}

#[test]
fn every_builtin_term_appears_with_its_variants_and_mode() {
    let text = page();
    for t in TermsFile::builtin().terms {
        let escaped = t.term.replace('|', "\\|");
        assert!(text.contains(&format!("| `{escaped}` | ")), "{}", t.term);
        for v in &t.variants {
            assert!(text.contains(&format!("`{v}`")), "{}: {v}", t.term);
        }
    }
}

#[test]
fn the_page_states_the_count_provenance_and_modes() {
    let text = page();
    let n = TermsFile::builtin().terms.len();
    assert!(
        text.starts_with(&format!("# Built-in terms\n\nslopvac ships {n} terms")),
        "{text}"
    );
    assert!(text.contains("Apache-2.0"));
    assert!(text.contains("**exact spelling only**"));
}

#[test]
fn rows_show_case_modes_and_group_by_kind() {
    let text = page();
    assert!(
        text.contains("| `Python` | - | exact spelling only |"),
        "{text}"
    );
    assert!(
        text.contains("| `GitHub` | - | flags wrong case |"),
        "{text}"
    );
    assert!(
        text.contains("| `Kubernetes` | `K8s` | flags wrong case |"),
        "{text}"
    );
    assert!(text.contains("\n## protocol\n\n| Term |"), "{text}");
}

/// The cargo profile this test binary was built with, from its path:
/// `target/<dir>/deps/<test>`, where `debug` is the `dev` profile.
fn profile() -> String {
    let exe = std::env::current_exe().unwrap();
    let dir = exe.parent().unwrap().parent().unwrap().file_name().unwrap();
    match dir.to_str().unwrap() {
        "debug" => "dev".to_owned(),
        other => other.to_owned(),
    }
}

/// Run the example with `args`. It holds a lock that every test in this file
/// takes, and builds the example under it.
///
/// Each test process builds the example, and cargo replaces the executable
/// on every build, even when nothing changed: it removes the file and links
/// it again. Without the lock, a build in a parallel test process can remove
/// the file just as another test starts it, and the start fails with
/// `NotFound`.
fn run_example(args: &[&OsStr]) -> Output {
    let lock =
        File::create(Path::new(env!("CARGO_TARGET_TMPDIR")).join("slopvac-terms-example.lock"))
            .unwrap();
    lock.lock().unwrap();
    Command::new(example()).args(args).output().unwrap()
}

/// The newest modification time of a source or manifest file under `dir`,
/// skipping the `tests` directories, which the example does not read.
fn newest_source(dir: &Path) -> std::time::SystemTime {
    let mut newest = std::time::SystemTime::UNIX_EPOCH;
    for entry in std::fs::read_dir(dir).unwrap().map(Result::unwrap) {
        let path = entry.path();
        let kind = entry.file_type().unwrap();
        let time = if kind.is_dir() {
            if entry.file_name() == "tests" {
                continue;
            }
            newest_source(&path)
        } else if path
            .extension()
            .is_some_and(|e| e == "rs" || e == "toml" || e == "json")
        {
            entry.metadata().unwrap().modified().unwrap()
        } else {
            continue;
        };
        newest = newest.max(time);
    }
    newest
}

/// The example that `cargo test` or `cargo nextest` already built next to the
/// test binary, when it is newer than every crate source. Building it again
/// from the test is not free: a build that selects only this package resolves
/// features differently from the workspace build, so cargo compiles the
/// package and its dependencies a second time. That took about 60 s on a slow
/// macOS runner, and every test in this file waited for it under the lock.
/// A run that skips examples (`cargo test --test reference`) leaves no fresh
/// file, and [`example`] then builds it.
fn prebuilt_example() -> Option<PathBuf> {
    let exe = std::env::current_exe().ok()?;
    let profile_dir = exe.parent()?.parent()?;
    let name = format!("slopvac_terms_reference{}", std::env::consts::EXE_SUFFIX);
    let path = profile_dir.join("examples").join(name);
    let built = std::fs::metadata(&path).ok()?.modified().ok()?;
    let crates = Path::new(env!("CARGO_MANIFEST_DIR")).parent()?;
    (built >= newest_source(crates)).then_some(path)
}

/// Return the example executable: the one the test run already built when it
/// is fresh, else a build with the test's own profile whose path cargo
/// reports, so any profile or target directory works. Building here also
/// covers `cargo test --test reference`, which skips examples.
/// Call it only while holding the lock in [`run_example`].
fn example() -> PathBuf {
    static BUILT: std::sync::OnceLock<PathBuf> = std::sync::OnceLock::new();
    BUILT
        .get_or_init(|| {
            if let Some(path) = prebuilt_example() {
                return path;
            }
            let output = Command::new(env!("CARGO"))
                .args(["build", "--quiet", "--example", "slopvac_terms_reference"])
                .args(["--profile", &profile(), "--message-format=json"])
                .args([
                    "--manifest-path",
                    concat!(env!("CARGO_MANIFEST_DIR"), "/Cargo.toml"),
                ])
                .output()
                .unwrap();
            assert!(output.status.success(), "building the example failed");
            String::from_utf8(output.stdout)
                .unwrap()
                .lines()
                .filter_map(|l| serde_json::from_str::<serde_json::Value>(l).ok())
                .filter(|m| {
                    m["reason"] == "compiler-artifact"
                        && m["target"]["name"] == "slopvac_terms_reference"
                })
                .find_map(|m| m["executable"].as_str().map(PathBuf::from))
                .expect("cargo reported no executable for the example")
        })
        .clone()
}

fn scratch(name: &str) -> PathBuf {
    let dir = std::env::temp_dir().join(format!("slopvac-terms-ref-{}-{name}", std::process::id()));
    std::fs::create_dir_all(&dir).unwrap();
    dir
}

#[test]
fn the_example_writes_terms_index_md_under_the_out_dir() {
    let out = scratch("write");
    assert!(run_example(&[out.as_os_str()]).status.success());
    let written = std::fs::read_to_string(out.join("terms/index.md")).unwrap();
    assert_eq!(written, page());
    // Running again over existing output succeeds and rewrites the page.
    assert!(run_example(&[out.as_os_str()]).status.success());
    std::fs::remove_dir_all(&out).unwrap();
}

#[test]
fn the_example_fails_without_writing_when_the_out_dir_is_a_file() {
    let dir = scratch("io-failure");
    let blocker: &Path = &dir.join("not-a-dir");
    std::fs::write(blocker, "x").unwrap();
    let output = run_example(&[blocker.as_os_str()]);
    assert!(!output.status.success());
    assert!(!String::from_utf8_lossy(&output.stderr).is_empty());
    assert_eq!(std::fs::read_to_string(blocker).unwrap(), "x");
    std::fs::remove_dir_all(&dir).unwrap();
}

#[test]
fn the_example_needs_an_out_dir_argument() {
    let output = run_example(&[]);
    assert!(!output.status.success());
    assert!(
        String::from_utf8_lossy(&output.stderr)
            .contains("usage: slopvac_terms_reference <out-dir>")
    );
}
