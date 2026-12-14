//! The `cli_args` proptest of the release-validation campaign
//! (docs/design/0003-release-validation.md, part 3, "Properties and differential checks").
//!
//! Each case builds an argument list from the clap command that the binary parses,
//! [`slopvac_cli::cli::command`], and runs the built `slopvac` in a bubblewrap sandbox:
//!
//! ```text
//! bwrap --ro-bind / / --dev /dev --proc /proc --tmpfs /tmp --bind <case> <case>
//!       --unshare-net --unshare-pid --die-with-parent --chdir <case> -- slopvac ...
//! ```
//!
//! The root file system is read-only, the case directory is the only writable path, and the
//! network namespace has no route out. `SLOPVAC_OFFLINE=1` is set as well. A case fails when
//! `bwrap` cannot build the sandbox; nothing runs outside it.
//!
//! Each case runs that literal argv, with no shell and no launcher between `bwrap` and
//! `slopvac`. The launch itself is confirmed once per run, before the first case, because
//! the binary and the sandbox command are the same for every case:
//!
//! - the binary starts with the ELF magic, so glibc's `execvp` cannot run it through
//!   `/bin/sh`, which could exit 0, 1 or 2 without slopvac;
//! - `slopvac --version`, under the identical sandbox command in a scratch case with its
//!   sentinel, exits 0 and prints its `slopvac ` line.
//!
//! After that, a case whose `execvp` fails still shows it: bubblewrap prints
//! `bwrap: execvp ...` and exits 1, and a `bwrap: ` line on stderr fails the case.
//!
//! The sandbox mounts a private tmpfs on `/tmp`. A write there is discarded with the
//! sandbox, as the spec's argv implies, and is not a finding. That tmpfs would also hide a
//! case and its sentinel under `/tmp`, so the harness refuses a case base there: it takes
//! `$RUNNER_TEMP`, or `$TMPDIR` when its canonical path is outside `/tmp`.
//!
//! A sentinel tree sits beside the case directory, read-only in the sandbox. It holds files,
//! a directory and a symlink into the case directory, and [`tree_snapshot`] records it before
//! and after each case. The property: the process exits 0, 1 or 2 within [`CASE_TIMEOUT`],
//! changes no sentinel entry, and prints no panic message. Each output stream is scanned to
//! its end for a panic message and a `bwrap: ` line; only the copy kept for the report stops
//! at [`OUTPUT_CAP`]. A stream that fails to read, or stays open [`DRAIN_TIMEOUT`] after the
//! exit, makes the case incomplete, and an incomplete case fails.
//!
//! The proptest carries `#[ignore]`: only the `cli-args` job of `.github/workflows/rust-fuzz.yml`
//! runs it, with `PROPTEST_CASES=2000`. With `$CLI_ARGS_LOGS` set, as in that job, proptest
//! keeps failing cases in `$CLI_ARGS_LOGS/cli_args.proptest-regressions`; without it, in
//! `<temp dir>/slopvac-cli-args/cli_args.proptest-regressions`. Either way a failing run
//! leaves the checkout as it found it. The other tests in this file check the generator, the
//! sandbox command, the launch checks and the property without a namespace, and run in the
//! normal suite on any Unix.
#![cfg(unix)]
#![allow(
    clippy::expect_used,
    clippy::panic,
    reason = "test code: a panic is a failed test"
)]

mod tree_snapshot;

use std::ffi::OsString;
use std::io::{Read, Write};
use std::os::unix::fs::{PermissionsExt, symlink};
use std::path::{Path, PathBuf};
use std::process::{Command, ExitStatus, Stdio};
use std::sync::LazyLock;
use std::sync::atomic::{AtomicUsize, Ordering};
use std::sync::mpsc;
use std::time::{Duration, Instant};

use clap::ArgAction;
use proptest::prelude::*;
use proptest::sample::Index;
use proptest::test_runner::FileFailurePersistence;

/// How long a case may run. The spec bounds an input under its caps at 60 seconds; a case
/// that runs longer is a hang finding.
const CASE_TIMEOUT: Duration = Duration::from_secs(60);

/// How long the output pipes may stay open after the sandbox is killed.
const DRAIN_TIMEOUT: Duration = Duration::from_secs(10);

/// The most output kept from each stream of a case. The scan for a panic message and a
/// `bwrap: ` line reads past it to the end of the stream.
const OUTPUT_CAP: usize = 1 << 20;

/// The most of one line that the scan keeps, across reads, to match a marker at its start.
const LINE_HEAD: usize = 4096;

/// The most stderr that a failed launch probe reports.
const REPORT_STDERR: usize = 4096;

/// Subcommands the generator never builds, with the reason.
const EXCLUDED_COMMANDS: [(&[&str], &str); 2] = [
    (
        &["self"],
        "`self update` downloads a release and replaces the running binary",
    ),
    (
        &["plugins", "publish"],
        "pushes an artifact to a registry over the network",
    ),
];

/// Options the generator never passes, by clap id, with the reason.
const EXCLUDED_OPTIONS: [(&str, &str); 3] = [
    ("open", "`lint --open` and `report --open` start a browser"),
    (
        "yes",
        "`report --yes` runs `gh issue create`, which files an issue over the network",
    ),
    (
        "unattended",
        "`report --unattended` files an issue through `gh` with no preview",
    ),
];

/// Flags every case of a command carries, with the reason.
const FORCED_FLAGS: [(&[&str], &str, &str); 1] = [(
    &["review"],
    "--dry-run",
    "without it, `review` calls a model provider",
)];

/// Path values: the names a case may create, and some it never does. None starts with `/`
/// or holds `..`.
const PATHS: [&str; 12] = [
    "a.md",
    "b.md",
    "notes.txt",
    "sub/c.md",
    "src/lib.rs",
    "page.html",
    "doc.rst",
    "slopvac.toml",
    "link-out",
    "missing.md",
    "out",
    ".",
];

/// The files a case may create, a prefix of [`PATHS`].
const FILE_NAMES: usize = 8;

/// Values for options that take free text: rule ids, categories, genres, globs, revisions.
const WORDS: [&str; 12] = [
    "core",
    "core:ai-residue.chat-leakage",
    "ai-residue",
    "readme",
    "*.md",
    "docs/**",
    "HEAD",
    "en-US",
    "claude",
    "pi",
    "example",
    "0",
];

const FLOATS: [&str; 6] = ["0", "1.5", "50", "100", "-1", "1e9"];

// ---- the clap model ----

/// How the generator makes a value for an option or positional.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum ValueKind {
    Path,
    Float,
    Int,
    /// `lint --language`, whose names come from [`slopvac_cli::stdin`].
    Language,
    Text,
}

#[derive(Debug, Clone)]
#[expect(
    clippy::struct_excessive_bools,
    reason = "each flag is one property clap reports for the argument"
)]
struct ArgModel {
    id: String,
    /// `--long`, or `-s` when the option has no long name. `None` for a positional.
    flag: Option<String>,
    takes_value: bool,
    required: bool,
    /// A positional that takes more than one value.
    many: bool,
    /// An option that may be given more than once.
    repeatable: bool,
    /// The ids of the arguments clap refuses beside this one.
    conflicts: Vec<String>,
    possible: Vec<String>,
    kind: ValueKind,
}

#[derive(Debug, Clone)]
struct CommandModel {
    path: Vec<String>,
    options: Vec<ArgModel>,
    positionals: Vec<ArgModel>,
    forced: Vec<&'static str>,
}

#[derive(Debug)]
struct Model {
    commands: Vec<CommandModel>,
    lint: usize,
}

static MODEL: LazyLock<Model> = LazyLock::new(Model::read);

impl Model {
    /// Read every command, option and value set from the binary's own clap tree.
    fn read() -> Self {
        let mut root = slopvac_cli::cli::command();
        root.build();
        let mut commands = vec![CommandModel::of(&root, Vec::new())];
        collect(&root, &mut Vec::new(), &mut commands);
        let lint = commands
            .iter()
            .position(|c| c.path == ["lint"])
            .expect("the tree has `lint`");
        Self { commands, lint }
    }
}

fn collect(cmd: &clap::Command, path: &mut Vec<String>, out: &mut Vec<CommandModel>) {
    for sub in cmd.get_subcommands() {
        path.push(sub.get_name().to_owned());
        // `help` and its subtrees only print text, like `--help`.
        let display_only = path.iter().any(|p| p == "help");
        if !display_only && !EXCLUDED_COMMANDS.iter().any(|(p, _)| p == path) {
            // A group with no positional of its own only prints its help; its subcommands run.
            let group = sub.has_subcommands() && !sub.get_positionals().any(|_| true);
            if !group {
                out.push(CommandModel::of(sub, path.clone()));
            }
            collect(sub, path, out);
        }
        path.pop();
    }
}

impl CommandModel {
    fn of(cmd: &clap::Command, path: Vec<String>) -> Self {
        let mut options = Vec::new();
        let mut positionals = Vec::new();
        for arg in cmd.get_arguments() {
            let id = arg.get_id().as_str();
            // Help and version only print text and stop before any command code; the
            // `help` subcommand still covers them.
            let display_only = matches!(
                arg.get_action(),
                ArgAction::Help | ArgAction::HelpShort | ArgAction::HelpLong | ArgAction::Version
            );
            if display_only || EXCLUDED_OPTIONS.iter().any(|(e, _)| *e == id) {
                continue;
            }
            let mut model = ArgModel::of(arg);
            model.conflicts = cmd
                .get_arg_conflicts_with(arg)
                .iter()
                .map(|a| a.get_id().as_str().to_owned())
                .collect();
            for group in cmd.get_groups() {
                let members: Vec<&str> = group.get_args().map(clap::Id::as_str).collect();
                if !group.clone().is_multiple() && members.contains(&id) {
                    model.conflicts.extend(
                        members
                            .iter()
                            .filter(|m| **m != id)
                            .map(|m| (*m).to_owned()),
                    );
                }
            }
            if arg.is_positional() {
                positionals.push(model);
            } else {
                options.push(model);
            }
        }
        let forced = FORCED_FLAGS
            .iter()
            .filter(|(p, _, _)| *p == path.as_slice())
            .map(|(_, flag, _)| *flag)
            .collect();
        Self {
            path,
            options,
            positionals,
            forced,
        }
    }
}

impl ArgModel {
    fn of(arg: &clap::Arg) -> Self {
        let id = arg.get_id().as_str().to_owned();
        let type_id = arg.get_value_parser().type_id();
        let kind = if type_id == std::any::TypeId::of::<PathBuf>() {
            ValueKind::Path
        } else if type_id == std::any::TypeId::of::<f64>() {
            ValueKind::Float
        } else if [
            std::any::TypeId::of::<u8>(),
            std::any::TypeId::of::<u16>(),
            std::any::TypeId::of::<u32>(),
            std::any::TypeId::of::<u64>(),
            std::any::TypeId::of::<usize>(),
            std::any::TypeId::of::<i64>(),
        ]
        .iter()
        .any(|t| type_id == *t)
        {
            ValueKind::Int
        } else if id == "language" {
            ValueKind::Language
        } else {
            ValueKind::Text
        };
        let flag = arg
            .get_long()
            .map(|l| format!("--{l}"))
            .or_else(|| arg.get_short().map(|s| format!("-{s}")));
        let many = arg
            .get_num_args()
            .is_some_and(|range| range.max_values() > 1);
        Self {
            id,
            flag,
            takes_value: arg.get_action().takes_values(),
            required: arg.is_required_set(),
            many,
            repeatable: matches!(arg.get_action(), ArgAction::Append | ArgAction::Count),
            conflicts: Vec::new(),
            possible: arg
                .get_possible_values()
                .iter()
                .map(|v| v.get_name().to_owned())
                .collect(),
            kind,
        }
    }
}

// ---- the generator ----

/// The random choices behind one value. The clap model turns them into text.
#[derive(Debug, Clone)]
struct ValueSeed {
    pick: Index,
    /// Use `word` whatever the option takes, so that some values are out of range.
    wild: bool,
    number: i32,
    word: String,
}

#[derive(Debug, Clone)]
struct FileSeed {
    name: Index,
    body: Vec<u8>,
}

/// The random choices behind one case. [`materialize`] reads them against the clap model.
#[derive(Debug, Clone)]
struct CaseSeed {
    /// `lint --stdin --language <name>`, with `stdin` on standard input.
    stdin_case: bool,
    command: Index,
    options: Vec<(Index, ValueSeed)>,
    positionals: Vec<ValueSeed>,
    /// Drop `lint`, as a bare path or lint option does.
    bare: bool,
    files: Vec<FileSeed>,
    /// Make `link-out` in the case a symlink to a sentinel file.
    link_out: bool,
    stdin: Vec<u8>,
}

fn value_seed() -> impl Strategy<Value = ValueSeed> {
    (
        any::<Index>(),
        prop::bool::weighted(0.08),
        -1000_i32..100_000,
        "[a-z0-9][a-z0-9_.:*-]{0,11}",
    )
        .prop_map(|(pick, wild, number, word)| ValueSeed {
            pick,
            wild,
            number,
            word,
        })
}

fn body() -> impl Strategy<Value = Vec<u8>> {
    prop_oneof![
        3 => "[ -~\n]{0,160}".prop_map(String::into_bytes),
        1 => Just(b"schema_version = 3\n".to_vec()),
        1 => prop::collection::vec(any::<u8>(), 0..96),
    ]
}

fn case_seed() -> impl Strategy<Value = CaseSeed> {
    (
        prop::bool::weighted(0.25),
        any::<Index>(),
        prop::collection::vec((any::<Index>(), value_seed()), 0..4),
        prop::collection::vec(value_seed(), 0..3),
        prop::bool::weighted(0.2),
        prop::collection::vec(
            (any::<Index>(), body()).prop_map(|(name, body)| FileSeed { name, body }),
            0..4,
        ),
        prop::bool::weighted(0.2),
        body(),
    )
        .prop_map(
            |(stdin_case, command, options, positionals, bare, files, link_out, stdin)| CaseSeed {
                stdin_case,
                command,
                options,
                positionals,
                bare,
                files,
                link_out,
                stdin,
            },
        )
}

/// One case, ready to run.
#[derive(Debug, Clone, PartialEq, Eq)]
struct Case {
    args: Vec<String>,
    stdin: Vec<u8>,
    files: Vec<(String, Vec<u8>)>,
    link_out: bool,
}

/// The generator keeps no argument that starts with `/` or holds `..`.
fn allowed(token: &str) -> bool {
    !token.starts_with('/') && !token.contains("..")
}

fn pick<'a>(index: Index, values: &[&'a str]) -> &'a str {
    values[index.index(values.len())]
}

fn value(arg: &ArgModel, seed: &ValueSeed, languages: &[&str]) -> String {
    if seed.wild {
        return seed.word.clone();
    }
    if !arg.possible.is_empty() {
        return arg.possible[seed.pick.index(arg.possible.len())].clone();
    }
    match arg.kind {
        ValueKind::Path => pick(seed.pick, &PATHS).to_owned(),
        ValueKind::Float => pick(seed.pick, &FLOATS).to_owned(),
        ValueKind::Int => seed.number.to_string(),
        ValueKind::Language => pick(seed.pick, languages).to_owned(),
        ValueKind::Text => {
            // One in four free-text values is a fresh word rather than a known one.
            if seed.pick.index(4) == 0 {
                seed.word.clone()
            } else {
                pick(seed.pick, &WORDS).to_owned()
            }
        }
    }
}

/// The value of a required argument that no seed filled: its first valid value.
fn default_value(arg: &ArgModel) -> String {
    if let Some(first) = arg.possible.first() {
        return first.clone();
    }
    match arg.kind {
        ValueKind::Path => PATHS[0],
        ValueKind::Float => FLOATS[0],
        ValueKind::Int => "1",
        ValueKind::Language => "markdown",
        ValueKind::Text => WORDS[0],
    }
    .to_owned()
}

fn all_languages() -> Vec<&'static str> {
    let mut all = slopvac_cli::stdin::PROSE_LANGUAGES.to_vec();
    all.extend(slopvac_cli::stdin::COMMENT_LANGUAGES);
    all
}

/// Whether `arg` may join the options already `chosen`, by clap's own conflict rules.
fn fits(arg: &ArgModel, chosen: &[&ArgModel]) -> bool {
    chosen.iter().all(|c| {
        (c.id != arg.id || arg.repeatable)
            && !c.conflicts.contains(&arg.id)
            && !arg.conflicts.contains(&c.id)
    })
}

/// Push `--flag value` for `arg`, unless the value is one the generator drops.
fn push_option(args: &mut Vec<String>, arg: &ArgModel, value: Option<String>) {
    let Some(flag) = &arg.flag else { return };
    match value {
        Some(v) if allowed(&v) => args.extend([flag.clone(), v]),
        Some(_) => {}
        None => args.push(flag.clone()),
    }
}

fn materialize(model: &Model, seed: &CaseSeed) -> Case {
    let languages = all_languages();
    let mut args = Vec::new();
    let command;
    if seed.stdin_case {
        command = &model.commands[model.lint];
        args.extend(["lint".to_owned(), "--stdin".to_owned()]);
        let first = seed.positionals.first();
        // The mode picks the language set; a wild value still mixes them.
        let mode = first.map_or(0, |s| s.pick.index(3));
        let set: &[&str] = match mode {
            1 => &slopvac_cli::stdin::COMMENT_LANGUAGES,
            _ => &slopvac_cli::stdin::PROSE_LANGUAGES,
        };
        let language = match first {
            Some(s) if s.wild => s.word.clone(),
            Some(s) => pick(s.pick, set).to_owned(),
            None => "markdown".to_owned(),
        };
        args.extend(["--language".to_owned(), language]);
        match mode {
            0 => args.extend(["--mode".to_owned(), "prose".to_owned()]),
            1 => args.extend(["--mode".to_owned(), "code-comments".to_owned()]),
            _ => {}
        }
        let others: Vec<&ArgModel> = command
            .options
            .iter()
            .filter(|a| !matches!(a.id.as_str(), "stdin" | "language" | "mode"))
            .collect();
        let mut chosen: Vec<&ArgModel> = Vec::new();
        for (index, v) in seed.options.iter().take(2) {
            let arg = others[index.index(others.len())];
            if fits(arg, &chosen) {
                chosen.push(arg);
                let val = arg.takes_value.then(|| value(arg, v, &languages));
                push_option(&mut args, arg, val);
            }
        }
    } else {
        command = &model.commands[seed.command.index(model.commands.len())];
        args.extend(command.path.iter().cloned());
        if seed.bare && command.path == ["lint"] {
            args.clear();
        }
        args.extend(command.forced.iter().map(|f| (*f).to_owned()));
        let mut chosen: Vec<&ArgModel> = Vec::new();
        for arg in command.options.iter().filter(|a| a.required) {
            chosen.push(arg);
            let val = arg.takes_value.then(|| default_value(arg));
            push_option(&mut args, arg, val);
        }
        if !command.options.is_empty() {
            for (index, v) in &seed.options {
                let arg = &command.options[index.index(command.options.len())];
                if fits(arg, &chosen) {
                    chosen.push(arg);
                    let val = arg.takes_value.then(|| value(arg, v, &languages));
                    push_option(&mut args, arg, val);
                }
            }
        }
        let mut seeds = seed.positionals.iter();
        for arg in &command.positionals {
            let take = if arg.many { seeds.len() } else { 1 };
            let mut given = 0;
            for v in seeds.by_ref().take(take) {
                let val = value(arg, v, &languages);
                if allowed(&val) {
                    args.push(val);
                    given += 1;
                }
            }
            if given == 0 && arg.required {
                args.push(default_value(arg));
            }
        }
    }
    let mut files: Vec<(String, Vec<u8>)> = Vec::new();
    for file in &seed.files {
        let name = PATHS[file.name.index(FILE_NAMES)].to_owned();
        files.retain(|(n, _)| *n != name);
        files.push((name, file.body.clone()));
    }
    args.retain(|a| allowed(a));
    Case {
        args,
        stdin: if seed.stdin_case {
            seed.stdin.clone()
        } else {
            Vec::new()
        },
        files,
        link_out: seed.link_out,
    }
}

// ---- the sandbox ----

/// The bubblewrap arguments before the program, exactly as the spec gives them.
fn sandbox_args(case: &Path) -> Vec<OsString> {
    let mut args: Vec<OsString> = [
        "--ro-bind",
        "/",
        "/",
        "--dev",
        "/dev",
        "--proc",
        "/proc",
        "--tmpfs",
        "/tmp",
        "--bind",
    ]
    .into_iter()
    .map(OsString::from)
    .collect();
    args.extend([case.into(), case.into()]);
    args.extend(
        [
            "--unshare-net",
            "--unshare-pid",
            "--die-with-parent",
            "--chdir",
        ]
        .into_iter()
        .map(OsString::from),
    );
    args.extend([case.into(), "--".into()]);
    args
}

/// The environment of a case: `HOME`, every XDG directory and every cache inside `case`.
fn case_env(case: &Path) -> Vec<(&'static str, OsString)> {
    let home = case.join(".home");
    vec![
        ("PATH", std::env::var_os("PATH").unwrap_or_default()),
        ("HOME", home.clone().into()),
        ("XDG_CONFIG_HOME", home.join(".config").into()),
        ("XDG_CACHE_HOME", home.join(".cache").into()),
        ("XDG_DATA_HOME", home.join(".local/share").into()),
        ("XDG_STATE_HOME", home.join(".local/state").into()),
        ("XDG_RUNTIME_DIR", home.join(".runtime").into()),
        ("SLOPVAC_CACHE_DIR", home.join(".cache/slopvac").into()),
        ("TMPDIR", case.join(".tmp").into()),
        ("SLOPVAC_OFFLINE", "1".into()),
        ("SLOPVAC_NO_UPDATE_CHECK", "1".into()),
    ]
}

/// The command that runs `program` with `args` in the sandbox of `case`.
fn sandboxed(case: &Path, program: &Path, args: &[String]) -> Command {
    let mut cmd = Command::new("bwrap");
    cmd.args(sandbox_args(case))
        .arg(program)
        .args(args)
        .env_clear()
        .envs(case_env(case));
    cmd
}

const NO_SANDBOX: &str = "the cli_args proptest needs bubblewrap to build its sandbox, and \
    `bwrap` cannot here. Install the `bubblewrap` package; on Ubuntu 24.04 also run \
    `sudo sysctl -w kernel.apparmor_restrict_unprivileged_userns=0`.";

/// Whether a sandbox can be built under `base`, with nothing in it but `true`.
fn prove_sandbox(base: &Path) -> Result<(), String> {
    let dir = tempfile::tempdir_in(base).map_err(|e| e.to_string())?;
    let out = Command::new("bwrap")
        .args(sandbox_args(dir.path()))
        .arg("true")
        .output()
        .map_err(|e| format!("{NO_SANDBOX} ({e})"))?;
    if out.status.success() {
        Ok(())
    } else {
        Err(format!(
            "{NO_SANDBOX}\n{}",
            String::from_utf8_lossy(&out.stderr)
        ))
    }
}

/// The `slopvac` that the cases run.
fn slopvac_exe() -> &'static Path {
    Path::new(env!("CARGO_BIN_EXE_slopvac"))
}

/// The first bytes of an ELF file.
const ELF_MAGIC: [u8; 4] = *b"\x7fELF";

/// The binary must be an ELF executable. glibc's `execvp` runs a file without a valid header
/// through `/bin/sh`, which can exit 0, 1 or 2 without slopvac ever starting.
fn check_elf(path: &Path) -> Result<(), String> {
    let mut magic = [0_u8; 4];
    let read = std::fs::File::open(path).and_then(|mut f| f.read_exact(&mut magic));
    if read.is_ok() && magic == ELF_MAGIC {
        Ok(())
    } else {
        Err(format!(
            "the slopvac binary is not an ELF executable: {}",
            path.display()
        ))
    }
}

/// Run `slopvac --version` in a scratch case under `base`, with the sandbox command, the
/// environment and the layout of every case.
fn prove_launch(base: &Path, exe: &Path) -> Result<(), String> {
    let probe = Case {
        args: vec!["--version".to_owned()],
        stdin: Vec::new(),
        files: Vec::new(),
        link_out: false,
    };
    let layout = Layout::new(base, &probe).map_err(|e| format!("launch probe setup: {e}"))?;
    let cmd = sandboxed(&layout.case(), exe, &probe.args);
    let outcome = run_bounded(cmd, Vec::new(), CASE_TIMEOUT)
        .map_err(|e| format!("the binary did not start in the sandbox: {e}"))?;
    check_launch(&outcome)
}

/// The launch probe passes when `slopvac --version` exits 0 in time, with every stream read
/// to its end, and prints a line that starts `slopvac `.
fn check_launch(outcome: &Outcome) -> Result<(), String> {
    let printed = String::from_utf8_lossy(&outcome.stdout.kept)
        .lines()
        .any(|line| line.starts_with("slopvac "));
    let exited_0 = outcome.status.and_then(|s| s.code()) == Some(0);
    if printed && exited_0 && !outcome.timed_out && outcome.incomplete.is_empty() {
        return Ok(());
    }
    let mut notes: Vec<&str> = Vec::new();
    if outcome.timed_out {
        notes.push("timed out");
    }
    notes.extend(outcome.incomplete.iter().map(String::as_str));
    let stderr = &outcome.stderr.kept;
    Err(format!(
        "the binary did not start in the sandbox: status {:?}{}\nstderr: {}",
        outcome.status,
        notes
            .iter()
            .map(|n| format!(", {n}"))
            .collect::<Vec<_>>()
            .concat(),
        String::from_utf8_lossy(&stderr[..stderr.len().min(REPORT_STDERR)]),
    ))
}

/// What the run proves before its first case: where the cases live, that the binary is an
/// ELF executable, that a sandbox can be built, and that the binary starts in one. It holds
/// the case base.
static RUN: LazyLock<Result<PathBuf, String>> = LazyLock::new(|| {
    let base = case_base()?;
    check_elf(slopvac_exe())?;
    prove_sandbox(&base)?;
    prove_launch(&base, slopvac_exe())?;
    Ok(base)
});

const TMP_FIX: &str = "the sandbox mounts a private tmpfs on /tmp, which would hide the case \
    and its sentinel. Set RUNNER_TEMP, or set TMPDIR to a directory outside /tmp.";

/// Where cases live: `$RUNNER_TEMP` on a runner, else `$TMPDIR`.
fn case_base() -> Result<PathBuf, String> {
    case_base_from(std::env::var_os("RUNNER_TEMP"), std::env::var_os("TMPDIR"))
}

/// The canonical case base from `runner_temp`, else `tmpdir`. A base under `/tmp` is
/// refused, compared by canonical path, because `/tmp` is a symlink on macOS.
fn case_base_from(
    runner_temp: Option<OsString>,
    tmpdir: Option<OsString>,
) -> Result<PathBuf, String> {
    let (name, dir) = match (runner_temp, tmpdir) {
        (Some(dir), _) if !dir.is_empty() => ("RUNNER_TEMP", dir),
        (_, Some(dir)) if !dir.is_empty() => ("TMPDIR", dir),
        _ => {
            return Err(format!(
                "the cli_args cases need a directory: neither RUNNER_TEMP nor TMPDIR is set; \
                 {TMP_FIX}"
            ));
        }
    };
    let shown = Path::new(&dir).display().to_string();
    let base = Path::new(&dir)
        .canonicalize()
        .map_err(|e| format!("{name}={shown} cannot be resolved: {e}"))?;
    let tmp = Path::new("/tmp")
        .canonicalize()
        .unwrap_or_else(|_| PathBuf::from("/tmp"));
    if base.starts_with(&tmp) || base.starts_with("/tmp") {
        return Err(format!(
            "{name}={shown} is under /tmp ({}); {TMP_FIX}",
            base.display()
        ));
    }
    Ok(base)
}

/// One case directory and the sentinel beside it. Dropping it deletes both.
struct Layout {
    dir: tempfile::TempDir,
}

impl Layout {
    fn case(&self) -> PathBuf {
        self.dir.path().join("case")
    }

    fn sentinel(&self) -> PathBuf {
        self.dir.path().join("sentinel")
    }

    fn new(base: &Path, case: &Case) -> std::io::Result<Self> {
        let layout = Self {
            dir: tempfile::Builder::new()
                .prefix("cli-args-")
                .tempdir_in(base)?,
        };
        let root = layout.case();
        let sentinel = layout.sentinel();
        std::fs::create_dir(&root)?;
        for (name, value) in case_env(&root) {
            if name != "PATH" && Path::new(&value).is_absolute() {
                std::fs::create_dir_all(&value)?;
            }
        }
        std::fs::set_permissions(
            root.join(".home/.runtime"),
            std::fs::Permissions::from_mode(0o700),
        )?;
        for (name, bytes) in &case.files {
            let path = root.join(name);
            if let Some(parent) = path.parent() {
                std::fs::create_dir_all(parent)?;
            }
            std::fs::write(path, bytes)?;
        }
        std::fs::create_dir(&sentinel)?;
        std::fs::write(sentinel.join("file-a"), "sentinel a\n")?;
        std::fs::create_dir(sentinel.join("dir"))?;
        std::fs::write(sentinel.join("dir/file-b"), "sentinel b\n")?;
        symlink(&root, sentinel.join("into-case"))?;
        if case.link_out && !root.join("link-out").exists() {
            symlink(sentinel.join("file-a"), root.join("link-out"))?;
        }
        Ok(layout)
    }
}

impl Drop for Layout {
    /// A case may leave sealed directories behind; open them so the directory can go.
    fn drop(&mut self) {
        fn unseal(path: &Path) {
            let Ok(meta) = std::fs::symlink_metadata(path) else {
                return;
            };
            if meta.is_dir() {
                let _ = std::fs::set_permissions(path, std::fs::Permissions::from_mode(0o700));
                if let Ok(entries) = std::fs::read_dir(path) {
                    for entry in entries.flatten() {
                        unseal(&entry.path());
                    }
                }
            }
        }
        unseal(self.dir.path());
    }
}

/// What a drain read from one output stream of a case.
#[derive(Debug, Default, Clone)]
struct Stream {
    /// The first [`OUTPUT_CAP`] bytes, for the report.
    kept: Vec<u8>,
    /// Every byte read, kept or not.
    total: usize,
    /// Whether any line of the whole stream is a panic message.
    panic: bool,
    /// The first line of the whole stream that bubblewrap wrote about itself.
    bwrap: Option<String>,
    /// The head of the line that the last read left open, carried into the next one.
    line: Vec<u8>,
}

impl Stream {
    /// The scan of `bytes` as one whole stream.
    fn of(bytes: &[u8]) -> Self {
        let mut stream = Self::default();
        stream.feed(bytes);
        stream.finish();
        stream
    }

    /// Take the next bytes of the stream: keep them up to the cap, and scan every line.
    fn feed(&mut self, bytes: &[u8]) {
        let room = OUTPUT_CAP.saturating_sub(self.kept.len());
        self.kept.extend_from_slice(&bytes[..bytes.len().min(room)]);
        self.total += bytes.len();
        let mut rest = bytes;
        while let Some(end) = rest.iter().position(|b| *b == b'\n') {
            self.extend_line(&rest[..end]);
            self.end_line();
            rest = &rest[end + 1..];
        }
        self.extend_line(rest);
    }

    /// Scan the last line when the stream ends without a newline.
    fn finish(&mut self) {
        if !self.line.is_empty() {
            self.end_line();
        }
    }

    fn extend_line(&mut self, part: &[u8]) {
        let room = LINE_HEAD.saturating_sub(self.line.len());
        self.line.extend_from_slice(&part[..part.len().min(room)]);
    }

    fn end_line(&mut self) {
        let line = std::mem::take(&mut self.line);
        self.panic |= is_panic_line(&line);
        if self.bwrap.is_none() && line.starts_with(b"bwrap: ") {
            self.bwrap = Some(String::from_utf8_lossy(&line).into_owned());
        }
    }
}

/// What a bounded run returned.
#[derive(Debug, Default)]
struct Outcome {
    status: Option<ExitStatus>,
    timed_out: bool,
    stdout: Stream,
    stderr: Stream,
    /// Why a stream was not read to its end: a read error, or a pipe left open.
    incomplete: Vec<String>,
    elapsed: Duration,
}

/// The scan of a stream read to its end, or the part read before an error.
type Drained = Result<Stream, (Stream, std::io::Error)>;

/// Read `source` to its end on a thread, and scan all of it.
fn drain(source: Option<impl Read + Send + 'static>) -> mpsc::Receiver<Drained> {
    let (tx, rx) = mpsc::channel();
    std::thread::spawn(move || {
        let mut stream = Stream::default();
        let mut result = Ok(());
        if let Some(mut source) = source {
            let mut buf = [0_u8; 8192];
            loop {
                match source.read(&mut buf) {
                    Ok(0) => break,
                    Ok(n) => stream.feed(&buf[..n]),
                    Err(e) if e.kind() == std::io::ErrorKind::Interrupted => {}
                    Err(e) => {
                        result = Err(e);
                        break;
                    }
                }
            }
        }
        stream.finish();
        let _ = tx.send(match result {
            Ok(()) => Ok(stream),
            Err(e) => Err((stream, e)),
        });
    });
    rx
}

/// Wait up to `limit` for the drain of `name`. A read error or a drain that does not finish
/// in time makes the case incomplete.
fn await_drain(
    name: &str,
    rx: &mpsc::Receiver<Drained>,
    limit: Duration,
) -> (Stream, Option<String>) {
    match rx.recv_timeout(limit) {
        Ok(Ok(stream)) => (stream, None),
        Ok(Err((stream, e))) => (
            stream,
            Some(format!("incomplete case: reading {name} failed: {e}")),
        ),
        Err(mpsc::RecvTimeoutError::Timeout) => (
            Stream::default(),
            Some(format!(
                "incomplete case: {name} stayed open {} seconds after the exit",
                limit.as_secs_f32()
            )),
        ),
        Err(mpsc::RecvTimeoutError::Disconnected) => (
            Stream::default(),
            Some(format!("incomplete case: the reader of {name} stopped")),
        ),
    }
}

/// Run `cmd` with `stdin`, and kill it by its own PID once `limit` passes. `--die-with-parent`
/// takes the sandboxed tree with it.
fn run_bounded(mut cmd: Command, stdin: Vec<u8>, limit: Duration) -> std::io::Result<Outcome> {
    cmd.stdin(Stdio::piped())
        .stdout(Stdio::piped())
        .stderr(Stdio::piped());
    let start = Instant::now();
    let mut child = cmd.spawn()?;
    if let Some(mut input) = child.stdin.take() {
        // A process that never reads its input must not block the case.
        std::thread::spawn(move || {
            let _ = input.write_all(&stdin);
        });
    }
    let stdout = drain(child.stdout.take());
    let stderr = drain(child.stderr.take());
    let mut outcome = Outcome::default();
    loop {
        if let Some(status) = child.try_wait()? {
            outcome.status = Some(status);
            break;
        }
        if start.elapsed() >= limit {
            outcome.timed_out = true;
            child.kill()?;
            outcome.status = Some(child.wait()?);
            break;
        }
        std::thread::sleep(Duration::from_millis(10));
    }
    outcome.elapsed = start.elapsed();
    let (out, out_fault) = await_drain("stdout", &stdout, DRAIN_TIMEOUT);
    let (err, err_fault) = await_drain("stderr", &stderr, DRAIN_TIMEOUT);
    outcome.stdout = out;
    outcome.stderr = err;
    outcome
        .incomplete
        .extend(out_fault.into_iter().chain(err_fault));
    Ok(outcome)
}

// ---- the property ----

/// Whether `line` is the first line of a Rust panic message. The pinned toolchain's default
/// hook writes `thread '<name>' (<tid>) panicked at <location>:` (Rust 1.99.1,
/// `library/std/src/panicking.rs:273`). Older toolchains, and the hook that slopvac installs
/// under GitHub Actions, write `thread '<name>' panicked at <location>:`.
fn is_panic_line(line: &[u8]) -> bool {
    const MARK: &[u8] = b"panicked at ";
    let Some(rest) = line.strip_prefix(b"thread '") else {
        return false;
    };
    // The name may hold a quote, so try each quote as the end of the name.
    (0..rest.len()).filter(|&i| rest[i] == b'\'').any(|i| {
        let Some(after) = rest[i + 1..].strip_prefix(b" ") else {
            return false;
        };
        if after.starts_with(MARK) {
            return true;
        }
        let Some(tid) = after.strip_prefix(b"(") else {
            return false;
        };
        let digits = tid.iter().take_while(|b| b.is_ascii_digit()).count();
        digits > 0
            && tid[digits..]
                .strip_prefix(b") ")
                .is_some_and(|tail| tail.starts_with(MARK))
    })
}

/// The property of one case: exit 0, 1 or 2 in time, no panic message, no sentinel change,
/// a sandbox that bubblewrap built, and both streams read to their end.
fn check(outcome: &Outcome, changes: &[tree_snapshot::Change]) -> Result<(), String> {
    let mut faults = Vec::new();
    if let Some(line) = &outcome.stderr.bwrap {
        faults.push(format!("the sandbox could not be built: {line}"));
    }
    if outcome.timed_out {
        faults.push(format!(
            "hang: no exit within {} seconds",
            CASE_TIMEOUT.as_secs()
        ));
    } else {
        match outcome.status.and_then(|s| s.code()) {
            Some(0..=2) => {}
            Some(101) => faults.push("crash: exit 101, a Rust panic".to_owned()),
            Some(code) => faults.push(format!("exit {code}, outside 0, 1 and 2")),
            None => faults.push(format!("killed by a signal: {:?}", outcome.status)),
        }
    }
    if outcome.stdout.panic || outcome.stderr.panic {
        faults.push("crash: a panic message in the output".to_owned());
    }
    faults.extend(outcome.incomplete.iter().cloned());
    faults.extend(changes.iter().map(|c| format!("sentinel {c}")));
    if faults.is_empty() {
        Ok(())
    } else {
        Err(faults.join("; "))
    }
}

static LOGS_WRITTEN: AtomicUsize = AtomicUsize::new(0);

/// Keep the log of a failing case in `$CLI_ARGS_LOGS`, at most 200 of them.
fn keep_log(case: &Case, outcome: &Outcome, fault: &str) {
    let Some(dir) = std::env::var_os("CLI_ARGS_LOGS").map(PathBuf::from) else {
        return;
    };
    let n = LOGS_WRITTEN.fetch_add(1, Ordering::Relaxed);
    if n >= 200 || std::fs::create_dir_all(&dir).is_err() {
        return;
    }
    let text = format!(
        "fault: {fault}\nargs: {:?}\nfiles: {:?}\nlink-out: {}\nstdin ({} bytes): {:?}\n\
         status: {:?}\nelapsed: {:?}\n--- stdout ({} of {} bytes) ---\n{}\n\
         --- stderr ({} of {} bytes) ---\n{}\n",
        case.args,
        case.files.iter().map(|(n, _)| n).collect::<Vec<_>>(),
        case.link_out,
        case.stdin.len(),
        String::from_utf8_lossy(&case.stdin),
        outcome.status,
        outcome.elapsed,
        outcome.stdout.kept.len(),
        outcome.stdout.total,
        String::from_utf8_lossy(&outcome.stdout.kept),
        outcome.stderr.kept.len(),
        outcome.stderr.total,
        String::from_utf8_lossy(&outcome.stderr.kept),
    );
    let _ = std::fs::write(dir.join(format!("case-{n:03}.log")), text);
}

/// Run one case in its sandbox and check the property.
fn run_case(case: &Case) -> Result<(), String> {
    let base = RUN.clone()?;
    let layout = Layout::new(&base, case).map_err(|e| format!("case setup: {e}"))?;
    let sentinel = layout.sentinel();
    let before = tree_snapshot::take(&sentinel).map_err(|e| format!("sentinel: {e}"))?;
    let cmd = sandboxed(&layout.case(), slopvac_exe(), &case.args);
    let outcome =
        run_bounded(cmd, case.stdin.clone(), CASE_TIMEOUT).map_err(|e| format!("spawn: {e}"))?;
    let changes = match tree_snapshot::take(&sentinel) {
        Ok(after) => tree_snapshot::diff(&before, &after),
        Err(e) => vec![tree_snapshot::Change::Removed(PathBuf::from(e.to_string()))],
    };
    check(&outcome, &changes).map_err(|fault| {
        keep_log(case, &outcome, &fault);
        format!(
            "{fault}\nargs: {:?}\nstderr: {}",
            case.args,
            String::from_utf8_lossy(&outcome.stderr.kept)
        )
    })
}

/// The name of the regressions file, beside this file and in the persistence directory.
const REGRESSIONS: &str = "cli_args.proptest-regressions";

/// The directory under the temp directory that keeps the regressions file when
/// `$CLI_ARGS_LOGS` is unset.
const LOCAL_LOGS: &str = "slopvac-cli-args";

/// The directory that keeps proptest's failing cases: `logs` when set and not empty, else a
/// fixed directory under `temp`. It is never source-relative, which is proptest's default
/// and would recreate the regressions file in the checkout; and the file is kept rather than
/// turned off, so a failing local run can be replayed.
fn persistence_dir(logs: Option<OsString>, temp: &Path) -> PathBuf {
    logs.filter(|d| !d.is_empty())
        .map_or_else(|| temp.join(LOCAL_LOGS), PathBuf::from)
}

/// The checkout root, canonical: the grandparent of `CARGO_MANIFEST_DIR`
/// (`<root>/crates/slopvac`), the workspace root that holds `crates/`.
fn checkout_root() -> PathBuf {
    Path::new(env!("CARGO_MANIFEST_DIR"))
        .ancestors()
        .nth(2)
        .expect("the manifest dir is <root>/crates/slopvac")
        .canonicalize()
        .expect("the checkout root")
}

/// `dir` with its symlinks resolved and nothing created: the deepest ancestor that exists,
/// canonicalized, with the missing rest appended.
fn resolve_without_creating(dir: &Path) -> std::io::Result<PathBuf> {
    let mut missing = Vec::new();
    let mut existing = dir;
    while !existing.exists() {
        let (Some(name), Some(parent)) = (existing.file_name(), existing.parent()) else {
            break;
        };
        missing.push(name);
        existing = parent;
    }
    let mut resolved = existing.canonicalize()?;
    resolved.extend(missing.into_iter().rev());
    Ok(resolved)
}

/// Refuses `dir` when it is the checkout `root` or under it, before anything is created, so a
/// failing run never leaves its seed in the checkout. `root` must be canonical.
fn refuse_inside_checkout(dir: &Path, root: &Path) -> Result<(), String> {
    let resolved = resolve_without_creating(dir)
        .map_err(|e| format!("proptest regressions directory {}: {e}", dir.display()))?;
    if resolved.starts_with(root) {
        return Err(format!(
            "proptest regressions directory {} is inside the checkout {}; set CLI_ARGS_LOGS or \
             TMPDIR to a directory outside it",
            resolved.display(),
            root.display()
        ));
    }
    Ok(())
}

/// Where proptest keeps failing cases: `<persistence_dir>/cli_args.proptest-regressions`,
/// seeded from the `committed` file when that exists, so a failing run writes nothing to the
/// checkout and still replays the committed seeds. The path is
/// `FileFailurePersistence::Direct`, which proptest uses as given (proptest 1.12,
/// `test_runner::failure_persistence::file`).
fn proptest_config(
    logs: Option<OsString>,
    temp: &Path,
    committed: &Path,
    root: &Path,
) -> Result<ProptestConfig, String> {
    let mut config = ProptestConfig {
        source_file: Some(file!()),
        // Each case starts a process, so shrinking is bounded to keep the job in its budget.
        max_shrink_time: 15 * 60 * 1000,
        ..ProptestConfig::default()
    };
    let dir = persistence_dir(logs, temp);
    refuse_inside_checkout(&dir, root)?;
    std::fs::create_dir_all(&dir)
        .and_then(|()| dir.canonicalize())
        .map_err(|e| format!("proptest regressions directory {}: {e}", dir.display()))
        .and_then(|dir| {
            let file = dir.join(REGRESSIONS);
            if committed.is_file() && !file.exists() {
                std::fs::copy(committed, &file)
                    .map_err(|e| format!("copying {}: {e}", committed.display()))?;
            }
            let file = file
                .into_os_string()
                .into_string()
                .map_err(|f| format!("the regressions path is not UTF-8: {}", f.display()))?;
            config.failure_persistence = Some(Box::new(FileFailurePersistence::Direct(Box::leak(
                file.into_boxed_str(),
            ))));
            Ok(config)
        })
}

/// The committed regressions file beside this one.
fn committed_regressions() -> PathBuf {
    Path::new(env!("CARGO_MANIFEST_DIR"))
        .join("tests")
        .join(REGRESSIONS)
}

/// The proptest. It proves the case base, the binary and its launch in the sandbox before
/// the first case, so a runner that cannot run a case fails the run without one, and no such
/// failure reaches the regressions file.
#[test]
#[ignore = "the cli-args job of rust-fuzz.yml runs it under bubblewrap"]
fn every_invocation_exits_0_1_or_2_and_writes_nothing_outside_its_case() {
    if let Err(e) = &*RUN {
        panic!("{e}");
    }
    let logs = std::env::var_os("CLI_ARGS_LOGS");
    let regressions = persistence_dir(logs.clone(), &std::env::temp_dir()).join(REGRESSIONS);
    let config = proptest_config(
        logs,
        &std::env::temp_dir(),
        &committed_regressions(),
        &checkout_root(),
    )
    .unwrap_or_else(|e| panic!("{e}"));
    let mut runner = proptest::test_runner::TestRunner::new(config);
    let result = runner.run(&case_seed(), |seed| {
        let case = materialize(&MODEL, &seed);
        run_case(&case).map_err(TestCaseError::fail)
    });
    if let Err(e) = result {
        panic!("{e}\n{runner}\nregressions file: {}", regressions.display());
    }
}

// ---- checks that need no namespace ----

mod generator {
    use proptest::strategy::ValueTree;
    use proptest::test_runner::TestRunner;

    use super::*;

    const SAMPLE: usize = 2000;

    /// `SAMPLE` cases from proptest's fixed seed.
    fn sample() -> Vec<Case> {
        let mut runner = TestRunner::deterministic();
        let strategy = case_seed();
        (0..SAMPLE)
            .map(|_| {
                let seed = strategy.new_tree(&mut runner).expect("a case").current();
                materialize(&MODEL, &seed)
            })
            .collect()
    }

    #[derive(Debug, PartialEq, Eq)]
    enum Parse {
        Command,
        Display,
        Usage,
    }

    /// How the binary's own parse step ends for `args`: `run::parse_args` inserts the
    /// default command and exits 2 on an error that clap prints to stderr.
    fn parse(case_args: &[String]) -> Parse {
        let tree = slopvac_cli::cli::command();
        let mut given: Vec<OsString> = vec!["slopvac".into()];
        given.extend(case_args.iter().map(OsString::from));
        let full = slopvac_cli::cli::insert_default_command(given, &tree);
        match tree.try_get_matches_from(full) {
            Ok(_) => Parse::Command,
            Err(e) if e.use_stderr() => Parse::Usage,
            Err(_) => Parse::Display,
        }
    }

    #[test]
    #[allow(
        clippy::print_stdout,
        reason = "the share is reported with --nocapture"
    )]
    fn at_least_80_percent_of_the_cases_get_past_clap() {
        let cases = sample();
        let results: Vec<Parse> = cases.iter().map(|c| parse(&c.args)).collect();
        let usage = results.iter().filter(|r| **r == Parse::Usage).count();
        let display = results.iter().filter(|r| **r == Parse::Display).count();
        let past = SAMPLE - usage - display;
        println!(
            "cli_args sample of {SAMPLE}: {past} past clap, {usage} usage errors (exit 2), \
             {display} help or version"
        );
        assert!(
            past * 100 >= SAMPLE * 80,
            "only {past} of {SAMPLE} cases get past clap ({usage} usage errors)"
        );
    }

    #[test]
    fn the_model_reads_the_command_tree() {
        let model = &*MODEL;
        let paths: Vec<String> = model.commands.iter().map(|c| c.path.join(" ")).collect();
        for expected in [
            "lint",
            "rules",
            "explain",
            "plugins sync",
            "report consent on",
        ] {
            assert!(
                paths.iter().any(|p| p == expected),
                "{expected} in {paths:?}"
            );
        }
        let lint = &model.commands[model.lint];
        let mode = lint.options.iter().find(|a| a.id == "mode").expect("mode");
        assert_eq!(mode.possible, ["prose", "code-comments"]);
        let out = lint.options.iter().find(|a| a.id == "out").expect("out");
        assert_eq!(out.kind, ValueKind::Path);
        let score = lint
            .options
            .iter()
            .find(|a| a.id == "min-score")
            .expect("min-score");
        assert_eq!(score.kind, ValueKind::Float);
    }

    #[test]
    fn no_case_reaches_an_excluded_command_or_option() {
        for case in sample() {
            let joined = case.args.join(" ");
            assert!(case.args.first().is_none_or(|a| a != "self"), "{joined}");
            assert!(!joined.starts_with("plugins publish"), "{joined}");
            for flag in ["--open", "--yes", "--unattended"] {
                assert!(!case.args.iter().any(|a| a == flag), "{joined}");
            }
            if case.args.first().is_some_and(|a| a == "review") {
                assert!(case.args.iter().any(|a| a == "--dry-run"), "{joined}");
            }
        }
    }

    #[test]
    fn no_argument_starts_with_a_slash_or_holds_dot_dot() {
        for case in sample() {
            assert!(case.args.iter().all(|a| allowed(a)), "{:?}", case.args);
        }
        assert!(!allowed("/etc/passwd"));
        assert!(!allowed("a/../b"));
        assert!(allowed("sub/c.md"));
    }

    #[test]
    fn the_sample_holds_stdin_cases_in_both_modes() {
        let cases = sample();
        let stdin: Vec<&Case> = cases
            .iter()
            .filter(|c| {
                c.args
                    .starts_with(&["lint".to_owned(), "--stdin".to_owned()])
            })
            .collect();
        assert!(stdin.iter().any(|c| !c.stdin.is_empty()));
        for mode in ["prose", "code-comments"] {
            assert!(
                stdin
                    .iter()
                    .any(|c| c.args.windows(2).any(|w| w == ["--mode", mode])),
                "no stdin case with --mode {mode}"
            );
        }
    }

    #[test]
    fn the_sample_reaches_most_commands() {
        let cases = sample();
        let reached = MODEL
            .commands
            .iter()
            .filter(|c| !c.path.is_empty())
            .filter(|c| {
                cases
                    .iter()
                    .any(|case| case.args.starts_with(c.path.as_slice()))
            })
            .count();
        assert!(
            reached * 10 >= (MODEL.commands.len() - 1) * 9,
            "{reached} of {} commands reached",
            MODEL.commands.len() - 1
        );
    }
}

mod sandbox {
    use std::os::unix::process::ExitStatusExt;

    use rstest::rstest;

    use super::*;
    use crate::tree_snapshot::Change;

    /// A scratch directory for the tests that write files, under the temp directory so that
    /// it follows `TMPDIR`. It is deleted when dropped, and it may be under `/tmp`.
    fn scratch() -> tempfile::TempDir {
        tempfile::tempdir().expect("scratch dir")
    }

    #[test]
    fn the_sandbox_command_is_the_one_the_spec_gives() {
        let case = Path::new("/runner/temp/cli-args-x/case");
        let cmd = sandboxed(case, Path::new("/bin/slopvac"), &["rules".to_owned()]);
        assert_eq!(cmd.get_program(), "bwrap");
        let args: Vec<_> = cmd
            .get_args()
            .map(|a| a.to_string_lossy().into_owned())
            .collect();
        let c = case.to_string_lossy();
        let expected = [
            "--ro-bind",
            "/",
            "/",
            "--dev",
            "/dev",
            "--proc",
            "/proc",
            "--tmpfs",
            "/tmp",
            "--bind",
            &c,
            &c,
            "--unshare-net",
            "--unshare-pid",
            "--die-with-parent",
            "--chdir",
            &c,
            "--",
            "/bin/slopvac",
            "rules",
        ];
        assert_eq!(args, expected);
    }

    #[test]
    fn the_environment_keeps_home_caches_and_temp_inside_the_case() {
        let case = Path::new("/runner/temp/cli-args-x/case");
        let env = case_env(case);
        let names: Vec<&str> = env.iter().map(|(n, _)| *n).collect();
        for name in [
            "HOME",
            "XDG_CONFIG_HOME",
            "XDG_CACHE_HOME",
            "XDG_DATA_HOME",
            "XDG_STATE_HOME",
            "XDG_RUNTIME_DIR",
            "SLOPVAC_CACHE_DIR",
            "TMPDIR",
        ] {
            let (_, value) = env.iter().find(|(n, _)| *n == name).expect(name);
            assert!(Path::new(value).starts_with(case), "{name}={value:?}");
        }
        assert!(env.iter().any(|(n, v)| *n == "SLOPVAC_OFFLINE" && v == "1"));
        // The command clears the rest, so CI, GITHUB_ACTIONS and real paths stay out.
        let cmd = sandboxed(case, Path::new("/bin/slopvac"), &[]);
        let set: Vec<_> = cmd
            .get_envs()
            .map(|(k, _)| k.to_string_lossy().into_owned())
            .collect();
        assert_eq!(set.len(), names.len());
    }

    #[test]
    fn the_layout_puts_the_sentinel_beside_the_case_with_a_link_into_it() {
        let case = Case {
            args: Vec::new(),
            stdin: Vec::new(),
            files: vec![("sub/c.md".to_owned(), b"text\n".to_vec())],
            link_out: true,
        };
        let scratch = scratch();
        let layout = Layout::new(scratch.path(), &case).expect("layout");
        let root = layout.case();
        assert_eq!(layout.sentinel().parent(), root.parent());
        assert_eq!(
            std::fs::read_link(layout.sentinel().join("into-case")).expect("link"),
            root
        );
        assert!(layout.sentinel().join("dir/file-b").is_file());
        assert_eq!(
            std::fs::read_link(root.join("link-out")).expect("link-out"),
            layout.sentinel().join("file-a")
        );
        assert_eq!(
            std::fs::read(root.join("sub/c.md")).expect("file"),
            b"text\n"
        );
        assert!(root.join(".home/.config").is_dir());
    }

    fn exited(code: i32) -> Outcome {
        Outcome {
            status: Some(ExitStatus::from_raw(code << 8)),
            ..Outcome::default()
        }
    }

    #[test]
    fn exit_0_1_and_2_pass() {
        for code in 0..=2 {
            assert_eq!(check(&exited(code), &[]), Ok(()));
        }
    }

    #[test]
    fn exit_101_and_other_codes_fail() {
        assert!(check(&exited(101), &[]).expect_err("101").contains("panic"));
        assert!(check(&exited(3), &[]).is_err());
        assert!(check(&exited(134), &[]).is_err());
    }

    #[test]
    fn a_signal_fails() {
        let outcome = Outcome {
            status: Some(ExitStatus::from_raw(6)),
            ..Outcome::default()
        };
        assert!(check(&outcome, &[]).expect_err("abort").contains("signal"));
    }

    #[test]
    fn a_timeout_is_a_hang() {
        let outcome = Outcome {
            timed_out: true,
            ..exited(0)
        };
        assert!(check(&outcome, &[]).expect_err("hang").starts_with("hang"));
    }

    #[test]
    fn a_panic_message_fails_even_with_exit_1() {
        let outcome = Outcome {
            stderr: Stream::of(b"thread 'main' panicked at crates/x/src/lib.rs:1:1:\nboom\n"),
            ..exited(1)
        };
        assert!(check(&outcome, &[]).is_err());
        // Quoted input that mentions a panic is not one.
        let quoted = Outcome {
            stdout: Stream::of(b"a.md:1: the text says it panicked at noon\n"),
            ..exited(1)
        };
        assert_eq!(check(&quoted, &[]), Ok(()));
    }

    #[test]
    fn a_panic_message_with_a_thread_id_fails() {
        let outcome = Outcome {
            stderr: Stream::of(
                b"\nthread 'main' (81234) panicked at crates/x/src/lib.rs:1:1:\nboom\n",
            ),
            ..exited(1)
        };
        assert!(
            check(&outcome, &[])
                .expect_err("panic")
                .contains("panic message")
        );
    }

    #[rstest]
    #[case::plain("thread 'main' panicked at src/a.rs:1:1:", true)]
    #[case::thread_id("thread 'main' (81234) panicked at src/a.rs:1:1:", true)]
    #[case::unnamed("thread '<unnamed>' (7) panicked at src/a.rs:1:1:", true)]
    #[case::quote_in_name("thread 'it's' (7) panicked at src/a.rs:1:1:", true)]
    #[case::quoted_text("a.md:1: the text says it panicked at noon", false)]
    #[case::indented("  thread 'main' panicked at src/a.rs:1:1:", false)]
    #[case::empty_id("thread 'main' () panicked at src/a.rs:1:1:", false)]
    #[case::id_not_digits("thread 'main' (7a) panicked at src/a.rs:1:1:", false)]
    fn the_panic_matcher_takes_both_forms_of_the_default_hook(
        #[case] line: &str,
        #[case] panic: bool,
    ) {
        assert_eq!(is_panic_line(line.as_bytes()), panic, "{line}");
    }

    #[test]
    fn a_sentinel_change_fails() {
        let changes = [Change::Added("dir/new".into())];
        assert!(
            check(&exited(0), &changes)
                .expect_err("change")
                .contains("dir/new")
        );
    }

    #[test]
    fn a_sandbox_that_bwrap_cannot_build_fails() {
        let outcome = Outcome {
            stderr: Stream::of(b"bwrap: setting up uid map: Permission denied\n"),
            ..exited(1)
        };
        assert!(check(&outcome, &[]).expect_err("bwrap").contains("sandbox"));
    }

    #[test]
    fn a_run_past_its_limit_is_killed_by_its_pid() {
        let mut cmd = Command::new("sleep");
        cmd.arg("30");
        let outcome = run_bounded(cmd, Vec::new(), Duration::from_millis(200)).expect("run");
        assert!(outcome.timed_out);
        assert!(outcome.elapsed < Duration::from_secs(10));
        assert_eq!(outcome.status.and_then(|s| s.signal()), Some(9));
    }

    #[test]
    fn a_run_gets_its_stdin_and_keeps_its_output() {
        let cmd = Command::new("cat");
        let outcome = run_bounded(cmd, b"hello".to_vec(), Duration::from_secs(10)).expect("run");
        assert!(!outcome.timed_out);
        assert_eq!(outcome.stdout.kept, b"hello");
        assert_eq!(outcome.incomplete, Vec::<String>::new());
        assert_eq!(outcome.status.and_then(|s| s.code()), Some(0));
    }

    // ---- the drain ----

    /// A reader that returns its chunks one read at a time, then an end or an error.
    struct Chunks {
        chunks: std::collections::VecDeque<Vec<u8>>,
        fail_at_end: bool,
    }

    impl Read for Chunks {
        fn read(&mut self, buf: &mut [u8]) -> std::io::Result<usize> {
            let Some(mut chunk) = self.chunks.pop_front() else {
                return if self.fail_at_end {
                    Err(std::io::Error::other("the pipe broke"))
                } else {
                    Ok(0)
                };
            };
            let n = chunk.len().min(buf.len());
            buf[..n].copy_from_slice(&chunk[..n]);
            if n < chunk.len() {
                self.chunks.push_front(chunk.split_off(n));
            }
            Ok(n)
        }
    }

    fn chunks(parts: &[&[u8]], fail_at_end: bool) -> Chunks {
        Chunks {
            chunks: parts.iter().map(|p| p.to_vec()).collect(),
            fail_at_end,
        }
    }

    fn drained(source: impl Read + Send + 'static) -> (Stream, Option<String>) {
        await_drain("stderr", &drain(Some(source)), Duration::from_secs(10))
    }

    #[test]
    fn the_scan_reads_past_the_kept_copy_to_the_end_of_the_stream() {
        let filler = vec![b'x'; OUTPUT_CAP + 10_000];
        let tail: &[u8] = b"\nbwrap: execvp /bin/slopvac: No such file or directory\n\
            thread 'main' (99) panicked at src/a.rs:1:1:\n";
        let (stream, fault) = drained(chunks(&[&filler, tail], false));
        assert_eq!(fault, None);
        assert_eq!(stream.kept.len(), OUTPUT_CAP);
        assert_eq!(stream.total, filler.len() + tail.len());
        assert!(stream.panic, "a panic message past the cap");
        assert_eq!(
            stream.bwrap.as_deref(),
            Some("bwrap: execvp /bin/slopvac: No such file or directory")
        );
    }

    #[test]
    fn a_marker_split_across_reads_is_found() {
        let parts: [&[u8]; 5] = [
            b"out\nthread 'ma",
            b"in' (4",
            b"2) panicked at src/a.rs:1:1:\nbw",
            b"rap: execvp slopvac: Exec for",
            b"mat error",
        ];
        let (stream, fault) = drained(chunks(&parts, false));
        assert_eq!(fault, None);
        assert!(stream.panic);
        assert_eq!(
            stream.bwrap.as_deref(),
            Some("bwrap: execvp slopvac: Exec format error")
        );
    }

    #[test]
    fn a_read_error_makes_the_case_incomplete() {
        let (stream, fault) = drained(chunks(&[b"partial\n"], true));
        assert_eq!(stream.kept, b"partial\n");
        let fault = fault.expect("a read error is reported");
        assert!(
            fault.starts_with("incomplete case: reading stderr failed"),
            "{fault}"
        );
    }

    /// A reader that holds its pipe open past any drain limit of a test.
    struct Stalled;

    impl Read for Stalled {
        fn read(&mut self, _: &mut [u8]) -> std::io::Result<usize> {
            std::thread::sleep(Duration::from_secs(2));
            Ok(0)
        }
    }

    #[test]
    fn a_drain_that_does_not_finish_in_time_makes_the_case_incomplete() {
        let (_, fault) = await_drain("stdout", &drain(Some(Stalled)), Duration::from_millis(50));
        let fault = fault.expect("a stalled drain is reported");
        assert!(
            fault.starts_with("incomplete case: stdout stayed open"),
            "{fault}"
        );
    }

    #[test]
    fn an_incomplete_case_fails() {
        let outcome = Outcome {
            incomplete: vec!["incomplete case: stdout stayed open 10 seconds".to_owned()],
            ..exited(0)
        };
        assert!(
            check(&outcome, &[])
                .expect_err("incomplete")
                .contains("incomplete case")
        );
    }

    // ---- the launch ----

    #[test]
    fn an_elf_binary_passes_the_launch_check() {
        let dir = scratch();
        let exe = dir.path().join("slopvac");
        std::fs::write(&exe, b"\x7fELF\x02\x01\x01\0rest").expect("write");
        assert_eq!(check_elf(&exe), Ok(()));
    }

    #[rstest]
    #[case::script(Some(&b"#!/bin/sh\nexit 0\n"[..]))]
    #[case::no_header(Some(&b"exit 1\n"[..]))]
    #[case::short(Some(&b"\x7fEL"[..]))]
    #[case::missing(None)]
    fn a_binary_that_is_not_elf_fails_the_launch_check(#[case] bytes: Option<&[u8]>) {
        let dir = scratch();
        let exe = dir.path().join("slopvac");
        if let Some(bytes) = bytes {
            std::fs::write(&exe, bytes).expect("write");
        }
        assert_eq!(
            check_elf(&exe),
            Err(format!(
                "the slopvac binary is not an ELF executable: {}",
                exe.display()
            ))
        );
    }

    fn probe(code: i32, stdout: &[u8], stderr: &[u8]) -> Outcome {
        Outcome {
            stdout: Stream::of(stdout),
            stderr: Stream::of(stderr),
            ..exited(code)
        }
    }

    #[test]
    fn a_version_line_and_exit_0_prove_the_launch() {
        assert_eq!(check_launch(&probe(0, b"slopvac 3.0.0\n", b"")), Ok(()));
    }

    #[rstest]
    // A shell that ran a non-ELF file in its place, or any program but slopvac.
    #[case::no_output(probe(0, b"", b""))]
    #[case::other_program(probe(0, b"other 1.0\n", b""))]
    // bubblewrap could not run the binary: it prints `bwrap: execvp ...` and exits 1.
    #[case::execvp_failed(probe(1, b"", b"bwrap: execvp /x/slopvac: No such file or directory\n"))]
    #[case::version_with_exit_2(probe(2, b"slopvac 3.0.0\n", b""))]
    #[case::timed_out(Outcome { timed_out: true, ..probe(0, b"slopvac 3.0.0\n", b"") })]
    #[case::incomplete(Outcome {
        incomplete: vec!["incomplete case: stdout stayed open".to_owned()],
        ..probe(0, b"slopvac 3.0.0\n", b"")
    })]
    fn a_probe_without_slopvac_s_version_fails_the_run(#[case] outcome: Outcome) {
        let fault = check_launch(&outcome).expect_err("no launch");
        assert!(
            fault.starts_with("the binary did not start in the sandbox: status "),
            "{fault}"
        );
        let stderr = String::from_utf8_lossy(&outcome.stderr.kept).into_owned();
        assert!(fault.contains(stderr.trim_end()), "{fault}");
    }

    #[test]
    fn a_failed_probe_reports_a_bounded_stderr() {
        let noise = vec![b'e'; REPORT_STDERR * 3];
        let fault = check_launch(&probe(1, b"", &noise)).expect_err("no launch");
        assert!(fault.len() < REPORT_STDERR + 200, "{} bytes", fault.len());
    }

    // ---- the case base ----

    #[test]
    fn the_case_base_is_runner_temp_then_tmpdir() {
        // `/` exists, is canonical and is never under `/tmp`, wherever the checkout lives.
        let base = PathBuf::from("/");
        assert_eq!(
            case_base_from(Some(base.clone().into()), Some("/tmp".into())),
            Ok(base.clone())
        );
        assert_eq!(case_base_from(None, Some(base.clone().into())), Ok(base));
    }

    #[rstest]
    #[case::tmpdir_is_tmp(None, Some("/tmp"))]
    #[case::runner_temp_is_tmp(Some("/tmp"), None)]
    #[case::neither_set(None, None)]
    #[case::both_empty(Some(""), Some(""))]
    fn a_case_base_under_tmp_or_unset_is_refused(
        #[case] runner_temp: Option<&str>,
        #[case] tmpdir: Option<&str>,
    ) {
        let fault = case_base_from(runner_temp.map(Into::into), tmpdir.map(Into::into))
            .expect_err("refused");
        assert!(
            fault.ends_with("set TMPDIR to a directory outside /tmp."),
            "{fault}"
        );
    }

    #[test]
    fn a_link_to_tmp_is_refused_by_its_canonical_path() {
        let dir = scratch();
        let link = dir.path().join("looks-outside");
        symlink("/tmp", &link).expect("link");
        let fault = case_base_from(None, Some(link.into())).expect_err("refused");
        assert!(fault.contains("is under /tmp"), "{fault}");
    }

    // ---- failure persistence ----

    #[test]
    fn a_failing_run_with_cli_args_logs_writes_its_seed_there_and_not_to_the_checkout() {
        let checkout_before = std::fs::read(committed_regressions()).ok();
        let logs = scratch();
        let missing = logs.path().join("no-committed-file");
        let mut config = proptest_config(
            Some(logs.path().into()),
            Path::new("/unused"),
            &missing,
            &checkout_root(),
        )
        .expect("config");
        config.cases = 1;
        config.max_shrink_iters = 0;
        let mut runner = proptest::test_runner::TestRunner::new(config);
        let result = runner.run(&any::<u8>(), |_| Err(TestCaseError::fail("planted")));
        assert!(result.is_err(), "the planted failure fails the run");
        let kept = std::fs::read_to_string(logs.path().join(REGRESSIONS)).expect("seed file");
        assert!(kept.lines().any(|l| l.starts_with("cc ")), "{kept}");
        assert_eq!(std::fs::read(committed_regressions()).ok(), checkout_before);
    }

    #[test]
    fn without_cli_args_logs_the_persistence_directory_is_under_the_temp_dir() {
        let temp = std::env::temp_dir();
        for logs in [None, Some(OsString::new())] {
            let dir = persistence_dir(logs, &temp);
            assert_eq!(dir, temp.join(LOCAL_LOGS));
            assert!(!dir.starts_with(checkout_root()), "{dir:?}");
        }
    }

    #[test]
    fn with_cli_args_logs_the_persistence_directory_is_that_directory() {
        let dir = persistence_dir(Some("/runner/logs".into()), Path::new("/var/scratch"));
        assert_eq!(dir, Path::new("/runner/logs"));
    }

    #[test]
    fn a_failing_run_without_cli_args_logs_writes_its_seed_under_the_temp_dir() {
        let checkout_before = std::fs::read(committed_regressions()).ok();
        let temp = scratch();
        let missing = temp.path().join("no-committed-file");
        let mut config =
            proptest_config(None, temp.path(), &missing, &checkout_root()).expect("config");
        config.cases = 1;
        config.max_shrink_iters = 0;
        let mut runner = proptest::test_runner::TestRunner::new(config);
        let result = runner.run(&any::<u8>(), |_| Err(TestCaseError::fail("planted")));
        assert!(result.is_err(), "the planted failure fails the run");
        let kept = temp.path().join(LOCAL_LOGS).join(REGRESSIONS);
        let kept = std::fs::read_to_string(kept).expect("seed file");
        assert!(kept.lines().any(|l| l.starts_with("cc ")), "{kept}");
        assert_eq!(std::fs::read(committed_regressions()).ok(), checkout_before);
    }

    #[test]
    fn the_logs_copy_starts_from_the_committed_seeds() {
        let dir = scratch();
        let committed = dir.path().join("committed");
        std::fs::write(&committed, "# seeds\ncc 00\n").expect("write");
        let logs = dir.path().join("logs");
        proptest_config(
            Some(logs.clone().into()),
            Path::new("/unused"),
            &committed,
            &checkout_root(),
        )
        .expect("config");
        assert_eq!(
            std::fs::read_to_string(logs.join(REGRESSIONS)).expect("copy"),
            "# seeds\ncc 00\n"
        );
    }

    /// A fake checkout root in scratch, canonical, and the refusal text it must give.
    fn fake_root() -> (tempfile::TempDir, PathBuf) {
        let dir = scratch();
        let root = dir.path().canonicalize().expect("root");
        (dir, root)
    }

    fn refusal(dir: &Path, root: &Path) -> String {
        format!(
            "proptest regressions directory {} is inside the checkout {}; set CLI_ARGS_LOGS or \
             TMPDIR to a directory outside it",
            dir.display(),
            root.display()
        )
    }

    #[test]
    fn a_temp_dir_inside_the_checkout_is_refused_and_nothing_is_created() {
        let (_guard, root) = fake_root();
        let temp = root.join("target").join("tmp");
        let would_be = temp.join(LOCAL_LOGS);
        let fault = proptest_config(None, &temp, &root.join("none"), &root).err();
        assert_eq!(fault, Some(refusal(&would_be, &root)));
        assert!(!would_be.exists(), "{would_be:?} was created");
        assert!(!temp.exists(), "{temp:?} was created");
    }

    #[test]
    fn a_cli_args_logs_inside_the_checkout_is_refused_and_nothing_is_created() {
        let (_guard, root) = fake_root();
        let logs = root.join("a").join("b").join("logs");
        let fault = proptest_config(
            Some(logs.clone().into()),
            Path::new("/unused"),
            &root.join("none"),
            &root,
        )
        .err();
        assert_eq!(fault, Some(refusal(&logs, &root)));
        assert!(!root.join("a").exists(), "a directory was created");
    }

    #[test]
    fn the_checkout_root_itself_is_refused() {
        let (_guard, root) = fake_root();
        assert_eq!(
            refuse_inside_checkout(&root, &root),
            Err(refusal(&root, &root))
        );
    }

    #[test]
    fn a_link_into_the_checkout_is_refused_by_its_resolved_path() {
        let (_guard, root) = fake_root();
        let outside = scratch();
        let link = outside.path().join("looks-outside");
        symlink(&root, &link).expect("link");
        let fault = refuse_inside_checkout(&link.join("new"), &root).expect_err("refused");
        assert!(fault.contains("is inside the checkout"), "{fault}");
    }

    #[test]
    fn a_destination_outside_the_checkout_is_accepted_and_created() {
        let (_guard, root) = fake_root();
        let outside = scratch();
        let logs = outside.path().join("new").join("logs");
        proptest_config(
            Some(logs.clone().into()),
            Path::new("/unused"),
            &root.join("none"),
            &root,
        )
        .expect("config");
        assert!(logs.is_dir());
    }
}
