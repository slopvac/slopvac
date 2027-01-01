//! The bytes of the CLI's own failures and help: each case pins the whole of stdout and stderr,
//! with values written out by hand, so a move of the text into the message registry cannot change
//! what a user reads.
#![allow(clippy::expect_used, reason = "test code: a panic is a failed test")]

use slopvac_fs::fork_fence::FencedCommand as _;
use std::io::{self, Write};
use std::path::Path;
use std::process::ExitCode;
use std::time::Duration;

use slopvac_cli::env::MapEnv;
use slopvac_cli::main_with_io;
use snapbox::cmd::{Command, cargo_bin};

const PROFILE: &str = "error[removed-option]: --profile is removed in 3.0. In slopvac.toml, set `profile` for the thresholds and `styles = [\"core:legacy-<profile>\"]` for the 2.x rule levels; `slopvac migrate --preserve-behavior` previews both from a 2.x config; add `--write` to apply them after review.\n";
const BINARY: &str = "error[removed-option]: --binary is removed in 3.0. Vale is gone.\n";
const RULES_DIR: &str = "error[removed-option]: --rules-dir is removed in 3.0. Delete the flag from the command or script, and declare the directory as a local plugin in slopvac.toml by hand; `slopvac migrate` does not rewrite scripts.\n";
const NO_VALE: &str = "error[removed-option]: --no-vale is removed in 3.0. Vale is gone.\n";
const COMMENTS: &str =
    "error[removed-option]: --comments is removed in 3.0. Use --mode code-comments.\n";

fn slopvac(dir: &Path) -> Command {
    Command::new(cargo_bin!("slopvac"))
        .env("NO_COLOR", "1")
        .env_remove("SLOPVAC_LOG")
        .env("SLOPVAC_NO_UPDATE_CHECK", "1")
        .current_dir(dir)
        .timeout(Duration::from_secs(60))
}

/// Run `cmd` and return (exit code, stdout, stderr).
fn run(cmd: Command) -> (Option<i32>, String, String) {
    let assert = cmd.assert();
    let out = assert.get_output();
    (
        out.status.code(),
        String::from_utf8(out.stdout.clone()).expect("utf8 stdout"),
        String::from_utf8(out.stderr.clone()).expect("utf8 stderr"),
    )
}

fn project() -> tempfile::TempDir {
    let dir = tempfile::tempdir().expect("temp dir");
    std::fs::write(dir.path().join("doc.md"), "x\n").expect("document");
    dir
}

#[test]
fn lint_without_a_path_or_stdin_says_so() {
    let dir = project();
    let got = run(slopvac(dir.path()).arg("lint"));
    assert_eq!(
        got,
        (
            Some(2),
            String::new(),
            "error[no-input]: pass paths or use --stdin\n".to_owned()
        )
    );
}

#[rstest::rstest]
#[case::lint_profile(&["lint", "--profile", "strict", "doc.md"], PROFILE)]
#[case::lint_rules_dir(&["lint", "--rules-dir", "rules", "doc.md"], RULES_DIR)]
#[case::lint_no_vale(&["lint", "--no-vale", "doc.md"], NO_VALE)]
#[case::lint_comments(&["lint", "--comments", "doc.md"], COMMENTS)]
#[case::init_profile(&["init", "--profile", "strict"], PROFILE)]
#[case::rules_profile(&["rules", "--profile", "strict"], PROFILE)]
#[case::rules_rules_dir(&["rules", "--rules-dir", "x"], RULES_DIR)]
#[case::explain_profile(&["explain", "--profile", "strict", "x:y"], PROFILE)]
#[case::explain_rules_dir(&["explain", "--rules-dir", "x", "x:y"], RULES_DIR)]
#[case::prime_rules_dir(&["prime", "--rules-dir", "x"], RULES_DIR)]
#[case::prime_rules_dir_repeated(&["prime", "--rules-dir", "a", "--rules-dir", "b"], RULES_DIR)]
#[case::doctor_binary(&["doctor", "--binary", "vale"], BINARY)]
fn a_removed_option_gets_its_pointer(#[case] args: &[&str], #[case] stderr: &str) {
    let dir = project();
    let got = run(slopvac(dir.path()).args(args));
    assert_eq!(got, (Some(2), String::new(), stderr.to_owned()));
}

/// The removed-option pointer comes before the config preflight, so a config that does not
/// parse cannot replace it.
#[rstest::rstest]
#[case::lint_rules_dir(&["lint", "--rules-dir", "old", "doc.md"], RULES_DIR)]
#[case::lint_no_vale(&["lint", "--no-vale", "doc.md"], NO_VALE)]
#[case::rules_rules_dir(&["rules", "--rules-dir", "old"], RULES_DIR)]
#[case::explain_profile(&["explain", "--profile", "strict", "x:y"], PROFILE)]
#[case::reference_rules_dir(&["reference", "--rules-dir", "old"], RULES_DIR)]
#[case::init_profile(&["init", "--profile", "strict"], PROFILE)]
#[case::prime_rules_dir(&["prime", "--rules-dir", "x"], RULES_DIR)]
#[case::doctor_binary(&["doctor", "--binary", "vale"], BINARY)]
fn a_removed_option_beats_a_broken_config(#[case] args: &[&str], #[case] stderr: &str) {
    let dir = project();
    std::fs::write(dir.path().join("slopvac.toml"), "schema_version = [\n").expect("config");
    let got = run(slopvac(dir.path()).args(args));
    assert_eq!(got, (Some(2), String::new(), stderr.to_owned()));
}

/// The `--out` collision check comes before the removed-option refusal (lint-report.md): the
/// refused JSON report goes to stdout and the input stays as it was.
#[test]
fn an_out_collision_beats_a_removed_option() {
    let dir = project();
    let got = run(slopvac(dir.path()).args([
        "lint",
        "--rules-dir",
        "old",
        "--format",
        "json",
        "--out",
        "doc.md",
        "doc.md",
    ]));
    assert_eq!(got.0, Some(2), "{got:?}");
    let report: serde_json::Value = serde_json::from_str(&got.1).expect("a JSON report");
    assert_eq!(report["notices"][0]["code"], "out-names-input", "{report}");
    assert!(got.2.starts_with("error[out-names-input]"), "{got:?}");
    assert_eq!(
        std::fs::read_to_string(dir.path().join("doc.md")).expect("doc"),
        "x\n"
    );
}

/// A `--out` probe that fails for another reason is no collision: the removed-option pointer
/// still comes first. Here `doc.md` is a file, so `doc.md/report.json` cannot be probed.
#[test]
fn a_failed_out_probe_does_not_hide_a_removed_option() {
    let dir = project();
    let got = run(slopvac(dir.path()).args([
        "lint",
        "--rules-dir",
        "old",
        "--out",
        "doc.md/report.json",
        "doc.md",
    ]));
    assert_eq!(got, (Some(2), String::new(), RULES_DIR.to_owned()));
}

/// Usage errors of `--stdin` come before the removed-option pointer (lint-report.md).
#[test]
fn a_stdin_usage_error_beats_a_removed_option() {
    let dir = project();
    let got = run(slopvac(dir.path()).args(["lint", "--stdin", "--fix", "--no-vale"]));
    assert_eq!(
        got,
        (
            Some(2),
            String::new(),
            "error[usage]: --fix is not supported with --stdin because stdin has no file to write back to.\n"
                .to_owned()
        )
    );
}

/// A confirmed collision in the text format reports `out-names-input`, not the pointer.
#[test]
fn a_confirmed_out_collision_in_text_format_beats_a_removed_option() {
    let dir = project();
    let got =
        run(slopvac(dir.path()).args(["lint", "--rules-dir", "old", "--out", "doc.md", "doc.md"]));
    assert_eq!(got.0, Some(2), "{got:?}");
    assert_eq!(got.1, "");
    assert!(got.2.starts_with("error[out-names-input]"), "{got:?}");
    assert_eq!(
        std::fs::read_to_string(dir.path().join("doc.md")).expect("doc"),
        "x\n"
    );
}

#[rstest::rstest]
#[case::unknown_argument(&["report", "--bogus"], "UnknownArgument")]
#[case::missing_value(&["report", "--title"], "InvalidValue")]
fn report_arguments_that_do_not_parse_name_only_the_kind(
    #[case] args: &[&str],
    #[case] kind: &str,
) {
    let dir = project();
    let got = run(slopvac(dir.path()).args(args));
    let stderr = format!(
        "error[usage]: invalid arguments for `slopvac report` ({kind}). Run `slopvac report --help`.\n"
    );
    assert_eq!(got, (Some(2), String::new(), stderr));
}

#[test]
fn man_pages_into_a_path_that_is_a_file_fail_with_the_io_kind() {
    let dir = project();
    let got = run(slopvac(dir.path()).args(["man", "--out-dir", "doc.md"]));
    assert_eq!(
        got,
        (
            Some(2),
            String::new(),
            "error[output-failed]: cannot write man pages: entity already exists\n".to_owned()
        )
    );
}

struct ClosedPipe;

impl Write for ClosedPipe {
    fn write(&mut self, _: &[u8]) -> io::Result<usize> {
        Err(io::ErrorKind::BrokenPipe.into())
    }

    fn flush(&mut self) -> io::Result<()> {
        Err(io::ErrorKind::BrokenPipe.into())
    }
}

#[test]
fn output_that_cannot_be_written_to_stdout_fails_with_the_io_kind() {
    let mut err = Vec::new();
    let code = main_with_io(
        ["slopvac", "cli-reference"],
        &MapEnv::default(),
        &mut ClosedPipe,
        &mut err,
    );
    assert_eq!(code, ExitCode::from(2));
    assert_eq!(
        String::from_utf8(err).expect("utf8 stderr"),
        "error[output-failed]: cannot write output: broken pipe\n"
    );
}

/// A stdout that takes some bytes, then closes. It counts every write attempt and records
/// the attempt that first failed.
struct ClosesAfter {
    got: Vec<u8>,
    room: usize,
    attempts: usize,
    failed_at: Option<usize>,
}

impl Write for ClosesAfter {
    fn write(&mut self, buf: &[u8]) -> io::Result<usize> {
        self.attempts += 1;
        if self.room == 0 {
            self.failed_at.get_or_insert(self.attempts);
            return Err(io::ErrorKind::BrokenPipe.into());
        }
        let n = self.room.min(buf.len());
        self.got.extend_from_slice(&buf[..n]);
        self.room -= n;
        Ok(n)
    }

    fn flush(&mut self) -> io::Result<()> {
        Ok(())
    }
}

/// A stdout that closes part way through the output fails the run like one closed from the
/// start, and what it took is the start of the output: the redactor makes no write attempt
/// after the first failed one, at the end of the run either.
#[test]
fn a_stdout_that_closes_early_fails_with_the_io_kind() {
    let mut full = Vec::new();
    let code = main_with_io(
        ["slopvac", "cli-reference"],
        &MapEnv::default(),
        &mut full,
        &mut Vec::new(),
    );
    assert_eq!(code, ExitCode::SUCCESS);
    let mut out = ClosesAfter {
        got: Vec::new(),
        room: 100,
        attempts: 0,
        failed_at: None,
    };
    let mut err = Vec::new();
    let code = main_with_io(
        ["slopvac", "cli-reference"],
        &MapEnv::default(),
        &mut out,
        &mut err,
    );
    assert_eq!(code, ExitCode::from(2));
    assert_eq!(
        String::from_utf8(err).expect("utf8 stderr"),
        "error[output-failed]: cannot write output: broken pipe\n"
    );
    assert_eq!(out.got, full[..100]);
    assert_eq!(Some(out.attempts), out.failed_at);
}

#[test]
fn a_language_server_that_stops_in_error_reports_its_reason() {
    let dir = project();
    // `params` is a number, so the server cannot read the initialize request.
    let body = r#"{"jsonrpc":"2.0","id":1,"method":"initialize","params":5}"#;
    let frame = format!("Content-Length: {}\r\n\r\n{body}", body.len());
    let got = run(slopvac(dir.path()).arg("lsp").stdin(frame));
    assert_eq!(
        got,
        (
            Some(2),
            String::new(),
            "error[lsp-initialize-invalid]: invalid initialize parameters: data error at line 0, column 0\n"
                .to_owned()
        )
    );
}

/// One JSON-RPC message as a `Content-Length` frame.
fn frame(body: &str) -> String {
    format!("Content-Length: {}\r\n\r\n{body}", body.len())
}

const INITIALIZE: &str =
    r#"{"jsonrpc":"2.0","id":1,"method":"initialize","params":{"capabilities":{}}}"#;
const INITIALIZED: &str = r#"{"jsonrpc":"2.0","method":"initialized","params":{}}"#;

/// A client that ends the connection before the handshake finishes, or sends `exit` before
/// `initialize`, gets exit 2 and `lsp-protocol-error`, not a closed-connection code. The
/// `exit_before_initialize_ends_with_protocol_error` case pins the CLI outcome only: a server that
/// ignored `exit` would end the same way, because the reader stops and the channel closes. Only a
/// client that sends nothing leaves stdout empty; in the other cases the server may or may not
/// flush a reply before it exits, so stdout is not pinned.
#[rstest::rstest]
#[case::eof_before_initialization(String::new(), true)]
#[case::exit_before_initialize_ends_with_protocol_error(
    frame(r#"{"jsonrpc":"2.0","method":"exit"}"#),
    false
)]
#[case::eof_before_initialized(frame(INITIALIZE), false)]
fn a_client_that_breaks_the_handshake_is_a_protocol_error(
    #[case] stdin: String,
    #[case] empty_stdout: bool,
) {
    let dir = project();
    let (code, stdout, stderr) = run(slopvac(dir.path()).arg("lsp").stdin(stdin));
    assert_eq!(code, Some(2), "{stderr}");
    assert_eq!(
        stderr,
        "error[lsp-protocol-error]: language server protocol error\n"
    );
    if empty_stdout {
        assert_eq!(stdout, "");
    }
}

/// A malformed frame after the handshake ends the reader thread with an I/O error. The server
/// itself stops cleanly, so the code is the I/O one, and the message holds the error kind only.
/// The test reads the initialize response before it sends the frame, because the CLI may exit
/// before the writer flushes a response that is still queued when the reader fails. Every
/// blocking step runs against a 60-second deadline that only acts on failure: the child is killed
/// and reaped, and the test fails with a message.
#[test]
fn a_malformed_frame_after_the_handshake_is_an_io_failure() {
    use std::io::Read;
    use std::process::{Child, Command as Std, Stdio};
    use std::sync::mpsc;

    /// A child that is killed and reaped when dropped, so a failing `expect` leaks no process.
    struct Reaper(Child);

    impl Drop for Reaper {
        fn drop(&mut self) {
            // The child may already be reaped; both calls then fail harmlessly.
            self.0.kill().ok();
            self.0.wait().ok();
        }
    }

    /// Run `f` on a thread and wait for its result; on timeout kill and reap `child`, then fail.
    fn within<T: Send + 'static>(
        child: &mut Child,
        what: &str,
        f: impl FnOnce() -> T + Send + 'static,
    ) -> T {
        let (tx, rx) = mpsc::channel();
        std::thread::spawn(move || {
            // The receiver is gone only after a timeout, so a failed send is harmless.
            tx.send(f()).ok();
        });
        if let Ok(value) = rx.recv_timeout(Duration::from_secs(60)) {
            value
        } else {
            child.kill().ok();
            child.wait().ok();
            panic!("timed out after 60 seconds waiting for {what}");
        }
    }

    let dir = project();
    let mut child = Reaper(
        Std::new(cargo_bin!("slopvac"))
            .arg("lsp")
            .env("NO_COLOR", "1")
            .env_remove("SLOPVAC_LOG")
            .env("SLOPVAC_NO_UPDATE_CHECK", "1")
            .current_dir(dir.path())
            .stdin(Stdio::piped())
            .stdout(Stdio::piped())
            .stderr(Stdio::piped())
            .spawn_fenced()
            .expect("spawn"),
    );
    let mut stdin = child.0.stdin.take().expect("stdin");
    let mut stdout = child.0.stdout.take().expect("stdout");
    let mut stderr = child.0.stderr.take().expect("stderr");
    stdin
        .write_all(frame(INITIALIZE).as_bytes())
        .expect("initialize");
    stdin.flush().expect("flush");
    // Read one frame: headers up to the blank line, then the body.
    let body = within(&mut child.0, "the initialize response", move || {
        let mut head = Vec::new();
        let mut byte = [0_u8; 1];
        while !head.ends_with(b"\r\n\r\n") {
            stdout.read_exact(&mut byte).expect("response header");
            head.push(byte[0]);
        }
        let head = String::from_utf8(head).expect("utf8 header");
        let len: usize = head
            .lines()
            .find_map(|l| l.strip_prefix("Content-Length: "))
            .expect("content length")
            .parse()
            .expect("length");
        let mut body = vec![0_u8; len];
        stdout.read_exact(&mut body).expect("response body");
        String::from_utf8(body).expect("utf8 body")
    });
    assert!(body.contains("\"id\":1"), "the initialize response: {body}");
    stdin
        .write_all(format!("{}Content-Length: nope\r\n\r\n", frame(INITIALIZED)).as_bytes())
        .expect("malformed frame");
    drop(stdin);
    let err = within(&mut child.0, "the server to exit", move || {
        let mut err = String::new();
        stderr.read_to_string(&mut err).expect("stderr");
        err
    });
    let status = child.0.wait().expect("wait");
    assert_eq!(status.code(), Some(2), "{err}");
    assert_eq!(
        err,
        "error[lsp-io-failed]: language server input or output failed: invalid data\n"
    );
}

#[test]
fn the_hidden_cli_reference_command_keeps_its_help() {
    let dir = project();
    let got = run(slopvac(dir.path()).args(["cli-reference", "--help"]));
    let help = "Print the Markdown CLI reference.\n\
\n\
Usage: slopvac cli-reference [OPTIONS]\n\
\n\
Options:\n      --offline       Slopvac opens no network connection. A plugin that declares network use does not start. A plugin that does start is not network-sandboxed. SLOPVAC_OFFLINE=1 and `[network] offline = true` do the same. Nothing turns it off.\n      --color <WHEN>  Colour output. NO_COLOR turns colour off unless --color or --no-color is given. [possible values: auto, always, never]\n      --no-color      Alias for --color never.\n  -h, --help          Print help\n";
    assert_eq!(got, (Some(0), help.to_owned(), String::new()));
}
