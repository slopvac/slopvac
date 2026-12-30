//! The GitHub CLI: print the exact `gh issue create` command, or run it after the user said yes.
//!
//! Slopvac never sees a token. `gh` holds the login; slopvac starts it with an argument list (no
//! shell), the host and repository pinned to [`HOST`] and [`REPOSITORY`], and the title and body
//! file it printed. `GH_HOST` and `GH_REPO` are cleared from the child's environment, so nothing
//! in the caller's environment can send the issue elsewhere.

use std::ffi::{OsStr, OsString};
use std::io::Read;
use std::os::unix::process::CommandExt as _;
use std::path::{Path, PathBuf};
use std::process::{Command, Stdio};
use std::time::{Duration, Instant};

use slopvac_plugins::process::leader::{has_exited, kill_group, lead};

use super::REPOSITORY;
use super::messages::{ReportPhrase, ReportText, phrase, say};

/// The only host a report goes to.
pub const HOST: &str = "github.com";

/// How long one `gh` call may run.
pub const GH_TIMEOUT: Duration = Duration::from_secs(60);

/// Why `gh` could not create the issue. The text holds no output of `gh`.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum GhError {
    /// No trusted `PATH` directory holds `gh`, or it could not be started.
    Missing,
    /// `gh auth status` failed: no login.
    NotLoggedIn,
    /// `gh issue create` or `gh issue list` failed or timed out.
    Failed(Option<i32>),
    /// `gh issue list` answered with more than could be read, or its answer could not be read.
    Unreadable,
    /// `gh issue list` answered with text that is not the expected list, or waiting for `gh` or
    /// reading its answer failed. The cause holds the kind of failure and its position or code,
    /// never the text.
    Undecodable(Decode),
}

/// Why an answer could not be used: the kind of failure and where it is, never any of the answer.
/// The error text of a decoder can quote a value (policies 1.7), so nothing of it is kept.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Decode {
    detail: Detail,
}

#[derive(Debug, Clone, PartialEq, Eq)]
enum Detail {
    /// The answer is not the expected JSON: the kind of failure and its position.
    Json {
        category: &'static str,
        line: usize,
        column: usize,
    },
    /// The answer is not UTF-8: how far it is valid, and the length of the bad sequence.
    Utf8 {
        valid_up_to: usize,
        error_len: Option<usize>,
    },
    /// A step that waits for the child or reads its answer failed.
    Io {
        step: &'static str,
        kind: String,
        os_code: Option<i32>,
    },
}

impl Decode {
    pub(super) fn json(error: &serde_json::Error) -> Self {
        use serde_json::error::Category;
        Self {
            detail: Detail::Json {
                category: match error.classify() {
                    Category::Io => "io",
                    Category::Syntax => "syntax",
                    Category::Data => "data",
                    Category::Eof => "end of input",
                },
                line: error.line(),
                column: error.column(),
            },
        }
    }

    pub(super) fn utf8(error: &std::str::Utf8Error) -> Self {
        Self {
            detail: Detail::Utf8 {
                valid_up_to: error.valid_up_to(),
                error_len: error.error_len(),
            },
        }
    }

    /// A failed step, with the kind and the OS code of its I/O error. `kind` is a fixed phrase
    /// of the standard library, so it holds no path.
    pub(super) fn io(step: &'static str, error: &std::io::Error) -> Self {
        Self {
            detail: Detail::Io {
                step,
                kind: error.kind().to_string(),
                os_code: error.raw_os_error(),
            },
        }
    }

    /// The reader gave no answer in time.
    pub(super) fn unfinished() -> Self {
        Self {
            detail: Detail::Io {
                step: "read",
                kind: "no answer in time".to_owned(),
                os_code: None,
            },
        }
    }
}

impl std::fmt::Display for Decode {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        let text = match &self.detail {
            Detail::Json {
                category,
                line,
                column,
            } => say(&ReportText::DecodeFailure {
                category: (*category).to_owned(),
                line: line.to_string(),
                column: column.to_string(),
            }),
            Detail::Utf8 {
                valid_up_to,
                error_len,
            } => say(&ReportText::Utf8Failure {
                valid_up_to: valid_up_to.to_string(),
                error_len: error_len
                    .map_or_else(|| "cut off at the end".to_owned(), |n| n.to_string()),
            }),
            Detail::Io {
                step,
                kind,
                os_code,
            } => say(&ReportText::ReadFailure {
                step: (*step).to_owned(),
                kind: kind.clone(),
                code: os_code.map_or_else(|| "none".to_owned(), |c| c.to_string()),
            }),
        };
        f.write_str(&text)
    }
}

impl std::error::Error for Decode {}

impl std::fmt::Display for GhError {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            Self::Missing => f.write_str(&phrase(ReportPhrase::GhMissingShort)),
            Self::NotLoggedIn => f.write_str(&phrase(ReportPhrase::GhNotLoggedInShort)),
            Self::Failed(Some(code)) => f.write_str(&say(&ReportText::GhFailedExit {
                code: code.to_string(),
            })),
            Self::Failed(None) => f.write_str(&phrase(ReportPhrase::GhFailedTimeout)),
            Self::Unreadable | Self::Undecodable(_) => {
                f.write_str(&phrase(ReportPhrase::GhFailedUnreadable))
            }
        }
    }
}

impl std::error::Error for GhError {
    fn source(&self) -> Option<&(dyn std::error::Error + 'static)> {
        match self {
            Self::Undecodable(cause) => Some(cause),
            _ => None,
        }
    }
}

/// The GitHub CLI.
pub trait Gh {
    /// Check that `gh` exists and is logged in.
    fn check(&self) -> Result<(), GhError>;
    /// Create the issue and return what `gh` printed (the issue URL).
    fn create(&self, title: &str, body_file: &Path) -> Result<String, GhError>;
    /// The open issues whose title may match `title`, at most [`SEARCH_LIMIT`] of them.
    fn search(&self, title: &str) -> Result<Vec<Found>, GhError>;
}

/// An open issue that a search found.
#[derive(Debug, Clone, PartialEq, Eq, serde::Deserialize)]
pub struct Found {
    /// The issue title.
    pub title: String,
    /// The issue URL.
    pub url: String,
}

/// The most issues one search returns.
pub const SEARCH_LIMIT: usize = 30;

/// The most bytes of the answer to a search that are read. A larger answer cannot be a list of
/// [`SEARCH_LIMIT`] issues, so it is refused as unreadable.
const SEARCH_ANSWER_CAP: usize = 64 * 1024;

/// The most bytes of the answer to `create` or `auth status` that are read.
const SHORT_ANSWER_CAP: usize = 1024;

/// The real `gh`.
#[derive(Debug, Clone)]
pub struct SystemGh {
    /// The `gh` that every call starts, or `None` when no trusted directory holds one.
    program: Option<PathBuf>,
    timeout: Duration,
}

impl SystemGh {
    /// A `gh` at `program` with its own deadline. Tests use it to point at a stand-in.
    #[must_use]
    pub fn at(program: impl Into<OsString>, timeout: Duration) -> Self {
        Self {
            program: Some(PathBuf::from(program.into())),
            timeout,
        }
    }

    /// The `gh` of one run: the first in a trusted directory of `search` (default: the `PATH`
    /// variable). The lookup runs once, so every call starts the same file. `project_root`
    /// anchors the check that `gh` is not in the project.
    #[must_use]
    pub fn find(search: Option<&OsStr>, project_root: &Path, timeout: Duration) -> Self {
        Self {
            program: slopvac_fs::find_trusted("gh", search, project_root),
            timeout,
        }
    }

    /// The program to start, or [`GhError::Missing`] when no trusted directory holds `gh`.
    fn program(&self) -> Result<&OsStr, GhError> {
        self.program
            .as_deref()
            .map(Path::as_os_str)
            .ok_or(GhError::Missing)
    }
}

/// `owner/repo` with the host in front, so `gh` cannot read it as another host's repository.
fn qualified_repository() -> String {
    format!("{HOST}/{REPOSITORY}")
}

/// The argument list of `gh issue list`, after the program name: the open issues of the
/// repository whose title holds `title` as a phrase. The phrase is quoted, with each quote and
/// backslash escaped, so words of the title cannot act as search qualifiers. Code compares the
/// titles it gets back, so the search only has to find the candidates.
#[must_use]
pub fn search_args(title: &str) -> Vec<OsString> {
    let phrase = title.replace('\\', r"\\").replace('"', "\\\"");
    let query = format!("\"{phrase}\" in:title");
    [
        "issue",
        "list",
        "-R",
        &qualified_repository(),
        "--state",
        "open",
        "--search",
        &query,
        "--json",
        "number,title,url",
        "--limit",
        &SEARCH_LIMIT.to_string(),
    ]
    .iter()
    .map(OsString::from)
    .collect()
}

/// The argument list of `gh issue create`, after the program name. The body path stays an
/// `OsString`, so a path that is not UTF-8 reaches `gh` unchanged.
#[must_use]
pub fn create_args(title: &str, body_file: &Path) -> Vec<OsString> {
    let mut args: Vec<OsString> = [
        "issue",
        "create",
        "-R",
        &qualified_repository(),
        "--title",
        title,
        "--body-file",
    ]
    .iter()
    .map(OsString::from)
    .collect();
    args.push(body_file.as_os_str().to_owned());
    args
}

/// Quote one word for a POSIX shell: single quotes, with `'` written as `'\''`.
#[must_use]
pub fn sh_quote(word: &str) -> String {
    if !word.is_empty()
        && word
            .bytes()
            .all(|b| b.is_ascii_alphanumeric() || b"-_./=:@%+".contains(&b))
    {
        return word.to_owned();
    }
    format!("'{}'", word.replace('\'', "'\\''"))
}

/// The command line a user can paste into a POSIX shell, or `None` when it cannot be printed
/// safely: the body path is not UTF-8 or holds a control character.
#[must_use]
pub fn command_line(title: &str, body_file: &Path) -> Option<String> {
    body_file.to_str()?;
    let mut words = vec!["gh".to_owned()];
    words.extend(
        create_args(title, body_file)
            .iter()
            .map(|w| w.to_string_lossy().into_owned()),
    );
    // A terminal would act on an escape sequence even inside quotes.
    if words.iter().any(|w| w.chars().any(char::is_control)) {
        return None;
    }
    Some(
        words
            .iter()
            .map(|w| sh_quote(w))
            .collect::<Vec<_>>()
            .join(" "),
    )
}

/// Whether `now` is at or past `deadline`. The run loop asks only this, so one test pins the
/// boundary.
fn expired(now: Instant, deadline: Instant) -> bool {
    now >= deadline
}

/// What one run of `gh` answered.
struct Answer {
    /// The exit status, `None` when the run was killed at the deadline.
    code: Option<i32>,
    /// The first `cap` bytes of standard output, as written.
    out: Vec<u8>,
    /// Standard output held more than `cap` bytes.
    overflow: bool,
}

/// Start `gh` as the leader of its own group, or `None` when the fence was not free by
/// `deadline`.
fn start(command: &mut Command, deadline: Instant) -> Result<Option<std::process::Child>, GhError> {
    match slopvac_fs::fork_fence::spawn_by(lead(command), deadline) {
        Ok(child) => Ok(Some(child)),
        Err(e) if e.kind() == std::io::ErrorKind::TimedOut => Ok(None),
        Err(_) => Err(GhError::Missing),
    }
}

/// The answer of a run that passed its deadline: no exit code and no output.
fn timed_out() -> Answer {
    Answer {
        code: None,
        out: Vec::new(),
        overflow: false,
    }
}

/// Read standard output to its end, so the child never blocks on a full pipe. Keep the first
/// `cap` bytes, and say whether there were more.
fn drain(mut stdout: impl Read, cap: usize) -> std::io::Result<(Vec<u8>, bool)> {
    let mut kept = Vec::new();
    let limit = u64::try_from(cap).unwrap_or(u64::MAX).saturating_add(1);
    stdout.by_ref().take(limit).read_to_end(&mut kept)?;
    let overflow = kept.len() > cap;
    if overflow {
        kept.truncate(cap);
        std::io::copy(&mut stdout, &mut std::io::sink())?;
    }
    Ok((kept, overflow))
}

/// Run `program` with `args`, no input, in a process group of its own, and kill the group at
/// the deadline. The program name it receives is `gh`, whatever the resolved file is called, so
/// a shim that picks its tool by that name, such as a mise shim, runs `gh`. Standard output is
/// read on a thread while the child runs. Standard error goes to the null device, so it cannot
/// fill a pipe either.
fn run(
    program: &OsStr,
    args: &[OsString],
    timeout: Duration,
    cap: usize,
) -> Result<Answer, GhError> {
    #[cfg(test)]
    tests::RUN_TIMEOUT.with(|t| t.set(Some(timeout)));
    let mut command = Command::new(program);
    command
        .arg0("gh")
        .args(args)
        .env("GH_PROMPT_DISABLED", "1")
        .env_remove("GH_HOST")
        .env_remove("GH_REPO")
        .stdin(Stdio::null())
        .stdout(Stdio::piped())
        .stderr(Stdio::null());
    // The fence wait spends the run's budget too: a writer that holds the fence past it ends
    // the run as a timeout, before `gh` starts.
    let deadline = Instant::now() + timeout;
    let Some(mut child) = start(&mut command, deadline)? else {
        return Ok(timed_out());
    };
    let Some(stdout) = child.stdout.take() else {
        kill_group(&child);
        let _ = child.kill();
        let _ = child.wait();
        return Err(GhError::Failed(None));
    };
    let (sender, receiver) = crossbeam_channel::bounded(1);
    std::thread::spawn(move || {
        // The receiver is gone after a timeout, and nobody needs the answer then.
        let _ = sender.send(drain(stdout, cap));
    });
    #[cfg(test)]
    if let Err(why) = tests::await_ready() {
        // The test fails, but what the fake `gh` started must not outlive it, and the child
        // must not stay a zombie.
        kill_group(&child);
        let _ = child.kill();
        let _ = child.wait();
        panic!("{why}");
    }
    // A test arms the deadline once its fixture is ready, so the fixture's setup is not charged.
    #[cfg(test)]
    let deadline = Instant::now() + timeout;
    loop {
        match has_exited(&child) {
            Ok(true) => break,
            Ok(false) if !expired(Instant::now(), deadline) => {
                std::thread::sleep(Duration::from_millis(10));
            }
            Err(e) => {
                kill_group(&child);
                let _ = child.kill();
                let _ = child.wait();
                return Err(GhError::Undecodable(Decode::io("wait", &e)));
            }
            Ok(false) => {
                kill_group(&child);
                let _ = child.kill();
                let _ = child.wait();
                // Every holder of the pipe is dead, so the reader ends at once. The wait is
                // bounded anyway, and the answer is not needed.
                let _ = receiver.recv_timeout(Duration::from_secs(1));
                return Ok(timed_out());
            }
        }
    }
    // What `gh` started and left running would hold its output open: end it while the pid of
    // the group is still reserved.
    kill_group(&child);
    let status = child
        .wait()
        .map_err(|e| GhError::Undecodable(Decode::io("wait", &e)))?;
    let wait = deadline
        .saturating_duration_since(Instant::now())
        .max(Duration::from_secs(1));
    let (kept, overflow) = match receiver.recv_timeout(wait) {
        Ok(Ok(read)) => read,
        Ok(Err(e)) => return Err(GhError::Undecodable(Decode::io("read", &e))),
        Err(_) => return Err(GhError::Undecodable(Decode::unfinished())),
    };
    Ok(Answer {
        code: status.code(),
        out: kept,
        overflow,
    })
}

impl Gh for SystemGh {
    fn check(&self) -> Result<(), GhError> {
        let args: Vec<OsString> = ["auth", "status", "--hostname", HOST]
            .iter()
            .map(OsString::from)
            .collect();
        match run(self.program()?, &args, self.timeout, SHORT_ANSWER_CAP)?.code {
            Some(0) => Ok(()),
            _ => Err(GhError::NotLoggedIn),
        }
    }

    fn create(&self, title: &str, body_file: &Path) -> Result<String, GhError> {
        let answer = run(
            self.program()?,
            &create_args(title, body_file),
            self.timeout,
            SHORT_ANSWER_CAP,
        )?;
        match answer.code {
            Some(0) => Ok(String::from_utf8_lossy(&answer.out).trim().to_owned()),
            code => Err(GhError::Failed(code)),
        }
    }

    fn search(&self, title: &str) -> Result<Vec<Found>, GhError> {
        let answer = run(
            self.program()?,
            &search_args(title),
            self.timeout,
            SEARCH_ANSWER_CAP,
        )?;
        match answer.code {
            // More than the cap cannot be a list of `SEARCH_LIMIT` issues, whatever its start says.
            Some(0) if answer.overflow => Err(GhError::Unreadable),
            Some(0) => {
                let text = String::from_utf8(answer.out)
                    .map_err(|e| GhError::Undecodable(Decode::utf8(&e.utf8_error())))?;
                serde_json::from_str(&text).map_err(|e| GhError::Undecodable(Decode::json(&e)))
            }
            code => Err(GhError::Failed(code)),
        }
    }
}

#[cfg(all(test, unix))]
#[path = "../../../../test-support/child_writer.rs"]
mod child_writer;

#[cfg(test)]
mod tests {
    #[cfg(unix)]
    use super::child_writer;
    use super::*;
    #[cfg(unix)]
    use slopvac_fs::fork_fence::FencedCommand as _;

    #[test]
    fn quoting_is_safe_for_a_posix_shell() {
        for (word, want) in [
            ("plain-word_1.md", "plain-word_1.md"),
            ("", "''"),
            ("two words", "'two words'"),
            ("it's", "'it'\\''s'"),
            ("a;b|c&d$(x)`y`", "'a;b|c&d$(x)`y`'"),
            ("[bug]: crash \"x\"", "'[bug]: crash \"x\"'"),
            ("-rf", "-rf"),
        ] {
            assert_eq!(sh_quote(word), want, "{word}");
        }
    }

    #[test]
    fn the_command_pins_the_host_and_repository_and_takes_the_body_from_a_file() {
        let line = command_line("[bug]: it's broken", Path::new("/tmp/body file.md"));
        assert_eq!(
            line.as_deref(),
            Some(
                "gh issue create -R github.com/slopvac/slopvac --title '[bug]: it'\\''s broken' --body-file '/tmp/body file.md'"
            )
        );
    }

    #[cfg(unix)]
    #[test]
    fn a_path_that_is_not_utf8_cannot_be_printed_but_reaches_gh_unchanged() {
        use std::os::unix::ffi::{OsStrExt, OsStringExt};
        let path = std::path::PathBuf::from(OsString::from_vec(b"/tmp/b\xffody.md".to_vec()));
        assert_eq!(command_line("t", &path), None);
        let args = create_args("t", &path);
        assert_eq!(args.last().unwrap().as_bytes(), b"/tmp/b\xffody.md");
    }

    /// A stand-in `gh` with this script body, written by a child process.
    #[cfg(unix)]
    fn script(dir: &Path, body: &str) -> std::path::PathBuf {
        let path = dir.join("gh");
        child_writer::write_executable(&path, &format!("#!/bin/sh\n{body}\n"));
        path
    }

    #[cfg(unix)]
    #[test]
    fn a_nonzero_exit_from_create_is_a_failure_with_the_code() {
        let dir = tempfile::tempdir().unwrap();
        let gh = SystemGh::at(script(dir.path(), "echo https://x/1; exit 3"), GH_TIMEOUT);
        assert_eq!(
            gh.create("t", Path::new("/tmp/b")),
            Err(GhError::Failed(Some(3)))
        );
    }

    thread_local! {
        /// The timeout the last `run` on this thread was given.
        pub(super) static RUN_TIMEOUT: std::cell::Cell<Option<Duration>> =
            const { std::cell::Cell::new(None) };
    }

    #[cfg(unix)]
    #[test]
    fn a_create_that_outlives_its_deadline_is_killed_and_fails() {
        // Never exits on its own, and the deadline has passed when it starts: only a run that
        // honours its deadline ends. Without that the test waits for nextest's slow-timeout.
        let dir = tempfile::tempdir().unwrap();
        let gh = SystemGh::at(script(dir.path(), "exec sleep 3600"), Duration::ZERO);
        // `Failed(None)` is the run killed at the deadline: a process that exited carries a code.
        assert_eq!(
            gh.create("t", Path::new("/tmp/b")),
            Err(GhError::Failed(None))
        );
    }

    /// A fence held for writing must not stretch the run's budget, so its spawn takes the fence
    /// with the budget's deadline. With the budget spent, both runs give up at the fence, and
    /// `gh` never starts: a spawn that ignored the deadline would start it, or report the
    /// missing program. The test counts the give-ups of its own thread and holds no fence, so
    /// other tests in the same process neither move the count nor wait on this test.
    #[cfg(unix)]
    #[test]
    fn a_spent_budget_gives_up_at_the_fence_without_starting_gh() {
        let dir = tempfile::tempdir().unwrap();
        let marker = dir.path().join("started");
        let started = SystemGh::at(
            script(dir.path(), &format!(": > '{}'", marker.display())),
            Duration::ZERO,
        );
        let missing = SystemGh::at(dir.path().join("missing"), Duration::ZERO);
        let before = slopvac_fs::fork_fence::timed_out_here();
        let ran = started.create("t", Path::new("/tmp/b"));
        let refused = missing.create("t", Path::new("/tmp/b"));
        let gave_up = slopvac_fs::fork_fence::timed_out_here() - before;
        assert_eq!(ran, Err(GhError::Failed(None)));
        assert_eq!(refused, Err(GhError::Failed(None)));
        assert_eq!(gave_up, 2, "both runs give up at the fence on this thread");
        assert!(!marker.exists(), "gh started");
    }

    #[cfg(unix)]
    #[test]
    fn every_call_runs_gh_under_the_timeout_it_was_built_with() {
        let dir = tempfile::tempdir().unwrap();
        let timeout = Duration::from_secs(7);
        let gh = SystemGh::at(script(dir.path(), "echo '[]'"), timeout);
        assert!(timeout != GH_TIMEOUT);
        let calls: [(&str, &dyn Fn()); 3] = [
            ("check", &|| drop(gh.check())),
            ("create", &|| drop(gh.create("t", Path::new("/tmp/b")))),
            ("search", &|| drop(gh.search("t"))),
        ];
        for (name, call) in calls {
            RUN_TIMEOUT.with(|t| t.set(None));
            call();
            assert_eq!(
                RUN_TIMEOUT.with(std::cell::Cell::take),
                Some(timeout),
                "{name}"
            );
        }
    }

    #[test]
    fn a_deadline_expires_exactly_at_its_instant() {
        let start = Instant::now();
        let at = start + Duration::from_secs(60);
        assert!(!expired(start + Duration::new(59, 999_999_999), at));
        assert!(expired(at, at));
        assert!(expired(at + Duration::from_nanos(1), at));
    }

    #[cfg(unix)]
    #[test]
    fn a_login_check_that_hangs_or_fails_is_not_logged_in() {
        let dir = tempfile::tempdir().unwrap();
        let hang = SystemGh::at(
            script(dir.path(), "exec sleep 30"),
            Duration::from_millis(300),
        );
        assert_eq!(hang.check(), Err(GhError::NotLoggedIn));
        let fail = SystemGh::at(script(dir.path(), "exit 1"), GH_TIMEOUT);
        assert_eq!(fail.check(), Err(GhError::NotLoggedIn));
    }

    #[test]
    fn a_missing_program_is_reported_as_missing() {
        let gh = SystemGh::at("/nonexistent/slopvac-no-gh", GH_TIMEOUT);
        assert_eq!(gh.check(), Err(GhError::Missing));
    }

    #[test]
    fn the_search_pins_the_repository_and_quotes_the_title_as_one_phrase() {
        let args: Vec<String> = search_args(r#"a "b" \ label:x"#)
            .iter()
            .map(|a| a.to_string_lossy().into_owned())
            .collect();
        assert_eq!(
            args,
            [
                "issue",
                "list",
                "-R",
                "github.com/slopvac/slopvac",
                "--state",
                "open",
                "--search",
                r#""a \"b\" \\ label:x" in:title"#,
                "--json",
                "number,title,url",
                "--limit",
                "30",
            ]
        );
    }

    #[cfg(unix)]
    #[test]
    fn a_search_reads_the_title_and_url_of_each_issue() {
        let dir = tempfile::tempdir().unwrap();
        let gh = SystemGh::at(
            script(
                dir.path(),
                r#"echo '[{"number":4,"title":"[bug]: x","url":"https://github.com/slopvac/slopvac/issues/4"}]'"#,
            ),
            GH_TIMEOUT,
        );
        assert_eq!(
            gh.search("x"),
            Ok(vec![Found {
                title: "[bug]: x".into(),
                url: "https://github.com/slopvac/slopvac/issues/4".into(),
            }])
        );
    }

    #[cfg(unix)]
    #[test]
    fn a_search_answer_that_is_not_a_list_is_unreadable() {
        let dir = tempfile::tempdir().unwrap();
        let gh = SystemGh::at(script(dir.path(), "echo not-json"), GH_TIMEOUT);
        assert!(matches!(gh.search("x"), Err(GhError::Undecodable(_))));
    }

    #[cfg(unix)]
    #[test]
    fn a_search_answer_over_64_kib_is_a_failed_search() {
        let dir = tempfile::tempdir().unwrap();
        // A valid list prefix, then 1 MiB: far past the pipe buffer and the cap.
        let body = r#"printf '[{"number":1,"title":"x","url":"u"}'
head -c 1048576 /dev/zero | tr '\0' ' '
printf ']'"#;
        let gh = SystemGh::at(script(dir.path(), body), Duration::from_secs(10));
        // A reader that waited for the deadline would fail the call, not refuse the answer.
        assert_eq!(gh.search("x"), Err(GhError::Unreadable));
    }

    #[cfg(unix)]
    #[test]
    fn a_search_answer_between_the_pipe_buffer_and_the_cap_is_read() {
        let dir = tempfile::tempdir().unwrap();
        // An empty list padded to 60 000 bytes: more than a macOS pipe holds, less than the cap.
        let body = r"printf '['
head -c 60000 /dev/zero | tr '\0' ' '
printf ']'";
        let gh = SystemGh::at(script(dir.path(), body), Duration::from_secs(10));
        assert_eq!(gh.search("x"), Ok(Vec::new()));
    }

    #[cfg(unix)]
    #[test]
    fn a_search_answer_over_the_cap_is_refused_even_when_its_first_64_kib_are_a_list() {
        let dir = tempfile::tempdir().unwrap();
        // `[]` is a whole list, and 70 000 bytes of blanks follow it.
        let body = r"printf '[]'
head -c 70000 /dev/zero | tr '\0' ' '";
        let gh = SystemGh::at(script(dir.path(), body), Duration::from_secs(10));
        assert_eq!(gh.search("x"), Err(GhError::Unreadable));
    }

    #[cfg(unix)]
    #[test]
    fn an_undecodable_answer_keeps_its_position_but_none_of_its_text() {
        let dir = tempfile::tempdir().unwrap();
        let gh = SystemGh::at(script(dir.path(), r#"echo '["SECRETVALUE"]'"#), GH_TIMEOUT);
        let err = gh.search("x").unwrap_err();
        let cause = std::error::Error::source(&err).map_or_default(ToString::to_string);
        assert!(cause.contains("data"), "{cause:?}");
        assert!(cause.contains("line 1"), "{cause:?}");
        assert!(!cause.contains("SECRETVALUE"), "{cause:?}");
        assert!(!err.to_string().contains("SECRETVALUE"));
    }

    #[cfg(unix)]
    #[test]
    fn an_answer_that_is_not_utf8_is_refused_even_when_it_would_repair_into_a_list() {
        let dir = tempfile::tempdir().unwrap();
        // The byte 0xFF inside a title: a lossy conversion turns it into valid JSON.
        let body = r#"printf '[{"title":"a\377","url":"u"}]'"#;
        let gh = SystemGh::at(script(dir.path(), body), GH_TIMEOUT);
        let err = gh.search("x").unwrap_err();
        let GhError::Undecodable(cause) = &err else {
            panic!("{err:?}");
        };
        // `[{"title":"a` is 12 bytes, and the byte 0xFF is one bad byte.
        assert_eq!(
            cause.to_string(),
            "not UTF-8: valid up to byte 12, bad sequence length 1"
        );
    }

    /// What `ps` shows for `pid`: its state and its arguments, or `None` when there is no such
    /// process. `Err` is a probe that could not run, which is not the same as a process that
    /// is gone.
    #[cfg(unix)]
    fn look(pid: &str) -> Result<Option<(String, String)>, String> {
        if FAIL_PROBE.with(std::cell::Cell::get) && MARKERS_SEEN.with(std::cell::Cell::get) {
            return Err("probe: failure injected into ps".into());
        }
        let out = Command::new("ps")
            // `-ww` keeps the whole line: without it `ps` cuts the arguments at the width of the
            // terminal, and with captured output that width can come from `COLUMNS`.
            .args(["-ww", "-o", "stat=", "-o", "args=", "-p", pid])
            .output_fenced()
            .map_err(|e| format!("probe: ps did not run: {e}"))?;
        let text = String::from_utf8_lossy(&out.stdout);
        let line = text.trim();
        if line.is_empty() {
            return Ok(None);
        }
        let (state, args) = line.split_once(char::is_whitespace).unwrap_or((line, ""));
        Ok(Some((state.to_owned(), args.trim().to_owned())))
    }

    /// Whether `pid` is gone: no such process, a process that is only waiting to be reaped, or
    /// one that no longer carries `marker` in its arguments, because the pid went to an
    /// unrelated process.
    #[cfg(unix)]
    fn gone(pid: &str, marker: &str) -> bool {
        for _ in 0..50 {
            if gone_now(pid, marker) {
                return true;
            }
            std::thread::sleep(Duration::from_millis(100));
        }
        false
    }

    /// One look at `pid`, as `gone` judges it.
    #[cfg(unix)]
    fn gone_now(pid: &str, marker: &str) -> bool {
        // Callers run after their cleanup, so a probe that cannot run may fail the test here.
        judge(look(pid), marker).unwrap_or_else(|why| panic!("{why}"))
    }

    /// `gone_now`'s verdict on one `look`. A probe that could not run stays an `Err`, so a
    /// caller with a live process can clean it up before it fails.
    #[cfg(unix)]
    fn judge(seen: Result<Option<(String, String)>, String>, marker: &str) -> Result<bool, String> {
        Ok(match seen? {
            None => true,
            Some((state, _)) if state.starts_with('Z') => true,
            Some((_, args)) => !args.contains(marker),
        })
    }

    /// Whether the test process has reaped its child `pid`: the kernel knows no such child any
    /// more. A zombie is still a child, and `ps` cannot tell one from a reaped process once the
    /// zombie has lost its arguments, so this asks the kernel. Nothing is consumed: `NOWAIT`
    /// leaves the exit status for whoever waits.
    #[cfg(unix)]
    fn reaped_child(pid: &str) -> bool {
        use rustix::io::Errno;
        use rustix::process::{Pid, WaitId, WaitIdOptions, waitid};
        let raw: i32 = pid.parse().unwrap();
        let pid = Pid::from_raw(raw).unwrap();
        let options = WaitIdOptions::EXITED | WaitIdOptions::NOHANG | WaitIdOptions::NOWAIT;
        matches!(waitid(WaitId::Pid(pid), options), Err(Errno::CHILD))
    }

    /// A marker no other process on the host carries: it is part of the arguments of what a
    /// fake `gh` starts, and `gone` looks for it.
    #[cfg(unix)]
    fn nonce() -> String {
        let nanos = std::time::SystemTime::now()
            .duration_since(std::time::UNIX_EPOCH)
            .unwrap()
            .subsec_nanos();
        format!("{}{nanos:09}", std::process::id())
    }

    thread_local! {
        /// The file the fake `gh` of the current test creates when it is running. `run` waits
        /// for it before it arms its deadline.
        static READY_FILE: std::cell::RefCell<Option<std::path::PathBuf>> =
            const { std::cell::RefCell::new(None) };
        /// Pid files of the fake `gh`, each with the marker its process carries in its
        /// arguments. Once the ready file exists, `await_ready` checks that `ps` shows every
        /// marker, so a cut or missing marker fails the test instead of passing as "gone".
        static WATCHED: std::cell::RefCell<Vec<(std::path::PathBuf, String)>> =
            const { std::cell::RefCell::new(Vec::new()) };
        /// Make `await_ready` fail once the ready file exists, as a setup failure would.
        static INJECT_FAILURE: std::cell::Cell<bool> = const { std::cell::Cell::new(false) };
        /// Make `look` fail as if `ps` could not be spawned, once `await_ready` has seen every
        /// marker, so the failure never fires before the fixture is known to be what it claims.
        static FAIL_PROBE: std::cell::Cell<bool> = const { std::cell::Cell::new(false) };
        /// Set by `await_ready` when `ps` has shown every watched marker.
        static MARKERS_SEEN: std::cell::Cell<bool> = const { std::cell::Cell::new(false) };
        /// When `await_ready` last returned, which is when `run` arms its deadline.
        static ARMED_AT: std::cell::Cell<Option<Instant>> = const { std::cell::Cell::new(None) };
    }

    /// How long a test waits for its fake `gh` to publish that it is running. Only a broken
    /// fixture reaches it: it is never what triggers a failure under test.
    const SETUP_BOUND: Duration = Duration::from_secs(60);

    /// Called by `run` after the spawn and before the deadline starts. Without a registered
    /// ready file it returns at once. `Err` is a setup failure that `run` turns into a panic
    /// after it has killed and reaped the child.
    pub(super) fn await_ready() -> Result<(), String> {
        let Some(file) = READY_FILE.with(|f| f.borrow().clone()) else {
            return Ok(());
        };
        MARKERS_SEEN.with(|m| m.set(false));
        let give_up = Instant::now() + SETUP_BOUND;
        while !file.exists() {
            if Instant::now() >= give_up {
                return Err("setup: the fake gh never signalled that it was running".into());
            }
            std::thread::sleep(Duration::from_millis(5));
        }
        // The pid files exist, but a forked child may not have exec'd yet, and until it has
        // `ps` shows the arguments of the shell. Wait until the marker is visible.
        for (pid_file, marker) in WATCHED.with(|w| w.borrow().clone()) {
            loop {
                let pid = std::fs::read_to_string(&pid_file).unwrap_or_default();
                if look(pid.trim())?.is_some_and(|(_, args)| args.contains(&marker)) {
                    break;
                }
                if Instant::now() >= give_up {
                    return Err(format!(
                        "setup: ps does not show {marker:?} for the process in {}",
                        pid_file.display()
                    ));
                }
                std::thread::sleep(Duration::from_millis(5));
            }
        }
        MARKERS_SEEN.with(|m| m.set(true));
        // One more look at the processes, now that their markers are known to show: an
        // injected probe failure fires here.
        for (pid_file, _) in WATCHED.with(|w| w.borrow().clone()) {
            let pid = std::fs::read_to_string(&pid_file).unwrap_or_default();
            look(pid.trim())?;
        }
        if INJECT_FAILURE.with(std::cell::Cell::get) {
            return Err("setup: failure injected after the fake gh was running".into());
        }
        ARMED_AT.with(|a| a.set(Some(Instant::now())));
        Ok(())
    }

    #[cfg(unix)]
    #[test]
    fn heavy_a_timeout_ends_what_gh_started_and_leaves_no_process_behind() {
        let dir = tempfile::tempdir().unwrap();
        let (ready, own, background) = (
            dir.path().join("ready"),
            dir.path().join("own"),
            dir.path().join("background"),
        );
        // A background process that holds standard output, then `gh` itself hangs. Both pids
        // are written before the ready file, and the ready file appears by a rename, so a
        // reader never sees half of it.
        // The sleeps carry the nonce as a fraction of a second, and the shell carries the name
        // of its directory in its script path, so `gone` can tell each from a reused pid.
        let marker = nonce();
        let body = format!(
            "sleep 300.{marker} &\necho $! > '{background}'\necho $$ > '{own}'\n\
             touch '{ready}.tmp'\nmv '{ready}.tmp' '{ready}'\nsleep 300.{marker}",
            background = background.display(),
            own = own.display(),
            ready = ready.display()
        );
        let dir_name = dir
            .path()
            .file_name()
            .unwrap()
            .to_string_lossy()
            .into_owned();
        READY_FILE.with(|f| *f.borrow_mut() = Some(ready));
        WATCHED.with(|w| {
            *w.borrow_mut() = vec![
                (own.clone(), dir_name.clone()),
                (background.clone(), marker.clone()),
            ];
        });
        let gh = SystemGh::at(script(dir.path(), &body), Duration::from_millis(500));
        let answer = gh.search("x");
        // Measured from the armed deadline, so a slow setup does not count against it.
        let elapsed = ARMED_AT.with(std::cell::Cell::take).unwrap().elapsed();
        READY_FILE.with(|f| *f.borrow_mut() = None);
        WATCHED.with(|w| w.borrow_mut().clear());
        assert_eq!(answer, Err(GhError::Failed(None)));
        // Far under the 300 s the script sleeps, so only the kill can have ended the run.
        assert!(elapsed < Duration::from_secs(5), "{elapsed:?}");
        for (file, marker) in [(&own, dir_name.as_str()), (&background, marker.as_str())] {
            let pid = std::fs::read_to_string(file).unwrap();
            assert!(
                gone(pid.trim(), marker),
                "process {} is still running",
                pid.trim()
            );
        }
    }

    /// Runs a fake `gh` whose setup is made to fail by `inject`, and checks that `run` killed
    /// the process group and reaped the child before the test failed with a message that
    /// contains `expected`.
    #[cfg(unix)]
    fn setup_failure_is_cleaned_up(inject: fn(bool), expected: &str) {
        let dir = tempfile::tempdir().unwrap();
        let (setup_done, own, background) = (
            dir.path().join("setup-done"),
            dir.path().join("own"),
            dir.path().join("background"),
        );
        // The fake `gh` starts its processes and publishes both pids, then the setup-done file
        // by a rename. The failure is injected so that it fires only after that file exists,
        // so the cleanup under test never races the fixture's writes.
        let marker = nonce();
        let body = format!(
            "sleep 300.{marker} &\necho $! > '{background}'\necho $$ > '{own}'\n\
             touch '{done}.tmp'\nmv '{done}.tmp' '{done}'\nsleep 300.{marker}",
            background = background.display(),
            own = own.display(),
            done = setup_done.display(),
        );
        let dir_name = dir
            .path()
            .file_name()
            .unwrap()
            .to_string_lossy()
            .into_owned();
        READY_FILE.with(|f| *f.borrow_mut() = Some(setup_done));
        WATCHED.with(|w| {
            *w.borrow_mut() = vec![
                (own.clone(), dir_name.clone()),
                (background.clone(), marker.clone()),
            ];
        });
        inject(true);
        let gh = SystemGh::at(script(dir.path(), &body), GH_TIMEOUT);
        let outcome = std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| gh.search("x")));
        READY_FILE.with(|f| *f.borrow_mut() = None);
        WATCHED.with(|w| w.borrow_mut().clear());
        inject(false);
        let panic = outcome.expect_err("a setup that fails must fail the test");
        let said = panic
            .downcast_ref::<String>()
            .map(String::as_str)
            .or_else(|| panic.downcast_ref::<&str>().copied())
            .unwrap_or_default();
        assert!(said.contains(expected), "{said:?}");
        let own_pid = std::fs::read_to_string(&own).unwrap();
        let background_pid = std::fs::read_to_string(&background).unwrap();
        // The shell is the child of this test: a zombie would mean nobody waited for it.
        assert!(
            reaped_child(own_pid.trim()),
            "child {} was not killed and reaped",
            own_pid.trim()
        );
        assert!(
            gone(background_pid.trim(), &marker),
            "process {} is still running",
            background_pid.trim()
        );
    }

    #[cfg(unix)]
    #[test]
    fn a_setup_failure_ends_what_gh_started_and_reaps_it_before_the_test_fails() {
        setup_failure_is_cleaned_up(
            |on| INJECT_FAILURE.with(|b| b.set(on)),
            "failure injected after",
        );
    }

    #[cfg(unix)]
    #[test]
    fn a_probe_error_goes_through_the_cleanup_path() {
        setup_failure_is_cleaned_up(
            |on| FAIL_PROBE.with(|b| b.set(on)),
            "probe: failure injected",
        );
    }

    #[cfg(unix)]
    #[test]
    fn a_pid_without_the_marker_is_gone_and_one_with_it_is_not() {
        let marker = nonce();
        let mut live = Command::new("sleep")
            .arg(format!("301.{marker}"))
            .spawn_fenced()
            .unwrap();
        let pid = live.id().to_string();
        // Same pid, other arguments: what a reused pid looks like.
        let seen = look(&pid);
        let other = judge(look(&pid), "no-such-marker-in-any-argument");
        // The marker is there, so the process is still the one that was started.
        let same = judge(look(&pid), &marker);
        // Kill and reap before any unwrap or assertion, so a probe that could not run, or a
        // failed assertion, leaves no sleep behind.
        live.kill().unwrap();
        live.wait().unwrap();
        let (other, same) = (other.unwrap(), same.unwrap());
        let (_, args) = seen.unwrap().unwrap();
        assert!(args.contains(&marker), "ps cut the marker: {args:?}");
        assert!(
            other,
            "a live process without the marker must count as gone"
        );
        assert!(
            !same,
            "a live process with the marker must not count as gone"
        );
        assert!(gone(&pid, &marker), "a reaped process is gone");
    }

    #[cfg(unix)]
    #[test]
    fn a_failed_search_reports_the_exit_status() {
        let dir = tempfile::tempdir().unwrap();
        let gh = SystemGh::at(script(dir.path(), "exit 4"), GH_TIMEOUT);
        assert_eq!(gh.search("x"), Err(GhError::Failed(Some(4))));
    }
}
