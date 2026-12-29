//! Wall-time benchmarks of the binary: the plugin host, and a lint of a directory of documents.
//!
//! `review_with_plugin`: `slopvac review` starts the trusted provider plugin of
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
//! user reaches the run. The benchmarks assert no time, only that the review exits 0 and the lint
//! exits 0 or 1.
//!
//! `rules_listing` runs `slopvac rules --format json` in the plugin project: a listing command
//! that matches no text, so most of its time is the load of the core rules, which the presets and
//! the catalogue share.
//!
//! `lint_corpus_directory` lints a directory of 60 copies of the README fixture (about 1.6 MB)
//! with one `slopvac lint` call, so the files are read from disk and linted on the lint's worker
//! threads.
#![allow(
    clippy::expect_used,
    clippy::panic,
    reason = "bench code: a panic is a failed run"
)]

use slopvac_fs::fork_fence::FencedCommand as _;
use std::io;
use std::path::{Path, PathBuf};
use std::process::{Command, Output};
use std::sync::OnceLock;

// The `codspeed` feature swaps the benchmark harness for CodSpeed's compat crate. Outside CodSpeed
// simulation the macros of both crates expand to `::divan`, so the compat crate takes that name
// here, in place of the plain dev-dependency.
#[cfg(feature = "codspeed")]
extern crate codspeed_divan_compat as divan;
use divan::{Bencher, black_box};

/// The slopvac binary that this package builds.
const BINARY: &str = env!("CARGO_BIN_EXE_slopvac");

/// Variables that would let the user's own setup reach the run.
const REMOVED_ENV: [&str; 4] = [
    "SLOPVAC_TRUST",
    "SLOPVAC_OFFLINE",
    "SLOPVAC_CACHE_DIR",
    "CI",
];

/// Where the benchmarks run: the project copy, the directory of documents with its config, and
/// the home of the per-user directories.
struct Scenario {
    project: PathBuf,
    corpus: PathBuf,
    home: PathBuf,
}

/// How many copies of the README fixture the corpus directory holds.
const CORPUS_DOCUMENTS: usize = 60;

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
        let output = self.command(args).output_fenced()?;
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
        corpus: scratch.path().join("corpus"),
        home: scratch.path().join("home"),
    };
    copy_dir(&fixture, &scenario.project)?;
    std::fs::create_dir_all(&scenario.home)?;
    let perf = Path::new(env!("CARGO_MANIFEST_DIR")).join("../../scripts/perf/fixtures");
    std::fs::create_dir_all(scenario.corpus.join("docs"))?;
    std::fs::copy(
        perf.join("slopvac.toml"),
        scenario.corpus.join("slopvac.toml"),
    )?;
    for n in 0..CORPUS_DOCUMENTS {
        std::fs::copy(
            perf.join("readme.md"),
            scenario
                .corpus
                .join("docs")
                .join(format!("readme-{n:02}.md")),
        )?;
    }
    scenario.run(&["--offline", "plugins", "sync"])?;
    scenario.run(&["--offline", "plugins", "trust", "provider"])?;
    // `main` runs once, so the cell is empty.
    let _ = SCENARIO.set(scenario);
    divan::main();
    scratch.close()
}

/// `slopvac review new.md --original old.md`: start the provider plugin, send it one request
/// and read the answer.
// walltime-justified: process spawn and pipe round trips with the plugin, system time and a child
// process that the CPU simulation does not count.
#[divan::bench(sample_count = 10)]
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

/// `slopvac lint docs` over the corpus directory: read 60 documents and lint them. The fixture has
/// findings, so the exit code is 0 or 1; any other code is a failed run.
// walltime-justified: file reads and the lint's worker threads run in parallel, wall time that
// the single-threaded CPU simulation cannot represent.
#[divan::bench(sample_count = 10)]
fn lint_corpus_directory(bencher: Bencher<'_, '_>) {
    let scenario = SCENARIO.get().expect("main prepared the scenario");
    bencher.bench_local(|| {
        let output = scenario
            .command(&["lint", "--config", "slopvac.toml", "docs"])
            .current_dir(&scenario.corpus)
            .output_fenced()
            .expect("start slopvac lint");
        assert!(
            matches!(output.status.code(), Some(0 | 1)),
            "slopvac lint exited {}: {}",
            output.status,
            String::from_utf8_lossy(&output.stderr)
        );
        black_box(output)
    });
}

/// `slopvac rules --format json` in the plugin project: load the presets and the catalogue for a
/// listing, which compiles the core for the interpreter once.
// walltime-justified: a process start whose time is the rule load, the same start cost that the
// CPU simulation leaves out of `review_with_plugin`.
#[divan::bench(sample_count = 10)]
fn rules_listing(bencher: Bencher<'_, '_>) {
    let scenario = SCENARIO.get().expect("main prepared the scenario");
    bencher.bench_local(|| {
        black_box(
            scenario
                .run(&["rules", "--format", "json"])
                .expect("list the rules"),
        )
    });
}
