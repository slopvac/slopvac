//! Benchmark of the plugin host: `slopvac review` starts the trusted provider plugin of
//! `scripts/perf/fixtures/plugin` as a subprocess and gets one `provider/complete` answer.
//!
//! It is the scenario `startup review plugin` of `scripts/perf/binary-scenarios.toml`, run as a
//! wall-time benchmark: the work is a process start and a pipe exchange, not CPU work that a
//! simulation can count. `.github/workflows/codspeed.yml` runs it on the macro runner only
//! (`cargo codspeed build -m walltime`). Run it locally with
//! `cargo bench -p slopvac --bench plugin_host`. The plugin is a Python script that names
//! `/usr/bin/python3`, so the benchmark needs that interpreter.
//!
//! The project copy, its plugin sync and its trust record are made once in `main`, outside
//! any timed region, with per-user directories of their own, so no plugin or trust state of the
//! user reaches the run. The benchmark asserts no time, only that the review exits 0.
#![allow(
    clippy::expect_used,
    clippy::panic,
    reason = "bench code: a panic is a failed run"
)]

use std::io;
use std::path::{Path, PathBuf};
use std::process::{Command, Output};
use std::sync::OnceLock;

// The `codspeed` feature swaps the benchmark harness for CodSpeed's compat crate. The alias has
// its own name: an alias named `divan` mixes the types of the compat crate and of the plain
// dev-dependency, which has that name.
#[cfg(feature = "codspeed")]
use codspeed_divan_compat as harness;
#[cfg(not(feature = "codspeed"))]
use divan as harness;
use harness::{Bencher, black_box};

/// The slopvac binary that this package builds.
const BINARY: &str = env!("CARGO_BIN_EXE_slopvac");

/// Variables that would let the user's own setup reach the run.
const REMOVED_ENV: [&str; 4] = [
    "SLOPVAC_TRUST",
    "SLOPVAC_OFFLINE",
    "SLOPVAC_CACHE_DIR",
    "CI",
];

/// Where the benchmark runs: the project copy and the home of the per-user directories.
struct Scenario {
    project: PathBuf,
    home: PathBuf,
}

/// The scenario that `main` prepared.
static SCENARIO: OnceLock<Scenario> = OnceLock::new();

impl Scenario {
    /// A `slopvac` command in the project copy with the scenario's own per-user directories.
    fn command(&self, args: &[&str]) -> Command {
        let mut command = Command::new(BINARY);
        command
            .args(args)
            .current_dir(&self.project)
            .env("HOME", &self.home)
            .env("XDG_CACHE_HOME", self.home.join("cache"))
            .env("XDG_CONFIG_HOME", self.home.join("config"))
            .env("XDG_DATA_HOME", self.home.join("data"))
            .env("XDG_STATE_HOME", self.home.join("state"))
            .env("SLOPVAC_NO_UPDATE_CHECK", "1");
        for name in REMOVED_ENV {
            command.env_remove(name);
        }
        command
    }

    /// Run `args` once and fail unless the exit code is 0.
    fn run(&self, args: &[&str]) -> io::Result<Output> {
        let output = self.command(args).output()?;
        if output.status.success() {
            Ok(output)
        } else {
            Err(io::Error::other(format!(
                "slopvac {args:?} exited {}: {}",
                output.status,
                String::from_utf8_lossy(&output.stderr)
            )))
        }
    }
}

/// Copy the directory `from` to `to`, files with their permission bits.
fn copy_dir(from: &Path, to: &Path) -> io::Result<()> {
    std::fs::create_dir_all(to)?;
    for entry in std::fs::read_dir(from)? {
        let entry = entry?;
        let target = to.join(entry.file_name());
        if entry.file_type()?.is_dir() {
            copy_dir(&entry.path(), &target)?;
        } else {
            std::fs::copy(entry.path(), target)?;
        }
    }
    Ok(())
}

fn main() -> io::Result<()> {
    let scratch = tempfile::tempdir()?;
    let fixture = Path::new(env!("CARGO_MANIFEST_DIR")).join("../../scripts/perf/fixtures/plugin");
    let scenario = Scenario {
        project: scratch.path().join("project"),
        home: scratch.path().join("home"),
    };
    copy_dir(&fixture, &scenario.project)?;
    std::fs::create_dir_all(&scenario.home)?;
    scenario.run(&["--offline", "plugins", "sync"])?;
    scenario.run(&["--offline", "plugins", "trust", "provider"])?;
    // `main` runs once, so the cell is empty.
    let _ = SCENARIO.set(scenario);
    harness::main();
    scratch.close()
}

/// `slopvac review new.md --original old.md`: start the provider plugin, send it one request
/// and read the answer.
#[harness::bench(sample_count = 10)]
fn review_with_plugin(bencher: Bencher<'_, '_>) {
    let scenario = SCENARIO.get().expect("main prepared the scenario");
    bencher.bench_local(|| {
        black_box(
            scenario
                .run(&["review", "new.md", "--original", "old.md"])
                .expect("review through the plugin"),
        )
    });
}
