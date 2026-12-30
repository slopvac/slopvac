//! Parse, resolve global settings and dispatch.

use std::ffi::OsString;
use std::path::{Path, PathBuf};
use std::process::ExitCode;

use clap::ArgMatches;
use slopvac_config::UpgradeHelp;
use slopvac_plugins::granted::RedactingWriter;
use slopvac_report::Format;

use crate::cli;
use crate::cli_messages::IoMessage;
use crate::color::{self, ColorChoice};
use crate::engine::{
    EngineLinter, LintRequest, Linter, destination_probe, probe, unreadable_probe,
};
use crate::env::Env;
use crate::errors::CliError;
use crate::preflight::{self, Preflight};
use crate::{
    exit, generate, init, inspect, lint_settings, logging, offline, output, owners, report,
    report_dispatch, stdin, workflow_stderr,
};

/// Settings every command shares, resolved once.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Globals {
    /// Offline mode is on.
    pub offline: bool,
    /// Colour output is on.
    pub color: bool,
}

/// Resolve the shared settings from parsed arguments and the environment.
///
/// The flags are global, so they count before or after the subcommand.
#[must_use]
pub fn resolve_globals(matches: &ArgMatches, env: &dyn Env) -> Globals {
    resolve_globals_with(matches, env, None)
}

/// Like [`resolve_globals`], with the project `[network] offline` value.
#[must_use]
pub fn resolve_globals_with(
    matches: &ArgMatches,
    env: &dyn Env,
    config_offline: Option<bool>,
) -> Globals {
    let flag = if matches.get_flag("no-color") {
        Some(ColorChoice::Never)
    } else {
        matches
            .get_one::<String>("color")
            .and_then(|v| ColorChoice::parse(v))
    };
    Globals {
        offline: offline::resolve(matches.get_flag("offline"), env, config_offline),
        color: color::resolve(flag, env),
    }
}

/// Read the colour flags from raw arguments, for output printed before parsing succeeds.
fn scan_color_flag(args: &[OsString]) -> Option<ColorChoice> {
    let mut choice = None;
    let mut iter = args.iter().skip(1).filter_map(|a| a.to_str());
    while let Some(arg) = iter.next() {
        if arg == "--no-color" {
            choice = Some(ColorChoice::Never);
        } else if arg == "--color" {
            choice = iter.next().and_then(ColorChoice::parse).or(choice);
        } else if let Some(value) = arg.strip_prefix("--color=") {
            choice = ColorChoice::parse(value).or(choice);
        }
    }
    choice
}

/// Run the CLI with the given arguments and environment, writing to the real stdout.
pub fn main_with<I, T>(args: I, env: &dyn Env) -> ExitCode
where
    I: IntoIterator<Item = T>,
    T: Into<OsString>,
{
    // Not locked for the whole run: `slopvac lsp` writes from its own thread, which would
    // wait forever on a lock held here.
    main_with_stdout(args, env, &mut std::io::stdout())
}

/// Like [`main_with`], with the standard output stream supplied by the caller.
pub fn main_with_stdout<I, T>(args: I, env: &dyn Env, out: &mut dyn std::io::Write) -> ExitCode
where
    I: IntoIterator<Item = T>,
    T: Into<OsString>,
{
    // Not a held lock: a log event from another thread, such as a plugin's standard error
    // reader, would wait on it until the run ends.
    main_with_io(args, env, out, &mut std::io::stderr())
}

/// Like [`main_with`], with both output streams supplied by the caller.
pub fn main_with_io<I, T>(
    args: I,
    env: &dyn Env,
    out: &mut dyn std::io::Write,
    err_out: &mut dyn std::io::Write,
) -> ExitCode
where
    I: IntoIterator<Item = T>,
    T: Into<OsString>,
{
    // The one choke point of the run's standard streams: every byte of both passes through a
    // redactor of the values granted to plugins (config.md, section 1.3.1). A command writes
    // only to `out` and `err_out`.
    let mut out = RedactingWriter::new(out);
    // Under GitHub Actions each stderr line is escaped for the job log (TM-13), and the escaped
    // bytes are redacted again ([`workflow_stderr::escaped`]). The escaper drops at the end of
    // the run and writes a last line that has no newline.
    if workflow_stderr::enabled(env) {
        let mut escaped = workflow_stderr::escaped(err_out);
        run_io(args, env, &mut out, &mut escaped)
    } else {
        run_io(args, env, &mut out, &mut RedactingWriter::new(err_out))
    }
}

fn run_io<I, T>(
    args: I,
    env: &dyn Env,
    out: &mut dyn std::io::Write,
    err_out: &mut dyn std::io::Write,
) -> ExitCode
where
    I: IntoIterator<Item = T>,
    T: Into<OsString>,
{
    let tree = cli::command();
    let args: Vec<OsString> = args.into_iter().map(Into::into).collect();
    let cwd = std::env::current_dir().unwrap_or_default();
    // `--version --json` is read before the default `lint` command is inserted. Every other
    // invocation parses once, before any config is read: a usage error, a help request and
    // the `--explain-config` refusals must not depend on `slopvac.toml`.
    let invocation = match version_json_offline_flag(&args) {
        Some(flag) => Invocation::VersionJson { offline_flag: flag },
        None => match parse_args(tree, args, env, err_out) {
            Ok(invocation) => invocation,
            Err(code) => return exit::code(code),
        },
    };
    let out_check = match early_refusals(&invocation, &cwd) {
        Ok(out_check) => out_check,
        Err(err) => {
            let _ = writeln!(err_out, "{err}");
            return exit::code(exit::INCOMPLETE);
        }
    };
    // A consent change in CI is refused before any project file is read.
    if let Invocation::Parsed(matches) = &invocation
        && let Some(err) = report::consent::ci_refusal(matches, env)
    {
        let _ = writeln!(err_out, "{err}");
        return exit::code(exit::INCOMPLETE);
    }
    // A scope that cannot be resolved refuses the run before the config is read and before
    // any path can deliver a report, as in 2.x. It is resolved once and handed to `lint`.
    let diff_scope = match early_diff_scope(&invocation, &cwd) {
        Ok(scope) => scope,
        Err(err) => return finish_failed(&err, err_out),
    };
    // One resolution of the configuration for the working directory (config.md, section 2.2).
    let preflight = Preflight::run(
        invocation.preflight_mode(),
        &cwd,
        invocation.explicit_config(),
        crate::upgrade_help::lookup(env, &cwd),
    );
    let refusal = preflight.refusal(&cwd);
    // `lint` reports the failure in its own form, so `--format json` still prints the report.
    if let Some(err) = &refusal
        && !invocation.is_lint()
    {
        // The run stops with exit 2 either way. A stderr that cannot take the line has no
        // other place to report to, so a failed write changes nothing.
        let _ = writeln!(err_out, "{err}");
        // A `plugins` command with `--format json` prints its document of the failure too.
        if let Invocation::Parsed(matches) = &invocation {
            plugins_json_refusal(matches, err, out, err_out);
        }
        return exit::code(exit::INCOMPLETE);
    }
    let network = preflight.network();
    let config_offline = network.offline.then_some(true);
    let matches = match invocation {
        Invocation::VersionJson { offline_flag } => {
            let rt = update_runtime(
                env,
                offline::resolve(offline_flag, env, config_offline),
                network.update_check,
            );
            return match write_stdout(
                out,
                slopvac_update::command::version_json(&rt, &crate::versions::supported())
                    .as_bytes(),
            ) {
                Ok(code) => exit::code(code),
                Err(failure) => {
                    let _ = writeln!(err_out, "{failure}");
                    exit::code(exit::INCOMPLETE)
                }
            };
        }
        Invocation::Parsed(matches) => matches,
        // Help and version text skip the preflight.
        Invocation::Display(text) => {
            return match write_stdout(out, text.as_bytes()) {
                Ok(code) => exit::code(code),
                Err(failure) => {
                    let _ = writeln!(err_out, "{failure}");
                    exit::code(exit::INCOMPLETE)
                }
            };
        }
    };
    let globals = resolve_globals_with(&matches, env, config_offline);
    logging::init(env, globals.color, workflow_stderr::enabled(env));
    tracing::debug!(
        offline = globals.offline,
        color = globals.color,
        "resolved globals"
    );
    let offline = globals.offline;
    let context = Context {
        preflight: &preflight,
        refusal,
        diff_scope,
        out_check,
        lint_network: RunNetwork::default(),
    };
    match dispatch(&matches, globals, &context, env, out, err_out) {
        Ok(code) => {
            if let Some((command, _)) = matches.subcommand() {
                let rt = after_run_update(&context, env, offline, network);
                crate::update_notice::emit(&rt, command, err_out);
            }
            exit::code(code)
        }
        Err(err) => finish_failed(&err, err_out),
    }
}

/// The update runtime of the notice after a command, offline and checking as follows: the policy of
/// the participating configs for a `lint` or `genre` run (config.md, section 1.3.5), else `offline`
/// and the preflight's `network`. A `lint` or `genre` run that ended before it found that policy,
/// such as one whose `--config` does not load, is offline and checks nothing. `review` shows no
/// update notice (`update_notice::COMMANDS`), so it needs no policy here.
fn after_run_update(
    context: &Context<'_>,
    env: &dyn Env,
    offline: bool,
    network: preflight::Network,
) -> slopvac_update::command::Runtime {
    let (offline, update_check) = match context.lint_network.get() {
        Some(run) => (offline || run.offline, run.update_check),
        None if context.preflight.per_input() => (true, Some(false)),
        None => (offline, network.update_check),
    };
    update_runtime(env, offline, update_check)
}

/// End a run whose command failed: print the error on `err_out` and exit 2.
fn finish_failed(err: &CliError, err_out: &mut dyn std::io::Write) -> ExitCode {
    let _ = writeln!(err_out, "{err}");
    exit::code(exit::INCOMPLETE)
}

/// What the arguments ask for, decided before any config is read.
enum Invocation {
    /// `--version --json`, which needs the network settings to report the update state.
    VersionJson { offline_flag: bool },
    /// Any other invocation, parsed once.
    Parsed(ArgMatches),
    /// Help or version text from the parser. It skips the preflight.
    Display(String),
}

impl Invocation {
    /// How the invocation treats the preflight. `--version --json` stops on a config that does
    /// not resolve, because its update state depends on `update_check`.
    fn preflight_mode(&self) -> preflight::Mode {
        match self {
            Self::VersionJson { .. } => preflight::Mode::Strict,
            Self::Display(_) => preflight::Mode::Skip,
            Self::Parsed(m) => preflight::Mode::of(m),
        }
    }

    /// The `--config` value of the command.
    fn explicit_config(&self) -> Option<PathBuf> {
        match self {
            Self::Parsed(m) => preflight::explicit(m),
            Self::VersionJson { .. } | Self::Display(_) => None,
        }
    }

    /// Whether this runs `slopvac lint`, given or inserted as the default command.
    fn is_lint(&self) -> bool {
        matches!(self, Self::Parsed(m) if m.subcommand_name() == Some("lint"))
    }
}

/// What the preflight hands to the command.
struct Context<'a> {
    /// The resolution, with its network settings.
    preflight: &'a Preflight,
    /// The failure that stops `lint`, which reports it in its own form.
    refusal: Option<CliError>,
    /// The changed-line scope of a `lint` run, resolved before the preflight.
    diff_scope: Option<crate::diff_scope::Scope>,
    /// The early `--out` probe, made only for a `lint` run with a removed option.
    out_check: Option<Result<(), OutRefusal>>,
    /// The network policy that a `lint` or `genre` run found in the configs of its inputs, for the
    /// update check after it (config.md, section 1.3.5).
    lint_network: RunNetwork,
}

/// Where a `lint` run leaves the network policy of its participating configs.
type RunNetwork = std::rc::Rc<std::cell::Cell<Option<preflight::Network>>>;

/// What `lint` takes from the run before it starts.
struct Resolved {
    /// Offline mode is on.
    offline: bool,
    /// The changed-line scope, if the command line asks for one.
    diff_scope: Option<crate::diff_scope::Scope>,
    /// The help of a refusal for a file newer than this build.
    upgrade: UpgradeHelp,
    /// The mode of standard input: `--mode`, else the `mode` of the root config, else prose.
    /// A named or walked input takes the `mode` of its own config instead.
    mode: lint_settings::RunMode,
    /// Where the run leaves the network policy of its participating configs.
    network: RunNetwork,
    /// `--stdin-filename`, resolved once for the run ([`stdin::identity`]).
    stdin_identity: Option<stdin::Identity>,
}

/// The changed-line scope of a `lint` invocation that asks for one, resolved from `cwd`.
///
/// `None` for any other invocation, and for `--explain-config`, which reads no input. The
/// `--stdin` options that a scope conflicts with are a usage error, and that comes first.
fn early_diff_scope(
    invocation: &Invocation,
    cwd: &Path,
) -> Result<Option<crate::diff_scope::Scope>, CliError> {
    let Invocation::Parsed(matches) = invocation else {
        return Ok(None);
    };
    let Some(("lint", m)) = matches.subcommand() else {
        return Ok(None);
    };
    if m.get_flag("explain-config") {
        return Ok(None);
    }
    if m.get_flag("stdin") {
        stdin::check(m)?;
    }
    crate::diff_scope::resolve(m, cwd)
}

/// Parse the arguments. On a usage error, print it and return the exit code. Help and version
/// text come back unprinted.
fn parse_args(
    tree: clap::Command,
    args: Vec<OsString>,
    env: &dyn Env,
    err_out: &mut dyn std::io::Write,
) -> Result<Invocation, u8> {
    if let Some((command, option)) = cli::removed_command_option(&args, &tree) {
        let _ = writeln!(
            err_out,
            "{}",
            IoMessage::removed_command_option(command, &option)
        );
        return Err(exit::INCOMPLETE);
    }
    let args = cli::insert_default_command(args, &tree);
    let early_color = color::resolve(scan_color_flag(&args), env);
    let tree = tree.color(if early_color {
        clap::ColorChoice::Always
    } else {
        clap::ColorChoice::Never
    });
    // `report` takes text that may be a pasted secret, and clap echoes the value it rejects.
    let is_report = args.iter().skip(1).any(|a| a == "report");
    match tree.try_get_matches_from(args) {
        Ok(m) => Ok(Invocation::Parsed(m)),
        Err(err) if err.use_stderr() && is_report => {
            let sentence = IoMessage::UsageReportInvalid {
                kind: format!("{:?}", err.kind()),
            };
            let _ = writeln!(err_out, "{}", IoMessage::usage(&sentence));
            Err(exit::INCOMPLETE)
        }
        Err(err) if err.use_stderr() => {
            let styled = err.render();
            let text = if early_color {
                styled.ansi().to_string()
            } else {
                styled.to_string()
            };
            let _ = write!(err_out, "{}", text.replacen("error:", "error[usage]:", 1));
            Err(exit::INCOMPLETE)
        }
        Err(err) => {
            let styled = err.render();
            let text = if early_color {
                styled.ansi().to_string()
            } else {
                styled.to_string()
            };
            Ok(Invocation::Display(text))
        }
    }
}

fn dispatch(
    matches: &ArgMatches,
    globals: Globals,
    context: &Context<'_>,
    env: &dyn Env,
    out: &mut dyn std::io::Write,
    err_out: &mut dyn std::io::Write,
) -> Result<u8, CliError> {
    match matches.subcommand() {
        Some(("self", m)) => {
            let rt = update_runtime(
                env,
                globals.offline,
                context.preflight.network().update_check,
            );
            let text = slopvac_update::command::run(m, &rt)
                .map_err(|f| CliError::from_text(f.code, f.message))?;
            write_stdout(out, text.as_bytes())
        }
        Some(("lint", m)) => lint(m, context, env, globals, out, err_out),
        Some(("lsp", m)) => lsp(m).map(|exit| match exit {
            slopvac_lsp::Exit::AfterShutdown => exit::PASS,
            // LSP says `exit` without `shutdown` ends the process with status 1.
            slopvac_lsp::Exit::WithoutShutdown => exit::GATE_FAILED,
        }),
        Some(("migrate", m)) => migrate(m, env, out),
        Some(("report", m)) => {
            if let Some(("consent", consent)) = m.subcommand() {
                let clock = || {
                    std::time::SystemTime::now()
                        .duration_since(std::time::UNIX_EPOCH)
                        .ok()
                        .map(|d| d.as_secs())
                };
                report::consent::run(consent, env, &clock, out)
            } else {
                let opener = report::github::SystemOpener;
                let cwd = std::env::current_dir().unwrap_or_default();
                // `gh` must lie outside the project: the root of the resolved config, or the
                // working directory when none resolves.
                let root = if let Some(Ok(Some(config))) = context.preflight.outcome() {
                    config.root.clone()
                } else {
                    cwd.clone()
                };
                let gh = report::gh::SystemGh::find(None, &root, report::gh::GH_TIMEOUT);
                let clock = || {
                    std::time::SystemTime::now()
                        .duration_since(std::time::UNIX_EPOCH)
                        .ok()
                        .map(|d| d.as_secs())
                };
                report_dispatch::run(
                    m,
                    context.preflight,
                    env,
                    report_dispatch::Parts {
                        offline_flag: globals.offline,
                        cwd,
                        opener: &opener,
                        gh: &gh,
                        channel: report::unattended::Channel::of(env!("CARGO_PKG_VERSION")),
                        clock: &clock,
                    },
                    out,
                    err_out,
                )
            }
        }
        Some(("completions", m)) => {
            let shell = *m
                .get_one::<clap_complete::Shell>("shell")
                .expect("required");
            write_stdout(out, &generate::completions(shell))
        }
        Some(("init", m)) => init::run(m, out),
        Some(("rules", m)) => inspect::rules(m, out, err_out),
        Some(("explain", m)) => inspect::explain(m, out, err_out),
        Some(("terms", m)) => owners::terms(m, context.preflight.upgrade(), out, err_out),
        Some(("genre", m)) => owners::genre(m, &context.lint_network, out, err_out),
        Some(("validate", m)) => owners::validate(m, context.preflight.upgrade(), out),
        Some(("setup", m)) => owners::setup(m, globals.offline, env, out, err_out),
        Some(("prime", m)) => {
            owners::prime(m, strict_config(context.preflight).as_deref(), env, out)
        }
        Some(("review", m)) => owners::review(
            m,
            (globals.offline, context.preflight.upgrade()),
            env,
            out,
            err_out,
        ),
        Some(("claims", m)) => owners::claims(m, out),
        Some(("man", m)) => man(m, out),
        Some(("plugins", m)) => plugins(m, globals.offline, context.preflight, env, out, err_out),
        Some(("doctor", m)) => doctor(matches, m, context.preflight, env, out),
        Some(("cli-reference", _)) => write_stdout(
            out,
            generate::markdown_reference(&cli::command()).as_bytes(),
        ),
        Some(("onboard", _)) => write_stdout(out, crate::onboard::output().as_bytes()),
        Some(("reference", m)) => crate::reference::run(m, out, err_out),
        Some((name, _)) => Err(not_wired(name)),
        None => {
            let mut cmd = cli::command();
            write_stdout(out, cmd.render_help().to_string().as_bytes())
        }
    }
}

/// The refusal of a command that is in the tree but not available yet. The plugins catalog
/// declares the code and the text once.
fn not_wired(command: &str) -> CliError {
    let err = slopvac_plugins::RunError::NotWired {
        command: command.to_owned(),
    };
    CliError::from_coded(&err)
}

/// A failure to set up `slopvac plugins` before any subcommand runs, as the plugins catalog
/// words it. The detail names a variable or a directory role and never a value.
fn plugins_setup_failed(detail: &str) -> CliError {
    let err = slopvac_plugins::RunError::setup_failed(detail);
    CliError::from_coded(&err)
}

/// The directories of `slopvac plugins`: the plugin store is the per-user data directory and
/// the trust store sits in the state directory (doctor.md, "Directories").
pub(crate) fn plugin_dirs(env: &dyn Env, root: PathBuf) -> Result<slopvac_plugins::Dirs, CliError> {
    let dir = |kind| {
        crate::env::user_dir(env, kind)
            .map(|d| d.path)
            .map_err(|e| plugins_setup_failed(&IoMessage::dir_failed(&e)))
    };
    let store = dir(slopvac_fs::DirKind::Data)?;
    let state = dir(slopvac_fs::DirKind::State)?;
    Ok(slopvac_plugins::Dirs::new(root, store, state))
}

/// The managed Python environments of the plugins (threat model section 6.6, plugins.md section
/// 2): the store that `sync` builds them into and that `trust` and every spawn read, and the uv
/// that builds them. Every command that syncs, trusts, loads or runs a plugin takes them from
/// here, so none can miss the environment of a Python plugin.
pub(crate) struct PythonEnvs {
    store: slopvac_plugins::pyenv::EnvStore,
    /// uv from a trusted `PATH` directory, or `None`: a sync of a Python plugin then fails.
    uv: Option<PathBuf>,
    /// Where uv keeps its managed interpreters.
    python_install_dir: PathBuf,
}

/// The directory of the environment store, inside the plugin store's data directory.
const PYTHON_ENVS_DIR: &str = "pyenvs";

impl PythonEnvs {
    /// The environments of `dirs`. uv comes from a trusted directory of `PATH` outside the
    /// project ([`slopvac_fs::find_trusted`]). Its interpreters are where uv keeps them: an
    /// absolute `UV_PYTHON_INSTALL_DIR`, else `uv/python` in the per-user data directory, beside
    /// slopvac's own.
    pub(crate) fn new(env: &dyn Env, dirs: &slopvac_plugins::Dirs) -> Self {
        let search = env.var_os("PATH");
        let uv = slopvac_fs::find_trusted("uv", search.as_deref(), &dirs.project_root);
        let data_home = dirs.data_dir.parent().unwrap_or(&dirs.data_dir);
        let python_install_dir = env
            .var_os("UV_PYTHON_INSTALL_DIR")
            .map(PathBuf::from)
            .filter(|dir| dir.is_absolute())
            .unwrap_or_else(|| data_home.join("uv").join("python"));
        Self {
            store: slopvac_plugins::pyenv::EnvStore::open(
                dirs.data_dir.join(PYTHON_ENVS_DIR),
                &dirs.project_root,
            ),
            uv,
            python_install_dir,
        }
    }

    /// The store of the environments.
    pub(crate) fn store(&self) -> &slopvac_plugins::pyenv::EnvStore {
        &self.store
    }

    /// What `sync` builds with, selecting each plugin's runtime through `manifests`.
    pub(crate) fn build<'a>(
        &'a self,
        manifests: &'a dyn slopvac_plugins::pyenv::ManifestReader,
    ) -> slopvac_plugins::sync::PythonBuild<'a> {
        slopvac_plugins::sync::PythonBuild {
            envs: &self.store,
            uv: self.uv.as_deref(),
            python_install_dir: &self.python_install_dir,
            manifests,
        }
    }
}

/// A `[[plugins]]` entry that the config accepts but the plugins group cannot use. The message
/// is the sentence from the plugins catalog, which names the entry and never a value. The
/// code is the config's own, `config-invalid-value`, as contract ruled on the pull request.
pub(crate) fn plugin_config_invalid(message: String) -> CliError {
    CliError::from_text(slopvac_config::Code::InvalidValue.as_str(), message)
}

/// `slopvac plugins`: build the runner from the environment and the resolved project config,
/// then run the subcommand the library selects. Notices that the run raised go to `err_out`.
/// `offline` is the resolved offline mode, which the preflight's config is part of.
fn plugins(
    m: &ArgMatches,
    offline: bool,
    preflight: &Preflight,
    env: &dyn Env,
    out: &mut dyn std::io::Write,
    err_out: &mut dyn std::io::Write,
) -> Result<u8, CliError> {
    // Refusals that need no store come first, so a damaged store cannot hide them.
    if let Err(e) = slopvac_plugins::preflight(m) {
        return json_failure(m, Err(CliError::from_coded(&e)), out);
    }
    // Authoring reads a plugin in place and needs no store, config or network.
    if crate::plugin_author::handles(m) {
        return crate::plugin_author::run(m, out);
    }
    let cwd = match std::env::current_dir() {
        Ok(cwd) => cwd,
        Err(e) => return json_failure(m, Err(plugins_setup_failed(&e.kind().to_string())), out),
    };
    // Publish reads a plugin in place too, with the trust store. The project config gives it
    // only the project root, where no credential helper may run from, and offline mode. Both
    // come from the one read of the strict preflight: a second read could find another config,
    // or none, and move the root that keeps helpers out.
    if m.subcommand_name() == Some("publish") {
        let config = strict_config(preflight);
        let mut printed = false;
        let at = crate::plugin_author::Publish {
            offline,
            json: json_wanted(m).then_some(&mut printed),
        };
        let ran =
            crate::plugin_author::run_publish(m, at, env, &cwd, config.as_deref(), out, err_out);
        if printed {
            return ran;
        }
        return json_failure(m, ran, out);
    }
    let presets = crate::lint_settings::presets();
    let config = slopvac_config::Discovery::new(presets)
        .nearest(&cwd)
        .map_err(|e| crate::engine::config_error(&e, &cwd));
    let mut printed = false;
    let ran = config.and_then(|config| {
        plugins_in(
            m,
            offline,
            env,
            &cwd,
            config.as_deref(),
            out,
            err_out,
            &mut printed,
        )
    });
    if printed {
        return ran;
    }
    json_failure(m, ran, out)
}

/// `slopvac --offline plugins <args>` in `cwd`, with `env` as the process environment, for a
/// unit test that syncs and trusts the plugins of a project as a user would, through the
/// production commands, without the process's working directory.
#[cfg(test)]
pub(crate) fn plugins_in_dir(args: &[&str], env: &dyn Env, cwd: &std::path::Path) -> u8 {
    let command_line = ["slopvac", "--offline", "plugins"]
        .into_iter()
        .chain(args.iter().copied());
    let matches = crate::cli::command()
        .try_get_matches_from(command_line)
        .expect("the arguments parse");
    let Some(("plugins", m)) = matches.subcommand() else {
        unreachable!("the arguments select `plugins`");
    };
    let config = slopvac_config::Discovery::new(crate::lint_settings::presets())
        .nearest(cwd)
        .expect("the project config loads");
    let (mut out, mut err_out) = (Vec::new(), Vec::new());
    let mut printed = false;
    let ran = plugins_in(
        m,
        true,
        env,
        cwd,
        config.as_deref(),
        &mut out,
        &mut err_out,
        &mut printed,
    );
    ran.unwrap_or_else(|e| panic!("{e}\n{}", String::from_utf8_lossy(&err_out)))
}

/// Whether the subcommand of `plugins` that `m` selects prints the JSON document (plugins.md,
/// section 8.1). Only the subcommands of `JSON_COMMANDS` declare `--format`.
fn json_wanted(m: &ArgMatches) -> bool {
    m.subcommand().is_some_and(|(name, sub)| {
        slopvac_plugins::JSON_COMMANDS.contains(&name)
            && crate::output::format_value(sub) == Some("json")
    })
}

/// `ran`, after the document of a `--format json` run that stopped before the library ran the
/// command, such as on a config that the group cannot use. The library prints the document of
/// every failure after that point.
fn json_failure(
    m: &ArgMatches,
    ran: Result<u8, CliError>,
    out: &mut dyn std::io::Write,
) -> Result<u8, CliError> {
    let Err(e) = ran else {
        return ran;
    };
    write_json_failure(m, &e, out)?;
    Err(e)
}

/// The document of the preflight refusal `err` when `matches` runs a `plugins` command with
/// `--format json`. The run exits 2 either way, so a document that cannot be written is one more
/// line on stderr.
fn plugins_json_refusal(
    matches: &ArgMatches,
    err: &CliError,
    out: &mut dyn std::io::Write,
    err_out: &mut dyn std::io::Write,
) {
    if let Some(("plugins", m)) = matches.subcommand()
        && let Err(failure) = write_json_failure(m, err, out)
    {
        let _ = writeln!(err_out, "{failure}");
    }
}

/// The document of `e` for the `plugins` subcommand that `m` selects, when it runs with
/// `--format json`. The message passes through the redaction of the binary's error line.
fn write_json_failure(
    m: &ArgMatches,
    e: &CliError,
    out: &mut dyn std::io::Write,
) -> Result<(), CliError> {
    if let Some((name, _)) = m.subcommand()
        && json_wanted(m)
    {
        let message = crate::redact::strip_url_userinfo(&e.message);
        let code = slopvac_model::KebabName::new(e.code)
            .map_err(|v| CliError::from_text(e.code, v.to_string()))?;
        slopvac_plugins::write_failed_json(name, code, message, out)
            .map_err(|w| CliError::from_coded(&w))?;
    }
    Ok(())
}

/// [`plugins`] once the project config around `cwd` is resolved as `config`. `printed` is set
/// once the library has run a `--format json` command, which prints its own document.
#[expect(
    clippy::too_many_arguments,
    reason = "the plugins entry takes the streams and the resolved context as they come"
)]
fn plugins_in(
    m: &ArgMatches,
    offline: bool,
    env: &dyn Env,
    cwd: &std::path::Path,
    config: Option<&slopvac_config::LoadedConfig>,
    out: &mut dyn std::io::Write,
    err_out: &mut dyn std::io::Write,
    printed: &mut bool,
) -> Result<u8, CliError> {
    if let Some(("search", search)) = m.subcommand() {
        let streams = if json_wanted(m) {
            SearchStreams::Json { out, printed }
        } else {
            SearchStreams::Text {
                out,
                notices: err_out,
            }
        };
        return plugin_search(search, offline, env, cwd, config, streams);
    }
    let index_cache = add_index_cache(m, offline, env, config);
    let json = json_wanted(m);
    // The project config of a `plugins` command is its run's root config.
    with_plugin_runner(offline, env, cwd, config, true, |runner, _| {
        let runner = match index_cache {
            Some(Ok(cache)) => &runner.clone().with_index_cache(cache),
            Some(Err(detail)) => &runner.clone().with_index_cache_unavailable(detail),
            None => runner,
        };
        let ran = if json {
            *printed = true;
            slopvac_plugins::run_json(m, runner, out, crate::redact::strip_url_userinfo)
        } else {
            slopvac_plugins::run_with_notices(m, runner, out, err_out)
        };
        ran.map_err(|e| CliError::from_coded(&e))
    })
}

/// The index cache of a `plugins` run that reads the indexes: `plugins add` without `--source`,
/// online. It reads them through the per-user cache, as `plugins search` does, so the rollback
/// floor and the cache fallback hold across runs. Offline it reads no index, and every other
/// subcommand reads none, so neither needs a cache directory. When the directory does not
/// resolve, its error detail goes to the runner: the library reports it only when the add
/// reads an index, after its local checks and the index selection, and never falls back to a
/// scratch cache.
fn add_index_cache(
    m: &ArgMatches,
    offline: bool,
    env: &dyn Env,
    config: Option<&slopvac_config::LoadedConfig>,
) -> Option<Result<slopvac_plugins::index::IndexCache, String>> {
    let Some(("add", add)) = m.subcommand() else {
        return None;
    };
    if add.contains_id("source") || offline::project(offline, env, config) {
        return None;
    }
    Some(index_cache_path(env).map(slopvac_plugins::index::IndexCache::new))
}

/// The project config of `plugins publish` and `prime`: the one that the preflight loaded.
/// Both run in the strict mode ([`preflight::Mode::of`]), so the preflight always ran and a
/// config that did not resolve has already stopped the command.
fn strict_config(preflight: &Preflight) -> Option<std::sync::Arc<slopvac_config::LoadedConfig>> {
    match preflight.outcome() {
        Some(Ok(config)) => config.clone(),
        _ => None,
    }
}

/// The project root of a `slopvac plugins` command run in `cwd`: the root of `config`, the project
/// config around `cwd`, or `cwd` when there is none. `plugins publish` keeps no credential
/// helper from running inside it.
pub(crate) fn project_root(
    cwd: &std::path::Path,
    config: Option<&slopvac_config::LoadedConfig>,
) -> std::path::PathBuf {
    config.map_or_else(|| cwd.to_path_buf(), |c| c.root.clone())
}

/// The directory whose `.slopvac/plugins.lock` pins the `plugins` list of `config`: the
/// [`project_root`], or the root of the extended file above it that a config inheriting its
/// `plugins` list takes them from ([`slopvac_config::LoadedConfig::plugins_root`]).
pub(crate) fn plugins_root(
    cwd: &std::path::Path,
    config: Option<&slopvac_config::LoadedConfig>,
) -> std::path::PathBuf {
    config.map_or_else(
        || cwd.to_path_buf(),
        slopvac_config::LoadedConfig::plugins_root,
    )
}

/// The directory that the path sources of `config`'s `plugins` list are relative to: that of
/// the config file that declares the list (config.md, rule 9), whose provenance names it
/// relative to `root`, the project root. `root` itself when no file declares it.
pub(crate) fn plugins_dir(
    config: Option<&slopvac_config::LoadedConfig>,
    root: &std::path::Path,
) -> std::path::PathBuf {
    config
        .and_then(|c| c.project_setting(&["plugins"]))
        .and_then(|s| s.source.file.as_deref())
        .and_then(|file| std::path::Path::new(file).parent())
        .map_or_else(
            || root.to_path_buf(),
            |dir| config.map_or_else(|| root.to_path_buf(), |c| c.root.join(dir)),
        )
}

/// Build the plugins runner for the project around `cwd` and hand it to `f`, with the loader
/// of installed code plugins. `slopvac plugins` and the model provider of `slopvac review`
/// share it, so both read the same lock, store, trust store, revocations and keys. `config` is
/// the project config the caller resolved, so one run reads its config files once.
pub(crate) fn with_plugin_runner<T>(
    offline: bool,
    env: &dyn Env,
    cwd: &std::path::Path,
    config: Option<&slopvac_config::LoadedConfig>,
    grants_env: bool,
    f: impl FnOnce(
        &slopvac_plugins::Runner<'_>,
        &crate::plugin_loader::InstalledPlugins<'_>,
    ) -> Result<T, CliError>,
) -> Result<T, CliError> {
    use slopvac_plugins::{Runner, oci, sync};
    let root = plugins_root(cwd, config);
    let offline = offline::project(offline, env, config);
    let dirs = plugin_dirs(env, root.clone())?;
    let dirs_state = dirs.state_dir.clone();
    let store_dir = dirs.data_dir.clone();
    let mut configured = Vec::new();
    let declaring_dir = plugins_dir(config, &root);
    if let Some(serde_json::Value::Array(entries)) =
        config.and_then(|c| c.project_value(&["plugins"]))
    {
        for (index, entry) in entries.iter().enumerate() {
            let Some(id) = entry.get("id").and_then(|v| v.as_str()) else {
                continue;
            };
            // An id that is not a valid plugin id stops the run, and so do an invalid range and
            // an invalid source: dropping any of them would let the drift check and `outdated`
            // ignore the entry.
            let plugin =
                slopvac_plugins::config_id(index + 1, id).map_err(plugin_config_invalid)?;
            let text = entry.get("source").and_then(|v| v.as_str()).unwrap_or("");
            let source = slopvac_plugins::config_source(id, text, &root, &declaring_dir)
                .map_err(plugin_config_invalid)?;
            let range = match entry.get("version").and_then(|v| v.as_str()) {
                Some(text) => {
                    Some(slopvac_plugins::config_range(id, text).map_err(plugin_config_invalid)?)
                }
                None => None,
            };
            configured.push(slopvac_plugins::lock::ConfiguredPlugin::new(
                plugin, source, range,
            ));
        }
    }
    let now = utc_now();
    let (policy, revocations, trusted_env) = trust_inputs(env, &dirs_state, &root)?;
    let client = oci::Client::new(&root);
    let network = if offline {
        sync::Network::Offline
    } else {
        sync::Network::Online(&client)
    };
    // CI runs `sync` from the lock only (policies.md, 1.4).
    let ci = env.var("CI").is_some();
    // Only the run's root config grants (config.md, section 1.3.1): the caller says whether
    // `config` is that config.
    let run_root = config
        .filter(|_| grants_env)
        .map(crate::engine::plugin_sets::config_file);
    let allowed = crate::plugin_loader::AllowedNames::of(config, run_root.as_deref()).resolve(env);
    let loader = crate::plugin_loader::InstalledPlugins::new(&root, &store_dir, &policy)
        .with_live_pins(&dirs_state)
        .with_allowed_env(allowed);
    let python = PythonEnvs::new(env, &dirs);
    let manifests = slopvac_plugin_loader::ManifestRuntimes;
    // Only `plugins search` and `plugins add` without `--source` read the index cache. The
    // runner resolves no cache directory, so no other command fails on one; `plugins_in` adds
    // the cache for `add`, and `plugin_search` builds no runner.
    let runner = Runner::new(dirs, network, &policy, &revocations, now)
        .with_configured_plugins(configured)
        .with_indexes(index_specs(config))
        .with_core_version(env!("CARGO_PKG_VERSION"))
        .with_loader(&loader)
        .with_inventory(&loader)
        .with_trusted_env(trusted_env)
        .with_python(python.build(&manifests))
        .with_envs(python.store(), &manifests)
        .with_locked(ci)
        .with_live_pins();
    let runner = match config.and_then(project_config) {
        Some(project) => runner.with_project_config(project),
        None => runner,
    };
    f(&runner, &loader)
}

/// `slopvac plugins search`. It runs no plugin, so it builds no plugin execution policy and
/// reads no trust store: a compiled plugins key that does not parse, or a revocation source
/// that cannot be set up, refuses the default index and still shows the extra indexes
/// (plugin-index.md, section 5.1). The commands that run plugins keep `with_plugin_runner`.
/// The streams of `streams` take the report and, in text mode, the credential helper notices,
/// as they do for the other commands. With no index selected it sets up nothing: no results,
/// no notice, exit 0 (plugin-index.md).
fn plugin_search(
    m: &ArgMatches,
    offline: bool,
    env: &dyn Env,
    cwd: &std::path::Path,
    config: Option<&slopvac_config::LoadedConfig>,
    streams: SearchStreams<'_>,
) -> Result<u8, CliError> {
    use slopvac_plugins::{index, oci, revoke, sync};
    let specs = index_specs(config);
    let index = m.get_one::<String>("index").map(String::as_str);
    let selected =
        slopvac_plugins::select_indexes(&specs, index).map_err(|e| CliError::from_coded(&e))?;
    if selected.is_empty() {
        return match streams {
            SearchStreams::Json { out, printed } => {
                *printed = true;
                slopvac_plugins::write_empty_search_json(out).map_err(|e| CliError::from_coded(&e))
            }
            SearchStreams::Text { .. } => Ok(0),
        };
    }
    let root = config.map_or_else(|| cwd.to_path_buf(), |c| c.root.clone());
    let offline = offline::project(offline, env, config);
    let dirs = plugin_dirs(env, root.clone())?;
    let now = utc_now();
    let revocations = oci::Reference::parse(revoke::DEFAULT_SOURCE)
        .ok()
        .and_then(|source| {
            revoke::Revocations::with_compiled_root(&dirs.state_dir, source, &now).ok()
        });
    let client = oci::Client::new(&root);
    let network = if offline {
        sync::Network::Offline
    } else {
        sync::Network::Online(&client)
    };
    let search = slopvac_plugins::IndexSearch::new(
        network,
        revocations.as_ref(),
        index::IndexKey::compiled().ok(),
        specs,
        Some(index::IndexCache::new(index_cache_dir(env)?)),
        now,
    );
    match streams {
        SearchStreams::Json { out, printed } => {
            *printed = true;
            slopvac_plugins::search_json(&search, m, out, crate::redact::strip_url_userinfo)
        }
        SearchStreams::Text { out, notices } => {
            slopvac_plugins::search_with_notices(&search, m, out, notices)
        }
    }
    .map_err(|e| CliError::from_coded(&e))
}

/// Where `plugins search` writes. The text report prints the credential helper notices as
/// lines on `notices`, standard error. The JSON document carries them in its own `notices`,
/// so the JSON variant holds no standard error writer: no notice line can reach standard error
/// (plugins.md, section 8.1), and the library writes to no stream it is not given.
enum SearchStreams<'a> {
    /// The text report on `out`, and its notice lines on `notices`.
    Text {
        out: &'a mut dyn std::io::Write,
        notices: &'a mut dyn std::io::Write,
    },
    /// The JSON document on `out`. `printed` is set once the search has printed it.
    Json {
        out: &'a mut dyn std::io::Write,
        printed: &'a mut bool,
    },
}

/// The indexes that `plugins search` reads, in search order: the default index unless
/// `[index] default = false`, then each `[[index.extra]]` entry in config order
/// (plugin-index.md, section 6). The config loader has already checked the table, so an entry
/// without a name or a source cannot reach here.
fn index_specs(
    config: Option<&slopvac_config::LoadedConfig>,
) -> Vec<slopvac_plugins::index::IndexSpec> {
    use slopvac_plugins::index::IndexSpec;
    // The loader keeps one setting per leaf key, so `[index]` is read as `index.default` and
    // `index.extra`, never as a table.
    let value = |key: &str| config.and_then(|c| c.project_value(&["index", key]));
    let default = value("default")
        .as_ref()
        .and_then(serde_json::Value::as_bool)
        .unwrap_or(true);
    let mut specs = Vec::new();
    if default {
        specs.push(IndexSpec::default_index());
    }
    if let Some(serde_json::Value::Array(extras)) = value("extra") {
        for extra in &extras {
            let field = |k: &str| extra.get(k).and_then(serde_json::Value::as_str);
            if let (Some(name), Some(source)) = (field("name"), field("source")) {
                specs.push(IndexSpec::extra(name, source));
            }
        }
    }
    specs
}

/// The cache of the plugin indexes: `plugin-index` in the per-user cache directory
/// (policies.md, section 1.8).
fn index_cache_dir(env: &dyn Env) -> Result<PathBuf, CliError> {
    index_cache_path(env).map_err(|e| plugins_setup_failed(&e))
}

/// As [`index_cache_dir`], with the failure as its detail.
fn index_cache_path(env: &dyn Env) -> Result<PathBuf, String> {
    let lookup = |name: &str| env.lookup(name);
    slopvac_fs::cache_dir_with(&lookup, &|| env.home_dir())
        .map(|dir| dir.join("plugin-index"))
        .map_err(|e| IoMessage::dir_failed(&e))
}

/// The nearest `slopvac.toml`, which `plugins add` edits, and the extended file that declares
/// the `plugins` list when the project config does not.
fn project_config(config: &slopvac_config::LoadedConfig) -> Option<slopvac_plugins::ProjectConfig> {
    use slopvac_config::ConfigLayer;
    let project = config
        .files
        .iter()
        .rfind(|f| f.layer == ConfigLayer::Project)?;
    let plugins_from = config
        .project_setting(&["plugins"])
        .filter(|s| s.source.layer != ConfigLayer::Project)
        .map(|s| s.source.file.clone().unwrap_or_default());
    Some(slopvac_plugins::ProjectConfig::new(
        config.root.join("slopvac.toml"),
        project.display.clone(),
        plugins_from,
    ))
}

/// The current time in the form the plugins library reads.
fn utc_now() -> String {
    slopvac_plugins::sign::utc_time(
        std::time::SystemTime::now()
            .duration_since(std::time::UNIX_EPOCH)
            .map_or(0, |d| i64::try_from(d.as_secs()).unwrap_or(i64::MAX)),
    )
}

/// The compiled keys with the user's pins from the trust store in `state_dir`, and the
/// revocation cache there. `slopvac plugins` and a lint run's load of synced plugins read the
/// same keys and the same pins. The third value is `SLOPVAC_TRUST`. Every command that builds the
/// plugin runner or loads synced plugins reads it here, as the operating system holds it, so a
/// value of invalid UTF-8 counts as set. It is parsed only when a code plugin needs a trust
/// answer.
///
/// # Errors
/// `plugins-setup-failed` when the compiled keys or the revocation source do not parse, the
/// trust store's code when its pins cannot be read, and the revocation cache's own code when it
/// cannot be set up.
pub(crate) fn trust_inputs(
    env: &dyn Env,
    state_dir: &std::path::Path,
    root: &std::path::Path,
) -> Result<
    (
        slopvac_plugins::sign::KeyPolicy,
        slopvac_plugins::revoke::Revocations,
        slopvac_plugins::trust::TrustEnv,
    ),
    CliError,
> {
    use slopvac_plugins::{oci, revoke, sign};
    let mut policy =
        sign::KeyPolicy::compiled().map_err(|e| plugins_setup_failed(&e.to_string()))?;
    // Each pin binds one registry host and namespace, so a pin never verifies an artifact
    // from another host. A store whose pins cannot be read stops the command.
    policy.pinned = slopvac_plugins::trust::TrustStore::open(state_dir)
        .pinned_map()
        .map_err(|e| {
            let e = slopvac_plugins::RunError::trust_store(root, &e);
            CliError::from_coded(&e)
        })?;
    let source = oci::Reference::parse(revoke::DEFAULT_SOURCE)
        .map_err(|e| plugins_setup_failed(&e.to_string()))?;
    let revocations = revoke::Revocations::with_compiled_root(state_dir, source, &utc_now())
        .map_err(|e| CliError::from_coded(&e))?;
    let trusted_env =
        slopvac_plugins::trust::TrustEnv::from_os(&env.var_os("SLOPVAC_TRUST").unwrap_or_default());
    Ok((policy, revocations, trusted_env))
}

/// The refusal of a `SLOPVAC_TRUST` that holds an entry that is not a content hash: the code
/// `trust-env-invalid` and the position of the entry, never the entry.
pub(crate) fn trust_env_error(
    error: &slopvac_plugins::trust::TrustError,
    root: &std::path::Path,
) -> CliError {
    let e = slopvac_plugins::RunError::trust_store(root, error);
    CliError::from_coded(&e)
}

/// `slopvac doctor`: print the report, and exit 2 when something needs attention. The config
/// sources are the files the preflight resolved, up to a failure.
fn doctor(
    root: &ArgMatches,
    m: &ArgMatches,
    preflight: &Preflight,
    env: &dyn Env,
    out: &mut dyn std::io::Write,
) -> Result<u8, CliError> {
    use crate::doctor::dirs::SharedDirs;
    use crate::doctor::update::InstalledUpdateProbe;
    let cwd = std::env::current_dir().unwrap_or_default();
    let scan = preflight
        .outcome()
        .map_or_else(Default::default, |outcome| {
            crate::doctor::config::scan(&cwd, preflight.explicit(), outcome)
        });
    let report = crate::doctor::build(&crate::doctor::Inputs {
        env,
        cwd: &cwd,
        offline_flag: root.get_flag("offline"),
        version: env!("CARGO_PKG_VERSION"),
        update: &InstalledUpdateProbe::new(),
        config: &scan,
        dirs: &SharedDirs,
        walk_limit: crate::doctor::WALK_LIMIT,
        plugin_load: &crate::doctor::load::RunLoad::default(),
        routes: &crate::rule_catalog::ConfigRoutes::new(
            preflight
                .outcome()
                .and_then(|o| o.as_ref().ok().cloned().flatten()),
            root.get_flag("offline"),
        ),
        reviewers: &crate::doctor::reviewers::InstalledReviewers,
        revocation: &crate::doctor::revocation::CachedRevocations::at(utc_now()),
    });
    let text = if output::format_value(m) == Some("json") {
        report.to_json()
    } else {
        report.to_text()
    };
    write_stdout(out, text.as_bytes())?;
    Ok(if report.ok {
        exit::PASS
    } else {
        exit::INCOMPLETE
    })
}

/// Refuse `--explain-config` with a format other than `text` or `json`, or with an option it
/// would ignore.
///
/// It prints from the config files. A setting flag, a rule selection or a report route has no
/// effect on it, and the command never says so by itself.
fn reject_explain_config_options(m: &ArgMatches) -> Result<(), CliError> {
    use crate::lint_messages::LintOptionError;
    if !m.get_flag("explain-config") {
        return Ok(());
    }
    let other_format = output::explicit_format(m)
        .is_some_and(|format| format != Format::Text && format != Format::Json);
    if other_format || output::plugin_format(m).is_some() {
        return Err(LintOptionError::ExplainConfigFormat {
            flag: output::flag_for_message(m),
        }
        .into());
    }
    for option in EXPLAIN_CONFIG_REFUSED {
        let given = m.try_contains_id(option).unwrap_or(false)
            && m.value_source(option) == Some(clap::parser::ValueSource::CommandLine);
        if given {
            return Err(LintOptionError::ExplainConfigOption {
                option: format!("--{option}"),
            }
            .into());
        }
    }
    Ok(())
}

/// Refuse `--dry-run` without `--fix`, with `--out`, and with a format that is not text-shaped: the diff goes
/// to standard output, so it must not share it with a machine report.
fn reject_dry_run_options(m: &ArgMatches, env: &dyn crate::env::Env) -> Result<(), CliError> {
    use crate::lint_messages::LintOptionError;
    if !m.get_flag("dry-run") {
        return Ok(());
    }
    if !m.get_flag("fix") {
        return Err(LintOptionError::DryRunNeedsFix.into());
    }
    // A preview writes nothing, so a file destination is refused whatever the format: the
    // report delivery would write it, and `--open` writes a temporary page.
    if m.get_one::<std::path::PathBuf>("out").is_some() {
        return Err(LintOptionError::DryRunOut {
            option: "--out".to_owned(),
        }
        .into());
    }
    if m.get_flag("open") {
        return Err(LintOptionError::DryRunOut {
            option: "--open".to_owned(),
        }
        .into());
    }
    if !matches!(
        output::resolve_format(m, env),
        Format::Text | Format::Pretty | Format::Full
    ) {
        return Err(LintOptionError::DryRunFormat {
            flag: output::format_flag(m).unwrap_or_else(|| "--out".to_owned()),
        }
        .into());
    }
    Ok(())
}

/// Options that `--explain-config` refuses: command-line settings, rule selection, the
/// changed-line scope and the report destination. Explaining the command-line layer is
/// separate work.
const EXPLAIN_CONFIG_REFUSED: [&str; 10] = [
    "min-score",
    "max-per-100-words",
    "locale",
    "category",
    "disable",
    "diff-base",
    "diff-working-tree",
    "out",
    "open",
    "verbose",
];

/// The refusal for `--explain-config`, from the matches of the one parse.
fn explain_config_refusal(matches: &ArgMatches) -> Option<CliError> {
    let (_, m) = matches.subcommand().filter(|(name, _)| *name == "lint")?;
    reject_explain_config_options(m).err()
}

/// The `--out` probe of a `lint` invocation; other commands have none.
fn lint_out_check(matches: &ArgMatches, cwd: &std::path::Path) -> Result<(), OutRefusal> {
    match matches.subcommand() {
        Some(("lint", m)) => out_names_operand(m, cwd),
        _ => Ok(()),
    }
}

/// The refusals that depend on the arguments alone, before any config is read. Returns the
/// early `--out` probe, made only for a `lint` run with a removed option, so the pointer
/// yields to a confirmed collision. Any other run probes late, as `lint` does, after the
/// preflight. `--stdin` usage errors come before the removed-option refusal.
fn early_refusals(
    invocation: &Invocation,
    cwd: &Path,
) -> Result<Option<Result<(), OutRefusal>>, CliError> {
    let Invocation::Parsed(matches) = invocation else {
        return Ok(None);
    };
    if let Some(err) = explain_config_refusal(matches) {
        return Err(err);
    }
    let mut out_check = None;
    if let Some(("lint", m)) = matches.subcommand()
        && removed_option_given(matches)
    {
        if m.get_flag("stdin") {
            stdin::check(m)?;
        }
        out_check = Some(lint_out_check(matches, cwd));
    }
    let out_refusal = out_check.as_ref().and_then(|probe| probe.as_ref().err());
    match removed_refusal(matches, out_refusal) {
        Some(err) => Err(err),
        None => Ok(out_check),
    }
}

/// Whether the invocation carries a removed 2.x option.
fn removed_option_given(matches: &ArgMatches) -> bool {
    matches
        .subcommand()
        .is_some_and(|(name, m)| reject_removed(m, cli::removed_names(name)).is_err())
}

/// The refusal for a removed option of any command. It comes before the config is read, so a
/// broken `slopvac.toml` cannot hide the pointer. For `lint` a confirmed `--out` collision
/// comes first, so it is left to `lint`, which reports it (lint-report.md). A probe that
/// failed for another reason does not: the pointer wins there.
fn removed_refusal(matches: &ArgMatches, out_refusal: Option<&OutRefusal>) -> Option<CliError> {
    let (name, m) = matches.subcommand()?;
    if out_refusal.is_some_and(|refusal| refusal.collision) {
        return None;
    }
    reject_removed(m, cli::removed_names(name)).err()
}

/// Fail with the 3.0 pointer when a removed 2.x option was given.
fn reject_removed(m: &ArgMatches, names: &[&str]) -> Result<(), CliError> {
    for name in names {
        if m.contains_id(name)
            && let Some(message) = cli::removed_message(name)
        {
            return Err(IoMessage::removed_option(message));
        }
    }
    Ok(())
}

/// For `--version --json` with only global flags around it, whether `--offline` was among them.
///
/// Returns `None` for any other invocation. The flags may come in any order.
fn version_json_offline_flag(args: &[OsString]) -> Option<bool> {
    let (mut version, mut json, mut offline) = (false, false, false);
    let mut tokens = args.iter().skip(1).map(|a| a.to_str());
    while let Some(token) = tokens.next() {
        match token? {
            "--version" | "-V" => version = true,
            "--json" => json = true,
            "--offline" => offline = true,
            "--no-color" => {}
            "--color" => {
                ColorChoice::parse(tokens.next()??)?;
            }
            t if t
                .strip_prefix("--color=")
                .is_some_and(|v| ColorChoice::parse(v).is_some()) => {}
            _ => return None,
        }
    }
    (version && json).then_some(offline)
}

/// Build the update runtime from the injected environment.
fn update_runtime(
    env: &dyn Env,
    offline: bool,
    update_check: Option<bool>,
) -> slopvac_update::command::Runtime {
    let vars: std::collections::HashMap<&'static str, String> = slopvac_update::command::ENV_VARS
        .iter()
        .filter_map(|name| env.var(name).map(|v| (*name, v)))
        .collect();
    // A variable that is set but not UTF-8 stays distinguishable, for the cache location.
    let not_utf8: std::collections::HashSet<&'static str> = slopvac_update::command::ENV_VARS
        .iter()
        .copied()
        .filter(|name| matches!(env.lookup(name), Err(std::env::VarError::NotUnicode(_))))
        .collect();
    slopvac_update::command::Runtime::with_lookup(
        offline,
        env!("CARGO_PKG_VERSION"),
        update_check,
        Box::new(move |k| match vars.get(k) {
            Some(v) => Ok(v.clone()),
            None if not_utf8.contains(k) => {
                Err(std::env::VarError::NotUnicode(std::ffi::OsString::new()))
            }
            None => Err(std::env::VarError::NotPresent),
        }),
    )
}

fn migrate(m: &ArgMatches, env: &dyn Env, out: &mut dyn std::io::Write) -> Result<u8, CliError> {
    let (linter, state) = match migrate_setup(env) {
        Ok(setup) => setup,
        Err(e) => {
            // Under `--format json` standard output still holds one document for the failure.
            let raw = e.report_message.as_deref().unwrap_or(&e.message);
            slopvac_migrate::print_refused(m, e.code, raw, out).map_err(|err| {
                IoMessage::output_failed(&IoMessage::RunOutputFailed {
                    kind: err.kind().to_string(),
                })
            })?;
            return Err(e);
        }
    };
    slopvac_migrate::execute(
        m,
        &linter,
        &slopvac_agents::content::steering_block(slopvac_agents::content::BlockKind::Standard),
        &state,
        out,
    )
    .map(|()| exit::PASS)
    .map_err(|e| CliError::from_coded(&e))
}

/// What `migrate` needs before it reads the project: the engine linter and the per-user
/// state directory.
fn migrate_setup(
    env: &dyn Env,
) -> Result<(slopvac_migrate::EngineLinter, std::path::PathBuf), CliError> {
    // The rule sets are built on the first lint: `--restore` and an empty plan lint nothing.
    let linter = crate::migrate_lint::engine_linter()?;
    // The backup record lives in the per-user cache, outside the project it vouches for.
    let state = slopvac_fs::cache_dir_with(&|name| env.lookup(name), &std::env::home_dir)
        .map_err(|e| cache_dir_failed(&IoMessage::dir_failed(&e)))?;
    Ok((linter, state))
}

/// The error for a per-user cache directory that cannot be resolved.
fn cache_dir_failed(reason: &str) -> CliError {
    let (code, text) = slopvac_migrate::io_failed(slopvac_migrate::cache_directory_place(), reason);
    CliError::escaping(code, &text)
}

/// Write `bytes` to `out` and flush it. A failure is `output-failed` with the I/O error kind.
pub(crate) fn write_stdout(out: &mut dyn std::io::Write, bytes: &[u8]) -> Result<u8, CliError> {
    out.write_all(bytes)
        .and_then(|()| out.flush())
        .map_err(|err| {
            IoMessage::output_failed(&IoMessage::RunOutputFailed {
                kind: err.kind().to_string(),
            })
        })?;
    Ok(exit::PASS)
}

/// Start the language server with the rules and the settings of the project config.
fn lsp(m: &ArgMatches) -> Result<slopvac_lsp::Exit, CliError> {
    let root = std::env::current_dir().unwrap_or_default();
    let server = crate::lsp_project::project_linter(&root).into_server();
    slopvac_lsp::run(m, server).map_err(|e| lsp_error(&e))
}

/// The error of a failed language server run: the server's own locked code, with its text
/// escaped once for the terminal.
fn lsp_error(error: &slopvac_lsp::RunError) -> CliError {
    use slopvac_messages::Catalog as _;
    CliError::escaping(error.code(), &slopvac_messages::render(error))
}

fn man(m: &ArgMatches, out: &mut dyn std::io::Write) -> Result<u8, CliError> {
    let failed = |err: std::io::Error| {
        IoMessage::output_failed(&IoMessage::ManWriteFailed {
            kind: err.kind().to_string(),
        })
    };
    if let Some(dir) = m.get_one::<PathBuf>("out-dir") {
        generate::write_man_pages(dir).map_err(failed)?;
        return Ok(exit::PASS);
    }
    let page = generate::man_page(&cli::command()).map_err(failed)?;
    write_stdout(out, &page)
}

/// `slopvac lint`. `refusal` is the preflight's failure, which stops the run before any input
/// resolves, as a config that the engine cannot load does.
fn lint(
    m: &ArgMatches,
    context: &Context<'_>,
    env: &dyn Env,
    globals: Globals,
    out: &mut dyn std::io::Write,
    err_out: &mut dyn std::io::Write,
) -> Result<u8, CliError> {
    let console = output::Console {
        env,
        color: globals.color,
    };
    // Before the run lints, so a refused command never writes a fix.
    output::refuse_open_with_plugin(m)?;
    // Before any path can deliver a report, even the refused report of a config that does
    // not load, so no report replaces an input that the command line names. Options that
    // `--stdin` refuses are a usage error, and the run reports that first.
    let cwd = std::env::current_dir().unwrap_or_default();
    // Resolved once: the mode, the out check and the request all take this identity.
    let stdin_identity = if m.get_flag("stdin") {
        stdin::check(m)?;
        stdin::identity(m, &cwd)?
    } else {
        None
    };
    // The preview options are checked here too, so a preview never writes a report: neither
    // the refused report of a config that does not load nor an `--out` collision's.
    reject_dry_run_options(m, env)?;
    let out_check = match &context.out_check {
        Some(probe) => probe.clone(),
        None => out_names_operand(m, &cwd),
    }
    .and_then(|()| out_names_identity(m, &cwd, stdin_identity.as_ref().map(|i| i.path.as_path())));
    if let Err(refusal) = &out_check {
        return out_refused(m, refusal.error.clone(), out);
    }
    if let Some(error) = &context.refusal {
        return lint_refused(m, error, console, out, err_out);
    }
    lint_with(
        m,
        Resolved {
            offline: globals.offline,
            diff_scope: context.diff_scope.clone(),
            upgrade: context.preflight.upgrade().clone(),
            mode: run_mode(
                m,
                mode_config(m, context.preflight, stdin_identity.as_ref()).as_deref(),
            ),
            network: std::rc::Rc::clone(&context.lint_network),
            stdin_identity,
        },
        &mut std::io::stdin().lock(),
        &EngineLinter,
        console,
        out,
        err_out,
    )
}

/// The config whose `mode` key standard input takes: the `--config` file, else the nearest config
/// of `identity`, the resolved `--stdin-filename` path, else of the working directory. A named or
/// walked input takes the `mode` of its own config instead. The preflight of `lint` reads no
/// config, and a config that does not load here sets no mode: the run reports it for the inputs
/// under it.
fn mode_config(
    m: &ArgMatches,
    preflight: &Preflight,
    identity: Option<&stdin::Identity>,
) -> Option<std::sync::Arc<slopvac_config::LoadedConfig>> {
    let cwd = std::env::current_dir().ok()?;
    let discovery = slopvac_config::Discovery::new(lint_settings::presets())
        .with_upgrade(preflight.upgrade().clone());
    match m.get_one::<PathBuf>("config") {
        Some(given) => discovery.explicit_in(&cwd, given).ok(),
        // The walk of standard input starts at its identity (config.md, section 2, rule 7).
        None => discovery
            .nearest(identity.map_or(&cwd, |identity| &identity.walk))
            .ok()
            .flatten(),
    }
}

/// The mode of standard input in a `lint` run: `--mode`, else the `mode` of the root config, else
/// prose.
fn run_mode(m: &ArgMatches, root: Option<&slopvac_config::LoadedConfig>) -> lint_settings::RunMode {
    lint_settings::RunMode::new(flag_mode(m), root)
}

/// The mode that `--mode` names, if the flag is given.
pub(crate) fn flag_mode(m: &ArgMatches) -> Option<slopvac_engine::Mode> {
    m.get_one::<String>("mode").map(|name| match name.as_str() {
        "code-comments" => slopvac_engine::Mode::CodeComments,
        _ => slopvac_engine::Mode::Prose,
    })
}

/// Report a run that could not start, in the form `lint` reports a config it cannot load:
/// the error on stderr, and with `--format json` the report with no documents
/// (config.md, section 1.4.1).
fn lint_refused(
    m: &ArgMatches,
    error: &CliError,
    console: output::Console<'_>,
    out: &mut dyn std::io::Write,
    err_out: &mut dyn std::io::Write,
) -> Result<u8, CliError> {
    let request = LintRequest {
        root: std::env::current_dir().unwrap_or_default(),
        ..LintRequest::default()
    };
    let outcome = crate::engine::refused(&request, error);
    for err in &outcome.incomplete {
        let _ = writeln!(err_out, "{err}");
    }
    let json = output::explicit_format(m) == Some(Format::Json);
    if !m.get_flag("explain-config") || json {
        output::deliver(m, &outcome, console, out, err_out)?;
    }
    Ok(exit::INCOMPLETE)
}

/// Why the `--out` check refuses a `lint` run.
#[derive(Debug, Clone)]
struct OutRefusal {
    /// The error to report.
    error: CliError,
    /// Whether the refusal is a confirmed `out-names-input` collision, not a failed probe.
    collision: bool,
}

impl OutRefusal {
    fn collision(error: CliError) -> Self {
        Self {
            error,
            collision: true,
        }
    }

    fn failed(error: CliError) -> Self {
        Self {
            error,
            collision: false,
        }
    }
}

/// `out-names-input` when `--out` names an existing file that the command line names as a
/// lint input: a target given as a path to a file, or standard input redirected from the
/// file. Files compare by device and inode. A directory or glob target is checked after
/// discovery, in the engine. A path, `--out` included, is read as discovery reads it. A probe
/// that fails for a reason other than a missing file refuses the run with `input-unreadable`.
fn out_names_operand(m: &ArgMatches, root: &std::path::Path) -> Result<(), OutRefusal> {
    let Some(out) = m.get_one::<PathBuf>("out") else {
        return Ok(());
    };
    let shown = crate::redact::shown_path(out, root);
    // The file that delivery would replace: `missing/../a.md` names `a.md`.
    let Some(report) = probe(&root.join(slopvac_engine::discover::resolve_target(out)))
        .map_err(|err| OutRefusal::failed(destination_probe(&err)))?
    else {
        return Ok(());
    };
    let names_report =
        |input: &std::fs::Metadata| input.is_file() && slopvac_fs::same_file(input, &report);
    if m.get_flag("stdin") && names_report(&stdin_metadata().map_err(OutRefusal::failed)?) {
        return Err(OutRefusal::collision(IoMessage::out_names_input(shown)));
    }
    for target in m.get_many::<PathBuf>("targets").into_iter().flatten() {
        // The path that discovery would open: `missing/../a.md` names `a.md`.
        let meta = probe_operand(target, root).map_err(OutRefusal::failed)?;
        if meta.is_some_and(|input| names_report(&input)) {
            return Err(OutRefusal::collision(IoMessage::out_names_input(shown)));
        }
    }
    Ok(())
}

/// `out-names-input` when `--out` names `identity`, the resolved `--stdin-filename` path, which
/// the run promises not to write: the same file by device and inode, or, for a path that does
/// not exist yet, the same resolved path.
fn out_names_identity(
    m: &ArgMatches,
    root: &Path,
    identity: Option<&Path>,
) -> Result<(), OutRefusal> {
    let (Some(out), Some(identity)) = (m.get_one::<PathBuf>("out"), identity) else {
        return Ok(());
    };
    let report = root.join(slopvac_engine::discover::resolve_target(out));
    let same_path = stdin::resolve_identity(&report).is_ok_and(|path| path == identity);
    let same_file = match (std::fs::metadata(&report), std::fs::metadata(identity)) {
        (Ok(a), Ok(b)) => a.is_file() && slopvac_fs::same_file(&a, &b),
        _ => false,
    };
    if same_path || same_file {
        let shown = crate::redact::shown_path(out, root);
        return Err(OutRefusal::collision(IoMessage::out_names_input(shown)));
    }
    Ok(())
}

/// The metadata of the file that the operand `target` names, or `None` when the probe proves
/// that no literal file can be there, for discovery to settle after expansion: the file is
/// missing, or a glob-shaped operand has a component over the name limit. Any other error,
/// permission denial included, refuses the run, whatever the operand looks like: discovery
/// prefers a literal path to its expansion.
fn probe_operand(
    target: &std::path::Path,
    root: &std::path::Path,
) -> Result<Option<std::fs::Metadata>, CliError> {
    let operand = root.join(slopvac_engine::discover::resolve_target(target));
    match probe(&operand) {
        Ok(meta) => Ok(meta),
        Err(err) if err.kind() == std::io::ErrorKind::InvalidFilename && is_glob(target) => {
            Ok(None)
        }
        Err(_) => Err(unreadable_probe(&crate::redact::shown_path(target, root))),
    }
}

/// Whether `target` holds a character that discovery reads as part of a glob.
fn is_glob(target: &std::path::Path) -> bool {
    target.to_string_lossy().contains(['*', '?', '[', '{'])
}

/// The metadata of the file behind standard input, as `fstat` on descriptor 0 reads it.
fn stdin_metadata() -> Result<std::fs::Metadata, CliError> {
    use std::os::fd::AsFd as _;
    let fd = std::io::stdin()
        .as_fd()
        .try_clone_to_owned()
        .map_err(|_| unreadable_probe(crate::redact::STDIN_NAME))?;
    std::fs::File::from(fd)
        .metadata()
        .map_err(|_| unreadable_probe(crate::redact::STDIN_NAME))
}

/// Log the start of a lint run, then each document it names, the way a message shows it: relative to the project root,
/// `<external>/<file name>` outside it, and `<stdin>` for standard input. The event holds no
/// text of the document (policies.md, section 1.7).
fn log_inputs(targets: &[PathBuf], stdin: bool, root: &Path) {
    tracing::info!(targets = targets.len(), stdin, "lint start");
    // Resolving a label canonicalizes the path, so skip it when no trace record will be written.
    if !tracing::enabled!(tracing::Level::TRACE) {
        return;
    }
    for target in targets {
        let shown = crate::redact::shown_path(target, root);
        // Debug formatting escapes a control character in a file name.
        tracing::trace!(document = ?shown, "lint input");
    }
}

/// Stop a run whose report would replace an input. With `--format json` the refused report
/// goes to stdout, as for a run that could not start, and never to the `--out` file.
pub(crate) fn out_refused(
    m: &ArgMatches,
    error: CliError,
    out: &mut dyn std::io::Write,
) -> Result<u8, CliError> {
    if output::explicit_format(m) == Some(Format::Json) {
        let report = IoMessage::render_failure_json(&error)?;
        write_stdout(out, report.as_bytes())?;
    }
    Err(error)
}

/// The plan and the bytes of standard input, when the run reads it.
fn stdin_input(
    m: &ArgMatches,
    mode: &lint_settings::RunMode,
    stdin_source: &mut dyn std::io::Read,
) -> Result<(Option<stdin::StdinPlan>, Option<Vec<u8>>), CliError> {
    if !m.get_flag("stdin") {
        return Ok((None, None));
    }
    let plan = stdin::plan(m, mode.mode, mode.origin)?;
    tracing::debug!(language = plan.language, mode = plan.mode, "stdin plan");
    // Logged before the read, so a stdin that is not UTF-8 still names its document.
    tracing::trace!(document = crate::redact::STDIN_NAME, "lint input");
    let bytes = stdin::read(stdin_source)?;
    Ok((Some(plan), Some(bytes)))
}

/// The lint request of `m` for the run in `root` over `targets`, with standard input.
fn lint_request(
    m: &ArgMatches,
    resolved: Resolved,
    console: output::Console<'_>,
    (root, targets): (PathBuf, Vec<PathBuf>),
    (stdin_plan, stdin): (Option<stdin::StdinPlan>, Option<Vec<u8>>),
) -> LintRequest {
    LintRequest {
        stdin_identity: resolved.stdin_identity,
        root,
        targets,
        stdin,
        stdin_plan,
        config: m.get_one::<PathBuf>("config").cloned(),
        mode: flag_mode(m),
        fix: m.get_flag("fix"),
        dry_run: m.get_flag("dry-run"),
        out: m.get_one::<PathBuf>("out").cloned(),
        offline: resolved.offline,
        overrides: lint_settings::Overrides {
            min_score: m.get_one::<f64>("min-score").copied(),
            max_per_100_words: m.get_one::<f64>("max-per-100-words").copied(),
            only_categories: m
                .get_many::<String>("category")
                .map_or_default(|v| v.cloned().collect()),
            disable: m
                .get_many::<String>("disable")
                .map_or_default(|v| v.cloned().collect()),
            mode: flag_mode(m),
            config_mode: true,
            selection_checked: false,
        },
        binary_clock: Some(console.env.clock()),
        diff_scope: resolved.diff_scope,
        upgrade: resolved.upgrade,
        reporter: output::plugin_format(m),
        run_mode: flag_mode(m).map(|_| resolved.mode.entry().clone()),
    }
}

/// Print what `--explain-config` gave, and return its exit code.
fn deliver_explained(
    m: &ArgMatches,
    explained: crate::engine::ExplainOutcome,
    console: output::Console<'_>,
    out: &mut dyn std::io::Write,
    err_out: &mut dyn std::io::Write,
) -> Result<u8, CliError> {
    for err in &explained.incomplete {
        let _ = writeln!(err_out, "{err}");
    }
    if output::explicit_format(m) == Some(Format::Json) {
        // A run that could not start prints what `lint --format json` prints.
        if let Some(refusal) = &explained.refusal {
            output::deliver(m, refusal, console, out, err_out)?;
        } else {
            let document = crate::explain_config::Document::new(explained.inputs)
                .with_content_not_applied(explained.content_not_applied)
                .render()
                .map_err(|err| IoMessage::render_failed(err.to_string()))?;
            write_stdout(out, document.as_bytes())?;
        }
    } else {
        write_stdout(out, explained.text.as_bytes())?;
    }
    Ok(if explained.incomplete.is_empty() {
        exit::PASS
    } else {
        exit::INCOMPLETE
    })
}

fn lint_with(
    m: &ArgMatches,
    resolved: Resolved,
    stdin_source: &mut dyn std::io::Read,
    linter: &dyn Linter,
    console: output::Console<'_>,
    out: &mut dyn std::io::Write,
    err_out: &mut dyn std::io::Write,
) -> Result<u8, CliError> {
    reject_removed(m, cli::removed_names("lint"))?;
    reject_explain_config_options(m)?;
    reject_dry_run_options(m, console.env)?;
    let (plan, stdin) = stdin_input(m, &resolved.mode, stdin_source)?;
    let targets: Vec<PathBuf> = m
        .get_many::<PathBuf>("targets")
        .map_or_default(|v| v.cloned().collect());
    if stdin.is_none() && targets.is_empty() {
        return Err(IoMessage::no_input());
    }
    let root = std::env::current_dir().unwrap_or_default();
    log_inputs(&targets, stdin.is_some(), &root);
    let network = std::rc::Rc::clone(&resolved.network);
    let request = lint_request(m, resolved, console, (root, targets), (plan, stdin));
    if m.get_flag("explain-config") {
        let explained = linter.explain_config(&request);
        network.set(explained.network);
        return deliver_explained(m, explained, console, out, err_out);
    }
    let mut outcome = linter.lint(&request);
    network.set(outcome.network);
    if let Some(refusal) = outcome.refusal {
        return out_refused(m, refusal, out);
    }
    // A renamed rule id on the command line is a run-level notice, like the one from a config.
    outcome
        .report
        .notices
        .extend(lint_settings::override_notices(&request.overrides)?);
    for err in &outcome.incomplete {
        let _ = writeln!(err_out, "{err}");
    }
    if !outcome.diff.is_empty() {
        // The diff holds source lines, which can carry terminal controls: escape at delivery.
        write_stdout(out, slopvac_sanitize::terminal(&outcome.diff).as_bytes())?;
    }
    // The selected reporter's plugin shuts down inside the delivery, after it rendered and
    // before its output is written: what its final drain finds fails the delivery.
    output::deliver(m, &outcome, console, out, err_out)?;
    tracing::info!(documents = outcome.documents, "lint done");
    Ok(if !outcome.incomplete.is_empty() {
        exit::INCOMPLETE
    } else if outcome.gate_failed {
        exit::GATE_FAILED
    } else {
        exit::PASS
    })
}

#[cfg(test)]
mod tests {
    use slopvac_lsp::{RunError, ServerError};

    /// The early `--out` probe is wanted only for a run with a removed option; every other
    /// run keeps the late check, after the preflight, so a file created there is still seen.
    #[test]
    fn only_a_removed_option_asks_for_the_early_out_probe() {
        let parse = |args: &[&str]| {
            crate::cli::command()
                .try_get_matches_from(args)
                .expect("parses")
        };
        assert!(super::removed_option_given(&parse(&[
            "slopvac",
            "lint",
            "--no-vale",
            "--out",
            "a.md",
            "a.md"
        ])));
        assert!(!super::removed_option_given(&parse(&[
            "slopvac", "lint", "--out", "a.md", "a.md"
        ])));
    }

    /// `--explain-config` refuses a plugin format under its typed code, and a selector that
    /// holds a bidirectional control reaches the message escaped.
    #[test]
    fn explain_config_refuses_a_plugin_format_with_the_selector_escaped() {
        for (selector, shown) in [
            ("plugin:acme:html", "plugin:acme:html"),
            ("plugin:acme:h\u{202e}tml", "plugin:acme:h\\u{202e}tml"),
        ] {
            let matches = crate::cli::command()
                .try_get_matches_from(["slopvac", "lint", "--explain-config", "--format", selector])
                .expect("parses");

            let refusal = super::explain_config_refusal(&matches).expect("refused");

            assert_eq!(refusal.code, "explain-config-format-unsupported");
            assert!(
                refusal.to_string().contains(&format!("`--format {shown}`")),
                "{refusal}"
            );
        }
    }

    /// `--dry-run` is refused with its own typed code for each cause: no `--fix`, a file
    /// destination (whatever the format) and a machine format.
    #[test]
    fn a_dry_run_option_error_has_one_code_per_cause() {
        let env = crate::env::MapEnv::new(&[], false);
        let code = |args: &[&str]| {
            let mut argv = vec!["slopvac", "lint"];
            argv.extend_from_slice(args);
            let matches = crate::cli::command().try_get_matches_from(argv).unwrap();
            let (_, m) = matches.subcommand().unwrap();
            super::reject_dry_run_options(m, &env).err().map(|e| e.code)
        };
        assert_eq!(code(&["--fix", "--dry-run", "a.md"]), None);
        assert_eq!(code(&["--dry-run", "a.md"]), Some("dry-run-needs-fix"));
        assert_eq!(
            code(&["--fix", "--dry-run", "--format", "json", "a.md"]),
            Some("dry-run-format-unsupported")
        );
        for out in [
            &["--fix", "--dry-run", "--out", "r.txt", "a.md"][..],
            &[
                "--fix",
                "--dry-run",
                "--format",
                "text",
                "--out",
                "r.txt",
                "a.md",
            ][..],
            &[
                "--fix",
                "--dry-run",
                "--format",
                "json",
                "--out",
                "r.txt",
                "a.md",
            ][..],
        ] {
            assert_eq!(code(out), Some("dry-run-out-unsupported"), "{out:?}");
        }
    }

    /// Every `RunError` reaches the user under its own locked code, and the reason that it
    /// quotes is escaped for the terminal.
    #[test]
    fn an_lsp_failure_keeps_its_own_code() {
        let cases = [
            (
                RunError::Setup {
                    detail: "a\u{1b}b".to_owned(),
                },
                "lsp-setup-failed",
                "cannot start the language server: a\\u{1b}b",
            ),
            (
                RunError::Io {
                    detail: "broken pipe".to_owned(),
                },
                "lsp-io-failed",
                "language server input or output failed: broken pipe",
            ),
            (
                RunError::Server {
                    source: ServerError::Closed,
                },
                "lsp-connection-closed",
                "the client connection closed",
            ),
        ];
        for (error, code, message) in cases {
            let got = lsp_error(&error);
            assert_eq!((got.code, got.message.as_str()), (code, message));
        }
    }

    use super::*;
    use crate::engine::RunOutcome;
    use crate::env::MapEnv;
    use crate::stdin::StdinPlan;
    use std::cell::RefCell;

    /// Records what the CLI hands to the engine.
    #[derive(Default)]
    struct Recorder(RefCell<Vec<LintRequest>>);

    impl Linter for Recorder {
        fn lint(&self, request: &LintRequest) -> RunOutcome {
            self.0.borrow_mut().push(request.clone());
            RunOutcome::default()
        }

        fn explain_config(&self, _request: &LintRequest) -> crate::engine::ExplainOutcome {
            crate::engine::ExplainOutcome::default()
        }
    }

    fn requests_for(args: &[&str], input: &[u8]) -> Vec<LintRequest> {
        requests_with_env(args, input, &crate::env::MapEnv::default())
    }

    fn requests_with_env(
        args: &[&str],
        input: &[u8],
        env: &crate::env::MapEnv,
    ) -> Vec<LintRequest> {
        let tree = cli::command();
        let args: Vec<OsString> = args.iter().map(OsString::from).collect();
        let matches = tree.try_get_matches_from(args).expect("parses");
        let (_, m) = matches.subcommand().expect("lint");
        let recorder = Recorder::default();
        let mut err = Vec::new();
        let console = output::Console { env, color: false };
        lint_with(
            m,
            Resolved {
                offline: crate::resolve_globals(m, env).offline,
                diff_scope: None,
                upgrade: UpgradeHelp::default(),
                mode: lint_settings::RunMode::new(flag_mode(m), None),
                network: RunNetwork::default(),
                stdin_identity: None,
            },
            &mut &*input,
            &recorder,
            console,
            &mut Vec::new(),
            &mut err,
        )
        .expect("lint runs");
        recorder.0.into_inner()
    }

    /// The offline state that preflight resolves from the injected environment, not only the
    /// `--offline` flag, reaches the lint request.
    #[test]
    fn the_resolved_offline_state_reaches_the_lint_request() {
        let env = crate::env::MapEnv::new(&[("SLOPVAC_OFFLINE", "1")], false);
        let requests = requests_with_env(&["slopvac", "lint", "--stdin"], b"", &env);
        assert!(requests[0].offline, "the injected SLOPVAC_OFFLINE is lost");
    }

    #[test]
    fn stdin_language_and_mode_reach_the_linter() {
        let cases: &[(&[&str], &str, &str)] = &[
            (&["slopvac", "lint", "--stdin"], "markdown", "prose"),
            (
                &["slopvac", "lint", "--stdin", "--language", "html"],
                "html",
                "prose",
            ),
            (
                &[
                    "slopvac",
                    "lint",
                    "--stdin",
                    "--mode",
                    "code-comments",
                    "--language",
                    "python",
                ],
                "python",
                "code-comments",
            ),
        ];
        for (args, language, mode) in cases {
            let got = requests_for(args, b"x\n");
            assert_eq!(got.len(), 1, "{args:?}");
            assert_eq!(
                got[0].stdin_plan,
                Some(StdinPlan {
                    mode,
                    language: (*language).to_owned()
                }),
                "{args:?}"
            );
            assert_eq!(got[0].stdin.as_deref(), Some(&b"x\n"[..]), "{args:?}");
        }
    }

    #[test]
    fn file_runs_carry_no_stdin_plan() {
        let got = requests_for(&["slopvac", "lint", "a.md"], b"");
        assert_eq!(got[0].stdin_plan, None);
    }

    fn globals_for(args: &[&str], vars: &[(&str, &str)], tty: bool) -> Globals {
        let tree = cli::command();
        let args: Vec<OsString> = args.iter().map(OsString::from).collect();
        let args = cli::insert_default_command(args, &tree);
        let matches = tree.try_get_matches_from(args).expect("parses");
        resolve_globals(&matches, &MapEnv::new(vars, tty))
    }

    #[test]
    fn flags_before_and_after_the_subcommand_both_count() {
        let cases: &[(&[&str], bool, bool)] = &[
            (&["slopvac", "--offline", "lint", "a.md"], true, false),
            (&["slopvac", "lint", "a.md", "--offline"], true, false),
            (&["slopvac", "a.md", "--offline"], true, false),
            (
                &["slopvac", "lint", "a.md", "--color", "always"],
                false,
                true,
            ),
            (&["slopvac", "--color=always", "doctor"], false, true),
            (&["slopvac", "lint", "a.md", "--no-color"], false, false),
            (&["slopvac", "lint", "a.md"], false, false),
        ];
        for (args, offline, color) in cases {
            let got = globals_for(args, &[], false);
            assert_eq!((got.offline, got.color), (*offline, *color), "{args:?}");
        }
    }

    #[test]
    fn environment_feeds_the_globals() {
        assert!(
            globals_for(
                &["slopvac", "lint", "a"],
                &[("SLOPVAC_OFFLINE", "1")],
                false
            )
            .offline
        );
        assert!(globals_for(&["slopvac", "lint", "a"], &[("FORCE_COLOR", "1")], false).color);
        assert!(!globals_for(&["slopvac", "lint", "a"], &[("NO_COLOR", "1")], true).color);
        assert!(
            !globals_for(
                &["slopvac", "lint", "a", "--color", "never"],
                &[("FORCE_COLOR", "1")],
                true
            )
            .color
        );
    }

    #[test]
    fn color_flag_scan_takes_the_last_value() {
        let a = |v: &[&str]| v.iter().map(OsString::from).collect::<Vec<_>>();
        assert_eq!(
            scan_color_flag(&a(&["s", "--color", "always", "--no-color"])),
            Some(ColorChoice::Never)
        );
        assert_eq!(
            scan_color_flag(&a(&["s", "--color=always"])),
            Some(ColorChoice::Always)
        );
        assert_eq!(scan_color_flag(&a(&["s", "x"])), None);
    }

    #[test]
    fn an_unresolvable_cache_directory_is_a_migrate_io_failure() {
        let reason = slopvac_fs::cache_dir_with(&|_| Err(std::env::VarError::NotPresent), &|| None)
            .expect_err("no home directory")
            .to_string();
        assert_eq!(
            cache_dir_failed(&reason).to_string(),
            "error[migrate-io-failed]: cache directory: cannot determine the home directory"
        );
    }
}

#[cfg(test)]
#[allow(
    clippy::unwrap_used,
    clippy::expect_used,
    reason = "test code: a panic is a failed test"
)]
pub(crate) mod after_run_update_tests {
    use std::sync::Arc;
    use std::sync::atomic::{AtomicUsize, Ordering};

    use super::*;
    use crate::env::MapEnv;

    /// A fetcher that counts its calls and fails each one.
    #[derive(Default)]
    struct Counting(AtomicUsize);

    impl slopvac_update::fetch::Fetcher for Counting {
        fn get(
            &self,
            _url: &str,
            _limit: u64,
        ) -> Result<Vec<u8>, slopvac_update::fetch::FetchError> {
            self.0.fetch_add(1, Ordering::SeqCst);
            Err(slopvac_update::fetch::FetchError::Network("503".to_owned()))
        }
    }

    /// The fetches of the notice after `command` with a stale cache, when the run left the
    /// policy of its configs as `found`, and whether a notice came from the cache.
    pub(crate) fn after(command: &str, found: Option<preflight::Network>) -> (usize, bool) {
        let cwd = tempfile::tempdir().unwrap();
        let cache = tempfile::tempdir().unwrap();
        let file = cache.path().join("update-check.json");
        std::fs::write(&file, r#"{"checked_at":1,"latest":"99.0.0"}"#).unwrap();
        let matches = crate::cli::command()
            .try_get_matches_from(["slopvac", command, "x.md"])
            .unwrap();
        let preflight = Preflight::run(
            preflight::Mode::of(&matches),
            cwd.path(),
            None,
            UpgradeHelp::default(),
        );
        let context = Context {
            preflight: &preflight,
            refusal: None,
            diff_scope: None,
            out_check: None,
            lint_network: RunNetwork::default(),
        };
        context.lint_network.set(found);
        let env = MapEnv::new(
            &[("SLOPVAC_CACHE_DIR", cache.path().to_str().unwrap())],
            false,
        );
        let mut rt = after_run_update(&context, &env, false, preflight.network());
        rt.current = "1.0.0".to_owned();
        let counting = Arc::new(Counting::default());
        rt.fetcher = Arc::clone(&counting) as _;
        let notice = rt.notice(Some(command)).is_some();
        (counting.0.load(Ordering::SeqCst), notice)
    }

    /// A `lint` or `genre` run that ends before it finds the network policy of its configs, as
    /// one whose `--config` does not load does, refreshes no stale cache and gives no notice.
    #[rstest::rstest]
    #[case::lint("lint")]
    #[case::genre("genre")]
    fn a_run_with_no_policy_of_its_configs_fetches_nothing(#[case] command: &str) {
        assert_eq!(after(command, None), (0, false));
    }

    /// The control: the same run that found a permissive policy refreshes the stale cache once
    /// and gives the notice from it.
    #[test]
    fn a_run_with_a_permissive_policy_refreshes_the_stale_cache() {
        assert_eq!(
            after("lint", Some(preflight::Network::default())),
            (1, true)
        );
    }
}

#[cfg(test)]
mod plugin_dir_tests {
    use super::*;
    use crate::env::MapEnv;

    /// Publish takes its project root from the config that the preflight read. The test removes
    /// that config after the preflight and before publish asks for it, as another process could:
    /// the root stays the project, not the subdirectory the command runs in.
    #[test]
    #[allow(clippy::unwrap_used, reason = "test code: a panic is a failed test")]
    fn publish_keeps_the_preflight_root_when_the_config_goes_away_after_the_preflight() {
        let dir = tempfile::tempdir().unwrap();
        let project = std::fs::canonicalize(dir.path()).unwrap();
        let file = project.join("slopvac.toml");
        std::fs::write(&file, "schema_version = 3\n").unwrap();
        let sub = project.join("sub");
        std::fs::create_dir(&sub).unwrap();
        let preflight = Preflight::run(preflight::Mode::Strict, &sub, None, UpgradeHelp::default());
        std::fs::remove_file(&file).unwrap();
        let config = strict_config(&preflight);
        assert_eq!(project_root(&sub, config.as_deref()), project);
    }

    /// The preflight of `plugins publish` is strict, so it always runs and reads the config that
    /// publish then uses.
    #[test]
    #[allow(clippy::unwrap_used, reason = "test code: a panic is a failed test")]
    fn the_preflight_of_publish_is_strict() {
        let matches = crate::cli::command()
            .try_get_matches_from([
                "slopvac",
                "plugins",
                "publish",
                "--to",
                "oci://h/a/b",
                "--signature",
                "s",
            ])
            .unwrap();
        assert_eq!(preflight::Mode::of(&matches), preflight::Mode::Strict);
    }

    #[test]
    fn the_plugin_store_is_in_the_data_directory_and_not_in_the_cache() {
        let env = MapEnv::new(
            &[
                ("XDG_DATA_HOME", "/xdg/data"),
                ("XDG_CACHE_HOME", "/xdg/cache"),
                ("XDG_STATE_HOME", "/xdg/state"),
            ],
            false,
        );
        let dirs = plugin_dirs(&env, PathBuf::from("/project")).unwrap();
        assert!(
            dirs.data_dir.starts_with("/xdg/data"),
            "{:?}",
            dirs.data_dir
        );
        assert!(
            dirs.state_dir.starts_with("/xdg/state"),
            "{:?}",
            dirs.state_dir
        );
    }

    /// uv keeps its interpreters in `UV_PYTHON_INSTALL_DIR` when that is absolute, and else in
    /// `uv/python` of the per-user data directory, beside slopvac's own. An empty `PATH` finds no
    /// uv, so a sync of a Python plugin fails closed.
    #[rstest::rstest]
    #[case::absolute(Some("/uv/pythons"), "/uv/pythons")]
    #[case::relative(Some("pythons"), "/xdg/data/uv/python")]
    #[case::unset(None, "/xdg/data/uv/python")]
    fn managed_pythons_are_where_uv_keeps_them(
        #[case] install_dir: Option<&str>,
        #[case] want: &str,
    ) {
        let mut vars = vec![
            ("XDG_DATA_HOME", "/xdg/data"),
            ("XDG_STATE_HOME", "/xdg/state"),
            ("PATH", ""),
        ];
        vars.extend(install_dir.map(|dir| ("UV_PYTHON_INSTALL_DIR", dir)));
        let env = MapEnv::new(&vars, false);
        let dirs = plugin_dirs(&env, PathBuf::from("/project")).unwrap();

        let envs = PythonEnvs::new(&env, &dirs);

        assert_eq!(envs.python_install_dir, Path::new(want));
        assert_eq!(envs.uv, None);
    }

    /// The runner works from the config snapshot that the command resolved and never discovers
    /// the config again: given project A's snapshot while the working directory is B, it reads
    /// A's lock.
    #[test]
    fn the_runner_reads_the_project_of_the_resolved_config() {
        let dir = tempfile::tempdir().unwrap();
        let (a, b) = (dir.path().join("a"), dir.path().join("b"));
        let tree = a.join("plugins/p");
        std::fs::create_dir_all(&tree).unwrap();
        std::fs::create_dir_all(a.join(".slopvac")).unwrap();
        std::fs::create_dir_all(&b).unwrap();
        std::fs::write(tree.join("main.txt"), "x").unwrap();
        std::fs::write(a.join("slopvac.toml"), "schema_version = 3\n").unwrap();
        let digest = slopvac_plugins::extract::tree_hash_as(
            &tree,
            slopvac_plugins::extract::ExecSource::Modes,
        )
        .unwrap();
        std::fs::write(
            a.join(".slopvac/plugins.lock"),
            format!(
                "schema_version = 3\n\n[[plugins]]\nid = \"p\"\nkind = \"code\"\n\
                 version = \"1.0.0\"\nslopvac_api = 1\nsource = \"plugins/p\"\n\
                 digest = \"{digest}\"\n"
            ),
        )
        .unwrap();
        let presets = crate::lint_settings::presets();
        let config = slopvac_config::Discovery::new(presets)
            .nearest(&a)
            .unwrap()
            .expect("project A's config");
        let home = dir.path().join("home");
        let (data, state) = (home.join("data"), home.join("state"));
        let env = MapEnv::new(
            &[
                ("XDG_DATA_HOME", data.to_str().unwrap()),
                ("XDG_STATE_HOME", state.to_str().unwrap()),
            ],
            false,
        );

        let found = with_plugin_runner(true, &env, &b, Some(&config), true, |runner, _| {
            Ok(runner.locked_code("p").map(|plugin| plugin.id.to_string()))
        });

        assert_eq!(found.ok().and_then(Result::ok).as_deref(), Some("p"));
    }

    /// Only `plugins search` reads the index cache, so the runner of the other commands needs
    /// no cache directory: with the data and state directories set and no home or cache
    /// directory known, it still builds.
    #[test]
    fn the_runner_needs_no_cache_directory() {
        let dir = tempfile::tempdir().unwrap();
        let (data, state) = (dir.path().join("data"), dir.path().join("state"));
        let env = MapEnv::new(
            &[
                ("XDG_DATA_HOME", data.to_str().unwrap()),
                ("XDG_STATE_HOME", state.to_str().unwrap()),
            ],
            false,
        );
        assert!(index_cache_dir(&env).is_err(), "a cache directory is known");

        let built = with_plugin_runner(true, &env, dir.path(), None, true, |_, _| Ok(()));

        assert!(
            built.is_ok(),
            "{}",
            built.err().map_or_default(|e| e.to_string())
        );
    }

    /// Only an online `plugins add` without `--source` reads the indexes, so only it resolves
    /// the index cache directory: with none known, it carries the setup failure to the read, and
    /// every other run needs none.
    #[rstest::rstest]
    #[case::add_online(&["add", "acme"], false, true)]
    #[case::add_offline(&["add", "acme"], true, false)]
    #[case::add_with_a_source(&["add", "acme", "--source", "oci://ghcr.io/acme/acme"], false, false)]
    #[case::sync(&["sync"], false, false)]
    fn only_an_online_add_without_a_source_needs_the_index_cache(
        #[case] args: &[&str],
        #[case] offline: bool,
        #[case] needs: bool,
    ) {
        let env = MapEnv::new(&[], false);
        assert!(index_cache_dir(&env).is_err(), "a cache directory is known");
        let words = ["slopvac", "plugins"]
            .into_iter()
            .chain(args.iter().copied());
        let matches = cli::command().try_get_matches_from(words).expect("parses");
        let m = matches.subcommand_matches("plugins").expect("plugins");

        let got = add_index_cache(m, offline, &env, None);

        assert_eq!(got.is_some(), needs);
        assert!(got.is_none_or(|cache| cache.is_err()));
    }

    /// A directory that does not resolve is a setup failure, with its own code and not the
    /// trust store's. The binary cannot reach this through a process: its home lookup asks the
    /// account database, so no environment leaves the home unknown.
    #[test]
    fn an_unresolved_index_cache_directory_reports_plugins_setup_failed() {
        let env = MapEnv::new(&[], false);

        let err = index_cache_dir(&env).expect_err("a cache directory is known");

        assert_eq!(err.code, "plugins-setup-failed");
    }

    /// The same failure through the plugins entry: `plugins search` with the data and state
    /// directories set and no home or cache directory reports `plugins-setup-failed`. A fixed
    /// environment knows no account, so this reaches the failure without a process. The
    /// project root and its config are fixed too, so the checkout's own config cannot decide
    /// whether an index is read first.
    #[test]
    fn plugins_search_without_a_cache_directory_reports_plugins_setup_failed_in_a_fixed_project() {
        let dir = tempfile::tempdir().unwrap();
        std::fs::write(dir.path().join("slopvac.toml"), "schema_version = 3\n").unwrap();
        let config = slopvac_config::Discovery::new(crate::lint_settings::presets())
            .nearest(dir.path())
            .unwrap()
            .expect("the project config");
        let (data, state) = (dir.path().join("data"), dir.path().join("state"));
        let env = MapEnv::new(
            &[
                ("XDG_DATA_HOME", data.to_str().unwrap()),
                ("XDG_STATE_HOME", state.to_str().unwrap()),
            ],
            false,
        );
        let matches = cli::command()
            .try_get_matches_from(["slopvac", "plugins", "search", "acme"])
            .expect("parses");
        let m = matches.subcommand_matches("plugins").expect("plugins");

        let got = plugins_in(
            m,
            false,
            &env,
            dir.path(),
            Some(&config),
            &mut Vec::new(),
            &mut Vec::new(),
            &mut false,
        );

        let shown = got.expect_err("the setup fails").to_string();
        assert!(
            shown.starts_with("error[plugins-setup-failed]:"),
            "shown: {shown}"
        );
    }

    /// With no cache directory known, an online `plugins add` without `--source` still reports
    /// each refusal that comes before the index read: a local check, an unknown `--index`, or
    /// an empty selection.
    #[rstest::rstest]
    #[case::outside_a_project(None, &["acme"], "plugins-add-no-config")]
    #[case::invalid_id(None, &["Bad_Id"], "config-invalid-value")]
    #[case::invalid_range(Some(""), &["acme", "--version", "not a range"], "config-invalid-value")]
    #[case::no_index_configured(Some("[index]\ndefault = false\n"), &["acme"], "plugins-add-not-listed")]
    #[case::unknown_index(Some(""), &["acme", "--index", "nope"], "index-unknown")]
    fn with_no_cache_directory_an_add_reports_what_it_finds_before_the_read(
        #[case] table: Option<&str>,
        #[case] args: &[&str],
        #[case] code: &str,
    ) {
        let got = add_with_no_cache_directory(table, args);

        assert_eq!(got.map_err(|e| e.code), Err(code));
    }

    /// An add that reaches the index read with no cache directory known fails with the setup
    /// failure of that directory, and reads no index over a scratch cache.
    #[test]
    fn with_no_cache_directory_an_add_that_reads_an_index_fails_to_set_up() {
        let got = add_with_no_cache_directory(Some(""), &["acme"]);

        let want = index_cache_dir(&MapEnv::new(&[], false)).expect_err("no cache directory");
        let got = got.expect_err("the add was refused");
        assert_eq!((got.code, got.to_string()), (want.code, want.to_string()));
    }

    /// Run `slopvac plugins add <args>` online in a project whose `slopvac.toml` holds `table`,
    /// or outside a project for `None`, with the data and state directories set and no home or
    /// cache directory known.
    fn add_with_no_cache_directory(table: Option<&str>, args: &[&str]) -> Result<u8, CliError> {
        let dir = tempfile::tempdir().unwrap();
        let config = table.map(|table| {
            std::fs::write(
                dir.path().join("slopvac.toml"),
                format!("schema_version = 3\n{table}"),
            )
            .unwrap();
            slopvac_config::Discovery::new(crate::lint_settings::presets())
                .nearest(dir.path())
                .unwrap()
                .expect("the project config")
        });
        let (data, state) = (dir.path().join("data"), dir.path().join("state"));
        let env = MapEnv::new(
            &[
                ("XDG_DATA_HOME", data.to_str().unwrap()),
                ("XDG_STATE_HOME", state.to_str().unwrap()),
            ],
            false,
        );
        assert!(index_cache_dir(&env).is_err(), "a cache directory is known");
        let words = ["slopvac", "plugins", "add"]
            .into_iter()
            .chain(args.iter().copied());
        let matches = cli::command().try_get_matches_from(words).expect("parses");
        let m = matches.subcommand_matches("plugins").expect("plugins");

        plugins_in(
            m,
            false,
            &env,
            dir.path(),
            config.as_deref(),
            &mut Vec::new(),
            &mut Vec::new(),
            &mut false,
        )
    }

    /// An online `plugins add` without `--source` reads the indexes through the same per-user
    /// cache directory as `plugins search`, so the rollback floor and the cache fallback hold
    /// across both commands.
    #[test]
    fn an_online_add_reads_the_index_cache_that_search_reads() {
        let dir = tempfile::tempdir().unwrap();
        let cache_home = dir.path().join("cache");
        let env = MapEnv::new(&[("XDG_CACHE_HOME", cache_home.to_str().unwrap())], false);
        let matches = cli::command()
            .try_get_matches_from(["slopvac", "plugins", "add", "acme"])
            .expect("parses");
        let m = matches.subcommand_matches("plugins").expect("plugins");

        let cache = add_index_cache(m, false, &env, None)
            .expect("an index cache")
            .unwrap();

        let search = slopvac_plugins::index::IndexCache::new(index_cache_dir(&env).unwrap());
        let name = slopvac_plugins::index::DEFAULT_INDEX_NAME;
        assert_eq!(cache.file(name), search.file(name));
        assert!(cache.file(name).is_some_and(|f| f.starts_with(&cache_home)));
    }

    /// With `[index] default = false` and no extra index, no index is selected: the search
    /// sets up no directory, so with no home, data, state or cache directory known it still
    /// has no results, prints nothing and exits 0, online and offline (plugin-index.md).
    #[test]
    fn with_no_index_configured_a_search_needs_no_directory() {
        let dir = tempfile::tempdir().unwrap();
        std::fs::write(
            dir.path().join("slopvac.toml"),
            "schema_version = 3\n[index]\ndefault = false\n",
        )
        .unwrap();
        let config = slopvac_config::Discovery::new(crate::lint_settings::presets())
            .nearest(dir.path())
            .unwrap()
            .expect("the project config");
        let env = MapEnv::new(&[], false);
        assert!(index_cache_dir(&env).is_err(), "a cache directory is known");
        let matches = cli::command()
            .try_get_matches_from(["slopvac", "plugins", "search", "acme"])
            .expect("parses");
        let search = matches
            .subcommand_matches("plugins")
            .and_then(|m| m.subcommand_matches("search"))
            .expect("a search");

        for offline in [false, true] {
            let (mut out, mut err) = (Vec::new(), Vec::new());
            let code = plugin_search(
                search,
                offline,
                &env,
                dir.path(),
                Some(&config),
                SearchStreams::Text {
                    out: &mut out,
                    notices: &mut err,
                },
            );

            assert_eq!(code.map_err(|e| e.to_string()), Ok(0), "offline: {offline}");
            assert_eq!(String::from_utf8_lossy(&out), "", "offline: {offline}");
            assert_eq!(String::from_utf8_lossy(&err), "", "offline: {offline}");
        }
    }

    /// `--index acme` with no index configured names an index that does not exist: the search
    /// refuses with `index-unknown` before it sets up any directory, so with no home known it
    /// still fails (a `CliError` always exits 2) with nothing on stdout, online and offline (plugin-index.md, I14).
    #[test]
    fn with_no_index_configured_a_named_index_is_unknown() {
        let dir = tempfile::tempdir().unwrap();
        std::fs::write(
            dir.path().join("slopvac.toml"),
            "schema_version = 3\n[index]\ndefault = false\n",
        )
        .unwrap();
        let config = slopvac_config::Discovery::new(crate::lint_settings::presets())
            .nearest(dir.path())
            .unwrap()
            .expect("the project config");
        let env = MapEnv::new(&[], false);
        assert!(index_cache_dir(&env).is_err(), "a cache directory is known");
        let matches = cli::command()
            .try_get_matches_from(["slopvac", "plugins", "search", "acme", "--index", "acme"])
            .expect("parses");
        let search = matches
            .subcommand_matches("plugins")
            .and_then(|m| m.subcommand_matches("search"))
            .expect("a search");

        for offline in [false, true] {
            let mut out = Vec::new();
            let result = plugin_search(
                search,
                offline,
                &env,
                dir.path(),
                Some(&config),
                SearchStreams::Text {
                    out: &mut out,
                    notices: &mut Vec::new(),
                },
            );

            let err = result.expect_err("an unknown index is refused");
            assert_eq!(err.code, "index-unknown", "offline: {offline}");
            assert!(err.message.contains("acme"), "{}", err.message);
            assert_eq!(String::from_utf8_lossy(&out), "", "offline: {offline}");
        }
    }
}
