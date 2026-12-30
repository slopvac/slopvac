//! The update notice after `lint`, `doctor` and `prime`: stderr only, once the command's own
//! output is done, and only where the update policy allows it.
//!
//! The network is never reached. A cache entry stamped far in the future counts as fresh, so
//! the notice comes from the cache and no refresh starts.

use std::cell::RefCell;
use std::fs;
use std::io::{self, Write};
use std::path::Path;
use std::rc::Rc;

use rstest::rstest;
use snapbox::cmd::{Command, cargo_bin};

const NOTICE: &str = "notice[update-available]: slopvac 99.0.0 is available (you have ";

/// A cache directory that says 99.0.0 is out.
fn seeded_cache() -> io::Result<tempfile::TempDir> {
    let dir = tempfile::tempdir()?;
    fs::write(
        dir.path().join("update-check.json"),
        r#"{"checked_at":4102444800,"latest":"99.0.0"}"#,
    )?;
    Ok(dir)
}

/// The binary in `work`, with home, cache and config directories inside `home`, and every
/// update opt-out removed.
fn slopvac(work: &Path, home: &Path, cache: &Path) -> Command {
    let mut cmd = Command::new(cargo_bin!("slopvac"));
    for var in [
        "CI",
        "NO_UPDATE_NOTIFIER",
        "SLOPVAC_NO_UPDATE_CHECK",
        "DO_NOT_TRACK",
        "SLOPVAC_OFFLINE",
        "SLOPVAC_LOG",
        "FORCE_COLOR",
        "CLICOLOR_FORCE",
        "XDG_CACHE_HOME",
        "XDG_CONFIG_HOME",
    ] {
        cmd = cmd.env_remove(var);
    }
    cmd.env("NO_COLOR", "1")
        .env("HOME", home)
        .env("SLOPVAC_CACHE_DIR", cache)
        .env("AXOUPDATER_CONFIG_PATH", home.join("receipts"))
        .current_dir(work)
}

struct Fixture {
    work: tempfile::TempDir,
    home: tempfile::TempDir,
}

fn fixture() -> io::Result<Fixture> {
    let work = tempfile::tempdir()?;
    fs::write(work.path().join("slopvac.toml"), "schema_version = 3\n")?;
    fs::write(work.path().join("doc.md"), "# Title\n\nPlain words here.\n")?;
    Ok(Fixture {
        work,
        home: tempfile::tempdir()?,
    })
}

fn run(fx: &Fixture, cache: &Path, args: &[&str]) -> std::process::Output {
    slopvac(fx.work.path(), fx.home.path(), cache)
        .args(args)
        .assert()
        .get_output()
        .clone()
}

mod conformance {
    use super::*;
    #[rstest]
    #[case::lint(&["lint", "doc.md"])]
    #[case::doctor(&["doctor"])]
    #[case::prime(&["prime"])]
    fn a_cached_newer_release_is_noticed_on_stderr_after_the_output(
        #[case] args: &[&str],
    ) -> io::Result<()> {
        let fx = fixture()?;
        let cache = seeded_cache()?;
        let out = run(&fx, cache.path(), args);
        let stderr = String::from_utf8_lossy(&out.stderr);
        let stdout = String::from_utf8_lossy(&out.stdout);
        assert!(stderr.contains(NOTICE), "stderr: {stderr}");
        assert!(!stdout.contains("update-available"), "stdout: {stdout}");
        let last = stderr.lines().last().unwrap_or_default();
        assert!(last.starts_with(NOTICE), "the notice comes last: {stderr}");
        Ok(())
    }

    /// Conformance: N6
    // `doctor` is left out: its report names the offline state this comparison turns on.
    #[rstest]
    #[case::prime(&["prime"])]
    fn the_notice_leaves_stdout_and_the_exit_code_alone(#[case] args: &[&str]) -> io::Result<()> {
        let fx = fixture()?;
        let quiet = tempfile::tempdir()?;
        let seeded = seeded_cache()?;
        let with = run(&fx, seeded.path(), args);
        let without = run(&fx, quiet.path(), &[args, &["--offline"]].concat());
        assert_eq!(with.status.code(), without.status.code());
        assert_eq!(with.stdout, without.stdout);
        Ok(())
    }

    /// The case of [`the_notice_leaves_stdout_and_the_exit_code_alone`] that takes 1 s or more, for the merge queue.
    #[rstest]
    #[case::lint(&["lint", "doc.md"])]
    fn heavy_the_notice_leaves_stdout_and_the_exit_code_alone(
        #[case] args: &[&str],
    ) -> io::Result<()> {
        the_notice_leaves_stdout_and_the_exit_code_alone(args)
    }

    /// Conformance: N5
    #[rstest]
    #[case::ci("CI", "true")]
    #[case::no_update_notifier("NO_UPDATE_NOTIFIER", "1")]
    #[case::no_update_check("SLOPVAC_NO_UPDATE_CHECK", "1")]
    #[case::do_not_track("DO_NOT_TRACK", "1")]
    fn an_opt_out_variable_suppresses_the_notice(
        #[case] name: &str,
        #[case] value: &str,
    ) -> io::Result<()> {
        let fx = fixture()?;
        let cache = seeded_cache()?;
        let out = slopvac(fx.work.path(), fx.home.path(), cache.path())
            .env(name, value)
            .args(["lint", "doc.md"])
            .assert()
            .get_output()
            .clone();
        let stderr = String::from_utf8_lossy(&out.stderr);
        assert!(!stderr.contains("update-available"), "stderr: {stderr}");
        Ok(())
    }

    /// Conformance: N5
    #[test]
    fn update_check_false_in_the_project_config_suppresses_the_notice() -> io::Result<()> {
        let fx = fixture()?;
        fs::write(
            fx.work.path().join("slopvac.toml"),
            "schema_version = 3\n[network]\nupdate_check = false\n",
        )?;
        let cache = seeded_cache()?;
        let out = run(&fx, cache.path(), &["lint", "doc.md"]);
        let stderr = String::from_utf8_lossy(&out.stderr);
        assert!(!stderr.contains("update-available"), "stderr: {stderr}");
        Ok(())
    }

    /// Conformance: N5
    #[rstest]
    #[case::offline("offline = true")]
    #[case::no_update_check("update_check = false")]
    fn heavy_the_config_of_the_input_decides_the_notice_not_the_working_directory(
        #[case] key: &str,
    ) -> io::Result<()> {
        let fx = fixture()?;
        fs::create_dir_all(fx.work.path().join("p"))?;
        fs::write(
            fx.work.path().join("p/slopvac.toml"),
            format!("schema_version = 3\n[network]\n{key}\n"),
        )?;
        fs::write(
            fx.work.path().join("p/doc.md"),
            "# Title\n\nPlain words here.\n",
        )?;
        let cache = seeded_cache()?;
        let out = run(&fx, cache.path(), &["lint", "p/doc.md"]);
        let stderr = String::from_utf8_lossy(&out.stderr);
        assert!(!stderr.contains("update-available"), "stderr: {stderr}");
        // The control: the same run over the working directory's own file gives the notice.
        let out = run(&fx, cache.path(), &["lint", "doc.md"]);
        let stderr = String::from_utf8_lossy(&out.stderr);
        assert!(stderr.contains(NOTICE), "stderr: {stderr}");
        Ok(())
    }

    /// Conformance: N5
    /// A `--config` file that does not load leaves the run no network policy, so it gives no
    /// notice, in a lint and in an explanation.
    #[rstest]
    #[case::lint(&["lint", "--config", "bad.toml", "doc.md"])]
    #[case::explain(&["lint", "--explain-config", "--config", "bad.toml", "doc.md"])]
    fn a_config_option_file_that_does_not_load_gives_no_notice(
        #[case] args: &[&str],
    ) -> io::Result<()> {
        let fx = fixture()?;
        fs::write(
            fx.work.path().join("bad.toml"),
            "schema_version = 3\nbogus = [\n",
        )?;
        let cache = seeded_cache()?;
        let out = run(&fx, cache.path(), args);
        let stderr = String::from_utf8_lossy(&out.stderr);
        assert_eq!(out.status.code(), Some(2), "stderr: {stderr}");
        assert!(!stderr.contains("update-available"), "stderr: {stderr}");
        Ok(())
    }

    /// Conformance: N5
    #[rstest]
    #[case::lint(&["lint", "doc.md"])]
    #[case::doctor(&["doctor"])]
    #[case::prime(&["prime"])]
    fn offline_gives_no_notice_even_from_a_cache(#[case] args: &[&str]) -> io::Result<()> {
        let fx = fixture()?;
        let cache = seeded_cache()?;
        let out = run(&fx, cache.path(), &[args, &["--offline"]].concat());
        let stderr = String::from_utf8_lossy(&out.stderr);
        assert!(!stderr.contains("update-available"), "stderr: {stderr}");
        Ok(())
    }

    /// Conformance: N5
    #[rstest]
    #[case::lint(&["lint", "doc.md"])]
    #[case::doctor(&["doctor"])]
    #[case::prime(&["prime"])]
    fn offline_starts_no_refresh_and_writes_no_cache(#[case] args: &[&str]) -> io::Result<()> {
        let fx = fixture()?;
        let cache = tempfile::tempdir()?;
        run(&fx, cache.path(), &[args, &["--offline"]].concat());
        assert!(!cache.path().join("update-check.json").exists());
        Ok(())
    }

    #[rstest]
    #[case::version(&["--version"])]
    #[case::rules(&["rules", "--help"])]
    #[case::self_update_help(&["self", "update", "--help"])]
    fn other_commands_print_no_notice(#[case] args: &[&str]) -> io::Result<()> {
        let fx = fixture()?;
        let cache = seeded_cache()?;
        let out = run(&fx, cache.path(), args);
        let stderr = String::from_utf8_lossy(&out.stderr);
        assert!(!stderr.contains("update-available"), "stderr: {stderr}");
        Ok(())
    }

    /// One ordered log of every write and flush on either stream.
    type Log = Rc<RefCell<Vec<String>>>;

    /// A stream that records each call, with its own name, in the shared log.
    struct Recorder {
        name: &'static str,
        log: Log,
    }

    impl Write for Recorder {
        fn write(&mut self, buf: &[u8]) -> std::io::Result<usize> {
            let text = String::from_utf8_lossy(buf);
            self.log
                .borrow_mut()
                .push(format!("{} write: {text}", self.name));
            Ok(buf.len())
        }

        fn flush(&mut self) -> std::io::Result<()> {
            self.log.borrow_mut().push(format!("{} flush", self.name));
            Ok(())
        }
    }

    /// Enters a directory and returns to the previous one on drop, also while unwinding.
    struct WorkingDir {
        previous: std::path::PathBuf,
    }

    impl WorkingDir {
        fn enter(dir: &Path) -> io::Result<Self> {
            let previous = std::env::current_dir()?;
            std::env::set_current_dir(dir)?;
            Ok(Self { previous })
        }
    }

    impl Drop for WorkingDir {
        fn drop(&mut self) {
            // A failure here has nowhere to go, and the test process ends soon after.
            let _ = std::env::set_current_dir(&self.previous);
        }
    }

    #[test]
    fn stdout_is_flushed_before_the_notice_is_written() {
        // `main_with_io` reads the working directory, and this test changes it. The crate's tests
        // share one binary, which `cargo test` runs as threads of one process, so the body runs
        // alone in a child process.
        let name = crate::test_name!("stdout_is_flushed_before_the_notice_is_written");
        crate::own_process::in_own_process(name, || {
            flushed_before_the_notice().expect("the run completes");
        });
    }

    #[expect(clippy::panic, reason = "test code: a panic is a failed test")]
    fn flushed_before_the_notice() -> io::Result<()> {
        let cache = seeded_cache()?;
        let home = tempfile::tempdir()?;
        let fx = fixture()?;
        // Declared after `fx`, so it drops first and leaves the directory before it is removed.
        let _back = WorkingDir::enter(fx.work.path())?;
        let cache_dir = cache.path().to_string_lossy().into_owned();
        let home_dir = home.path().to_string_lossy().into_owned();
        let env = slopvac_cli::env::MapEnv::new(
            &[
                ("SLOPVAC_CACHE_DIR", cache_dir.as_str()),
                ("HOME", home_dir.as_str()),
            ],
            false,
        );
        let log = Log::default();
        let mut out = Recorder {
            name: "out",
            log: Rc::clone(&log),
        };
        let mut err = Recorder {
            name: "err",
            log: Rc::clone(&log),
        };
        let _ = slopvac_cli::main_with_io(["slopvac", "prime"], &env, &mut out, &mut err);

        let log = log.borrow();
        // The flush that counts is the first one after the last stdout write. The redactor
        // that wraps stdout flushes it once more when it drops at the end of the run, after
        // the notice; that flush passes on nothing, because nothing was written since.
        let last_out_write = log
            .iter()
            .rposition(|l| l.starts_with("out write: "))
            .unwrap_or_else(|| panic!("nothing was written to stdout: {log:?}"));
        let flush_after_write = last_out_write
            + log
                .iter()
                .skip(last_out_write)
                .position(|l| l == "out flush")
                .unwrap_or_else(|| panic!("stdout was not flushed: {log:?}"));
        let notice = log
            .iter()
            .position(|l| l.starts_with("err write: ") && l.contains(NOTICE))
            .unwrap_or_else(|| panic!("no notice on stderr: {log:?}"));
        assert!(
            flush_after_write < notice,
            "stdout is flushed before the notice: {log:?}"
        );
        Ok(())
    }

    #[rstest]
    #[case::update_check("[network]\nupdate_check = false\n", "")]
    #[case::sticky_offline("[network]\noffline = true\n", "[network]\noffline = false\n")]
    fn network_settings_in_an_extended_file_suppress_the_notice(
        #[case] base: &str,
        #[case] project: &str,
    ) -> io::Result<()> {
        let fx = fixture()?;
        fs::write(
            fx.work.path().join("slopvac.toml"),
            format!("schema_version = 3\nextends = [\"base.toml\"]\n{project}"),
        )?;
        fs::write(
            fx.work.path().join("base.toml"),
            format!("schema_version = 3\n{base}"),
        )?;
        let cache = seeded_cache()?;
        let out = run(&fx, cache.path(), &["lint", "doc.md"]);
        let stderr = String::from_utf8_lossy(&out.stderr);
        assert_eq!(out.status.code(), Some(0), "stderr: {stderr}");
        assert!(!stderr.contains("update-available"), "stderr: {stderr}");
        Ok(())
    }

    #[test]
    fn update_check_false_in_the_config_option_file_suppresses_the_notice() -> io::Result<()> {
        let fx = fixture()?;
        fs::write(
            fx.work.path().join("ci.toml"),
            "schema_version = 3\n[network]\nupdate_check = false\n",
        )?;
        let cache = seeded_cache()?;
        let out = run(
            &fx,
            cache.path(),
            &["lint", "--config", "ci.toml", "doc.md"],
        );
        let stderr = String::from_utf8_lossy(&out.stderr);
        assert_eq!(out.status.code(), Some(0), "stderr: {stderr}");
        assert!(!stderr.contains("update-available"), "stderr: {stderr}");
        Ok(())
    }

    #[test]
    fn doctor_on_a_config_that_does_not_resolve_shows_no_notice() -> io::Result<()> {
        let fx = fixture()?;
        fs::write(fx.work.path().join("slopvac.toml"), "{{{\n")?;
        let cache = seeded_cache()?;
        let out = run(&fx, cache.path(), &["doctor"]);
        let stderr = String::from_utf8_lossy(&out.stderr);
        assert_eq!(out.status.code(), Some(2), "stderr: {stderr}");
        assert!(!stderr.contains("update-available"), "stderr: {stderr}");
        Ok(())
    }

    /// A machine format keeps the update notice out of stdout. The notice still reaches stderr, so
    /// a missing notice cannot pass for a clean stream.
    ///
    /// Conformance: N6
    #[rstest]
    #[case::json("json")]
    #[case::github("github")]
    #[case::sarif("sarif")]
    #[case::rdjsonl("rdjsonl")]
    #[case::codeclimate("codeclimate")]
    #[case::junit("junit")]
    #[case::checkstyle("checkstyle")]
    fn a_machine_format_keeps_stdout_free_of_the_update_notice(
        #[case] format: &str,
    ) -> io::Result<()> {
        let fx = fixture()?;
        let cache = seeded_cache()?;
        let out = run(&fx, cache.path(), &["lint", "doc.md", "--format", format]);
        let stderr = String::from_utf8_lossy(&out.stderr);
        let stdout = String::from_utf8_lossy(&out.stdout);
        assert!(stderr.contains(NOTICE), "stderr: {stderr}");
        assert!(!stdout.contains("update-available"), "stdout: {stdout}");
        Ok(())
    }

    /// The JSON lint report lists no update notice in `notices`. The notice goes to stderr, which
    /// the first assertion shows is active in this run.
    ///
    /// Conformance: N6
    #[test]
    fn lint_json_carries_no_update_notice() -> io::Result<()> {
        let fx = fixture()?;
        let cache = seeded_cache()?;
        let out = run(&fx, cache.path(), &["lint", "doc.md", "--format", "json"]);
        let stderr = String::from_utf8_lossy(&out.stderr);
        assert!(stderr.contains(NOTICE), "stderr: {stderr}");
        let report: serde_json::Value = serde_json::from_slice(&out.stdout)
            .unwrap_or_else(|e| panic!("stdout is not JSON ({e}): {out:?}"));
        let codes: Vec<&str> = report["notices"]
            .as_array()
            .map_or_default(|list| list.iter().filter_map(|n| n["code"].as_str()).collect());
        assert!(!codes.contains(&"update-available"), "notices: {codes:?}");
        Ok(())
    }

    /// `--version --json` is the JSON document that carries the notice, in `notices`.
    ///
    /// Conformance: N6
    #[test]
    fn version_json_carries_the_update_notice_in_notices() -> io::Result<()> {
        let fx = fixture()?;
        let cache = seeded_cache()?;
        let out = run(&fx, cache.path(), &["--version", "--json"]);
        let doc: serde_json::Value = serde_json::from_slice(&out.stdout)
            .unwrap_or_else(|e| panic!("stdout is not JSON ({e}): {out:?}"));
        let notices = doc["notices"].as_array().expect("notices is an array");
        assert_eq!(notices.len(), 1, "notices: {notices:?}");
        assert_eq!(notices[0]["code"], "update-available");
        assert_eq!(notices[0]["x-latest"], "99.0.0");
        Ok(())
    }
}
