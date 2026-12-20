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
use std::time::{Duration, Instant};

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

/// How long a test waits for the build lock and the build together. With the 120 s deadline
/// of [`run`], a test stays under nextest's 300 s slow-timeout, and plain `cargo test`, which
/// has no timeout of its own, cannot hang on a stalled build.
const BUILD_BUDGET: Duration = Duration::from_secs(150);

/// Builds the example once for this test run and returns its executable. The test harness
/// does not build examples on its own, and the crate has no helper that does.
///
/// Every test in this file calls it. A process builds at most once. Under nextest each test
/// is its own process, so the first process of a run to take the build lock builds and
/// publishes a copy of the executable in a directory that belongs to the run, and the others
/// in that run reuse the copy. A failed build panics with Cargo's stderr, and the lock is
/// dropped as the panic unwinds, so the next test fails the same way instead of waiting.
fn example() -> &'static Path {
    static BUILT: std::sync::OnceLock<PathBuf> = std::sync::OnceLock::new();
    BUILT.get_or_init(build_example)
}

/// Holds a shared lock on the run directory's `alive` file for the life of this process, so
/// another run does not remove the directory while this process uses the executable in it.
static ALIVE: std::sync::OnceLock<std::fs::File> = std::sync::OnceLock::new();

fn build_example() -> PathBuf {
    // One budget for the process: after a build that panicked, the next test's attempt has
    // only what is left of it, so plain `cargo test` cannot wait once per test.
    static DEADLINE: std::sync::OnceLock<Instant> = std::sync::OnceLock::new();
    let deadline = *DEADLINE.get_or_init(|| Instant::now() + BUILD_BUDGET);
    assert!(
        Instant::now() < deadline,
        "no diagram_eval build finished within {BUILD_BUDGET:?}"
    );
    let tmp = Path::new(env!("CARGO_TARGET_TMPDIR"));
    let lock = std::fs::File::create(tmp.join("slopvac-engine-diagram-eval.lock")).unwrap();
    loop {
        match lock.try_lock() {
            Ok(()) => break,
            Err(std::fs::TryLockError::WouldBlock) => {
                assert!(
                    Instant::now() < deadline,
                    "the diagram_eval build lock was not free within {BUILD_BUDGET:?}"
                );
                std::thread::sleep(Duration::from_millis(50));
            }
            Err(std::fs::TryLockError::Error(e)) => panic!("take the build lock: {e}"),
        }
    }
    // A nextest run is owned by the nextest process that started this test; without a run id
    // (plain `cargo test`) the run is this process.
    let (run, owner) = match std::env::var("NEXTEST_RUN_ID") {
        Ok(id) => (id, std::os::unix::process::parent_id()),
        Err(_) => (format!("pid-{}", std::process::id()), std::process::id()),
    };
    let runs = tmp.join("slopvac-engine-diagram-eval");
    let mine = runs.join(&run);
    std::fs::create_dir_all(&mine).unwrap();
    std::fs::write(mine.join("owner"), owner.to_string()).unwrap();
    let alive = std::fs::File::create(mine.join("alive")).unwrap();
    alive.lock_shared().unwrap();
    let _ = ALIVE.set(alive);
    remove_ended_runs(&runs, &mine);
    let exe = mine.join("diagram_eval");
    if exe.is_file() {
        return exe;
    }
    let output = bounded(
        Command::new(env!("CARGO"))
            .args(["build", "-q", "--locked", "-p", "slopvac-engine"])
            .args(["--example", "diagram_eval"])
            .args(["--profile", &profile(), "--message-format=json"])
            .args([
                "--manifest-path",
                concat!(env!("CARGO_MANIFEST_DIR"), "/Cargo.toml"),
            ]),
        deadline,
        "cargo build of diagram_eval",
    );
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
    // Copy to a temporary name and rename, so the run's executable appears complete or not at
    // all, and a later build in `target` cannot change it under this run.
    let partial = mine.join(format!("diagram_eval.{}.partial", std::process::id()));
    std::fs::copy(&built, &partial).unwrap();
    std::fs::rename(&partial, &exe).unwrap();
    exe
}

/// Remove the directories of runs that have ended: the owner process is gone and no process
/// of the run holds its `alive` file. The caller holds the build lock, under which a run
/// creates its directory and locks its `alive` file, so a directory is never taken while a
/// new process of its run is setting it up.
fn remove_ended_runs(runs: &Path, mine: &Path) {
    for entry in std::fs::read_dir(runs).unwrap().flatten() {
        let dir = entry.path();
        if dir == mine {
            continue;
        }
        let owner_alive = std::fs::read_to_string(dir.join("owner")).is_ok_and(|pid| {
            Command::new("/bin/sh")
                .args(["-c", "kill -0 \"$1\" 2>/dev/null", "sh", pid.trim()])
                .status()
                .is_ok_and(|s| s.success())
        });
        if owner_alive {
            continue;
        }
        let ended = std::fs::File::open(dir.join("alive")).map_or(true, |f| f.try_lock().is_ok());
        if ended {
            let _ = std::fs::remove_dir_all(&dir);
        }
    }
}

/// Read both pipes of `cmd` on threads while it runs, so output cannot fill a pipe and stall
/// it, and kill it at `deadline`. The child leads a process group of its own, and the whole
/// group is killed, so a `rustc` that Cargo started cannot keep the pipes open. A killed child
/// fails the test with what it printed to stderr so far.
fn bounded(cmd: &mut Command, deadline: Instant, what: &str) -> Output {
    use std::io::Read;
    use std::os::unix::process::CommandExt;
    use std::process::Stdio;
    fn drain(mut pipe: impl Read + Send + 'static) -> std::thread::JoinHandle<Vec<u8>> {
        std::thread::spawn(move || {
            let mut buf = Vec::new();
            let _ = pipe.read_to_end(&mut buf);
            buf
        })
    }
    let mut child = cmd
        .process_group(0)
        .stdout(Stdio::piped())
        .stderr(Stdio::piped())
        .spawn()
        .unwrap_or_else(|e| panic!("start {what}: {e}"));
    let stdout = drain(child.stdout.take().unwrap());
    let stderr = drain(child.stderr.take().unwrap());
    let status = loop {
        if let Some(status) = child.try_wait().expect("poll") {
            break status;
        }
        if Instant::now() > deadline {
            let group = format!("-{}", child.id());
            let killed = Command::new("/bin/sh")
                .args(["-c", "kill -KILL -- \"$1\"", "sh", &group])
                .status();
            if !killed.is_ok_and(|s| s.success()) {
                child.kill().expect("kill the child this test started");
            }
            child.wait().expect("reap");
            panic!(
                "{what} did not exit by its deadline; its stderr:\n{}",
                String::from_utf8_lossy(&stderr.join().unwrap())
            );
        }
        std::thread::sleep(Duration::from_millis(50));
    };
    Output {
        status,
        stdout: stdout.join().unwrap(),
        stderr: stderr.join().unwrap(),
    }
}

/// Runs the built example with `arg`. The deadline is shorter than nextest's 300 s
/// slow-timeout, so a hang kills the child and fails this test alone.
fn run(arg: &std::ffi::OsStr) -> Output {
    let exe = example();
    bounded(
        Command::new(exe).arg(arg),
        Instant::now() + Duration::from_secs(120),
        "diagram_eval",
    )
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
