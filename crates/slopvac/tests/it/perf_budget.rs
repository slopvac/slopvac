//! Performance budgets measured on the installed CLI (`docs/release/readiness-gate.md`,
//! "Performance budget tests"). The release gate's `perf-budgets` item runs this module.
//!
//! nextest builds a debug binary, so these tests set no absolute time or memory number. Each
//! test runs the binary on an input and on the same input repeated [`SCALE`] times, and bounds
//! the ratio of the two costs. A cost that grows linearly with the input stays well inside the
//! bound. A cost that grows with the square of the input and dominates the run exceeds the
//! bound, so the test fails: on the measured inputs a fully quadratic lint would give a ratio
//! of about 34 (Markdown) and 44 (comments). The fixed start-up cost of each run dilutes the
//! ratio, so a smaller quadratic part next to a large linear part can stay under the bound.
//! The absolute numbers for the
//! release binary are in `scripts/perf/binary-budgets.toml`, which the gate's
//! `perf-installed-binary` item enforces.
//!
//! Each run goes through the shim in `scripts/perf/maxrss.c`, built with `cc`. The shim reports
//! the wall time and the peak RSS of the binary alone: on Linux a child's peak RSS includes the
//! process that forked it, and the shim is far smaller than this test process.
//!
//! The timing is noisy on shared runners, so `.config/nextest.toml` runs these tests one at a
//! time, and each cost is the median of [`RUNS`] runs after a warm-up run.
#![allow(
    clippy::expect_used,
    clippy::panic,
    clippy::print_stderr,
    reason = "test code: a panic is a failed test, and each test prints what it measured"
)]

// Owner exception 2026-12-21: the only wall-clock tests; release gate only (the nextest perf profile), never on pull requests.
#[allow(
    clippy::module_inception,
    reason = "the release gate and the nextest profiles select these tests by the module name"
)]
mod perf_budget {
    use slopvac_fs::fork_fence::FencedCommand as _;
    use std::fmt::Write as _;
    use std::fs;
    use std::path::{Path, PathBuf};
    use std::process::Command;
    use std::time::Duration;

    /// How many times larger the large input is than the small one.
    const SCALE: usize = 8;
    /// Measured runs per input, after one warm-up run.
    const RUNS: usize = 3;
    /// Upper bound on time(large) / time(small). A linear cost gives at most [`SCALE`].
    const MAX_TIME_RATIO: f64 = 16.0;
    /// Upper bound on peak RSS(large) / peak RSS(small).
    const MAX_RSS_RATIO: f64 = 1.5;

    fn repo_root() -> PathBuf {
        Path::new(env!("CARGO_MANIFEST_DIR"))
            .ancestors()
            .nth(2)
            .expect("the crate sits two levels below the repository root")
            .to_path_buf()
    }

    /// Build the shim from `scripts/perf/maxrss.c` into a directory of this test.
    fn build_shim(dir: &Path) -> PathBuf {
        let source = repo_root().join("scripts/perf/maxrss.c");
        let shim = dir.join("maxrss");
        let out = Command::new("cc")
            .args(["-O2", "-o"])
            .arg(&shim)
            .arg(&source)
            .output_fenced()
            .unwrap_or_else(|e| panic!("cannot run cc to build {}: {e}", source.display()));
        assert!(
            out.status.success(),
            "cc failed to build {}: {}",
            source.display(),
            String::from_utf8_lossy(&out.stderr)
        );
        shim
    }

    /// One run: wall time and peak RSS in KiB.
    #[derive(Clone, Copy)]
    struct Sample {
        wall: Duration,
        rss_kib: u64,
    }

    /// Run the binary once through the shim in `project`, and check that it exits 0 or 1.
    fn run_once(shim: &Path, project: &Path, args: &[&str]) -> Sample {
        let out = Command::new(shim)
            .arg(env!("CARGO_BIN_EXE_slopvac"))
            .args(args)
            .current_dir(project)
            .env("NO_COLOR", "1")
            .env("SLOPVAC_NO_UPDATE_CHECK", "1")
            .env_remove("SLOPVAC_LOG")
            .output_fenced()
            .expect("run the shim");
        let report = String::from_utf8_lossy(&out.stdout);
        assert!(
            out.status.success(),
            "the shim failed: {}",
            String::from_utf8_lossy(&out.stderr)
        );
        let fields: Vec<i64> = report
            .split_whitespace()
            .map(|f| {
                f.parse()
                    .unwrap_or_else(|e| panic!("shim field {f:?}: {e}"))
            })
            .collect();
        let [elapsed_ns, status, maxrss] = fields[..] else {
            panic!("the shim printed {report:?}, not three numbers");
        };
        // A wait status: the low 7 bits are the signal, bits 8-15 the exit code.
        assert_eq!(
            status & 0x7f,
            0,
            "slopvac {args:?} died from signal {}",
            status & 0x7f
        );
        let code = (status >> 8) & 0xff;
        assert!(code <= 1, "slopvac {args:?} exited {code}");
        // ru_maxrss is in bytes on macOS and in KiB on Linux.
        let maxrss = u64::try_from(maxrss).expect("a non-negative ru_maxrss");
        let rss_kib = if cfg!(target_os = "macos") {
            maxrss / 1024
        } else {
            maxrss
        };
        Sample {
            wall: Duration::from_nanos(u64::try_from(elapsed_ns).expect("a non-negative time")),
            rss_kib,
        }
    }

    /// The median wall time and the median peak RSS of [`RUNS`] runs after one warm-up run.
    fn measure(shim: &Path, project: &Path, args: &[&str]) -> Sample {
        run_once(shim, project, args);
        let mut samples: Vec<Sample> = (0..RUNS).map(|_| run_once(shim, project, args)).collect();
        samples.sort_by_key(|s| s.wall);
        let wall = samples[RUNS / 2].wall;
        samples.sort_by_key(|s| s.rss_kib);
        Sample {
            wall,
            rss_kib: samples[RUNS / 2].rss_kib,
        }
    }

    /// Lint `small` and `small` repeated [`SCALE`] times, both as `name` in a fresh project, and
    /// check the time and peak RSS ratios.
    fn check_scaling(name: &str, small: &str, extra_args: &[&str]) {
        let dir = tempfile::tempdir().expect("tempdir");
        let shim = build_shim(dir.path());
        let project = dir.path().join("project");
        fs::create_dir_all(project.join("small")).expect("mkdir small");
        fs::create_dir_all(project.join("large")).expect("mkdir large");
        fs::write(project.join("slopvac.toml"), "schema_version = 3\n").expect("write config");
        fs::write(project.join("small").join(name), small).expect("write small input");
        fs::write(project.join("large").join(name), small.repeat(SCALE))
            .expect("write large input");

        let lint = |size: &str| {
            let path = format!("{size}/{name}");
            let mut args = vec!["lint"];
            args.extend_from_slice(extra_args);
            args.push(&path);
            measure(&shim, &project, &args)
        };
        let small_cost = lint("small");
        let large_cost = lint("large");

        let time_ratio = large_cost.wall.as_secs_f64() / small_cost.wall.as_secs_f64();
        #[expect(
            clippy::cast_precision_loss,
            reason = "peak RSS in KiB is far below 2^52"
        )]
        let rss_ratio = large_cost.rss_kib as f64 / small_cost.rss_kib as f64;
        let mut summary = String::new();
        writeln!(
            summary,
            "perf_budget {name} x{SCALE}: time {:.1} ms -> {:.1} ms (ratio {time_ratio:.2}, max \
             {MAX_TIME_RATIO}), peak RSS {} KiB -> {} KiB (ratio {rss_ratio:.3}, max \
             {MAX_RSS_RATIO})",
            small_cost.wall.as_secs_f64() * 1000.0,
            large_cost.wall.as_secs_f64() * 1000.0,
            small_cost.rss_kib,
            large_cost.rss_kib,
        )
        .expect("write to a String");
        eprint!("{summary}");
        assert!(
            time_ratio <= MAX_TIME_RATIO,
            "lint time grows faster than the input: {summary}"
        );
        assert!(
            rss_ratio <= MAX_RSS_RATIO,
            "peak RSS grows with the input: {summary}"
        );
    }

    /// The first `bytes` of the perf README fixture, cut at a paragraph break.
    fn readme_prefix(bytes: usize) -> String {
        let readme = fs::read_to_string(repo_root().join("scripts/perf/fixtures/readme.md"))
            .expect("read scripts/perf/fixtures/readme.md");
        let mut end = bytes.min(readme.len());
        while !readme.is_char_boundary(end) {
            end -= 1;
        }
        let cut = readme[..end]
            .rfind("\n\n")
            .expect("a paragraph break in the prefix");
        format!("{}\n\n", &readme[..cut])
    }

    #[test]
    fn markdown_lint_cost_grows_linearly_with_the_input() {
        check_scaling("doc.md", &readme_prefix(3 * 1024), &[]);
    }

    #[test]
    fn comment_lint_cost_grows_linearly_with_the_input() {
        let source =
            fs::read_to_string(repo_root().join("scripts/perf/fixtures/comments/example.py"))
                .expect("read scripts/perf/fixtures/comments/example.py");
        // 64 copies, so the lint of the comments costs more than starting the binary. With
        // fewer, start-up hides most of the lint cost and a quadratic part stays under the
        // bound.
        check_scaling(
            "example.py",
            &source.repeat(64),
            &["--mode", "code-comments"],
        );
    }
}
