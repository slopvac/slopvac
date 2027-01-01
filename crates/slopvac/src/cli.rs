//! The clap command tree.
//!
//! The CLI epic owns this tree. Other epics expose `command()` and `run()`
//! for their commands and get wired in here.

use clap::{Arg, ArgAction, ArgGroup, Command, value_parser};
use slopvac_report::Format;

use crate::cli_messages::{CliPhrase, IoMessage};

/// Output formats accepted by `lint --format`, in help order.
pub const LINT_FORMATS: [&str; 12] = [
    "text",
    "pretty",
    "full",
    "json",
    "github",
    "sarif",
    "rdjsonl",
    "codeclimate",
    "junit",
    "checkstyle",
    "markdown",
    "html",
];

/// The value parser of `lint --format`: one of [`LINT_FORMATS`], or `plugin:<PLUGIN>:<HOOK>` to
/// render with a reporter hook (plugin-protocol.md, section 5.2). Help and completions list the
/// built-in names. The value stays a string, and [`crate::output::PluginFormat`] reads the
/// plugin form from it.
#[derive(Clone, Copy)]
struct LintFormatParser;

impl clap::builder::TypedValueParser for LintFormatParser {
    type Value = String;

    fn parse_ref(
        &self,
        cmd: &Command,
        arg: Option<&Arg>,
        value: &std::ffi::OsStr,
    ) -> Result<String, clap::Error> {
        if value
            .to_str()
            .is_some_and(|v| crate::output::PluginFormat::parse(v).is_some())
        {
            return Ok(value.to_string_lossy().into_owned());
        }
        clap::builder::PossibleValuesParser::new(LINT_FORMATS).parse_ref(cmd, arg, value)
    }

    fn possible_values(
        &self,
    ) -> Option<Box<dyn Iterator<Item = clap::builder::PossibleValue> + '_>> {
        Some(Box::new(
            LINT_FORMATS
                .iter()
                .map(|name| clap::builder::PossibleValue::new(*name)),
        ))
    }
}

/// Formats for `rules` and `explain`.
pub const INSPECT_FORMATS: [&str; 3] = ["text", "json", "md"];

/// 2.x options that 3.0 removes, with the pointer printed when one is used.
///
/// They are declared hidden so the error is specific, not a generic usage error.
pub const REMOVED_LINT_OPTIONS: [(&str, &str); 5] = [
    ("profile", CliPhrase::RemovedProfile.as_static()),
    ("rules-dir", CliPhrase::RemovedRulesDir.as_static()),
    ("no-vale", CliPhrase::RemovedNoVale.as_static()),
    ("comments", CliPhrase::RemovedComments.as_static()),
    ("binary", CliPhrase::RemovedBinary.as_static()),
];

/// The removed 2.x options each command no longer takes, by command name.
///
/// This table is the one place that names them: the parser declares them from it so that using
/// one gets the pointer, the refusal reads it, and the completion scripts leave them out.
pub const REMOVED_BY_COMMAND: [(&str, &[&str]); 7] = [
    ("lint", &["profile", "rules-dir", "no-vale", "comments"]),
    ("rules", &["profile", "rules-dir"]),
    ("explain", &["profile", "rules-dir"]),
    ("init", &["profile"]),
    ("prime", &["rules-dir"]),
    ("doctor", &["binary"]),
    ("reference", &["rules-dir"]),
];

/// The 2.x commands that 3.0 dropped, with the options each one took.
///
/// 3.0 reads the name of a dropped command as a lint path, so these options would reach `lint`:
/// some as lint options of the same name (`--format`, `--config`), the rest as usage errors.
/// [`removed_command_option`] refuses them first. Options that `lint` itself removed are not
/// listed here: [`REMOVED_BY_COMMAND`] covers them. Each option takes a value unless
/// it is a flag (`--all`, `--no-validate`, `--prune`).
pub const REMOVED_COMMANDS: [(&str, &[&str]); 2] = [
    ("cache", &["all", "prune"]),
    (
        "compile",
        &[
            "config",
            "format",
            "no-validate",
            "outdir",
            "profile",
            "rules-dir",
        ],
    ),
];

/// The options in [`REMOVED_COMMANDS`] that take no value.
const REMOVED_COMMAND_FLAGS: [&str; 3] = ["all", "no-validate", "prune"];

/// The removed options of the command `command`, empty when it has none.
#[must_use]
pub fn removed_names(command: &str) -> &'static [&'static str] {
    REMOVED_BY_COMMAND
        .iter()
        .find(|(name, _)| *name == command)
        .map_or(&[], |(_, names)| *names)
}

/// Whether the tree declares the removed options. The parser does, so that using one gets the
/// pointer; the completion scripts do not, because clap lists hidden long options.
#[derive(Clone, Copy, PartialEq, Eq)]
pub(crate) enum Removed {
    Declare,
    Omit,
}

/// The pointer printed for a removed option.
#[must_use]
pub fn removed_message(name: &str) -> Option<&'static str> {
    REMOVED_LINT_OPTIONS
        .iter()
        .find(|(n, _)| *n == name)
        .map(|(_, message)| *message)
}

/// Declare the removed options of `cmd` hidden, so using one gets the pointer. `Omit` leaves
/// them out.
pub(crate) fn with_removed(mut cmd: Command, removed: Removed) -> Command {
    if removed == Removed::Omit {
        return cmd;
    }
    for name in removed_names(cmd.get_name()) {
        cmd = cmd.arg(
            Arg::new(*name)
                .long(*name)
                .num_args(0..=1)
                .action(clap::ArgAction::Append)
                .hide(true),
        );
    }
    cmd
}

/// `--format` with the values `values` and no default. `lint` has none, because its format
/// depends on the output ([`crate::output::resolve_format`]); the other commands add `text`.
fn format_arg(values: &'static [&'static str], help: &'static str) -> Arg {
    Arg::new("format")
        .long("format")
        .value_name("FORMAT")
        .value_parser(values.to_vec())
        .help(help)
}

/// The id of the group that holds a command's format shorthands.
const SHORTHAND_GROUP: &str = "format-shorthand";

/// The shorthand flags `names` declare, each an alias for `--format <name>`. At most one may be
/// given, and none beside `--format`.
fn with_shorthands(cmd: Command, names: impl IntoIterator<Item = &'static str>) -> Command {
    let mut group = ArgGroup::new(SHORTHAND_GROUP).multiple(false);
    let mut cmd = cmd;
    for name in names {
        group = group.arg(name);
        cmd = cmd.arg(
            Arg::new(name)
                .long(name)
                .action(ArgAction::SetTrue)
                .conflicts_with("format")
                .help(
                    IoMessage::HelpFormatAlias {
                        format: name.to_owned(),
                    }
                    .text(),
                ),
        );
    }
    cmd.group(group)
}

/// The shorthand names of `lint`: one per format that is not laid out for a person.
pub(crate) fn lint_shorthands() -> impl Iterator<Item = &'static str> {
    Format::ALL
        .into_iter()
        .filter(|f| !f.is_human())
        .map(Format::name)
}

/// The shorthand names of `rules` and `explain`.
pub(crate) const INSPECT_SHORTHANDS: [&str; 2] = ["json", "md"];

fn config_arg() -> Arg {
    Arg::new("config")
        .long("config")
        .value_name("FILE")
        .value_parser(value_parser!(std::path::PathBuf))
        .help(CliPhrase::HelpConfig.as_static())
}

/// The help of `lint --language`: the parser names of each mode, from the lists that the
/// option check accepts, so the help cannot name a language that `--stdin` refuses.
fn language_help() -> String {
    let list = |names: &[&str]| {
        names
            .iter()
            .map(|n| format!("`{n}`"))
            .collect::<Vec<_>>()
            .join(", ")
    };
    format!(
        "{} {} {}; {} {}.",
        CliPhrase::HelpLintLanguage.as_static(),
        CliPhrase::ReferenceValues.as_static(),
        list(&crate::stdin::PROSE_LANGUAGES),
        CliPhrase::HelpLintLanguageComments.as_static(),
        list(&crate::stdin::COMMENT_LANGUAGES),
    )
}

fn lint(removed: Removed) -> Command {
    let cmd = Command::new("lint")
        .about(CliPhrase::HelpLintAbout.as_static())
        .arg(
            Arg::new("targets")
                .value_name("PATH")
                .num_args(0..)
                .value_parser(value_parser!(std::path::PathBuf))
                .help(CliPhrase::HelpLintTargets.as_static()),
        )
        .arg(
            Arg::new("stdin")
                .long("stdin")
                .action(ArgAction::SetTrue)
                .help(CliPhrase::HelpLintStdin.as_static()),
        )
        .arg(
            Arg::new("stdin-filename")
                .long("stdin-filename")
                .value_name("PATH")
                .requires("stdin")
                .value_parser(value_parser!(std::path::PathBuf))
                .help(CliPhrase::HelpLintStdinFilename.as_static()),
        )
        .arg(
            Arg::new("language")
                .long("language")
                .value_name("LANG")
                .requires("stdin")
                .help(language_help()),
        )
        .arg(
            Arg::new("mode")
                .long("mode")
                .value_parser(["prose", "code-comments"])
                .help(CliPhrase::HelpLintMode.as_static()),
        )
        .arg(config_arg())
        .arg(
            Arg::new("category")
                .long("category")
                .action(ArgAction::Append)
                .help(CliPhrase::HelpLintCategory.as_static()),
        )
        .arg(
            Arg::new("disable")
                .long("disable")
                .action(ArgAction::Append)
                .help(CliPhrase::HelpLintDisable.as_static()),
        )
        .arg(
            format_arg(&LINT_FORMATS, CliPhrase::HelpLintFormat.as_static())
                .value_parser(LintFormatParser),
        )
        .arg(
            Arg::new("out")
                .long("out")
                .value_name("FILE")
                .value_parser(value_parser!(std::path::PathBuf))
                .help(CliPhrase::HelpLintOut.as_static()),
        )
        .arg(
            Arg::new("open")
                .long("open")
                .action(ArgAction::SetTrue)
                .help(CliPhrase::HelpLintOpen.as_static()),
        );
    lint_run_args(with_shorthands(cmd, lint_shorthands()), removed)
}

fn lint_run_args(cmd: Command, removed: Removed) -> Command {
    let cmd = cmd
        .arg(
            Arg::new("min-score")
                .long("min-score")
                .value_parser(value_parser!(f64))
                .help(CliPhrase::HelpLintMinScore.as_static()),
        )
        .arg(
            Arg::new("max-per-100-words")
                .long("max-per-100-words")
                .value_parser(value_parser!(f64))
                .help(CliPhrase::HelpLintMaxPer100Words.as_static()),
        )
        .arg(
            Arg::new("locale")
                .long("locale")
                .value_name("TAG")
                .value_parser(["en-US", "en-GB", "und"])
                .hide_possible_values(true)
                .help(CliPhrase::HelpLintLocale.as_static()),
        )
        .arg(
            Arg::new("diff-base")
                .long("diff-base")
                .value_name("REV")
                .conflicts_with("diff-working-tree")
                .help(CliPhrase::HelpLintDiffBase.as_static()),
        )
        .arg(
            Arg::new("diff-working-tree")
                .long("diff-working-tree")
                .action(ArgAction::SetTrue)
                .help(CliPhrase::HelpLintDiffWorkingTree.as_static()),
        )
        .arg(
            Arg::new("fix")
                .long("fix")
                .action(ArgAction::SetTrue)
                .help(CliPhrase::HelpLintFix.as_static()),
        )
        .arg(
            Arg::new("dry-run")
                .long("dry-run")
                .action(ArgAction::SetTrue)
                .help(CliPhrase::HelpLintDryRun.as_static()),
        )
        .arg(
            Arg::new("verbose")
                .long("verbose")
                .action(ArgAction::SetTrue)
                .help(CliPhrase::HelpLintVerbose.as_static()),
        )
        .arg(
            Arg::new("explain-config")
                .long("explain-config")
                .action(ArgAction::SetTrue)
                .help(CliPhrase::HelpLintExplainConfig.as_static()),
        );
    with_removed(cmd, removed)
}

fn explain(removed: Removed) -> Command {
    let cmd = Command::new("explain")
        .about(CliPhrase::HelpExplainAbout.as_static())
        .arg(
            Arg::new("rule")
                .value_name("RULE")
                .required(true)
                .help(CliPhrase::HelpExplainRule.as_static()),
        )
        .arg(
            format_arg(&INSPECT_FORMATS, CliPhrase::HelpOutputFormat.as_static())
                .default_value("text"),
        )
        .arg(config_arg());
    with_removed(with_shorthands(cmd, INSPECT_SHORTHANDS), removed)
}

fn rules(removed: Removed) -> Command {
    let cmd = Command::new("rules")
        .about(CliPhrase::HelpRulesAbout.as_static())
        .arg(
            Arg::new("category")
                .long("category")
                .action(ArgAction::Append)
                .help(CliPhrase::HelpRulesCategory.as_static()),
        )
        .arg(
            Arg::new("kind")
                .long("kind")
                .value_name("KIND")
                .value_parser(crate::inspect::kind_names())
                .help(CliPhrase::HelpRulesKind.as_static()),
        )
        .arg(
            Arg::new("genre")
                .long("genre")
                .value_name("GENRE")
                .help(CliPhrase::HelpRulesGenre.as_static()),
        )
        .arg(
            Arg::new("include-excluded")
                .long("include-excluded")
                .action(ArgAction::SetTrue)
                .help(CliPhrase::HelpRulesIncludeExcluded.as_static()),
        )
        .arg(
            format_arg(&INSPECT_FORMATS, CliPhrase::HelpOutputFormat.as_static())
                .default_value("text"),
        )
        .arg(config_arg());
    with_removed(with_shorthands(cmd, INSPECT_SHORTHANDS), removed)
}

fn init(removed: Removed) -> Command {
    let cmd = Command::new("init")
        .about(CliPhrase::HelpInitAbout.as_static())
        .arg(
            Arg::new("force")
                .long("force")
                .action(ArgAction::SetTrue)
                .help(CliPhrase::HelpInitForce.as_static()),
        )
        .arg(
            Arg::new("path")
                .long("path")
                .value_name("FILE")
                .value_parser(value_parser!(std::path::PathBuf))
                .default_value("slopvac.toml")
                .help(CliPhrase::HelpInitPath.as_static()),
        )
        .arg(
            Arg::new("skip-agents")
                .long("skip-agents")
                .action(ArgAction::SetTrue)
                .help(CliPhrase::HelpInitSkipAgents.as_static()),
        )
        .arg(
            Arg::new("harness")
                .long("harness")
                .value_name("HARNESS")
                .action(ArgAction::Append)
                .value_parser(crate::init::harness_names())
                .help(CliPhrase::HelpInitHarness.as_static()),
        )
        .arg(
            Arg::new("no-skills")
                .long("no-skills")
                .action(ArgAction::SetTrue)
                .help(CliPhrase::HelpInitNoSkills.as_static()),
        );
    // Removed in 3.0; `init::run` prints the pointer.
    with_removed(cmd, removed)
}

fn doctor(removed: Removed) -> Command {
    let cmd = Command::new("doctor")
        .about(CliPhrase::HelpDoctorAbout.as_static())
        .arg(
            format_arg(&["text", "json"], CliPhrase::HelpOutputFormat.as_static())
                .default_value("text"),
        )
        .arg(config_arg());
    // Removed in 3.0; `run` prints the pointer.
    with_removed(with_shorthands(cmd, ["json"]), removed)
}

fn self_cmd() -> Command {
    slopvac_update::command::command()
}

/// The `plugins` group, with `--format text|json` and its shorthand `--json` on each
/// subcommand that prints the JSON document (plugins.md, section 8.1).
fn plugins() -> Command {
    slopvac_plugins::command_with(|cmd| {
        let cmd = cmd.arg(
            format_arg(&["text", "json"], CliPhrase::HelpOutputFormat.as_static())
                .default_value("text"),
        );
        with_shorthands(cmd, ["json"])
    })
}

fn completions() -> Command {
    Command::new("completions")
        .about(CliPhrase::HelpCompletionsAbout.as_static())
        .arg(
            Arg::new("shell")
                .value_name("SHELL")
                .required(true)
                .value_parser(value_parser!(clap_complete::Shell)),
        )
}

fn man() -> Command {
    Command::new("man")
        .about(CliPhrase::HelpManAbout.as_static())
        .arg(
            Arg::new("out-dir")
                .long("out-dir")
                .value_name("DIR")
                .value_parser(value_parser!(std::path::PathBuf))
                .help(CliPhrase::HelpManOutDir.as_static()),
        )
}

/// Build the full command tree.
#[must_use]
pub fn command() -> Command {
    command_with(Removed::Declare)
}

/// The command tree for the completion scripts: without the removed 2.x options.
#[must_use]
pub(crate) fn completion_command() -> Command {
    command_with(Removed::Omit)
}

fn command_with(removed: Removed) -> Command {
    Command::new("slopvac")
        .version(env!("CARGO_PKG_VERSION"))
        .about(CliPhrase::HelpRootAbout.as_static())
        .long_about(CliPhrase::HelpRootLongAbout.as_static())
        .subcommand_required(false)
        .arg(
            Arg::new("offline")
                .long("offline")
                .global(true)
                .action(ArgAction::SetTrue)
                .help(CliPhrase::HelpOffline.as_static()),
        )
        .arg(
            Arg::new("color")
                .long("color")
                .global(true)
                .value_name("WHEN")
                .value_parser(["auto", "always", "never"])
                .help(CliPhrase::HelpColor.as_static()),
        )
        .arg(
            Arg::new("no-color")
                .long("no-color")
                .global(true)
                .action(ArgAction::SetTrue)
                .help(CliPhrase::HelpNoColor.as_static()),
        )
        .subcommand(lint(removed))
        .subcommand(explain(removed))
        .subcommand(rules(removed))
        .subcommand(init(removed))
        .subcommand(doctor(removed))
        .subcommand(self_cmd())
        .subcommand(slopvac_lsp::command())
        .subcommand(slopvac_migrate::command())
        .subcommand(crate::report::command())
        .subcommand(slopvac_terms::cli::command().arg(config_arg().global(true)))
        .subcommand(slopvac_context::command())
        .subcommand(slopvac_config::validate::command())
        .subcommand(slopvac_agents::setup::command())
        .subcommand(with_removed(slopvac_agents::prime::command(), removed))
        .subcommand(slopvac_agents::review::command().arg(config_arg()))
        .subcommand(slopvac_agents::claims::command())
        .subcommand(plugins())
        .subcommand(completions())
        .subcommand(man())
        .subcommand(
            Command::new("cli-reference")
                .about(CliPhrase::HelpCliReferenceAbout.as_static())
                .hide(true),
        )
        .subcommand(crate::onboard::command())
        .subcommand(crate::reference::command(removed))
}

/// Options that take a value before the subcommand and so must be skipped
/// when looking for the first real token.
const GLOBAL_WITH_VALUE: [&str; 1] = ["--color"];
const GLOBAL_FLAGS: [&str; 2] = ["--offline", "--no-color"];

/// The index of the first argument that is not a global option, if there is one.
fn command_index(args: &[std::ffi::OsString]) -> Option<usize> {
    let mut i = 1;
    while let Some(arg) = args.get(i).and_then(|a| a.to_str()) {
        if GLOBAL_FLAGS.contains(&arg) || (arg.starts_with("--color=")) {
            i += 1;
        } else if GLOBAL_WITH_VALUE.contains(&arg) {
            i += 2;
        } else {
            break;
        }
    }
    (i < args.len()).then_some(i)
}

/// The removed option that an invocation of a dropped 2.x command carries, as
/// `(command, option)` with `option` as written (`--format`).
///
/// The decision reads the command line only, never the file system. `Some` when the first word
/// is a command in [`REMOVED_COMMANDS`] that 3.0 does not have and every later word is one of
/// that command's options, alone, as `--option=value` or followed by its value. Any other word,
/// including a target after `--`, makes the invocation a lint of that target: `None`.
#[must_use]
pub fn removed_command_option(
    args: &[std::ffi::OsString],
    cmd: &Command,
) -> Option<(&'static str, String)> {
    let i = command_index(args)?;
    let first = args[i].to_str()?;
    if cmd.get_subcommands().any(|s| s.get_name() == first) {
        return None;
    }
    let (command, options) = REMOVED_COMMANDS.iter().find(|(name, _)| *name == first)?;
    let mut found = None;
    let mut rest = args[i + 1..].iter().peekable();
    while let Some(arg) = rest.next() {
        let name = arg.to_str()?.strip_prefix("--")?;
        if name.is_empty() {
            // Everything after `--` is a target.
            return rest.next().map_or(found, |_| None);
        }
        let (name, value) = name
            .split_once('=')
            .map_or((name, None), |(n, v)| (n, Some(v)));
        if !options.contains(&name) {
            return None;
        }
        // A value never consumes `--`: it stays the separator before targets.
        if value.is_none()
            && !REMOVED_COMMAND_FLAGS.contains(&name)
            && rest.peek().is_some_and(|next| next.as_os_str() != "--")
        {
            rest.next();
        }
        found.get_or_insert_with(|| (*command, format!("--{name}")));
    }
    found
}

/// Insert `lint` when the invocation starts with a path or a lint option.
#[must_use]
pub fn insert_default_command(
    args: Vec<std::ffi::OsString>,
    cmd: &Command,
) -> Vec<std::ffi::OsString> {
    let Some(i) = command_index(&args) else {
        return args;
    };
    let first = args[i].to_string_lossy();
    let known = first == "help"
        || matches!(first.as_ref(), "-h" | "--help" | "-V" | "--version")
        || cmd.get_subcommands().any(|s| s.get_name() == first);
    if known {
        return args;
    }
    let mut out = args;
    out.insert(i, "lint".into());
    out
}
