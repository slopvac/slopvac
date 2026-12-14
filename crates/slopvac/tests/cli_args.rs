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
//! A sentinel tree sits beside the case directory, read-only in the sandbox. It holds files,
//! a directory and a symlink into the case directory, and [`tree_snapshot`] records it before
//! and after each case. The property: the process exits 0, 1 or 2 within [`CASE_TIMEOUT`],
//! changes no sentinel entry, and prints no panic message.
//!
//! The proptest carries `#[ignore]`: only the `cli-args` job of `.github/workflows/rust-fuzz.yml`
//! runs it, with `PROPTEST_CASES=2000`. The other tests in this file check the generator, the
//! sandbox command and the property without a namespace, and run in the normal suite.
#![cfg(target_os = "linux")]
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

/// How long a case may run. The spec bounds an input under its caps at 60 seconds; a case
/// that runs longer is a hang finding.
const CASE_TIMEOUT: Duration = Duration::from_secs(60);

/// How long the output pipes may stay open after the sandbox is killed.
const DRAIN_TIMEOUT: Duration = Duration::from_secs(10);

/// The most output kept from each stream of a case.
const OUTPUT_CAP: usize = 1 << 20;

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

/// Whether a sandbox can be built here, proved once for the run.
static SANDBOX: LazyLock<Result<(), String>> = LazyLock::new(|| {
    let dir = tempfile::tempdir_in(case_base()).map_err(|e| e.to_string())?;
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
});

/// Where cases live: `$RUNNER_TEMP` on a runner, else the temporary directory.
fn case_base() -> PathBuf {
    std::env::var_os("RUNNER_TEMP").map_or_else(std::env::temp_dir, PathBuf::from)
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

    fn new(case: &Case) -> std::io::Result<Self> {
        let layout = Self {
            dir: tempfile::Builder::new()
                .prefix("cli-args-")
                .tempdir_in(case_base())?,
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

/// What a bounded run returned.
#[derive(Debug, Default)]
struct Outcome {
    status: Option<ExitStatus>,
    timed_out: bool,
    stdout: Vec<u8>,
    stderr: Vec<u8>,
    elapsed: Duration,
}

/// Read `source` to its end on a thread, keeping at most [`OUTPUT_CAP`] bytes.
fn drain(source: Option<impl Read + Send + 'static>) -> mpsc::Receiver<Vec<u8>> {
    let (tx, rx) = mpsc::channel();
    std::thread::spawn(move || {
        let mut kept = Vec::new();
        if let Some(mut source) = source {
            let mut buf = [0_u8; 8192];
            while let Ok(n) = source.read(&mut buf) {
                if n == 0 {
                    break;
                }
                let room = OUTPUT_CAP.saturating_sub(kept.len());
                kept.extend_from_slice(&buf[..n.min(room)]);
            }
        }
        let _ = tx.send(kept);
    });
    rx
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
    outcome.stdout = stdout.recv_timeout(DRAIN_TIMEOUT).unwrap_or_default();
    outcome.stderr = stderr.recv_timeout(DRAIN_TIMEOUT).unwrap_or_default();
    Ok(outcome)
}

// ---- the property ----

/// A panic message of the Rust runtime: `thread '<name>' panicked at <location>`.
fn has_panic_message(bytes: &[u8]) -> bool {
    String::from_utf8_lossy(bytes)
        .lines()
        .any(|line| line.starts_with("thread '") && line.contains("' panicked at "))
}

/// The property of one case: exit 0, 1 or 2 in time, no panic message, no sentinel change,
/// and a sandbox that bubblewrap built.
fn check(outcome: &Outcome, changes: &[tree_snapshot::Change]) -> Result<(), String> {
    let mut faults = Vec::new();
    let stderr = String::from_utf8_lossy(&outcome.stderr);
    if let Some(line) = stderr.lines().find(|l| l.starts_with("bwrap: ")) {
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
    if has_panic_message(&outcome.stdout) || has_panic_message(&outcome.stderr) {
        faults.push("crash: a panic message in the output".to_owned());
    }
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
         status: {:?}\nelapsed: {:?}\n--- stdout ---\n{}\n--- stderr ---\n{}\n",
        case.args,
        case.files.iter().map(|(n, _)| n).collect::<Vec<_>>(),
        case.link_out,
        case.stdin.len(),
        String::from_utf8_lossy(&case.stdin),
        outcome.status,
        outcome.elapsed,
        String::from_utf8_lossy(&outcome.stdout),
        String::from_utf8_lossy(&outcome.stderr),
    );
    let _ = std::fs::write(dir.join(format!("case-{n:03}.log")), text);
}

/// Run one case in its sandbox and check the property.
fn run_case(case: &Case) -> Result<(), String> {
    SANDBOX.clone()?;
    let layout = Layout::new(case).map_err(|e| format!("case setup: {e}"))?;
    let sentinel = layout.sentinel();
    let before = tree_snapshot::take(&sentinel).map_err(|e| format!("sentinel: {e}"))?;
    let cmd = sandboxed(
        &layout.case(),
        Path::new(env!("CARGO_BIN_EXE_slopvac")),
        &case.args,
    );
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
            String::from_utf8_lossy(&outcome.stderr)
        )
    })
}

/// The proptest. It proves the sandbox before the first case, so a runner that cannot build
/// one fails the run without a case, and no such failure reaches the regressions file.
#[test]
#[ignore = "the cli-args job of rust-fuzz.yml runs it under bubblewrap"]
fn every_invocation_exits_0_1_or_2_and_writes_nothing_outside_its_case() {
    if let Err(e) = &*SANDBOX {
        panic!("{e}");
    }
    let config = ProptestConfig {
        // Failing cases go to the committed `cli_args.proptest-regressions` beside this file.
        source_file: Some(file!()),
        // Each case starts a process, so shrinking is bounded to keep the job in its budget.
        max_shrink_time: 15 * 60 * 1000,
        ..ProptestConfig::default()
    };
    let mut runner = proptest::test_runner::TestRunner::new(config);
    let result = runner.run(&case_seed(), |seed| {
        let case = materialize(&MODEL, &seed);
        run_case(&case).map_err(TestCaseError::fail)
    });
    if let Err(e) = result {
        panic!("{e}\n{runner}");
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

    use super::*;
    use crate::tree_snapshot::Change;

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
        let layout = Layout::new(&case).expect("layout");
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
            stderr: b"thread 'main' panicked at crates/x/src/lib.rs:1:1:\nboom\n".to_vec(),
            ..exited(1)
        };
        assert!(check(&outcome, &[]).is_err());
        // Quoted input that mentions a panic is not one.
        let quoted = Outcome {
            stdout: b"a.md:1: the text says it panicked at noon\n".to_vec(),
            ..exited(1)
        };
        assert_eq!(check(&quoted, &[]), Ok(()));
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
            stderr: b"bwrap: setting up uid map: Permission denied\n".to_vec(),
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
        assert_eq!(outcome.stdout, b"hello");
        assert_eq!(outcome.status.and_then(|s| s.code()), Some(0));
    }
}
