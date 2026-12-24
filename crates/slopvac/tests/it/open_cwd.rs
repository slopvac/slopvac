//! `deliver_with` hands the opener the absolute path of the file it wrote, even when flushing
//! the caller's writer changes the working directory first.
//!
//! This file holds one test: it changes the process working directory, so its body runs in a
//! child process (`own_process`).
#![allow(
    clippy::expect_used,
    clippy::unwrap_used,
    reason = "test code: a panic is a failed test"
)]

use slopvac_cli::SystemEnv;
use slopvac_cli::engine::RunOutcome;
use slopvac_cli::output::{Console, Opener, deliver_with};
use std::io::Write;
use std::path::{Path, PathBuf};
use std::sync::Mutex;

/// Accepts writes; its flush moves the process into `elsewhere`.
struct MovingWriter {
    elsewhere: PathBuf,
}

impl Write for MovingWriter {
    fn write(&mut self, buf: &[u8]) -> std::io::Result<usize> {
        Ok(buf.len())
    }

    fn flush(&mut self) -> std::io::Result<()> {
        std::env::set_current_dir(&self.elsewhere)
    }
}

/// Records the path it is asked to open.
#[derive(Default)]
struct Recorder {
    opened: Mutex<Vec<PathBuf>>,
}

impl Opener for Recorder {
    fn open(&self, path: &Path) -> std::io::Result<()> {
        self.opened.lock().unwrap().push(path.to_path_buf());
        Ok(())
    }
}

#[test]
fn the_opener_gets_the_absolute_written_path_after_a_flush_changes_the_cwd() {
    // `cargo test` runs the crate's tests as threads of one process; the body changes the
    // working directory, so it runs alone in a child process.
    let name = crate::test_name!(
        "the_opener_gets_the_absolute_written_path_after_a_flush_changes_the_cwd"
    );
    crate::own_process::in_own_process(name, || {
        let dir = tempfile::tempdir().unwrap();
        let root = dir.path().canonicalize().unwrap();
        let work = root.join("work");
        let elsewhere = root.join("elsewhere");
        std::fs::create_dir(&work).unwrap();
        std::fs::create_dir(&elsewhere).unwrap();
        std::fs::write(elsewhere.join("r.html"), "decoy").unwrap();
        std::env::set_current_dir(&work).unwrap();

        let matches = slopvac_cli::cli::command()
            .try_get_matches_from([
                "slopvac", "lint", "--format", "html", "--open", "--out", "r.html",
            ])
            .unwrap();
        let (_, lint) = matches.subcommand().unwrap();
        let env = SystemEnv;
        let opener = Recorder::default();
        let mut out = MovingWriter { elsewhere };
        let mut err_out = Vec::new();
        deliver_with(
            lint,
            &RunOutcome::default(),
            Console {
                env: &env,
                color: false,
            },
            &mut out,
            &mut err_out,
            &opener,
            false,
        )
        .unwrap();

        assert!(work.join("r.html").is_file());
        assert_eq!(*opener.opened.lock().unwrap(), vec![work.join("r.html")]);
    });
}
