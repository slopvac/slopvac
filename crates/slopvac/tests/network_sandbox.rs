//! Conformance test N1 (policies.md section 4): with the update check off, the commands that
//! have no network path make no network connection. The test also checks that each command
//! leaves no persistent change in its scratch project, which holds the redirected HOME and
//! temporary directory. It does not see writes anywhere else.
//!
//! Each command runs with `http_proxy`, `https_proxy` and `all_proxy` (upper and lower case)
//! pointed at a loopback `TcpListener` and `no_proxy` empty. After the run a non-blocking
//! `accept` must find no queued connection. The project and a scratch HOME are snapshotted
//! before and after, and the two must match, so a command that writes a cache, a state file
//! or a stray temporary file fails. `TMPDIR` points under the project, so a write to the system
//! temporary directory lands in the snapshot. The snapshot records each entry's type, a
//! file's bytes and a symlink's target without following links.
//!
//! The snapshot compares the state before and after the run. It cannot see a write that the
//! command reverts before it exits.
//!
//! The gap: this is a tripwire, not a sandbox. A client that ignores the proxy variables
//! would connect without being seen. Code review covers that. The test needs no privilege and
//! runs on every platform with a loopback interface.
//!
//! `a_connection_through_the_proxy_trips_the_wire` shows the wire works: a fixture that does
//! connect through the proxy must fail the same assertion.
#![allow(
    clippy::expect_used,
    clippy::panic,
    reason = "test code: a panic is a failed test"
)]

mod conformance {
    use std::collections::BTreeMap;
    use std::net::TcpListener;
    use std::path::{Path, PathBuf};
    use std::time::Duration;

    use assert_cmd::Command;
    use rstest::rstest;

    const PROXY_VARIABLES: [&str; 6] = [
        "http_proxy",
        "https_proxy",
        "all_proxy",
        "HTTP_PROXY",
        "HTTPS_PROXY",
        "ALL_PROXY",
    ];

    fn scratch() -> tempfile::TempDir {
        tempfile::tempdir().expect("scratch directory")
    }

    fn binary() -> PathBuf {
        Command::cargo_bin("slopvac")
            .expect("binary builds")
            .get_program()
            .into()
    }

    /// One entry in a snapshot. Symlinks are recorded, never followed.
    #[derive(Debug, PartialEq, Eq)]
    enum Entry {
        Dir,
        File(Vec<u8>),
        Link(PathBuf),
        Other,
    }

    /// Every entry under `root`, keyed by relative path, without following symlinks.
    fn snapshot(root: &Path) -> BTreeMap<PathBuf, Entry> {
        fn walk(root: &Path, dir: &Path, out: &mut BTreeMap<PathBuf, Entry>) {
            for entry in std::fs::read_dir(dir).expect("read dir") {
                let path = entry.expect("entry").path();
                let rel = path.strip_prefix(root).expect("under root").to_path_buf();
                let kind = std::fs::symlink_metadata(&path)
                    .expect("entry metadata")
                    .file_type();
                if kind.is_symlink() {
                    out.insert(rel, Entry::Link(std::fs::read_link(&path).expect("link")));
                } else if kind.is_dir() {
                    out.insert(rel, Entry::Dir);
                    walk(root, &path, out);
                } else if kind.is_file() {
                    out.insert(rel, Entry::File(std::fs::read(&path).expect("read file")));
                } else {
                    out.insert(rel, Entry::Other);
                }
            }
        }
        let mut out = BTreeMap::new();
        walk(root, root, &mut out);
        out
    }

    /// Result of one run under the tripwire.
    struct Run {
        stdout: String,
        stderr: String,
        code: Option<i32>,
        connections: usize,
        before: BTreeMap<PathBuf, Entry>,
        after: BTreeMap<PathBuf, Entry>,
    }

    /// Run `program args` in a fresh project with every proxy variable aimed at a loopback
    /// listener, and count the connections the listener queued.
    fn run_under_tripwire(program: &Path, args: &[&str]) -> Run {
        let listener = TcpListener::bind("127.0.0.1:0").expect("bind loopback");
        listener.set_nonblocking(true).expect("non-blocking");
        let proxy = format!("http://{}", listener.local_addr().expect("address"));

        let project = scratch();
        let root = project.path();
        let home = root.join("home");
        std::fs::create_dir_all(&home).expect("home");
        let tmp = root.join("tmp");
        std::fs::create_dir_all(&tmp).expect("tmp");
        let outside = scratch();
        std::fs::write(root.join("slopvac.toml"), "schema_version = 3\n").expect("config");
        std::fs::write(root.join("a.md"), "The cache holds 10 entries.\n").expect("a.md");
        std::fs::write(root.join("b.md"), "The cache holds 20 entries.\n").expect("b.md");

        let before = snapshot(root);
        let mut cmd = Command::new(program);
        cmd.args(args)
            .current_dir(root)
            .timeout(Duration::from_secs(60))
            .env_clear()
            .env("PATH", std::env::var_os("PATH").unwrap_or_default())
            .env("HOME", &home)
            .env("TMPDIR", &tmp)
            .env("N1_OUTSIDE", outside.path())
            .env("XDG_CACHE_HOME", home.join("cache"))
            .env("XDG_CONFIG_HOME", home.join("config"))
            .env("XDG_DATA_HOME", home.join("data"))
            .env("XDG_STATE_HOME", home.join("state"))
            .env("SLOPVAC_NO_UPDATE_CHECK", "1")
            .env("NO_COLOR", "1")
            .env("no_proxy", "")
            .env("NO_PROXY", "");
        for name in PROXY_VARIABLES {
            cmd.env(name, &proxy);
        }
        let out = cmd
            .output()
            .unwrap_or_else(|e| panic!("{args:?} did not finish: {e}"));
        let after = snapshot(root);

        let mut connections = 0;
        loop {
            match listener.accept() {
                Ok(_) => connections += 1,
                Err(e) if e.kind() == std::io::ErrorKind::WouldBlock => break,
                Err(e) if e.kind() == std::io::ErrorKind::Interrupted => {}
                Err(e) => panic!("the tripwire listener failed to accept: {e}"),
            }
        }
        Run {
            stdout: String::from_utf8_lossy(&out.stdout).into_owned(),
            stderr: String::from_utf8_lossy(&out.stderr).into_owned(),
            code: out.status.code(),
            connections,
            before,
            after,
        }
    }

    fn assert_no_connection_and_no_writes(run: &Run, what: &str) {
        assert_eq!(
            run.connections, 0,
            "{what} connected to the proxy tripwire {} time(s)",
            run.connections
        );
        assert_eq!(
            run.before, run.after,
            "{what} changed files in its project or HOME"
        );
    }

    /// Conformance: N1
    #[rstest]
    #[case::lint(&["lint", "a.md"], 0, "a.md: PASS")]
    #[case::validate(&["validate"], 0, "")]
    #[case::rules(&["rules"], 0, "chat-leakage")]
    #[case::explain(&["explain", "core:ai-residue.chat-leakage"], 0, "chat-leakage")]
    #[case::prime(&["prime"], 0, "slopvac")]
    #[case::reference(&["reference"], 0, "# Rules reference")]
    #[case::claims(&["claims", "b.md", "--original", "a.md"], 0, "\"change\": \"changed\"")]
    fn a_command_with_no_network_path_finishes_with_no_connection(
        #[case] args: &[&str],
        #[case] expected_exit: i32,
        #[case] marker: &str,
    ) {
        let run = run_under_tripwire(&binary(), args);
        let (stdout, stderr) = (&run.stdout, &run.stderr);
        assert_no_connection_and_no_writes(&run, &format!("{args:?}"));
        assert_eq!(
            run.code,
            Some(expected_exit),
            "{args:?}\nstdout: {stdout}\nstderr: {stderr}"
        );
        assert!(stdout.contains(marker), "{args:?} printed:\n{stdout}");
        let expects_error = expected_exit != 0;
        assert_eq!(
            stderr.contains("error["),
            expects_error,
            "{args:?}\nstderr: {stderr}"
        );
        assert!(
            !stderr.contains("offline-network-needed"),
            "{args:?} needed the network:\n{stderr}"
        );
    }

    /// The red run: a fixture that connects to the address in `http_proxy` must trip the
    /// wire. Without `should_panic` this test fails with the connection message.
    #[test]
    #[cfg(unix)]
    #[should_panic(expected = "connected to the proxy tripwire 1 time(s)")]
    fn a_connection_through_the_proxy_trips_the_wire() {
        let script = r#"exec 3<>"/dev/tcp/127.0.0.1/${http_proxy##*:}""#;
        let run = run_under_tripwire(Path::new("bash"), &["-c", script]);
        assert_no_connection_and_no_writes(&run, "the connecting fixture");
    }

    /// The red run for writes: a fixture that writes to the system temporary directory
    /// (`TMPDIR`, under the project) must fail the snapshot check.
    #[test]
    #[cfg(unix)]
    #[should_panic(expected = "changed files in its project or HOME")]
    fn a_write_to_the_temporary_directory_trips_the_snapshot() {
        let run = run_under_tripwire(Path::new("bash"), &["-c", r#"echo x > "$TMPDIR/stray""#]);
        assert_no_connection_and_no_writes(&run, "the writing fixture");
    }

    /// The red run for symlinks: replacing `a.md` with a link to a same-content copy outside
    /// the project must fail the snapshot check.
    #[test]
    #[cfg(unix)]
    #[should_panic(expected = "changed files in its project or HOME")]
    fn replacing_a_file_with_a_link_to_a_copy_trips_the_snapshot() {
        let script = r#"cp a.md "$N1_OUTSIDE/a.md" && rm a.md && ln -s "$N1_OUTSIDE/a.md" a.md"#;
        let run = run_under_tripwire(Path::new("bash"), &["-c", script]);
        assert_no_connection_and_no_writes(&run, "the linking fixture");
    }
}
