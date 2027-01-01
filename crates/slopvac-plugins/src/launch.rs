//! The plugin launcher: resource limits and, on Linux, a child subreaper
//! (threat model P5, P6 and NEW-3).
//!
//! A limit for a child process has to be set between `fork` and `exec`, and
//! the standard library offers that step only through the `unsafe`
//! `pre_exec`, which this workspace forbids. So on Unix the host starts the
//! launcher, a mode of the `slopvac` binary itself, and the launcher sets the
//! limits on itself with `setrlimit` before the plugin starts. The plugin
//! inherits them and cannot raise them: each hard limit is set too.
//!
//! - CPU time: SIGXCPU at the soft limit, SIGKILL one second later.
//! - Open files, and file size.
//! - Core files: none.
//! - Memory, on Linux only: the data limit, which covers every private
//!   writable mapping. macOS enforces no memory limit (residual R2).
//!
//! No process limit is set. `RLIMIT_NPROC` counts every process of the user,
//! not the plugin's, so any value either does nothing or breaks the plugin on
//! a busy machine. The process group kill and the wall-clock cap end a fork
//! loop (R2).
//!
//! On Linux the launcher also marks itself a child subreaper and stays as the
//! parent of the plugin. A descendant whose parent exits is reparented to the
//! launcher rather than to init, so the host's walk still finds it below the
//! stopped group leader. When the plugin exits, the launcher kills and reaps
//! what is left below it, then exits with the plugin's status: a descendant
//! reparented to init after that would be out of every walk's reach.
//!
//! Only an exit of the launcher confirms that cleanup. The launcher relays a
//! plugin that a signal ended as exit code 128 plus the signal number, and
//! refuses tracing, so no other process of the user can make it exit. If the
//! cleanup cannot account for every child within its time (two seconds), the
//! launcher kills itself with SIGKILL. The host reports a teardown incomplete
//! whenever it finds the launcher ended by a signal it did not send, before
//! or during its walk: a plugin that kills its launcher, with any signal,
//! gets the same report. Elsewhere the launcher replaces itself with the
//! plugin, which keeps its process id.
//!
//! The launcher runs with an empty environment. The plugin's variables reach
//! it under a prefix and it passes them on without the prefix, so a variable
//! such as `LD_PRELOAD` that a manifest names applies to the plugin and never
//! runs code in the launcher before the limits are set.
//!
//! Before it starts the plugin, and before it lowers the open-file limit, the
//! launcher marks every descriptor above 2 close-on-exec, so the plugin holds
//! only its standard streams. It then lists its open descriptors, and on Linux
//! reads the flags of each one; when it cannot, it starts no plugin.

#[cfg(target_os = "linux")]
use slopvac_fs::fork_fence::FencedCommand as _;
use std::ffi::{OsStr, OsString};
#[cfg(unix)]
use std::path::Path;
use std::path::PathBuf;
#[cfg(unix)]
use std::process::Command;
use std::sync::atomic::{AtomicBool, Ordering};
use std::time::Duration;

use crate::messages::host::{self as messages, HostPhrase, HostText};

/// The first argument that selects launcher mode.
pub const FLAG: &str = "--slopvac-plugin-launcher";
/// Prefix of the variables that carry the plugin's environment.
const ENV_PREFIX: &str = "SLOPVAC_PLUGIN_ENV_";

/// The most bytes one environment string may take: Linux's `MAX_ARG_STRLEN` on 4 KiB pages,
/// terminator included. A longer string makes the launcher's own `exec` fail with `E2BIG`.
pub(crate) const MAX_ENV_STRING_BYTES: usize = 128 << 10;

/// The bytes that the variable `name=value` takes in the launcher's environment: the
/// launcher prefix, the name, `=`, the value and the terminating NUL. The same count stands
/// on every platform, so a trust record that one host admits launches on every other.
pub(crate) fn encoded_env_len(name: &str, value: &str) -> usize {
    ENV_PREFIX
        .len()
        .saturating_add(name.len())
        .saturating_add(value.len())
        .saturating_add(2)
}

/// What the launcher invocation passes besides the plugin's arguments and variables: the
/// launcher path as the file name and as `argv[0]`, and the program path, each counted at
/// Linux's `PATH_MAX`, and the launcher's flags.
const LAUNCH_RESERVE: usize = 3 * 4096 + 512;

/// The argument and environment pointers of the launcher invocation besides one per plugin
/// argument and variable: `argv[0]`, the flag, five limits, `arg0=`, `--`, the program,
/// `PATH`, `LANG` and the two terminating null pointers.
const LAUNCH_SLOTS: usize = 14;

/// The bytes that one `execve` may pass as arguments and environment, pointers included, under
/// the host's soft stack limit: a quarter of the limit, at most 6 MiB and at least 128 KiB, as
/// Linux counts it. `None` on another platform, whose fixed limit holds every grant that
/// [`crate::trust::MAX_PLUGIN_ENV_BYTES`] admits.
#[must_use]
#[cfg_attr(
    target_os = "linux",
    expect(
        clippy::unnecessary_wraps,
        reason = "only Linux bounds one execve by the stack limit"
    )
)]
pub(crate) fn exec_budget() -> Option<usize> {
    #[cfg(target_os = "linux")]
    {
        use rustix::process::{Resource, getrlimit};
        const STK_LIM: u64 = 8 << 20;
        const ARG_MAX: u64 = 128 << 10;
        let soft = getrlimit(Resource::Stack).current.unwrap_or(u64::MAX);
        let limit = (soft / 4).clamp(ARG_MAX, STK_LIM / 4 * 3);
        Some(usize::try_from(limit).unwrap_or(usize::MAX))
    }
    #[cfg(not(target_os = "linux"))]
    {
        None
    }
}

/// The bytes of the launcher invocation for a plugin with `args`, the baseline `PATH` of
/// `path_env` and `vars` variables, without those variables' own strings: the reserve, each
/// argument and its terminator, the baseline `PATH` and `LANG`, and every pointer.
#[must_use]
pub(crate) fn launch_overhead(args: &[String], path_env: &str, vars: usize) -> usize {
    let strings = args
        .iter()
        .fold(LAUNCH_RESERVE, |n, a| {
            n.saturating_add(a.len()).saturating_add(1)
        })
        .saturating_add(encoded_env_len("PATH", path_env))
        .saturating_add(encoded_env_len("LANG", "C.UTF-8"));
    let pointers = LAUNCH_SLOTS
        .saturating_add(args.len())
        .saturating_add(vars)
        .saturating_mul(size_of::<usize>());
    strings.saturating_add(pointers)
}

/// Whether [`intercept`] has run in this process.
static INSTALLED: AtomicBool = AtomicBool::new(false);

/// Why the host cannot name its launcher.
#[derive(Debug, thiserror::Error)]
pub(crate) enum LaunchError {
    /// The running program never called [`intercept`], so a child started
    /// through it would be the program itself, not the launcher.
    #[error("{}", HostPhrase::NotInstalled.as_static())]
    NotInstalled,
    /// The OS cannot name the running executable.
    #[error("{}", messages::current_exe_failed(.0))]
    CurrentExe(#[source] std::io::Error),
}

/// A launcher result; the error defaults to [`LaunchError`].
pub(crate) type Result<T, E = LaunchError> = std::result::Result<T, E>;

/// Which program the host starts as the launcher.
#[derive(Debug, Clone, PartialEq, Eq, Default)]
pub enum Launcher {
    /// The running executable, which must call [`intercept`] first thing in
    /// `main`. Production uses this. A process that never called
    /// [`intercept`] gets [`PluginError::LauncherNotInstalled`](crate::PluginError::LauncherNotInstalled)
    /// and nothing starts.
    #[default]
    CurrentExe,
    /// Another program that calls [`intercept`], such as this package's
    /// `slopvac-plugin-launcher`.
    Program(PathBuf),
}

impl Launcher {
    /// The absolute path of the program.
    ///
    /// # Errors
    ///
    /// [`LaunchError::NotInstalled`] for [`Launcher::CurrentExe`] when the
    /// process never called [`intercept`]; nothing is spawned then.
    pub(crate) fn path(&self) -> Result<PathBuf> {
        match self {
            Self::CurrentExe if !INSTALLED.load(Ordering::Acquire) => {
                Err(LaunchError::NotInstalled)
            }
            Self::CurrentExe => current_exe(),
            Self::Program(p) => Ok(p.clone()),
        }
    }
}

/// The path that starts this process's own program again.
///
/// Linux: `/proc/self/exe`, which opens the running image even after an upgrade or a rebuild
/// unlinked the file or put another file at its path, so a plugin or a git fetch starts the
/// version that is running. Where `/proc` is not mounted, and on the other Unix systems, this
/// is [`std::env::current_exe`], a pathname: once the file is unlinked the start fails, and
/// once another file sits at that path the start runs that file, whichever build it is.
/// Windows does not start a plugin or a git fetch through the launcher.
fn current_exe() -> Result<PathBuf> {
    #[cfg(target_os = "linux")]
    {
        let own = PathBuf::from("/proc/self/exe");
        if own.exists() {
            return Ok(own);
        }
    }
    std::env::current_exe().map_err(LaunchError::CurrentExe)
}

/// The limits the launcher sets, from the host's [`RunCaps`](crate::RunCaps).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) struct Limits {
    /// CPU time in whole seconds, rounded up.
    pub(crate) cpu_secs: u64,
    /// Open files.
    pub(crate) open_files: u64,
    /// Largest file the plugin may write, in bytes.
    pub(crate) file_size: u64,
    /// Data limit in bytes, set on Linux only.
    pub(crate) memory: u64,
}

/// What a launcher invocation asks for.
#[derive(Debug, PartialEq, Eq)]
struct Plan {
    limits: Limits,
    /// How long the Linux launcher may spend clearing what the plugin left.
    sweep: Duration,
    /// The name the program starts under, when it is not its file name.
    arg0: Option<OsString>,
    program: PathBuf,
    args: Vec<OsString>,
}

/// The host's command that starts `program` through the launcher at
/// `launcher` under `limits`, with `env` as the plugin's whole environment.
/// On Linux the launcher gets `sweep` to clear what the plugin leaves behind.
/// With `name` the launcher starts `program` under that name, so a tool that
/// picks its behaviour from its name (a version-manager shim) sees its own.
#[cfg(unix)]
pub(crate) fn command<'a>(
    launcher: &Path,
    limits: Limits,
    sweep: Duration,
    name: Option<&str>,
    program: &Path,
    args: &[String],
    env: impl IntoIterator<Item = (&'a str, &'a str)>,
) -> Command {
    let mut cmd = Command::new(launcher);
    cmd.arg(FLAG)
        .arg(format!("cpu={}", limits.cpu_secs))
        .arg(format!("nofile={}", limits.open_files))
        .arg(format!("fsize={}", limits.file_size))
        .arg(format!("data={}", limits.memory))
        .arg(format!("sweep={}", sweep.as_millis()));
    if let Some(name) = name {
        cmd.arg(format!("arg0={name}"));
    }
    cmd.arg("--").arg(program).args(args).env_clear();
    for (k, v) in env {
        cmd.env(format!("{ENV_PREFIX}{k}"), v);
    }
    cmd
}

/// How the system's `exec` reads a `#!` line: how many bytes of the file's start it reads, and
/// whether a `#` after the `#!` ends the line as a newline does.
#[cfg(unix)]
#[derive(Debug, Clone, Copy)]
struct ShebangRules {
    /// The bytes of the file's start that `exec` reads, the `#!` included.
    window: usize,
    /// Whether a `#` ends the line, so `#!/bin/sh#comment` names `/bin/sh`.
    hash_ends_line: bool,
}

/// Linux's `load_script`: `BINPRM_BUF_SIZE` bytes, and only a newline ends the line.
#[cfg(unix)]
const LINUX_SHEBANG: ShebangRules = ShebangRules {
    window: 256,
    hash_ends_line: false,
};

/// macOS's `exec_shell_imgact`: `IMG_SHSIZE` bytes, and a `#` ends the line.
#[cfg(unix)]
const MACOS_SHEBANG: ShebangRules = ShebangRules {
    window: 512,
    hash_ends_line: true,
};

/// The `#!` rules of the running system, or `None` on a system whose rules the host does not
/// hold, where the launcher's own start is the only answer.
#[cfg(unix)]
const fn host_shebang() -> Option<ShebangRules> {
    if cfg!(any(target_os = "linux", target_os = "android")) {
        Some(LINUX_SHEBANG)
    } else if cfg!(target_os = "macos") {
        Some(MACOS_SHEBANG)
    } else {
        None
    }
}

/// The interpreter that the `#!` line at the start of `head` names under `rules`, when `exec`
/// would look up exactly that name. `None` when the line names none, and whenever the name is
/// not certain from `head`: the window holds no end of the line, so `exec` may cut the name
/// short or refuse the line, or the line holds a NUL byte.
#[cfg(unix)]
fn shebang_interpreter(head: &[u8], rules: ShebangRules) -> Option<&[u8]> {
    let head = &head[..head.len().min(rules.window)];
    let line = head.strip_prefix(b"#!")?;
    let end = line
        .iter()
        .position(|b| *b == b'\n' || (rules.hash_ends_line && *b == b'#'))?;
    let line = &line[..end];
    if line.contains(&0) {
        return None;
    }
    line.split(|b| *b == b' ' || *b == b'\t')
        .find(|word| !word.is_empty())
}

/// Why `program` cannot start, when its `#!` line names an absolute interpreter that does not
/// exist: the system's `exec` would fail with `ENOENT` for it. The launcher sees that failure
/// only after it has started, and reports it on the plugin's own standard error and in its exit
/// status, which a plugin that started can write too. So the host checks the interpreter before
/// it starts the launcher, and reports a failed start (plugin-protocol.md, section 10). The
/// message names the interpreter by its file name alone, because its directory can be the
/// user's (policies.md, section 1.7).
///
/// The check never refuses a program that `exec` would run: a program it cannot read, one with
/// no `#!` line or a relative interpreter, a line whose interpreter [`shebang_interpreter`]
/// cannot name for certain, and a system whose rules the host does not hold all get no answer
/// here, and the launcher's own start reports them.
#[cfg(unix)]
pub(crate) fn missing_interpreter(program: &Path) -> Option<String> {
    missing_interpreter_by(program, host_shebang()?)
}

/// [`missing_interpreter`] under `rules`.
#[cfg(unix)]
fn missing_interpreter_by(program: &Path, rules: ShebangRules) -> Option<String> {
    use std::io::Read as _;
    let mut head = Vec::with_capacity(rules.window);
    std::fs::File::open(program)
        .ok()?
        .take(rules.window as u64)
        .read_to_end(&mut head)
        .ok()?;
    let interpreter = Path::new(<OsStr as std::os::unix::ffi::OsStrExt>::from_bytes(
        shebang_interpreter(&head, rules)?,
    ));
    if !interpreter.is_absolute() {
        return None;
    }
    let err = std::fs::metadata(interpreter).err()?;
    (err.kind() == std::io::ErrorKind::NotFound).then(|| {
        HostText::RunFailed {
            error: format!("{}: {err}", slopvac_fs::display_external(interpreter)),
        }
        .to_string()
    })
}

/// Run as the plugin launcher if the first argument is [`FLAG`], and never
/// return then. Otherwise return at once.
///
/// A binary that hosts plugins calls this first thing in `main`, before it
/// reads its arguments, its environment or any configuration. On a setup
/// failure the launcher prints one line to standard error and exits with
/// status 127, so the plugin fails to start.
pub fn intercept() {
    intercept_with(fail);
}

/// Like [`intercept`], for a program that people also run by hand: a malformed launcher
/// invocation prints the reason and the usage line, then exits 2, the usage-error status.
/// The plugin host always sends a well-formed invocation, so this differs from [`intercept`]
/// only for a typed command. A failure after the arguments parse still exits 127.
pub fn intercept_for_users() {
    intercept_with(usage_failure);
}

fn intercept_with(on_malformed: fn(&str) -> !) {
    INSTALLED.store(true, Ordering::Release);
    let mut argv = std::env::args_os();
    let _ = argv.next();
    if argv.next().as_deref() != Some(OsStr::new(FLAG)) {
        return;
    }
    let rest: Vec<OsString> = argv.collect();
    match parse(&rest) {
        Ok(plan) => run(&plan),
        Err(m) => on_malformed(&m),
    }
}

/// The usage line of the launcher program, which the plugin host alone starts.
#[doc(hidden)]
#[must_use]
pub fn usage() -> String {
    HostText::LaunchUsage {
        flag: FLAG.to_owned(),
    }
    .to_string()
}

#[expect(
    clippy::print_stderr,
    reason = "process entry point reports to the terminal"
)]
fn usage_failure(msg: &str) -> ! {
    eprintln!(
        "{}",
        HostText::LaunchFailure {
            message: msg.to_owned()
        }
    );
    eprintln!("{}", usage());
    std::process::exit(2)
}

#[expect(
    clippy::print_stderr,
    reason = "process entry point reports to the terminal"
)]
fn fail(msg: &str) -> ! {
    eprintln!(
        "{}",
        HostText::LaunchFailure {
            message: msg.to_owned()
        }
    );
    std::process::exit(127)
}

/// Parse `cpu=N nofile=N fsize=N data=N sweep=MS [arg0=NAME] -- PROGRAM
/// ARGS...`, all or nothing.
fn parse(args: &[OsString]) -> Result<Plan, String> {
    let [cpu, nofile, fsize, data, sweep, tail @ ..] = args else {
        return Err(HostPhrase::MalformedArgs.as_static().into());
    };
    let (alias, tail) = match tail {
        [first, rest @ ..] if first.to_str().is_some_and(|s| s.starts_with("arg0=")) => {
            let name = first
                .to_str()
                .and_then(|s| s.strip_prefix("arg0="))
                .filter(|n| !n.is_empty() && !n.contains(['/', '\0']))
                .ok_or_else(|| {
                    HostText::MalformedArg {
                        key: "arg0".to_owned(),
                    }
                    .to_string()
                })?;
            (Some(OsString::from(name)), rest)
        }
        _ => (None, tail),
    };
    let [sep, program, rest @ ..] = tail else {
        return Err(HostPhrase::MalformedArgs.as_static().into());
    };
    let num = |a: &OsString, key: &str| {
        a.to_str()
            .and_then(|s| s.strip_prefix(key))
            .and_then(|s| s.strip_prefix('='))
            .filter(|s| !s.is_empty() && s.bytes().all(|b| b.is_ascii_digit()))
            .and_then(|s| s.parse::<u64>().ok())
            .ok_or_else(|| {
                HostText::MalformedArg {
                    key: key.to_owned(),
                }
                .to_string()
            })
    };
    let limits = Limits {
        cpu_secs: num(cpu, "cpu")?,
        open_files: num(nofile, "nofile")?,
        file_size: num(fsize, "fsize")?,
        memory: num(data, "data")?,
    };
    let sweep = Duration::from_millis(num(sweep, "sweep")?);
    if sep != "--" {
        return Err(HostPhrase::MalformedArgs.as_static().into());
    }
    let program = PathBuf::from(program);
    // An absolute path is never looked up through `PATH`.
    if !program.is_absolute() {
        return Err(HostPhrase::ProgramNotAbsolute.as_static().into());
    }
    Ok(Plan {
        limits,
        sweep,
        arg0: alias,
        program,
        args: rest.to_vec(),
    })
}

#[cfg(not(unix))]
fn run(_plan: &Plan) -> ! {
    fail(HostPhrase::UnixOnly.as_static())
}

#[cfg(unix)]
fn run(plan: &Plan) -> ! {
    if let Err(m) = seal_descriptors() {
        fail(&m);
    }
    if let Err(m) = apply(&plan.limits) {
        fail(&m);
    }
    let mut cmd = Command::new(&plan.program);
    if let Some(name) = &plan.arg0 {
        use std::os::unix::process::CommandExt as _;
        cmd.arg0(name);
    }
    cmd.args(&plan.args).env_clear();
    for (k, v) in std::env::vars_os() {
        if let Some(name) = k.to_str().and_then(|k| k.strip_prefix(ENV_PREFIX)) {
            cmd.env(name, v);
        }
    }
    start(cmd, plan.sweep, busy_wait)
}

/// Threat model P12: the plugin gets only descriptors 0 to 2. Mark every
/// other one close-on-exec, so one that the host's parent passed in without
/// the flag ends at the exec, then confirm it from a listing of the open
/// descriptors. The exec-error pipe of `Command` opens later, with its own
/// flag.
///
/// This runs before the open-file limit drops. Lowering the limit closes no
/// descriptor, and a listing needs a free descriptor below the limit: without
/// one, `close_fds` marks only the descriptors up to a fixed bound, and one
/// numbered above it would reach the plugin.
///
/// On Linux, `/proc/self/fdinfo` gives the flags of each listed descriptor,
/// and a listed descriptor without a readable entry fails the check.
/// macOS has no such file, and reading the flags there needs `fcntl` on a raw
/// descriptor, which is `unsafe`, so on macOS the check only confirms that
/// the listing that `close_fds` reads can be made.
#[cfg(unix)]
fn seal_descriptors() -> Result<(), String> {
    close_fds::set_fds_cloexec_threadsafe(3, &[]);
    #[cfg(target_os = "linux")]
    {
        use rustix::fs::{Mode, OFlags};
        let listing = rustix::fs::open(
            "/proc/self/fd",
            OFlags::RDONLY | OFlags::DIRECTORY | OFlags::CLOEXEC,
            Mode::empty(),
        )
        .map_err(|e| linux::list_failed(&e))?;
        linux::confirm_sealed(listing, std::path::Path::new("/proc/self/fdinfo"))
    }
    #[cfg(not(target_os = "linux"))]
    {
        open_descriptors().map_err(|e| {
            HostText::ListDescriptors {
                error: e.to_string(),
            }
            .to_string()
        })?;
        Ok(())
    }
}

/// The open descriptors of this process, from the directory that lists them.
/// The listing's own descriptor is among them, closed by the time this
/// returns.
#[cfg(all(unix, not(target_os = "linux")))]
fn open_descriptors() -> std::io::Result<Vec<u64>> {
    let mut fds = Vec::new();
    for entry in std::fs::read_dir("/dev/fd")? {
        // Every name in the directory is a descriptor number.
        if let Some(fd) = entry?.file_name().to_str().and_then(|n| n.parse().ok()) {
            fds.push(fd);
        }
    }
    Ok(fds)
}

/// Set the limits on this process, soft and hard, never above a hard limit
/// already in place.
#[cfg(unix)]
fn apply(l: &Limits) -> Result<(), String> {
    use rustix::process::{Resource, Rlimit, getrlimit, setrlimit};
    let set = |resource: Resource, name: &str, soft: u64, hard: u64| {
        let (soft, hard) = capped(soft, hard, getrlimit(resource).maximum);
        let new = Rlimit {
            current: Some(soft),
            maximum: Some(hard),
        };
        setrlimit(resource, new).map_err(|e| {
            HostText::SetLimit {
                name: name.to_owned(),
                error: e.to_string(),
            }
            .to_string()
        })
    };
    set(Resource::Core, HostPhrase::LimitCore.as_static(), 0, 0)?;
    set(
        Resource::Cpu,
        HostPhrase::LimitCpu.as_static(),
        l.cpu_secs,
        l.cpu_secs.saturating_add(1),
    )?;
    set(
        Resource::Nofile,
        HostPhrase::LimitOpenFile.as_static(),
        l.open_files,
        l.open_files,
    )?;
    set(
        Resource::Fsize,
        HostPhrase::LimitFileSize.as_static(),
        l.file_size,
        l.file_size,
    )?;
    #[cfg(target_os = "linux")]
    set(
        Resource::Data,
        HostPhrase::LimitMemory.as_static(),
        l.memory,
        l.memory,
    )?;
    Ok(())
}

/// The soft and hard values to set: the wanted ones, lowered to the hard
/// limit already in place (`None`: unlimited), which no process can raise.
#[cfg(unix)]
fn capped(soft: u64, hard: u64, ceiling: Option<u64>) -> (u64, u64) {
    let cap = |v: u64| ceiling.map_or(v, |c| v.min(c));
    (cap(soft), cap(hard))
}

/// Become the plugin; its process id and group stay the launcher's.
#[cfg(all(unix, not(target_os = "linux")))]
fn start(mut cmd: Command, _sweep: Duration, wait: impl FnMut(u32, Duration)) -> ! {
    use std::os::unix::process::CommandExt;
    let Err(err) = retry_busy(wait, || Err::<std::convert::Infallible, _>(cmd.exec()));
    fail(
        &HostText::RunFailed {
            error: err.to_string(),
        }
        .to_string(),
    )
}

/// How many times the launcher tries to start the plugin while its file is busy.
#[cfg(unix)]
const BUSY_ATTEMPTS: u32 = 6;

/// The wait after the first busy attempt. Each later wait doubles it, so the waits sum to
/// 310 ms.
#[cfg(unix)]
const BUSY_FIRST_WAIT: Duration = Duration::from_millis(10);

/// Run `start` until it succeeds, fails other than with `ETXTBSY` ("Text file busy"), or has
/// run [`BUSY_ATTEMPTS`] times. After each busy try it calls `wait` with the try's number,
/// from 1, and how long to wait: [`BUSY_FIRST_WAIT`] after the first, and twice the wait
/// before it after each later one. No wait follows the last try.
///
/// The plugin runs from a run copy that the host has just written. A process the host forks
/// while a file of the copy is open for writing holds that descriptor until its own `exec`,
/// and starting the file meanwhile fails with `ETXTBSY`. The shared fork fence of
/// `slopvac_fs` keeps each fenced spawn of the workspace apart from those writes. This retry
/// covers a fork outside the fence that the workspace's lint cannot see, such as one inside a
/// dependency. Such a child reaches its `exec` within milliseconds.
#[cfg(unix)]
fn retry_busy<T>(
    mut wait: impl FnMut(u32, Duration),
    mut start: impl FnMut() -> std::io::Result<T>,
) -> std::io::Result<T> {
    let mut next = BUSY_FIRST_WAIT;
    for attempt in 1..BUSY_ATTEMPTS {
        match start() {
            Err(e) if e.kind() == std::io::ErrorKind::ExecutableFileBusy => {
                wait(attempt, next);
                next = next.saturating_mul(2);
            }
            done => return done,
        }
    }
    start()
}

/// The wait of [`retry_busy`] in the launcher: sleep, and note nothing. The launcher's only
/// way to the host's log is the plugin's standard error, which the host charges to the
/// plugin's budget and shows in a failed start's error, so a note there would change the
/// failure that the same busy file gives with and without debug logging. Another channel
/// would need a descriptor or a file that the host passes in.
#[cfg(unix)]
fn busy_wait(_attempt: u32, wait: Duration) {
    std::thread::sleep(wait);
}

/// Start the plugin as a child, reap until it exits, clear what is left
/// below the launcher within `sweep`, then exit with the plugin's status.
#[cfg(target_os = "linux")]
fn start(mut cmd: Command, sweep: Duration, wait: impl FnMut(u32, Duration)) -> ! {
    use rustix::process::{DumpableBehavior, getpid, set_child_subreaper, set_dumpable_behavior};
    if let Err(e) = set_child_subreaper(Some(getpid())) {
        fail(
            &HostText::Subreaper {
                error: e.to_string(),
            }
            .to_string(),
        );
    }
    // No process of the same user may attach to the launcher and fake its
    // exit; the plugin regains the default with its own `exec`.
    if let Err(e) = set_dumpable_behavior(DumpableBehavior::NotDumpable) {
        fail(
            &HostText::RefuseTracing {
                error: e.to_string(),
            }
            .to_string(),
        );
    }
    let child = match retry_busy(wait, || cmd.spawn_fenced()) {
        Ok(c) => c,
        Err(e) => fail(
            &HostText::RunFailed {
                error: e.to_string(),
            }
            .to_string(),
        ),
    };
    let plugin = rustix::process::Pid::from_child(&child);
    // The launcher reaps through `wait`; dropping the handle neither waits nor kills.
    drop(child);
    linux::release_stdio();
    let status = linux::reap(plugin);
    if !linux::sweep(sweep) {
        // Something below the launcher survived the cleanup, or could not be
        // seen. Only an exit confirms a cleanup, so the host reports a
        // launcher that a signal ended as an incomplete teardown.
        let _ = rustix::process::kill_process(getpid(), rustix::process::Signal::KILL);
    }
    linux::relay(status)
}

#[cfg(target_os = "linux")]
mod linux {
    //! The supervising launcher.
    //!
    //! The launcher is single-threaded, and only it reaps its children: it
    //! never ignores `SIGCHLD`, so the kernel reaps none of them on its
    //! behalf. A process that a scan shows as its child therefore keeps its
    //! id until the launcher reaps it, and the launcher signals such a
    //! process by id only between the scan and its next `wait`.

    use std::os::fd::{AsRawFd, OwnedFd};
    use std::path::Path;
    use std::time::{Duration, Instant};

    use rustix::fs::Dir;
    use rustix::io::Errno;

    use crate::messages::host::HostText;
    use rustix::process::{Pid, Signal, WaitOptions, WaitStatus, getpid, kill_process, wait};

    use super::fail;

    /// The failure to list or inspect the open descriptors.
    pub(super) fn list_failed(e: &dyn std::fmt::Display) -> String {
        HostText::ListDescriptors {
            error: e.to_string(),
        }
        .to_string()
    }

    /// Confirm from `fdinfo` that every descriptor above 2 that the open
    /// directory `listing` names closes at the exec. `listing` stays open
    /// until the check ends, so no file that the check opens takes its
    /// number, and the check skips it by that number. Every other listed
    /// descriptor needs a readable fdinfo entry with the close-on-exec flag.
    pub(super) fn confirm_sealed(listing: OwnedFd, fdinfo: &Path) -> Result<(), String> {
        let own = u64::try_from(listing.as_raw_fd()).map_err(|e| list_failed(&e))?;
        let mut dir = Dir::new(listing).map_err(|e| list_failed(&e))?;
        let mut listed = Vec::new();
        for entry in &mut dir {
            let entry = entry.map_err(|e| list_failed(&e))?;
            // Every name but `.` and `..` is a descriptor number.
            if let Some(fd) = entry.file_name().to_str().ok().and_then(|n| n.parse().ok()) {
                listed.push(fd);
            }
        }
        for fd in listed.into_iter().filter(|&fd| fd > 2 && fd != own) {
            confirm_close_on_exec(fdinfo, fd)?;
        }
        drop(dir);
        Ok(())
    }

    /// Confirm from `fdinfo` that `fd` closes at the exec. An entry that
    /// cannot be read or holds no flags fails the check.
    fn confirm_close_on_exec(fdinfo: &Path, fd: u64) -> Result<(), String> {
        let info =
            std::fs::read_to_string(fdinfo.join(fd.to_string())).map_err(|e| list_failed(&e))?;
        // The kernel prints the open flags in octal, with `O_CLOEXEC` set for
        // a descriptor that closes at exec.
        let flags = info
            .lines()
            .find_map(|l| l.strip_prefix("flags:"))
            .and_then(|v| u32::from_str_radix(v.trim(), 8).ok());
        match flags {
            Some(f) if f & rustix::fs::OFlags::CLOEXEC.bits() != 0 => Ok(()),
            _ => Err(HostText::DescriptorInheritable { fd }.to_string()),
        }
    }

    /// Point the launcher's own standard streams at `/dev/null`, so that
    /// only the plugin and its descendants hold the host's pipes.
    pub(super) fn release_stdio() {
        let Ok(null) = std::fs::File::options()
            .read(true)
            .write(true)
            .open("/dev/null")
        else {
            return;
        };
        let _ = rustix::stdio::dup2_stdin(&null);
        let _ = rustix::stdio::dup2_stdout(&null);
        let _ = rustix::stdio::dup2_stderr(&null);
    }

    /// Reap children until the plugin exits, and return its status.
    /// Descendants reparented to the launcher that exit first are reaped too.
    pub(super) fn reap(plugin: Pid) -> WaitStatus {
        loop {
            match wait(WaitOptions::empty()) {
                Ok(Some((pid, status))) if pid == plugin => return status,
                Ok(_) | Err(Errno::INTR) => {}
                Err(e) => fail(
                    &HostText::LostPlugin {
                        error: e.to_string(),
                    }
                    .to_string(),
                ),
            }
        }
    }

    /// Kill and reap every child of the launcher until none is left, and
    /// return whether that happened within `within`. Each killed child's own
    /// children are reparented to the launcher, so the next round reaches
    /// them. Only `ECHILD` ends the sweep early: a child that the scan cannot
    /// read or the kill cannot reach keeps it going until the deadline.
    pub(super) fn sweep(within: Duration) -> bool {
        let me = getpid();
        let end = Instant::now() + within;
        loop {
            loop {
                match wait(WaitOptions::NOHANG) {
                    Ok(Some(_)) | Err(Errno::INTR) => {}
                    Ok(None) => break,
                    Err(Errno::CHILD) => return true,
                    Err(_) => return false,
                }
            }
            if Instant::now() >= end {
                return false;
            }
            // No `wait` runs between the scan and the kills.
            for pid in children(me) {
                let _ = kill_process(pid, Signal::KILL);
            }
            std::thread::sleep(Duration::from_millis(5));
        }
    }

    /// The children of `me`, from the parent ids in `/proc`.
    fn children(me: Pid) -> Vec<Pid> {
        let me = me.as_raw_nonzero().get().unsigned_abs();
        let Ok(dir) = std::fs::read_dir("/proc") else {
            return Vec::new();
        };
        dir.filter_map(|e| e.ok()?.file_name().to_str()?.parse::<u32>().ok())
            .filter(|&p| crate::process::proc_ppid(p).is_ok_and(|parent| parent == me))
            .filter_map(|p| i32::try_from(p).ok().and_then(Pid::from_raw))
            .collect()
    }

    /// Exit with the plugin's status: its exit code, or 128 plus the number
    /// of the signal that ended it. The launcher always exits, because only
    /// an exit tells the host that the cleanup finished.
    pub(super) fn relay(status: WaitStatus) -> ! {
        if let Some(code) = status.exit_status() {
            std::process::exit(code);
        }
        if let Some(sig) = status.terminating_signal() {
            std::process::exit(128 + sig);
        }
        std::process::exit(127)
    }

    #[cfg(test)]
    mod tests {
        use std::os::fd::{AsRawFd, OwnedFd};
        use std::path::Path;

        use rustix::fs::{Mode, OFlags};
        use rustix::io::Errno;

        use super::confirm_sealed;
        use crate::messages::host::HostText;

        /// `dir`, open for listing as the launcher opens `/proc/self/fd`, and
        /// a descriptor number that is not the listing's own.
        fn open_listing(dir: &Path) -> (OwnedFd, u64) {
            let handle = rustix::fs::open(
                dir,
                OFlags::RDONLY | OFlags::DIRECTORY | OFlags::CLOEXEC,
                Mode::empty(),
            )
            .unwrap();
            let other = u64::try_from(handle.as_raw_fd()).unwrap() + 1;
            (handle, other)
        }

        /// Add descriptor `fd` to the fake listing `dir`.
        fn list(dir: &Path, fd: u64) {
            std::fs::write(dir.join(fd.to_string()), "").unwrap();
        }

        /// Write the fdinfo entry of `fd` into `dir`, with `flags`.
        fn fdinfo(dir: &Path, fd: u64, flags: OFlags) {
            let info = format!("pos:\t0\nflags:\t{:o}\nmnt_id:\t1\n", flags.bits());
            std::fs::write(dir.join(fd.to_string()), info).unwrap();
        }

        /// Threat model P12: a listed descriptor whose fdinfo entry cannot be
        /// read was never confirmed, so the launcher refuses to start.
        #[test]
        fn p12_the_launcher_refuses_a_listed_descriptor_without_fdinfo() {
            let listing = tempfile::tempdir().unwrap();
            let info = tempfile::tempdir().unwrap();
            let (handle, fd) = open_listing(listing.path());
            for fd in [0, 1, 2, fd] {
                list(listing.path(), fd);
            }
            let got = confirm_sealed(handle, info.path());
            let want = HostText::ListDescriptors {
                error: std::io::Error::from(Errno::NOENT).to_string(),
            }
            .to_string();
            assert_eq!(got, Err(want));
        }

        /// Threat model P12: the listing's own descriptor, found by its
        /// number, is the one listed descriptor the check skips.
        #[test]
        fn p12_the_launcher_skips_only_its_listing_descriptor() {
            let listing = tempfile::tempdir().unwrap();
            let info = tempfile::tempdir().unwrap();
            let (handle, other) = open_listing(listing.path());
            let own = u64::try_from(handle.as_raw_fd()).unwrap();
            list(listing.path(), own);
            list(listing.path(), other);
            fdinfo(info.path(), other, OFlags::RDONLY | OFlags::CLOEXEC);
            assert_eq!(confirm_sealed(handle, info.path()), Ok(()));
        }

        /// Threat model P12: an fdinfo entry without the close-on-exec flag,
        /// or without readable flags, fails the check.
        #[test]
        fn p12_the_launcher_refuses_an_fdinfo_entry_without_close_on_exec() {
            for info_text in [None, Some("pos:\t0\n")] {
                let listing = tempfile::tempdir().unwrap();
                let info = tempfile::tempdir().unwrap();
                let (handle, fd) = open_listing(listing.path());
                list(listing.path(), fd);
                match info_text {
                    None => fdinfo(info.path(), fd, OFlags::RDONLY),
                    Some(t) => std::fs::write(info.path().join(fd.to_string()), t).unwrap(),
                }
                let got = confirm_sealed(handle, info.path());
                let want = HostText::DescriptorInheritable { fd }.to_string();
                assert_eq!(got, Err(want), "{info_text:?}");
            }
        }
    }
}

#[cfg(all(test, unix))]
mod busy_tests {
    use std::io::{Error, ErrorKind, Result};
    use std::time::Duration;

    use super::retry_busy;

    /// The error a start of a file open for writing gets from the kernel.
    fn busy() -> Error {
        Error::from_raw_os_error(rustix::io::Errno::TXTBSY.raw_os_error())
    }

    /// Run [`retry_busy`] over `outcomes` in turn, then success. Returns its result, the
    /// calls made and the waits asked for, in milliseconds; nothing sleeps.
    fn run(outcomes: &[fn() -> Error]) -> (Result<()>, usize, Vec<(u32, u128)>) {
        let mut calls = 0;
        let mut waits = Vec::new();
        let got = retry_busy(
            |attempt, wait: Duration| waits.push((attempt, wait.as_millis())),
            || {
                calls += 1;
                outcomes.get(calls - 1).map_or(Ok(()), |e| Err(e()))
            },
        );
        (got, calls, waits)
    }

    #[test]
    fn a_busy_file_is_tried_again_until_it_starts() {
        let (got, calls, waits) = run(&[busy, busy]);
        assert!(got.is_ok());
        assert_eq!(calls, 3);
        assert_eq!(waits, [(1, 10), (2, 20)]);
    }

    /// Six tries, with a wait that starts at 10 ms and doubles after each of the first five,
    /// and none after the last: 310 ms of waits in all.
    #[test]
    fn a_file_that_stays_busy_fails_after_the_sixth_try() {
        let (got, calls, waits) = run(&[busy as fn() -> Error; 10]);
        assert_eq!(got.unwrap_err().kind(), ErrorKind::ExecutableFileBusy);
        assert_eq!(calls, 6);
        assert_eq!(waits, [(1, 10), (2, 20), (3, 40), (4, 80), (5, 160)]);
    }

    #[test]
    fn another_failure_is_not_tried_again() {
        let (got, calls, waits) = run(&[|| Error::from(ErrorKind::NotFound)]);
        assert_eq!(got.unwrap_err().kind(), ErrorKind::NotFound);
        assert_eq!(calls, 1);
        assert!(waits.is_empty(), "{waits:?}");
    }
}

#[cfg(test)]
#[cfg(unix)]
mod parse_tests {
    use std::ffi::OsString;

    use super::parse;

    fn line(middle: &[&str]) -> Vec<OsString> {
        let mut v: Vec<OsString> = ["cpu=1", "nofile=2", "fsize=3", "data=4", "sweep=5"]
            .iter()
            .map(OsString::from)
            .collect();
        v.extend(middle.iter().map(OsString::from));
        v.extend(["--", "/bin/tool", "x"].iter().map(OsString::from));
        v
    }

    #[test]
    fn arg0_is_optional_and_carried_into_the_plan() {
        assert_eq!(parse(&line(&[])).unwrap().arg0, None);
        let plan = parse(&line(&["arg0=git"])).unwrap();
        assert_eq!(plan.arg0, Some(OsString::from("git")));
        assert_eq!(plan.program, std::path::PathBuf::from("/bin/tool"));
        assert_eq!(plan.args, [OsString::from("x")]);
    }

    #[test]
    fn a_malformed_arg0_is_refused() {
        for bad in ["arg0=", "arg0=a/b", "arg0"] {
            assert!(parse(&line(&[bad])).is_err(), "{bad}");
        }
        // Two arg0 elements: the second is not the separator.
        assert!(parse(&line(&["arg0=a", "arg0=b"])).is_err());
    }

    /// Only an absolute interpreter on the `#!` line that does not exist is a failed start.
    #[rstest::rstest]
    #[case::missing("#!/nonexistent/python3\n", true)]
    #[case::missing_after_a_space("#! /nonexistent/python3 -u\n", true)]
    #[case::present("#!/bin/sh\n", false)]
    #[case::present_with_an_argument("#!/usr/bin/env python3\n", false)]
    #[case::relative("#!python3\n", false)]
    #[case::no_line("print('hi')\n", false)]
    #[case::empty_line("#!\n", false)]
    fn a_missing_interpreter_is_found_before_the_start(#[case] head: &str, #[case] missing: bool) {
        let dir = tempfile::tempdir().unwrap();
        let program = dir.path().join("plugin");
        std::fs::write(&program, head).unwrap();
        for rules in [super::LINUX_SHEBANG, super::MACOS_SHEBANG] {
            assert_eq!(
                super::missing_interpreter_by(&program, rules).is_some(),
                missing,
                "{head:?} under {rules:?}"
            );
        }
    }

    /// The name that each system's `exec` looks up for a `#!` line, or `None` where the
    /// system's choice is not certain and the launcher decides.
    #[rstest::rstest]
    #[case::hash_ends_the_line_on_macos_only(
        "#!/bin/sh#comment\n",
        Some("/bin/sh#comment"),
        Some("/bin/sh")
    )]
    #[case::no_end_of_line("#!/bin/sh", None, None)]
    #[case::a_nul_byte("#!/bin/sh\0x\n", None, None)]
    #[case::only_a_comment_on_macos("#! #x\n", Some("#x"), None)]
    #[case::tab_separated("#!\t/bin/sh\t-e\n", Some("/bin/sh"), Some("/bin/sh"))]
    fn each_system_reads_the_shebang_line_by_its_own_rules(
        #[case] head: &str,
        #[case] linux: Option<&str>,
        #[case] macos: Option<&str>,
    ) {
        let named = |rules| {
            super::shebang_interpreter(head.as_bytes(), rules)
                .map(|name| std::str::from_utf8(name).unwrap().to_owned())
        };
        assert_eq!(named(super::LINUX_SHEBANG).as_deref(), linux, "Linux");
        assert_eq!(named(super::MACOS_SHEBANG).as_deref(), macos, "macOS");
    }

    /// A line that ends after Linux's 256 bytes and within macOS's 512: Linux may cut the name
    /// short or refuse the line, so the host leaves it to the launcher there, and macOS reads
    /// the whole name.
    #[test]
    fn a_line_longer_than_the_linux_window_is_read_whole_on_macos_only() {
        let name = format!("/{}/sh", "d".repeat(300));
        let head = format!("#!{name}\n");
        assert_eq!(
            super::shebang_interpreter(head.as_bytes(), super::LINUX_SHEBANG),
            None
        );
        assert_eq!(
            super::shebang_interpreter(head.as_bytes(), super::MACOS_SHEBANG),
            Some(name.as_bytes())
        );
    }

    /// The message names the missing interpreter by its file name, not by its directory.
    #[test]
    fn a_missing_interpreter_is_named_without_its_directory() {
        let dir = tempfile::tempdir().unwrap();
        let interpreter = dir.path().join("venv/bin/python3");
        let program = dir.path().join("plugin");
        std::fs::write(&program, format!("#!{}\n", interpreter.display())).unwrap();
        let detail = super::missing_interpreter_by(&program, super::LINUX_SHEBANG).unwrap();
        assert!(detail.contains("<external>/python3"), "{detail}");
        assert!(!detail.contains(&*dir.path().to_string_lossy()), "{detail}");
    }

    /// An interpreter path of more than 254 bytes that exists: `/bin/sh` under a deep
    /// directory of `dir`.
    fn long_sh(dir: &std::path::Path) -> std::io::Result<std::path::PathBuf> {
        let deep = (0..5).fold(dir.to_path_buf(), |p, i| {
            p.join(format!("{i}{}", "d".repeat(60)))
        });
        std::fs::create_dir_all(&deep)?;
        let sh = deep.join("sh");
        std::os::unix::fs::symlink("/bin/sh", &sh)?;
        assert!(sh.as_os_str().len() > 254);
        Ok(sh)
    }

    /// Run `program` as the launcher's `exec` does, trying again while another test's child
    /// still holds it open for writing.
    fn exec(program: &std::path::Path) -> std::io::Result<std::process::Output> {
        let mut tries = 0;
        loop {
            match slopvac_fs::fork_fence::output(&mut std::process::Command::new(program)) {
                Err(e) if e.kind() == std::io::ErrorKind::ExecutableFileBusy && tries < 50 => {
                    tries += 1;
                    std::thread::sleep(std::time::Duration::from_millis(20));
                }
                other => return other,
            }
        }
    }

    /// On the running system, the check refuses a program only when `exec` fails to find its
    /// interpreter, and never one that `exec` runs: a `#` after the interpreter, which ends the
    /// line on macOS, and a complete interpreter path longer than Linux's window.
    #[rstest::rstest]
    #[case::hash_after_the_interpreter("hash")]
    #[case::long_interpreter_path("long")]
    #[case::missing_interpreter("missing")]
    fn the_check_refuses_only_what_exec_cannot_find(#[case] shape: &str) {
        use std::os::unix::fs::PermissionsExt as _;
        let dir = tempfile::tempdir().unwrap();
        let program = dir.path().join("plugin");
        let first = match shape {
            "hash" => "#!/bin/sh#comment".to_owned(),
            "long" => format!("#!{}", long_sh(dir.path()).unwrap().display()),
            _ => "#!/nonexistent/sh".to_owned(),
        };
        std::fs::write(&program, format!("{first}\necho started\n")).unwrap();
        std::fs::set_permissions(&program, std::fs::Permissions::from_mode(0o755)).unwrap();
        let refused = super::missing_interpreter(&program).is_some();
        let ran = exec(&program);
        let started =
            matches!(&ran, Ok(out) if String::from_utf8_lossy(&out.stdout).contains("started"));
        let not_found = matches!(&ran, Err(e) if e.kind() == std::io::ErrorKind::NotFound);
        assert!(
            !refused || not_found,
            "{first:?}: refused, but exec gave {ran:?}"
        );
        assert!(
            !(refused && started),
            "{first:?} runs, but the check refused it"
        );
        if shape == "missing" {
            assert!(refused, "{first:?}: exec gave {ran:?}");
        }
        if cfg!(target_os = "macos") && shape != "missing" {
            assert!(started, "{first:?} does not run on macOS: {ran:?}");
        }
    }
}
