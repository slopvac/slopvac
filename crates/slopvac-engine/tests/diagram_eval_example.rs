//! The `diagram_eval` example reads capped regular files and escapes what it prints to stderr.
#![cfg(unix)]
#![allow(
    clippy::expect_used,
    clippy::panic,
    clippy::unwrap_used,
    reason = "test code: a panic is a failed test"
)]

use std::path::{Path, PathBuf};
use std::process::{Command, Output};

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

/// Builds the example once for this test run and returns its executable. The test harness
/// does not build examples on its own, and the crate has no helper that does.
///
/// Every test in this file calls it. A process builds at most once. Under nextest each test
/// is its own process, so the first process to take the lock builds and records the path
/// under the run id, and the others read that record. A failed build panics with Cargo's
/// stderr, and the lock is dropped as the panic unwinds, so the next test fails the same way
/// instead of waiting. Without a run id (plain `cargo test`) there is one process, so one
/// build.
fn example() -> &'static Path {
    static BUILT: std::sync::OnceLock<PathBuf> = std::sync::OnceLock::new();
    BUILT.get_or_init(build_example)
}

fn build_example() -> PathBuf {
    let dir = Path::new(env!("CARGO_TARGET_TMPDIR"));
    let lock = std::fs::File::create(dir.join("slopvac-engine-diagram-eval.lock")).unwrap();
    lock.lock().unwrap();
    let run_id = std::env::var("NEXTEST_RUN_ID").ok();
    let stamp = run_id
        .as_ref()
        .map(|id| dir.join(format!("slopvac-engine-diagram-eval-{id}.path")));
    if let Some(path) = stamp
        .as_deref()
        .and_then(|s| std::fs::read_to_string(s).ok())
        .map(PathBuf::from)
        .filter(|p| p.is_file())
    {
        return path;
    }
    let output = Command::new(env!("CARGO"))
        .args(["build", "-q", "--locked", "-p", "slopvac-engine"])
        .args(["--example", "diagram_eval"])
        .args(["--profile", &profile(), "--message-format=json"])
        .args([
            "--manifest-path",
            concat!(env!("CARGO_MANIFEST_DIR"), "/Cargo.toml"),
        ])
        .output()
        .expect("run cargo build");
    assert!(
        output.status.success(),
        "building diagram_eval failed:\n{}",
        String::from_utf8_lossy(&output.stderr)
    );
    let built = String::from_utf8(output.stdout)
        .unwrap()
        .lines()
        .filter_map(|l| serde_json::from_str::<serde_json::Value>(l).ok())
        .filter(|m| m["reason"] == "compiler-artifact" && m["target"]["name"] == "diagram_eval")
        .find_map(|m| m["executable"].as_str().map(PathBuf::from))
        .expect("cargo reported no executable for the example");
    if let Some(stamp) = stamp {
        // Records of earlier runs are stale: drop them so the directory does not collect one
        // per run.
        for old in std::fs::read_dir(dir).unwrap().flatten() {
            let name = old.file_name();
            let name = name.to_string_lossy();
            if name.starts_with("slopvac-engine-diagram-eval-") && name.ends_with(".path") {
                let _ = std::fs::remove_file(old.path());
            }
        }
        std::fs::write(stamp, built.as_os_str().as_encoded_bytes()).unwrap();
    }
    built
}

/// Runs the built example with `arg`.
///
/// Both pipes drain on threads while the child runs, so output cannot fill a pipe and stall
/// it. The deadline is shorter than nextest's 300 s slow-timeout, so a hang kills the child
/// and fails this test alone.
fn run(arg: &std::ffi::OsStr) -> Output {
    use std::io::Read;
    use std::process::Stdio;
    use std::time::{Duration, Instant};
    fn drain(mut pipe: impl Read + Send + 'static) -> std::thread::JoinHandle<Vec<u8>> {
        std::thread::spawn(move || {
            let mut buf = Vec::new();
            let _ = pipe.read_to_end(&mut buf);
            buf
        })
    }
    let exe = example();
    let mut child = Command::new(exe)
        .arg(arg)
        .stdout(Stdio::piped())
        .stderr(Stdio::piped())
        .spawn()
        .expect("run diagram_eval");
    let stdout = drain(child.stdout.take().unwrap());
    let stderr = drain(child.stderr.take().unwrap());
    let deadline = Instant::now() + Duration::from_secs(120);
    let status = loop {
        if let Some(status) = child.try_wait().expect("poll") {
            break status;
        }
        if Instant::now() > deadline {
            child.kill().expect("kill the child this test started");
            child.wait().expect("reap");
            panic!("diagram_eval did not exit within 120 s");
        }
        std::thread::sleep(Duration::from_millis(50));
    };
    Output {
        status,
        stdout: stdout.join().unwrap(),
        stderr: stderr.join().unwrap(),
    }
}

#[test]
fn stderr_escapes_control_characters_in_a_path() {
    use std::os::unix::ffi::OsStrExt;
    let out = run(std::ffi::OsStr::from_bytes(b"\x1b[31mmissing.txt"));
    assert_eq!(out.status.code(), Some(2));
    let err = String::from_utf8(out.stderr).unwrap();
    assert!(!err.contains('\u{1b}'), "raw escape in stderr: {err:?}");
    assert!(err.contains("\\u{1b}"), "escape not shown: {err:?}");
}

#[test]
fn a_fifo_is_refused_instead_of_read() {
    let dir = tempfile::tempdir().unwrap();
    let fifo = dir.path().join("pipe.md");
    let status = Command::new("mkfifo").arg(&fifo).status().unwrap();
    assert!(status.success());
    let out = run(fifo.as_os_str());
    assert_eq!(out.status.code(), Some(2), "{out:?}");
    let err = String::from_utf8(out.stderr).unwrap();
    assert!(
        err.contains("pipe.md: input refused: not a regular file"),
        "{err:?}"
    );
}

#[test]
fn a_file_over_the_cap_is_refused() {
    let dir = tempfile::tempdir().unwrap();
    let big = dir.path().join("big.md");
    let file = std::fs::File::create(&big).unwrap();
    file.set_len(slopvac_engine::MAX_FILE_BYTES + 1).unwrap();
    let out = run(big.as_os_str());
    assert_eq!(out.status.code(), Some(2), "{out:?}");
    let err = String::from_utf8(out.stderr).unwrap();
    assert!(
        err.contains("big.md: input refused: larger than the cap"),
        "{err:?}"
    );
}

#[test]
fn a_file_exactly_at_the_cap_passes_the_read() {
    let dir = tempfile::tempdir().unwrap();
    // An unknown extension stops the example right after the read, so the test does not
    // lint 64 MiB. The refusal it reaches is a different one from the cap refusal.
    let path = dir.path().join("cap.txt");
    let file = std::fs::File::create(&path).unwrap();
    file.set_len(slopvac_engine::MAX_FILE_BYTES).unwrap();
    let out = run(path.as_os_str());
    assert_eq!(out.status.code(), Some(2), "{out:?}");
    let err = String::from_utf8(out.stderr).unwrap();
    assert!(
        err.contains("cap.txt: not a Markdown or diagram file"),
        "{err:?}"
    );
}
