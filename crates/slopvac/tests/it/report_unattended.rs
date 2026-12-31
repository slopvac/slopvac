//! `slopvac report --gh --unattended`: filing on a release candidate for a user who turned issue
//! reporting on.
//!
//! The built binary takes its channel from its own version: a development build (`0.0.0`) is
//! stable, and the build of a release PR (`3.0.0-rc.4`) is a candidate. The binary tests of the
//! stable refusal skip on a candidate build. The tests of the release-candidate path call the
//! library with `Channel::Candidate`, the same seam the release workflow's `evals` job uses with
//! an rc version, so both channels run on every build. Every test points `XDG_STATE_HOME` at its own
//! temporary directory, and none sets `CI` or `GITHUB_ACTIONS` unless it tests them.
#![allow(
    clippy::expect_used,
    clippy::panic,
    clippy::unwrap_used,
    reason = "test code: a panic is a failed test"
)]
#![cfg(unix)]

use crate::child_writer;
use crate::gh_layout;
use slopvac_fs::fork_fence::FencedCommand as _;

use std::cell::{Cell, RefCell};
use std::path::{Path, PathBuf};
use std::rc::Rc;
use std::time::Duration;

use rstest::rstest;
use slopvac_cli::cli;
use slopvac_cli::env::{Env, MapEnv};
use slopvac_cli::errors::CliError;
use slopvac_cli::report::gh::{Found, Gh, GhError, SystemGh};
use slopvac_cli::report::github::Opener;
use slopvac_cli::report::messages::ReportError;
use slopvac_cli::report::unattended::Channel;
use slopvac_cli::report::{Deps, run};
use slopvac_messages::Catalog;

/// The fixed time of every library test, in Unix seconds.
const NOW: u64 = 1_800_000_000;
const HOUR: u64 = 3_600;

const BUG_FIELDS: [&str; 20] = [
    "--field",
    "agent=Claude Code",
    "--field",
    "model=test-model",
    "--field",
    "harness=test-harness 1.0",
    "--field",
    "latest=Yes",
    "--field",
    "duplicates=true",
    "--field",
    "environment={\"ok\":true}",
    "--field",
    "command=slopvac lint --stdin",
    "--field",
    "what-happened=it crashed",
    "--field",
    "expected=no crash",
    "--field",
    "reporter=true",
];

const ISSUE_URL: &str = "https://github.com/slopvac/slopvac/issues/77";

/// A fixed environment in which `var`, when set, holds bytes that are not UTF-8.
struct NotUtf8 {
    inner: MapEnv,
    var: Option<&'static str>,
}

impl Env for NotUtf8 {
    fn var(&self, name: &str) -> Option<String> {
        if self.var == Some(name) {
            return None;
        }
        self.inner.var(name)
    }

    fn var_os(&self, name: &str) -> Option<std::ffi::OsString> {
        use std::os::unix::ffi::OsStringExt as _;
        if self.var == Some(name) {
            return Some(std::ffi::OsString::from_vec(b"/tmp/\xff".to_vec()));
        }
        self.inner.var_os(name)
    }

    fn var_is_set(&self, name: &str) -> bool {
        self.var == Some(name) || self.inner.var_is_set(name)
    }

    fn stdout_is_terminal(&self) -> bool {
        self.inner.stdout_is_terminal()
    }

    fn home_dir(&self) -> Option<PathBuf> {
        self.inner.home_dir()
    }
}

/// A stand-in for the GitHub CLI that counts what it was asked to do.
struct FakeGh {
    checks: Cell<usize>,
    searches: RefCell<Vec<String>>,
    created: RefCell<Vec<String>>,
    found: Result<Vec<Found>, GhError>,
    create: Result<String, GhError>,
    /// Runs while a search is in progress, as another process would.
    on_search: RefCell<Option<Box<dyn Fn()>>>,
    /// Runs when `create` is called, before it reads the body file it was given.
    on_create: RefCell<Option<Box<dyn Fn()>>>,
    /// What `create` found in the file it was given: the path, the bytes, the mode of the file
    /// and the mode of its directory.
    given: RefCell<Vec<Given>>,
}

/// The body file `create` was given, as it was when `gh` would read it.
struct Given {
    path: PathBuf,
    bytes: Vec<u8>,
    file_mode: u32,
    dir_mode: u32,
}

impl FakeGh {
    fn new() -> Self {
        Self {
            checks: Cell::new(0),
            searches: RefCell::default(),
            created: RefCell::default(),
            found: Ok(Vec::new()),
            create: Ok(ISSUE_URL.to_owned()),
            on_search: RefCell::new(None),
            on_create: RefCell::new(None),
            given: RefCell::default(),
        }
    }

    /// Every call, `check` included.
    fn calls(&self) -> usize {
        self.checks.get() + self.searches.borrow().len() + self.created.borrow().len()
    }
}

impl Gh for FakeGh {
    fn check(&self) -> Result<(), GhError> {
        self.checks.set(self.checks.get() + 1);
        Ok(())
    }

    fn create(&self, title: &str, body_file: &Path) -> Result<String, GhError> {
        use std::os::unix::fs::PermissionsExt;
        self.created.borrow_mut().push(title.to_owned());
        if let Some(hook) = self.on_create.borrow().as_ref() {
            hook();
        }
        let mode = |p: &Path| std::fs::metadata(p).unwrap().permissions().mode() & 0o777;
        self.given.borrow_mut().push(Given {
            path: body_file.to_path_buf(),
            bytes: std::fs::read(body_file).unwrap(),
            file_mode: mode(body_file),
            dir_mode: mode(body_file.parent().unwrap()),
        });
        self.create.clone()
    }

    fn search(&self, title: &str) -> Result<Vec<Found>, GhError> {
        self.searches.borrow_mut().push(title.to_owned());
        if let Some(hook) = self.on_search.borrow().as_ref() {
            hook();
        }
        self.found.clone()
    }
}

/// The error of a run that had to refuse. A run that went through fails the test here.
fn refused(result: Result<u8, CliError>) -> CliError {
    assert!(result.is_err(), "the run was not refused: {result:?}");
    result.unwrap_err()
}

struct NoBrowser;

impl Opener for NoBrowser {
    fn open(&self, _url: &str) -> std::io::Result<()> {
        Ok(())
    }
}

/// One run of `slopvac report` in a state directory of its own.
struct World {
    state: tempfile::TempDir,
    work: tempfile::TempDir,
    vars: Vec<(&'static str, &'static str)>,
    gh: FakeGh,
    channel: Channel,
    offline: bool,
    /// `guidance.report` is not `off`, as the resolved configuration says.
    project_reports: bool,
    /// The error of a configuration that does not resolve, as the preflight hands it on.
    config_failure: Option<CliError>,
    cache: tempfile::TempDir,
    /// The clock of the run, in Unix seconds.
    clock: Rc<Cell<u64>>,
    /// A variable whose value is bytes that are not UTF-8.
    not_utf8: Option<&'static str>,
}

impl World {
    /// A release candidate with consent `on` recorded now.
    fn candidate() -> Self {
        let w = Self {
            state: tempfile::tempdir().unwrap(),
            work: tempfile::tempdir().unwrap(),
            vars: Vec::new(),
            gh: FakeGh::new(),
            channel: Channel::Candidate,
            offline: false,
            project_reports: true,
            config_failure: None,
            cache: tempfile::tempdir().unwrap(),
            clock: Rc::new(Cell::new(NOW)),
            not_utf8: None,
        };
        w.seed("on", &[]);
        w
    }

    fn record_path(&self) -> PathBuf {
        self.state.path().join("slopvac").join("reporting.json")
    }

    fn seed_bytes(&self, bytes: &[u8]) {
        std::fs::create_dir_all(self.record_path().parent().unwrap()).unwrap();
        std::fs::write(self.record_path(), bytes).unwrap();
    }

    fn seed(&self, consent: &str, entries: &[u64]) {
        let list: Vec<String> = entries.iter().map(u64::to_string).collect();
        self.seed_bytes(
            format!(
                "{{\"schema\":1,\"consent\":\"{consent}\",\"recorded\":5,\"unattended\":[{}]}}",
                list.join(",")
            )
            .as_bytes(),
        );
    }

    /// The bytes of the record, or `None` when no file exists.
    fn record(&self) -> Option<Vec<u8>> {
        std::fs::read(self.record_path()).ok()
    }

    /// The `unattended` entries of the record.
    fn entries(&self) -> Vec<u64> {
        let record: serde_json::Value = serde_json::from_slice(&self.record().unwrap()).unwrap();
        record["unattended"]
            .as_array()
            .unwrap()
            .iter()
            .map(|v| v.as_u64().unwrap())
            .collect()
    }

    /// `report bug --title <title> ... --gh <flags>` with a body file in the work directory.
    fn args(&self, title: &str, flags: &[&str]) -> Vec<String> {
        let mut args = vec!["bug".to_owned(), "--title".to_owned(), title.to_owned()];
        args.extend(BUG_FIELDS.iter().map(|s| (*s).to_owned()));
        args.push("--body-file".to_owned());
        args.push(self.work.path().join("body.md").display().to_string());
        args.push("--gh".to_owned());
        args.extend(flags.iter().map(|s| (*s).to_owned()));
        args
    }

    fn run(&self, args: &[String]) -> Result<u8, CliError> {
        self.run_capture(args).0
    }

    /// The result of a run and what it wrote to standard output.
    fn run_capture(&self, args: &[String]) -> (Result<u8, CliError>, String) {
        self.run_on(args, &self.gh)
    }

    /// Like `run_capture`, with this `gh` in place of the fake.
    fn run_on(&self, args: &[String], gh: &dyn Gh) -> (Result<u8, CliError>, String) {
        let state = self.state.path().display().to_string();
        let cache = self.cache.path().display().to_string();
        let mut vars: Vec<(&str, &str)> =
            vec![("XDG_STATE_HOME", &state), ("XDG_CACHE_HOME", &cache)];
        vars.extend(self.vars.iter().copied());
        let env = NotUtf8 {
            inner: MapEnv::new(&vars, false),
            var: self.not_utf8,
        };
        let matches = cli::command()
            .try_get_matches_from(
                ["slopvac", "report"]
                    .into_iter()
                    .chain(args.iter().map(String::as_str)),
            )
            .unwrap_or_else(|e| panic!("usage: {e}"));
        let (_, m) = matches.subcommand().unwrap();
        let mut out = Vec::new();
        let result = run(
            m,
            &Deps {
                env: &env,
                offline: self.offline,
                cwd: self.work.path().to_path_buf(),
                opener: &NoBrowser,
                gh,
                channel: self.channel,
                config_failure: self.config_failure.clone(),
                project_reports: self.project_reports,
                clock: &|| Some(self.clock.get()),
            },
            &mut out,
            &mut Vec::new(),
        );
        (result, String::from_utf8(out).unwrap())
    }

    /// File `title` unattended.
    fn file(&self, title: &str) -> Result<u8, CliError> {
        self.run(&self.args(title, &["--unattended"]))
    }

    /// The refusal of an unattended filing of the default title.
    fn refusal(&self) -> CliError {
        refused(self.file("crash on empty input"))
    }
}

mod conformance {
    use super::binary::{counting_gh, finish, report_args, slopvac};
    use super::*;

    /// Conformance: N14
    #[test]
    fn a_stable_build_refuses_unattended_and_runs_no_gh() {
        if !super::binary::is_stable() {
            return;
        }
        let bin_dir = tempfile::tempdir().unwrap();
        let log = counting_gh(bin_dir.path());
        let state = tempfile::tempdir().unwrap();
        let work = tempfile::tempdir().unwrap();
        let body = work.path().join("b.md");
        let (code, stderr) = finish(
            slopvac(bin_dir.path(), state.path(), work.path())
                .args(report_args(&body, &["--unattended"])),
        );
        assert_eq!(code, Some(2), "{stderr}");
        assert!(
            stderr.contains("error[report-unattended-stable]"),
            "{stderr}"
        );
        assert!(!log.exists(), "gh ran");
        assert!(!body.exists(), "the body was written");
        assert_eq!(std::fs::read_dir(state.path()).unwrap().count(), 0);
    }

    #[rstest]
    #[case::off("off")]
    #[case::unset("unset")]
    fn without_consent_nothing_runs_and_the_record_stays(#[case] consent: &str) {
        let w = World::candidate();
        if consent == "unset" {
            std::fs::remove_file(w.record_path()).unwrap();
        } else {
            w.seed(consent, &[]);
        }
        let before = w.record();
        let err = w.refusal();
        assert_eq!(err.code, "report-consent-missing", "{err}");
        assert_eq!(w.gh.calls(), 0);
        assert_eq!(w.record(), before);
    }

    #[test]
    fn a_stable_build_refuses_and_nothing_runs() {
        let mut w = World::candidate();
        w.channel = Channel::Stable;
        let before = w.record();
        let err = w.refusal();
        assert_eq!(err.code, "report-unattended-stable", "{err}");
        assert_eq!(w.gh.calls(), 0);
        assert_eq!(w.record(), before);
    }

    #[test]
    fn the_stable_refusal_with_yes_names_both_flags_and_the_retry_only_previews() {
        let mut w = World::candidate();
        w.channel = Channel::Stable;
        let err = w
            .run(&w.args("crash on empty input", &["--yes", "--unattended"]))
            .unwrap_err();
        assert_eq!(err.code, "report-unattended-stable", "{err}");
        assert!(
            err.to_string().contains("without --unattended and --yes"),
            "{err}"
        );
        assert_eq!(w.gh.calls(), 0);

        // Following the guidance: both flags removed.
        let (result, out) = w.run_capture(&w.args("crash on empty input", &[]));
        result.unwrap();
        assert!(out.contains("crash on empty input"), "{out}");
        assert!(out.contains("gh issue create"), "{out}");
        assert_eq!(w.gh.calls(), 0);
    }

    #[test]
    fn a_fourth_filing_in_24_hours_starts_no_gh_issue_create() {
        let w = World::candidate();
        for title in ["one", "two", "three"] {
            assert_eq!(w.file(title).unwrap(), 0);
        }
        assert_eq!(w.gh.created.borrow().len(), 3);
        let before = w.record();
        let calls = w.gh.calls();
        let err = refused(w.file("four"));
        assert_eq!(err.code, "report-rate-limited", "{err}");
        assert_eq!(w.gh.calls(), calls, "the refusal ran gh");
        assert_eq!(w.record(), before);
    }

    #[rstest]
    #[case::one("1")]
    #[case::true_word("true")]
    #[case::zero("0")]
    #[case::any_text("anything")]
    fn a_non_empty_do_not_track_refuses_and_starts_nothing(#[case] value: &'static str) {
        let mut w = World::candidate();
        w.vars.push(("DO_NOT_TRACK", value));
        let before = w.record();
        let err = w.refusal();
        assert_eq!(err.code, "report-do-not-track", "{err}");
        assert_eq!(w.gh.calls(), 0);
        assert_eq!(w.record(), before);
    }
}

#[test]
fn an_empty_do_not_track_does_not_refuse() {
    let mut w = World::candidate();
    w.vars.push(("DO_NOT_TRACK", ""));
    assert_eq!(w.file("crash on empty input").unwrap(), 0);
}

#[test]
fn an_environment_variable_cannot_turn_reporting_on() {
    let mut w = World::candidate();
    std::fs::remove_file(w.record_path()).unwrap();
    w.vars.push(("SLOPVAC_REPORTING", "on"));
    let err = w.refusal();
    assert_eq!(err.code, "report-consent-missing", "{err}");
    assert_eq!(w.gh.calls(), 0);
}

#[test]
fn a_do_not_track_value_does_not_stop_an_attended_filing() {
    let mut w = World::candidate();
    w.vars.push(("DO_NOT_TRACK", "1"));
    let args = w.args("crash on empty input", &["--yes"]);
    assert_eq!(w.run(&args).unwrap(), 0);
    assert_eq!(w.gh.created.borrow().len(), 1);
}

#[test]
fn a_candidate_with_consent_files_once_and_records_the_time() {
    let w = World::candidate();
    assert_eq!(w.file("crash on empty input").unwrap(), 0);
    assert_eq!(*w.gh.created.borrow(), ["[bug]: crash on empty input"]);
    assert_eq!(w.entries(), [NOW]);
}

#[test]
fn an_unattended_filing_prints_no_preview_and_no_command() {
    let w = World::candidate();
    let (result, out) = w.run_capture(&w.args("crash on empty input", &["--unattended"]));
    assert_eq!(result.unwrap(), 0);
    assert!(out.contains(ISSUE_URL), "{out}");
    assert!(!out.contains("crash on empty input"), "{out}");
    assert!(!out.contains("issue create"), "{out}");
}

#[test]
fn a_filing_that_loses_the_last_slot_at_the_recheck_leaves_an_existing_body_file_alone() {
    let w = World::candidate();
    w.seed("on", &[NOW - 2 * HOUR, NOW - HOUR]);
    let body = w.work.path().join("body.md");
    std::fs::write(&body, "mine").unwrap();
    // Another run takes the last slot while this one searches.
    let record = w.record_path();
    let taken = format!(
        "{{\"schema\":1,\"consent\":\"on\",\"recorded\":5,\"unattended\":[{},{},{}]}}",
        NOW - 2 * HOUR,
        NOW - HOUR,
        NOW - 60
    );
    *w.gh.on_search.borrow_mut() = Some(Box::new(move || {
        std::fs::write(&record, &taken).unwrap();
    }));
    let err = w.refusal();
    assert_eq!(err.code, "report-rate-limited", "{err}");
    assert_eq!(std::fs::read(&body).unwrap(), b"mine");
    assert!(w.gh.created.borrow().is_empty());
}

#[test]
fn the_slot_records_the_time_of_the_claim_not_the_time_of_the_checks() {
    let w = World::candidate();
    let clock = Rc::clone(&w.clock);
    *w.gh.on_search.borrow_mut() = Some(Box::new(move || clock.set(NOW + 90)));
    assert_eq!(w.file("crash on empty input").unwrap(), 0);
    assert_eq!(w.entries(), [NOW + 90]);
}

/// The expected values come from Unicode `CaseFolding.txt`: `Σ` (03A3) and `ς` (03C2) fold to `σ`
/// (03C3), and `ß` (00DF) folds to `ss`.
#[rstest]
#[case::capital_sigma_at_the_end("\u{391}\u{3a3}", "\u{3b1}\u{3c3}")]
#[case::final_sigma_for_a_capital("\u{3b1}\u{3c2}", "\u{391}\u{3a3}")]
#[case::sharp_s("STRASSE", "stra\u{df}e")]
fn a_title_that_folds_to_the_same_text_is_a_duplicate(#[case] title: &str, #[case] other: &str) {
    let mut w = World::candidate();
    w.gh.found = Ok(vec![Found {
        title: format!("[bug]: {other}"),
        url: "https://github.com/slopvac/slopvac/issues/9".to_owned(),
    }]);
    let err = refused(w.file(title));
    assert_eq!(err.code, "report-duplicate", "{err}");
}

#[test]
fn a_filing_keeps_the_consent_and_its_time() {
    let w = World::candidate();
    w.file("crash on empty input").unwrap();
    let record: serde_json::Value = serde_json::from_slice(&w.record().unwrap()).unwrap();
    assert_eq!(record["consent"], "on");
    assert_eq!(record["recorded"], 5);
}

#[rstest]
#[case::ci("CI")]
#[case::github_actions("GITHUB_ACTIONS")]
fn ci_refuses_and_starts_nothing(#[case] var: &'static str) {
    let mut w = World::candidate();
    w.vars.push((var, "true"));
    let before = w.record();
    let err = w.refusal();
    assert_eq!(err.code, "report-ci-refused", "{err}");
    assert_eq!(w.gh.calls(), 0);
    assert_eq!(w.record(), before);
}

#[test]
fn offline_refuses_before_the_search_and_before_a_slot_is_charged() {
    let mut w = World::candidate();
    w.offline = true;
    let before = w.record();
    let err = w.refusal();
    assert_eq!(err.code, "offline-network-needed", "{err}");
    assert_eq!(w.gh.calls(), 0);
    assert_eq!(w.record(), before);
}

/// TM-88: on a release candidate with the consent on, a `slopvac.toml` that does not parse
/// refuses with the configuration's own error. The tests in `report_dispatch.rs` check that the
/// preflight hands that error on.
#[test]
fn a_broken_config_refuses_a_candidate_with_the_config_error() {
    let mut w = World::candidate();
    w.config_failure = Some(CliError::from_text(
        slopvac_config::Code::Parse.as_str(),
        "slopvac.toml does not parse",
    ));
    let before = w.record();
    let err = w.refusal();
    assert_eq!(err.code, "config-parse", "{err}");
    assert_eq!(w.gh.calls(), 0);
    assert_eq!(w.record(), before);
}

/// The project setting arrives in `Deps` from the resolved configuration. The tests in
/// `report_dispatch.rs` check that it comes from the preflight snapshot.
#[test]
fn a_project_that_turns_reporting_off_refuses() {
    let mut w = World::candidate();
    w.project_reports = false;
    let before = w.record();
    let err = w.refusal();
    assert_eq!(err.code, "report-project-off", "{err}");
    assert_eq!(w.gh.calls(), 0);
    assert_eq!(w.record(), before);
}

#[test]
fn a_body_file_that_cannot_be_written_takes_no_slot_and_files_nothing() {
    let w = World::candidate();
    let before = w.record();
    let mut args = w.args("crash on empty input", &["--unattended"]);
    let at = args.iter().position(|a| a == "--body-file").unwrap();
    args[at + 1] = w
        .work
        .path()
        .join("missing-directory")
        .join("body.md")
        .display()
        .to_string();
    let err = refused(w.run(&args));
    assert_eq!(err.code, "report-body-file", "{err}");
    assert!(w.gh.created.borrow().is_empty());
    assert_eq!(w.record(), before);
}

/// A cache directory variable that is not UTF-8 fails the filing with an error that names the
/// variable, takes no slot and files nothing.
#[test]
fn a_non_utf8_cache_home_names_the_variable_and_files_nothing() {
    let mut w = World::candidate();
    w.not_utf8 = Some("XDG_CACHE_HOME");
    let before = w.record();
    let err = w.refusal();
    assert_eq!(err.code, "report-body-file", "{err}");
    assert_eq!(
        err.message,
        "--body-file: environment variable XDG_CACHE_HOME is not valid UTF-8"
    );
    assert!(w.gh.created.borrow().is_empty());
    assert_eq!(w.record(), before);
}

/// A `gh` on disk that logs its calls and answers a search with `printf` arguments `reply`.
fn script_gh(dir: &Path, reply: &str) -> (PathBuf, PathBuf) {
    let log = dir.join("calls.log");
    let script = dir.join("gh");
    let text = format!(
        "#!/bin/sh\nprintf '%s\\n' \"$*\" >> '{}'\nif [ \"$1\" = auth ]; then exit 0; fi\nif [ \"$2\" = list ]; then {reply}; exit 0; fi\necho {ISSUE_URL}\n",
        log.display()
    );
    child_writer::write_executable(&script, &text);
    (script, log)
}

#[test]
fn an_answer_that_does_not_decode_names_its_position_and_none_of_its_text() {
    let w = World::candidate();
    let dir = tempfile::tempdir().unwrap();
    let (script, _) = script_gh(dir.path(), r#"echo '["SECRETVALUE"]'"#);
    let gh = SystemGh::at(script, Duration::from_secs(10));
    let before = w.record();
    let args = w.args("crash on empty input", &["--unattended"]);
    let err = refused(w.run_on(&args, &gh).0);
    assert_eq!(err.code, "report-search-failed", "{err}");
    assert!(
        err.message.contains("data error at line 1, column"),
        "{err}"
    );
    assert!(!err.message.contains("SECRETVALUE"), "{err}");
    assert_eq!(w.record(), before);
}

#[test]
fn gh_reads_a_private_copy_that_a_second_writer_cannot_replace() {
    let w = World::candidate();
    let body_file = w.work.path().join("body.md");
    let written = Rc::new(RefCell::new(Vec::new()));
    {
        let (path, written) = (body_file.clone(), Rc::clone(&written));
        // Another filing with the same body file, after this run recorded its slot.
        *w.gh.on_create.borrow_mut() = Some(Box::new(move || {
            *written.borrow_mut() = std::fs::read(&path).unwrap();
            std::fs::write(&path, b"SWAPPED").unwrap();
        }));
    }
    assert_eq!(w.file("crash on empty input").unwrap(), 0);
    let given = w.gh.given.borrow();
    let given = &given[0];
    assert!(
        written.borrow().starts_with(b"### "),
        "the run wrote its body"
    );
    assert_eq!(given.bytes, *written.borrow());
    assert_ne!(given.path, body_file);
    assert!(given.path.starts_with(w.cache.path()), "{:?}", given.path);
    assert_eq!((given.file_mode, given.dir_mode), (0o600, 0o700));
    assert!(
        !given.path.exists(),
        "the private copy is removed afterwards"
    );
    assert!(!given.path.parent().unwrap().exists());
    assert_eq!(std::fs::read(&body_file).unwrap(), b"SWAPPED");
}

/// The record and its guard file are never a place for the body, whichever way the path reaches
/// them. Nothing is written, started or recorded, and the guard stays the same file.
#[rstest]
#[case::record("record", false)]
#[case::guard("guard", false)]
#[case::guard_not_yet_created("guard", true)]
#[case::symlink_to_record("symlink-record", false)]
#[case::symlink_to_guard("symlink-guard", false)]
#[case::hard_link_to_guard("hard-link-guard", false)]
#[case::dot_dot_to_record("dot-dot-record", false)]
fn a_body_file_that_is_the_record_or_its_guard_is_refused_before_anything_is_written(
    #[case] how: &str,
    #[case] guard_missing: bool,
) {
    use std::os::unix::fs::{MetadataExt, symlink};
    let w = World::candidate();
    let dir = w.record_path().parent().unwrap().to_path_buf();
    let guard = dir.join("reporting.json.lock");
    if !guard_missing {
        std::fs::write(&guard, b"guard").unwrap();
    }
    let record = w.record_path();
    let target = match how {
        "record" => record.clone(),
        "guard" => guard.clone(),
        "symlink-record" => {
            let link = w.work.path().join("link");
            symlink(&record, &link).unwrap();
            link
        }
        "symlink-guard" => {
            let link = w.work.path().join("link");
            symlink(&guard, &link).unwrap();
            link
        }
        "hard-link-guard" => {
            let link = w.work.path().join("link");
            std::fs::hard_link(&guard, &link).unwrap();
            link
        }
        "dot-dot-record" => dir.join("..").join("slopvac").join("reporting.json"),
        other => panic!("{other}"),
    };
    let before = w.record();
    let guard_before = std::fs::metadata(&guard).ok().map(|m| (m.dev(), m.ino()));
    let mut args = w.args("crash on empty input", &["--unattended"]);
    let at = args.iter().position(|a| a == "--body-file").unwrap();
    args[at + 1] = target.display().to_string();
    let err = refused(w.run(&args));
    assert_eq!(err.code, "report-body-file", "{err}");
    assert_eq!(w.gh.calls(), 0);
    assert_eq!(w.record(), before);
    assert_eq!(
        std::fs::metadata(&guard).ok().map(|m| (m.dev(), m.ino())),
        guard_before
    );
    if !guard_missing {
        assert_eq!(std::fs::read(&guard).unwrap(), b"guard");
    }
}

#[test]
fn an_answer_that_is_not_utf8_refuses_takes_no_slot_and_runs_no_create() {
    let w = World::candidate();
    let dir = tempfile::tempdir().unwrap();
    // The byte 0xFF inside a title: a lossy conversion would turn this into a valid list.
    let (script, log) = script_gh(dir.path(), r#"printf '[{"title":"a\377","url":"u"}]'"#);
    let gh = SystemGh::at(script, Duration::from_secs(10));
    let before = w.record();
    let args = w.args("crash on empty input", &["--unattended"]);
    let err = refused(w.run_on(&args, &gh).0);
    assert_eq!(err.code, "report-search-failed", "{err}");
    // The byte 0xFF follows `[{"title":"a`, which is 12 bytes. The refusal gives the position and
    // none of the answer.
    assert!(
        err.message
            .contains("not UTF-8: valid up to byte 12, bad sequence length 1"),
        "{err}"
    );
    assert!(!err.message.contains("{\"title\""), "{err}");
    let calls = std::fs::read_to_string(log).unwrap();
    assert!(!calls.contains("issue create"), "{calls}");
    assert_eq!(w.record(), before);
}

#[test]
fn text_that_looks_private_refuses_and_names_the_kind_and_field_and_never_the_text() {
    let w = World::candidate();
    let token = format!("{}{}", "ghp_", "A1b2C3d4E5f6G7h8I9j0K1l2M3n4O5p6Q7r8");
    let mut args = w.args("crash on empty input", &["--unattended"]);
    args.extend(["--field".to_owned(), format!("output={token}")]);
    let before = w.record();
    let err = refused(w.run(&args));
    assert_eq!(err.code, "report-private-data", "{err}");
    // A GitHub token prefix is the kind `credential` (docs/contract/policies.md:117, section 1.5),
    // and the message names it with its field.
    assert!(
        err.message.contains("credential in field `output`"),
        "{err}"
    );
    assert!(!err.message.contains(&token), "{err}");
    assert_eq!(w.gh.calls(), 0);
    assert_eq!(w.record(), before);
}

#[test]
fn a_search_result_with_the_same_title_stops_the_filing() {
    let mut w = World::candidate();
    w.gh.found = Ok(vec![Found {
        title: "  [BUG]: Crash on EMPTY input ".to_owned(),
        url: "https://github.com/slopvac/slopvac/issues/9".to_owned(),
    }]);
    let before = w.record();
    let err = w.refusal();
    assert_eq!(err.code, "report-duplicate", "{err}");
    assert!(
        err.message
            .contains("https://github.com/slopvac/slopvac/issues/9"),
        "{err}"
    );
    assert!(w.gh.created.borrow().is_empty());
    assert_eq!(w.record(), before, "a duplicate uses no slot");
}

#[test]
fn an_issue_with_another_title_is_not_a_duplicate() {
    let mut w = World::candidate();
    w.gh.found = Ok(vec![Found {
        title: "[bug]: crash on empty input and more".to_owned(),
        url: "https://github.com/slopvac/slopvac/issues/9".to_owned(),
    }]);
    assert_eq!(w.file("crash on empty input").unwrap(), 0);
    assert_eq!(w.gh.created.borrow().len(), 1);
}

#[test]
fn the_search_asks_for_the_title_of_the_report() {
    let w = World::candidate();
    w.file("crash on empty input").unwrap();
    assert_eq!(*w.gh.searches.borrow(), ["[bug]: crash on empty input"]);
}

#[rstest]
#[case::exit(GhError::Failed(Some(1)))]
#[case::timeout(GhError::Failed(None))]
#[case::unreadable(GhError::Unreadable)]
fn a_failed_search_refuses_and_files_nothing(#[case] failure: GhError) {
    let mut w = World::candidate();
    w.gh.found = Err(failure);
    let before = w.record();
    let err = w.refusal();
    assert_eq!(err.code, "report-search-failed", "{err}");
    assert!(w.gh.created.borrow().is_empty());
    assert_eq!(w.record(), before);
}

#[test]
fn three_fresh_entries_refuse_a_fourth_and_leave_the_record() {
    let w = World::candidate();
    w.seed("on", &[NOW - 3 * HOUR, NOW - 2 * HOUR, NOW - HOUR]);
    let before = w.record();
    let err = w.refusal();
    assert_eq!(err.code, "report-rate-limited", "{err}");
    assert_eq!(w.gh.calls(), 0, "the limit comes before the search");
    assert_eq!(w.record(), before);
}

#[test]
fn an_entry_older_than_24_hours_does_not_count_and_is_pruned_on_the_write() {
    let w = World::candidate();
    let stale = NOW - 25 * HOUR;
    let fresh = [NOW - 3 * HOUR, NOW - HOUR];
    w.seed("on", &[stale, fresh[0], fresh[1]]);
    assert_eq!(w.file("crash on empty input").unwrap(), 0);
    assert_eq!(w.entries(), [fresh[0], fresh[1], NOW]);
}

#[test]
fn an_entry_inside_24_hours_still_counts() {
    let w = World::candidate();
    w.seed("on", &[NOW - 23 * HOUR, NOW - 2 * HOUR, NOW - HOUR]);
    assert_eq!(w.refusal().code, "report-rate-limited");
}

#[test]
fn a_failed_create_still_uses_its_slot() {
    let mut w = World::candidate();
    w.gh.create = Err(GhError::Failed(Some(1)));
    let err = w.refusal();
    assert_eq!(err.code, "report-gh-failed", "{err}");
    assert_eq!(w.entries(), [NOW]);
}

#[rstest]
#[case::empty(b"".as_slice())]
#[case::not_json(b"consent: on".as_slice())]
#[case::unknown_field(br#"{"schema":1,"consent":"on","recorded":5,"unattended":[],"x":1}"#.as_slice())]
#[case::other_schema(br#"{"schema":2,"consent":"on","recorded":5,"unattended":[]}"#.as_slice())]
fn a_damaged_record_refuses_with_a_state_failure_and_stays_as_it_was(#[case] bytes: &[u8]) {
    let w = World::candidate();
    w.seed_bytes(bytes);
    let err = w.refusal();
    assert_eq!(err.code, "report-state-failed", "{err}");
    // The guidance closes the message. Without the record, a failed create can still hold a slot
    // (policies section 2, the rate limit), so the wait counts from the latest attempt.
    let guidance = err
        .message
        .split_once(REPAIR_GUIDANCE)
        .map(|(_, tail)| tail);
    assert_eq!(guidance, Some(LOST_RECORD_GUIDANCE), "{err}");
    assert_eq!(w.gh.calls(), 0);
    assert_eq!(w.record().unwrap(), bytes);
}

/// What `report-state-failed` tells a user who repairs the record by hand: keep the filing times.
const REPAIR_GUIDANCE: &str = "repair the file by hand if it is damaged and keep every timestamp in its `unattended` list, then run the command again. ";

/// What `report-state-failed` tells a user whose `unattended` list is lost.
const LOST_RECORD_GUIDANCE: &str = "If the list cannot be recovered, file no unattended report until 24 hours have passed since the latest attempt that may have taken a slot, a failed one included. If you do not know when that was, wait 24 hours from when you stop trying.";

#[test]
fn a_slot_that_cannot_be_restored_refuses_with_an_unknown_state_and_files_nothing() {
    let w = World::candidate();
    w.seed("on", &[NOW - HOUR]);
    // The sync after the rename fails, and so does the sync of the restore.
    slopvac_fs::fault::fail_directory_sync(0, 2, 28);
    let err = w.refusal();
    slopvac_fs::fault::clear_directory_sync();
    assert_eq!(err.code, "report-state-unknown", "{err}");
    assert!(w.gh.created.borrow().is_empty(), "nothing is filed");
    let shown = err.to_string();
    assert!(
        shown.starts_with("error[report-state-unknown]: "),
        "{shown}"
    );
    // `main_with_io` prints this error as `{err}` and a newline, the whole of standard error.
    let expected = ReportError::StateUnknown;
    assert_eq!(
        format!("{err}\n"),
        format!("error[{}]: {}\n", expected.code(), expected)
    );
    assert!(shown.contains("no issue was filed"), "{shown}");
    assert!(shown.contains("out of date"), "{shown}");
    assert!(
        shown.contains("Do not delete"),
        "the message must not tell the user to remove the record: {shown}"
    );
    assert!(!shown.contains("Remove the file"), "{shown}");
}

/// The production error branch of the CLI: a refused run prints its error on standard error and
/// exits 2, through the public entry point.
#[test]
fn a_refused_run_reaches_standard_error_through_main_with_io_and_exits_2() {
    let w = World::candidate();
    // Whatever the build channel, an unattended run is refused before it files anything: a
    // stable build refuses the channel, a candidate build the missing consent.
    std::fs::remove_file(w.record_path()).unwrap();
    let state = w.state.path().display().to_string();
    let cache = w.cache.path().display().to_string();
    let env = MapEnv::new(
        &[("XDG_STATE_HOME", &state), ("XDG_CACHE_HOME", &cache)],
        false,
    );
    let args = ["slopvac", "report"]
        .into_iter()
        .map(str::to_owned)
        .chain(w.args("crash on empty input", &["--unattended"]));
    let (mut out, mut stderr) = (Vec::new(), Vec::new());
    let code = slopvac_cli::main_with_io(args, &env, &mut out, &mut stderr);
    let stderr = String::from_utf8(stderr).unwrap();
    let refusal = if env!("CARGO_PKG_VERSION").contains("-rc") {
        ReportError::ConsentMissing
    } else {
        ReportError::UnattendedStable
    };
    assert_eq!(stderr, format!("error[{}]: {}\n", refusal.code(), refusal));
    assert!(out.is_empty(), "nothing on standard output");
    assert_eq!(
        format!("{code:?}"),
        format!("{:?}", std::process::ExitCode::from(2))
    );
}

const ROLLBACK_CHILD: &str = "SLOPVAC_TEST_ROLLBACK_CHILD";
const ROLLBACK_TEST: &str =
    "report_unattended::a_slot_that_cannot_be_restored_reaches_standard_error_through_main_with_io";

/// The CLI finds `gh` on the process `PATH`, so the test re-runs itself in a child whose `PATH`
/// holds only a stand-in `gh`. The fault plan is per thread, so the child plans it itself.
#[test]
fn a_slot_that_cannot_be_restored_reaches_standard_error_through_main_with_io() {
    if binary::is_stable() {
        return; // A stable build refuses an unattended run before it takes a slot.
    }
    if std::env::var_os(ROLLBACK_CHILD).is_none() {
        use std::os::unix::fs::PermissionsExt;
        let bin = tempfile::tempdir().unwrap();
        let log = bin.path().join("calls.log");
        let script = format!(
            "#!/bin/sh\nprintf '%s\\n' \"$*\" >> '{}'\nif [ \"$1\" = issue ] && [ \"$2\" = list ]; then echo '[]'; fi\n",
            log.display()
        );
        std::fs::write(bin.path().join("gh"), script).unwrap();
        std::fs::set_permissions(
            bin.path().join("gh"),
            std::fs::Permissions::from_mode(0o755),
        )
        .unwrap();
        let out = std::process::Command::new(std::env::current_exe().unwrap())
            .args(["--exact", ROLLBACK_TEST, "--test-threads=1", "--nocapture"])
            .env(ROLLBACK_CHILD, "1")
            .env("PATH", bin.path())
            .output_fenced()
            .unwrap();
        let text = String::from_utf8_lossy(&out.stdout) + String::from_utf8_lossy(&out.stderr);
        assert!(out.status.success(), "{text}");
        assert!(text.contains("1 passed"), "the child ran no test: {text}");
        let calls = std::fs::read_to_string(&log).unwrap();
        assert!(
            calls.contains("issue list"),
            "the run never reached the slot: {calls}"
        );
        assert!(
            !calls.contains("issue create"),
            "an issue was filed: {calls}"
        );
        return;
    }
    let w = World::candidate();
    let state = w.state.path().display().to_string();
    let cache = w.cache.path().display().to_string();
    let env = MapEnv::new(
        &[
            ("XDG_STATE_HOME", &state),
            ("XDG_CACHE_HOME", &cache),
            ("SLOPVAC_NO_UPDATE_CHECK", "1"),
        ],
        false,
    );
    let args = ["slopvac", "report"]
        .into_iter()
        .map(str::to_owned)
        .chain(w.args("crash on empty input", &["--unattended"]));
    let (mut out, mut stderr) = (Vec::new(), Vec::new());
    // The sync after the rename fails, and so does the sync of the restore.
    slopvac_fs::fault::fail_directory_sync(0, 2, 28);
    let code = slopvac_cli::main_with_io(args, &env, &mut out, &mut stderr);
    slopvac_fs::fault::clear_directory_sync();
    let stderr = String::from_utf8(stderr).unwrap();
    let expected = ReportError::StateUnknown;
    assert_eq!(
        stderr,
        format!("error[{}]: {}\n", expected.code(), expected)
    );
    assert!(out.is_empty(), "nothing on standard output");
    assert_eq!(
        format!("{code:?}"),
        format!("{:?}", std::process::ExitCode::from(2))
    );
}

#[test]
fn a_rolled_back_slot_keeps_the_record_and_never_advises_deleting_it() {
    let w = World::candidate();
    let earlier = [NOW - 2 * HOUR, NOW - HOUR];
    w.seed("on", &earlier);
    let before = w.record();
    // Only the sync after the rename fails, so the restore works.
    slopvac_fs::fault::fail_directory_sync(0, 1, 28);
    let err = w.refusal();
    slopvac_fs::fault::clear_directory_sync();
    assert_eq!(err.code, "report-state-failed", "{err}");
    assert!(w.gh.created.borrow().is_empty(), "nothing is filed");
    assert_eq!(w.record(), before, "the old record is back");
    assert_eq!(w.entries(), earlier);
    let shown = err.to_string();
    assert!(shown.contains("Do not delete"), "{shown}");
    for advice in ["Remove the file", "start again", "remove `reporting.json`"] {
        assert!(!shown.contains(advice), "{shown}");
    }
}

/// A writer that keeps what the tracing subscriber prints.
#[derive(Clone, Default)]
struct LogBuffer(std::sync::Arc<std::sync::Mutex<Vec<u8>>>);

impl std::io::Write for LogBuffer {
    fn write(&mut self, bytes: &[u8]) -> std::io::Result<usize> {
        self.0.lock().unwrap().extend_from_slice(bytes);
        Ok(bytes.len())
    }
    fn flush(&mut self) -> std::io::Result<()> {
        Ok(())
    }
}

const RECOVERY_LOG_CHILD: &str = "SLOPVAC_TEST_RECOVERY_LOG_CHILD";
const RECOVERY_LOG_TEST: &str =
    "report_unattended::both_recovery_logs_name_the_failure_without_a_path";

/// A callsite that two threads reach for the first time while a subscriber is set on one of them
/// can end up disabled for good: `tracing-core` computes its interest from the dispatchers it
/// saw before the new one registered, and stores it after the new one's rebuild
/// (`DefaultCallsite::register` in `tracing-core/src/callsite.rs`). Other tests in this file
/// reach the same two `debug!` callsites without a subscriber, so the test re-runs itself in a
/// child process that runs only this test, on one thread. No other thread can reach a callsite
/// there, and the child checks the count, the content and the redaction on its first refusal.
#[test]
fn both_recovery_logs_name_the_failure_without_a_path() {
    if std::env::var_os(RECOVERY_LOG_CHILD).is_none() {
        let out = std::process::Command::new(std::env::current_exe().unwrap())
            .args([
                "--exact",
                RECOVERY_LOG_TEST,
                "--test-threads=1",
                "--nocapture",
            ])
            .env(RECOVERY_LOG_CHILD, "1")
            .output_fenced()
            .unwrap();
        let text = String::from_utf8_lossy(&out.stdout) + String::from_utf8_lossy(&out.stderr);
        assert!(out.status.success(), "{text}");
        assert!(text.contains("1 passed"), "the child ran no test: {text}");
        return;
    }
    let w = World::candidate();
    w.seed("on", &[NOW - HOUR]);
    let log = LogBuffer::default();
    let subscriber = tracing_subscriber::fmt()
        .with_max_level(tracing::Level::DEBUG)
        .with_writer({
            let log = log.clone();
            move || log.clone()
        })
        .with_ansi(false)
        .finish();
    tracing::subscriber::with_default(subscriber, || {
        slopvac_fs::fault::fail_directory_sync(0, 2, 28);
        let err = w.refusal();
        slopvac_fs::fault::clear_directory_sync();
        assert_eq!(err.code, "report-state-unknown", "{err}");
    });
    let logged = String::from_utf8(log.0.lock().unwrap().clone()).unwrap();
    let lines: Vec<&str> = logged.lines().collect();
    assert_eq!(lines.len(), 2, "{logged}");
    assert!(
        lines[0].contains("the slot was written but not synced"),
        "{logged}"
    );
    assert!(
        lines[1].contains("the old record could not be put back"),
        "{logged}"
    );
    for line in &lines {
        assert!(line.contains("os_code: Some(28)"), "{logged}");
        assert!(
            line.contains("StorageFull") || line.contains("kind:"),
            "{logged}"
        );
    }
    for dir in [w.state.path(), w.work.path(), w.cache.path()] {
        let name = dir.file_name().unwrap().to_str().unwrap();
        assert!(!logged.contains(name), "a path leaked: {logged}");
    }
    assert!(!logged.contains("reporting.json"), "{logged}");
}

#[rstest]
#[case::candidate(Channel::Candidate)]
#[case::stable(Channel::Stable)]
fn an_attended_filing_ignores_the_cap_and_leaves_the_record(#[case] channel: Channel) {
    let mut w = World::candidate();
    w.channel = channel;
    w.seed("on", &[NOW - 3 * HOUR, NOW - 2 * HOUR, NOW - HOUR]);
    let before = w.record();
    let args = w.args("crash on empty input", &["--yes"]);
    assert_eq!(w.run(&args).unwrap(), 0);
    assert_eq!(w.gh.created.borrow().len(), 1);
    assert!(w.gh.searches.borrow().is_empty());
    assert_eq!(w.record(), before);
}

#[test]
fn an_attended_filing_needs_no_record() {
    let w = World::candidate();
    std::fs::remove_file(w.record_path()).unwrap();
    let args = w.args("crash on empty input", &["--yes"]);
    assert_eq!(w.run(&args).unwrap(), 0);
    assert!(w.record().is_none());
}

/// The built binary, whose channel follows its own version.
mod binary {
    use std::time::Duration;

    use super::*;
    use snapbox::cmd::{Command, cargo_bin};

    /// Whether the built binary is a stable build. It has this package's version, so a test of
    /// the stable refusal skips on a candidate build, such as the one in a release PR.
    pub(super) fn is_stable() -> bool {
        Channel::of(env!("CARGO_PKG_VERSION")) == Channel::Stable
    }

    /// A `gh` on `PATH` that records every call and answers as a logged-in `gh` does.
    pub(super) fn counting_gh(dir: &Path) -> PathBuf {
        use std::os::unix::fs::PermissionsExt;
        let log = dir.join("calls.log");
        let script = format!(
            "#!/bin/sh\nprintf '%s\\n' \"$*\" >> '{}'\nif [ \"$1\" = auth ]; then exit 0; fi\necho {ISSUE_URL}\n",
            log.display()
        );
        let bin = dir.join("gh");
        std::fs::write(&bin, script).unwrap();
        std::fs::set_permissions(&bin, std::fs::Permissions::from_mode(0o755)).unwrap();
        log
    }

    /// The binary in `cwd`, with `bin_dir` as the only place to find `gh` and the reporting
    /// record under `state`.
    pub(super) fn slopvac(bin_dir: &Path, state: &Path, cwd: &Path) -> Command {
        let mut cmd = Command::new(cargo_bin!("slopvac"));
        for var in [
            "CI",
            "GITHUB_ACTIONS",
            "DO_NOT_TRACK",
            "GH_TOKEN",
            "GITHUB_TOKEN",
            "SLOPVAC_OFFLINE",
            "SLOPVAC_LOG",
            "FORCE_COLOR",
            "CLICOLOR_FORCE",
        ] {
            cmd = cmd.env_remove(var);
        }
        cmd.env("NO_COLOR", "1")
            .env("SLOPVAC_NO_UPDATE_CHECK", "1")
            .env("PATH", bin_dir)
            .env("XDG_STATE_HOME", state)
            .current_dir(cwd)
            .timeout(Duration::from_secs(30))
    }

    /// The exit code and the standard error of a run.
    pub(super) fn finish(cmd: Command) -> (Option<i32>, String) {
        let assert = cmd.assert();
        let output = assert.get_output();
        (
            output.status.code(),
            String::from_utf8_lossy(&output.stderr).into_owned(),
        )
    }

    pub(super) fn report_args(body: &Path, flags: &[&str]) -> Vec<String> {
        let mut args = vec!["report", "bug", "--title", "crash on empty input"]
            .into_iter()
            .map(String::from)
            .collect::<Vec<_>>();
        args.extend(BUG_FIELDS.iter().map(|s| (*s).to_owned()));
        args.extend(["--body-file".to_owned(), body.display().to_string()]);
        args.push("--gh".to_owned());
        args.extend(flags.iter().map(|s| (*s).to_owned()));
        args
    }

    #[test]
    fn an_attended_filing_ignores_the_cap_and_leaves_the_record_as_it_was() {
        let bin_dir = tempfile::tempdir().unwrap();
        let log = counting_gh(bin_dir.path());
        let state = tempfile::tempdir().unwrap();
        let dir = state.path().join("slopvac");
        std::fs::create_dir_all(&dir).unwrap();
        let now = std::time::SystemTime::now()
            .duration_since(std::time::UNIX_EPOCH)
            .unwrap()
            .as_secs();
        let record = format!(
            "{{\"schema\":1,\"consent\":\"on\",\"recorded\":5,\"unattended\":[{},{},{}]}}",
            now - 30,
            now - 20,
            now - 10
        );
        std::fs::write(dir.join("reporting.json"), &record).unwrap();
        let work = tempfile::tempdir().unwrap();
        let body = work.path().join("b.md");
        let (code, stderr) = finish(
            slopvac(bin_dir.path(), state.path(), work.path()).args(report_args(&body, &["--yes"])),
        );
        assert_eq!(code, Some(0), "{stderr}");
        let calls = std::fs::read_to_string(log).unwrap();
        assert!(calls.contains("issue create"), "{calls}");
        assert!(!calls.contains("issue list"), "{calls}");
        assert_eq!(
            std::fs::read_to_string(dir.join("reporting.json")).unwrap(),
            record
        );
    }

    #[test]
    fn a_broken_config_does_not_change_the_refusal_on_a_stable_build() {
        if !is_stable() {
            return;
        }
        let bin_dir = tempfile::tempdir().unwrap();
        let log = counting_gh(bin_dir.path());
        let state = tempfile::tempdir().unwrap();
        let dir = state.path().join("slopvac");
        std::fs::create_dir_all(&dir).unwrap();
        let record = r#"{"schema":1,"consent":"on","recorded":5,"unattended":[]}"#;
        std::fs::write(dir.join("reporting.json"), record).unwrap();
        let work = tempfile::tempdir().unwrap();
        std::fs::write(work.path().join("slopvac.toml"), "[guidance\n").unwrap();
        let body = work.path().join("b.md");
        let (code, stderr) = finish(
            slopvac(bin_dir.path(), state.path(), work.path())
                .args(report_args(&body, &["--unattended"])),
        );
        assert_eq!(code, Some(2), "{stderr}");
        assert!(
            stderr.contains("error[report-unattended-stable]"),
            "{stderr}"
        );
        assert!(!log.exists(), "gh ran");
        assert_eq!(
            std::fs::read_to_string(dir.join("reporting.json")).unwrap(),
            record
        );
    }

    #[test]
    fn unattended_cannot_be_combined_with_a_document_sample() {
        let bin_dir = tempfile::tempdir().unwrap();
        let state = tempfile::tempdir().unwrap();
        let work = tempfile::tempdir().unwrap();
        let body = work.path().join("b.md");
        let sample = work.path().join("s.txt");
        std::fs::write(&sample, "text").unwrap();
        let (code, stderr) = finish(slopvac(bin_dir.path(), state.path(), work.path()).args(
            report_args(
                &body,
                &["--unattended", "--include-text", sample.to_str().unwrap()],
            ),
        ));
        assert_eq!(code, Some(2), "{stderr}");
        assert!(stderr.contains("error[usage]"), "{stderr}");
    }
}

/// TM-94 for `--unattended`. A development build is stable and refuses `--unattended`
/// before any `gh` starts, so these tests hand the library a `gh` looked up in a `PATH` that
/// they build.
mod trusted_gh {
    use std::ffi::OsStr;

    use super::gh_layout::{Layout, Untrusted, call_names, calls, names};
    use super::*;

    /// File the default title unattended with `path` as `PATH`, with the project of `layout`
    /// as the root of the lookup.
    fn file_with(w: &World, layout: &Layout, path: &OsStr) -> Result<u8, CliError> {
        let gh = SystemGh::find(Some(path), &layout.work, Duration::from_secs(10));
        let args = w.args("crash on empty input", &["--unattended"]);
        w.run_on(&args, &gh).0
    }

    /// The directory that a relative `PATH` entry of a library run starts from.
    fn here() -> PathBuf {
        std::env::current_dir().unwrap()
    }

    /// TM-94: an untrusted `gh` comes before a trusted one on `PATH`. Only the trusted one
    /// starts, for the login check, the search and the filing.
    #[rstest]
    #[case::relative(Untrusted::Relative)]
    #[case::project(Untrusted::Project)]
    #[case::others(Untrusted::Others)]
    #[case::group(Untrusted::Group)]
    fn an_unattended_filing_runs_only_the_trusted_gh_for_every_call(#[case] kind: Untrusted) {
        let w = World::candidate();
        let layout = Layout::new();
        let (entry, untrusted_log) = layout.untrusted(kind, &here());
        let (trusted, trusted_log) = layout.trusted("trusted");
        let path = std::env::join_paths([entry, trusted.into_os_string()]).unwrap();
        assert_eq!(file_with(&w, &layout, &path).unwrap(), 0);
        assert_eq!(
            call_names(&trusted_log),
            ["auth status", "issue list", "issue create"]
        );
        assert!(calls(&untrusted_log).is_empty(), "the untrusted gh ran");
    }

    /// TM-94: every call of an unattended filing starts `gh` with `gh` as its program name,
    /// also when the trusted `gh` is a link to a file of another name.
    #[test]
    fn an_unattended_filing_starts_a_linked_gh_under_the_name_gh() {
        let w = World::candidate();
        let layout = Layout::new();
        let (dir, log) = layout.trusted_link("linked");
        assert_eq!(file_with(&w, &layout, dir.as_os_str()).unwrap(), 0);
        assert_eq!(names(&log), ["gh", "gh", "gh"]);
    }

    /// TM-94: with only an untrusted `gh` on `PATH`, nothing starts, the filing refuses with
    /// `report-gh-missing` and the reporting record stays as it was.
    #[rstest]
    #[case::relative(Untrusted::Relative)]
    #[case::project(Untrusted::Project)]
    #[case::others(Untrusted::Others)]
    #[case::group(Untrusted::Group)]
    fn an_unattended_filing_with_only_an_untrusted_gh_refuses_with_report_gh_missing(
        #[case] kind: Untrusted,
    ) {
        let w = World::candidate();
        let layout = Layout::new();
        let (entry, log) = layout.untrusted(kind, &here());
        let before = w.record();
        let err = refused(file_with(&w, &layout, &entry));
        assert_eq!(err.code, "report-gh-missing", "{err}");
        assert!(calls(&log).is_empty(), "the untrusted gh ran");
        assert_eq!(w.record(), before);
    }
}
