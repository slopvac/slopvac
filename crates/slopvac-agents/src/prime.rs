//! `slopvac prime`: guidance for agents, rendered from Markdown topics.
//!
//! Each topic is a Markdown file under `topics/`, embedded at build time. A topic
//! may open with `<!-- summary: ... -->`, which feeds the index in the base topic.
//! The base topic's command list and topic index come from the clap tree and the
//! registry, so they cannot drift from the code. `.slopvac/PRIME.md` adds project notes after
//! a topic: the built-in text comes first and the notes follow as labelled data.

use std::fmt::Write as _;
use std::path::{Path, PathBuf};

use cap_std::ambient_authority;
use cap_std::fs::Dir;
use clap::{Arg, ArgMatches, Command};
use minijinja::syntax::SyntaxConfig;
use minijinja::{Environment, UndefinedBehavior, Value, context};
use slopvac_fs::InputKind;

use crate::error::AgentsError;
use crate::guidance::{Guidance, Report, Review, ReviewDepth, Write};
use crate::harness;
use crate::messages::{AgentsPhrase, AgentsText, PrimeText, quoted};
use crate::models::{self, Evals};
use crate::review::ReviewType;
use crate::setup::{EXIT_FINDINGS, EXIT_INCOMPLETE, EXIT_OK};

/// Schema version the topics name for lint JSON and config.
pub const SCHEMA_VERSION: u8 = 3;

/// The base topic; it has no name on the command line.
const BASE: &str = include_str!("../topics/base.md.j2");

/// Topics in index order: name and source.
const TOPICS: [(&str, &str); 8] = [
    ("write", include_str!("../topics/write.md.j2")),
    ("review", include_str!("../topics/review.md.j2")),
    ("report", include_str!("../topics/report.md.j2")),
    ("diagrams", include_str!("../topics/diagrams.md.j2")),
    ("configure", include_str!("../topics/configure.md.j2")),
    ("migrate", include_str!("../topics/migrate.md.j2")),
    ("setup", include_str!("../topics/setup.md.j2")),
    ("rules", include_str!("../topics/rules.md.j2")),
];

/// How much detail a topic renders.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub enum Level {
    /// Names and checklists only.
    Minimal,
    /// The standard text.
    #[default]
    Default,
    /// Everything.
    Full,
}

impl Level {
    /// The name used in config and on the command line.
    #[must_use]
    pub fn name(self) -> &'static str {
        match self {
            Self::Minimal => "minimal",
            Self::Default => "default",
            Self::Full => "full",
        }
    }
}

/// The build channel, which the `report` topic names. The binary sets it from its own version;
/// no flag, variable or config key changes it.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub enum ReportChannel {
    /// A stable release, a development build or a version that does not parse.
    #[default]
    Stable,
    /// A release candidate.
    Candidate,
}

impl ReportChannel {
    /// The value the `report` topic reads.
    #[must_use]
    pub fn name(self) -> &'static str {
        match self {
            Self::Stable => "stable",
            Self::Candidate => "candidate",
        }
    }
}

/// The issue reporting consent that `slopvac report consent` recorded, which the `report` topic
/// names. The binary reads it from the user's record; a record that cannot be read is `Unset`.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub enum ReportConsent {
    /// The user ran `slopvac report consent on`.
    On,
    /// The user ran `slopvac report consent off`.
    Off,
    /// No record, or one that cannot be read.
    #[default]
    Unset,
}

impl ReportConsent {
    /// The value the `report` topic reads.
    #[must_use]
    pub fn name(self) -> &'static str {
        match self {
            Self::On => "on",
            Self::Off => "off",
            Self::Unset => "unset",
        }
    }
}

/// Guidance settings for one render.
#[derive(Debug, Clone, Default)]
pub struct Settings {
    /// The `[guidance]` controls. `level` here wins over `guidance.level`.
    pub guidance: Guidance,
    /// Detail level.
    pub level: Level,
    /// Render the review topic for one type; `None` shows how to pick.
    pub review_type: Option<ReviewType>,
    /// The build channel, for the `report` topic.
    pub report_channel: ReportChannel,
    /// The recorded reporting consent, for the `report` topic.
    pub report_consent: ReportConsent,
    /// The `prime` snippets of the synced plugins that the config lists, in load order. The
    /// base topic shows them as data after the built-in guidance.
    pub plugin_notes: Vec<PluginNote>,
    /// Print the built-in guidance only, with no plugin snippet and no project notes, as the
    /// fallback when the checked load refuses a plugin.
    pub built_in_only: bool,
}

/// What the checked prime load of the synced plugins gives a render.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum PluginLoad {
    /// The load read these snippets, in load order; the base topic shows them.
    Notes(Vec<PluginNote>),
    /// The load refused a plugin: the render prints the built-in guidance only.
    Refused,
}

/// One `prime` snippet of a synced plugin, as the checked prime load read it.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct PluginNote {
    /// The plugin that ships the snippet.
    pub plugin: String,
    /// The snippet file, relative to the plugin root.
    pub path: String,
    /// The snippet text.
    pub text: String,
}

impl From<slopvac_plugin_loader::PrimeSnippet<'_>> for PluginNote {
    fn from(snippet: slopvac_plugin_loader::PrimeSnippet<'_>) -> Self {
        Self {
            plugin: snippet.plugin.to_string(),
            path: snippet.path.to_owned(),
            text: snippet.text.to_owned(),
        }
    }
}

/// The topic names, in index order.
#[must_use]
pub fn topic_names() -> Vec<&'static str> {
    TOPICS.iter().map(|(n, _)| *n).collect()
}

fn split_summary(source: &str) -> (&str, &str) {
    let Some(first) = source.lines().next() else {
        return ("", source);
    };
    match first
        .strip_prefix("<!-- summary:")
        .and_then(|s| s.strip_suffix("-->"))
    {
        Some(summary) => (
            summary.trim(),
            source[first.len()..].trim_start_matches(['\r', '\n']),
        ),
        None => ("", source),
    }
}

struct CommandLine {
    usage: String,
    about: String,
}

fn positional(arg: &Arg) -> String {
    let name = arg.get_id().as_str().to_uppercase();
    let many = arg.get_num_args().is_some_and(|r| r.max_values() > 1);
    let dots = if many { "..." } else { "" };
    if arg.is_required_set() {
        format!("<{name}>{dots}")
    } else {
        format!("[{name}]{dots}")
    }
}

fn command_lines(cli: &Command) -> Vec<CommandLine> {
    cli.get_subcommands()
        .filter(|c| !c.is_hide_set() && c.get_name() != "help")
        .map(|c| {
            let mut usage = AgentsText::PrimeCommandUsage {
                name: c.get_name().to_owned(),
            }
            .to_string();
            for arg in c.get_positionals() {
                usage.push(' ');
                usage.push_str(&positional(arg));
            }
            let about = c.get_about().map(ToString::to_string).unwrap_or_default();
            CommandLine {
                usage,
                about: about.trim_end_matches('.').to_owned(),
            }
        })
        .collect()
}

/// Parse `.slopvac/PRIME.md` into `(topic, text)` sections. Text before any topic line
/// belongs to the base topic (`""`), and so does a topic line with no name.
fn overrides(text: &str) -> Vec<(String, String)> {
    const MARK: &str = "<!-- slopvac:topic ";
    let mut out: Vec<(String, String)> = Vec::new();
    for line in text.split_inclusive('\n') {
        if let Some(name) = line
            .trim()
            .strip_prefix(MARK)
            .and_then(|s| s.strip_suffix("-->"))
        {
            out.push((name.trim().to_owned(), String::new()));
        } else if let Some((_, body)) = out.last_mut() {
            body.push_str(line);
        } else if !line.trim().is_empty() {
            out.push((String::new(), line.to_owned()));
        }
    }
    out
}

/// Where the project's notes live, relative to the project root.
const NOTES_PATH: &str = ".slopvac/PRIME.md";

/// The most notes text prime reads.
const NOTES_CAP: u64 = 64 * 1024;

/// What the project's notes add to a topic.
enum Notes {
    /// No notes file, or nothing in it for the topic.
    None,
    /// Text for the topic, shown as data after the built-in guidance.
    Text(String),
    /// Slopvac refused the file. Show a fixed notice and no file text.
    Refused(PrimeText),
}

fn refusal(kind: Option<InputKind>) -> PrimeText {
    match kind {
        Some(InputKind::Symlink) => PrimeText::OverrideSymlink,
        Some(InputKind::NotRegular) => PrimeText::OverrideNotRegular,
        Some(InputKind::TooLarge) => PrimeText::OverrideTooLarge,
        Some(InputKind::NotUtf8) => PrimeText::OverrideNotUtf8,
        Some(InputKind::MultiplyLinked) => PrimeText::OverrideHardlinked,
        _ => PrimeText::OverrideUnreadable,
    }
}

/// Read `.slopvac/PRIME.md` under `root` through the confined reader and pick the text for
/// `topic`. A refused file yields a notice, and the built-in guidance stands alone.
fn project_notes(root: &Path, topic: &str) -> Notes {
    let dir = match Dir::open_ambient_dir(root, ambient_authority()) {
        Ok(dir) => dir,
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => return Notes::None,
        Err(_) => return Notes::Refused(PrimeText::OverrideUnreadable),
    };
    let text = match slopvac_fs::read_capped_regular_to_string_in(
        &dir,
        Path::new(NOTES_PATH),
        NOTES_CAP,
    ) {
        Ok(text) => text.replace("\r\n", "\n"),
        Err(e) if e.input_kind() == Some(InputKind::NotFound) => return Notes::None,
        Err(e) => return Notes::Refused(refusal(e.input_kind())),
    };
    let sections = overrides(&text);
    let names = topic_names();
    if sections
        .iter()
        .any(|(n, _)| !n.is_empty() && !names.contains(&n.as_str()))
    {
        return Notes::Refused(PrimeText::OverrideUnknownTopic);
    }
    match sections.into_iter().find(|(n, _)| n == topic) {
        Some((_, body)) if !body.trim().is_empty() => Notes::Text(body),
        _ => Notes::None,
    }
}

/// The info string of the fence around the project's notes, which agents parse as Markdown.
const PROJECT_NOTES_INFO: &str = "text project-notes";

/// The info string of the fence around one plugin snippet, which agents parse as Markdown.
const PLUGIN_NOTES_INFO: &str = "text plugin-notes";

/// The length of the longest run of backticks in `text`.
fn longest_backtick_run(text: &str) -> usize {
    text.split(|c| c != '`').map(str::len).max().unwrap_or(0)
}

/// `text` as data: escaped for the terminal, in a fence longer than any backtick run in it,
/// with `info` after the opening fence.
fn fenced(text: &str, info: &str) -> String {
    let mut body = slopvac_sanitize::terminal(text);
    if !body.ends_with('\n') {
        body.push('\n');
    }
    let fence = "`".repeat((longest_backtick_run(&body) + 1).max(3));
    // The fence is Markdown that agents parse as a delimiter around the data, not a message.
    format!("{fence}{info}\n{body}{fence}\n")
}

/// `text` as one-line data: escaped for the terminal on one line, in a Markdown code span
/// whose backtick run is longer than any in it, so no markup or HTML in it can form.
fn code_span(text: &str) -> String {
    let body = slopvac_sanitize::line(text);
    let fence = "`".repeat(longest_backtick_run(&body) + 1);
    // A parser strips one space from each end of a padded span, so padding keeps a backtick
    // or a space at either end of the data. It strips none from a span of only spaces, so such
    // data goes unpadded.
    let pad = if body.starts_with('`')
        || body.ends_with('`')
        || (body.starts_with(' ')
            && body.ends_with(' ')
            && !body.trim_start_matches(' ').is_empty())
    {
        " "
    } else {
        ""
    };
    format!("{fence}{pad}{body}{pad}{fence}")
}

/// After the built-in `out`, a blank line and `addition`.
fn appended(mut out: String, addition: &str) -> String {
    if !out.ends_with('\n') {
        out.push('\n');
    }
    out.push('\n');
    out.push_str(addition);
    out
}

/// After the built-in `out`, each plugin snippet in `notes` as data under one heading, each
/// labelled with its plugin and file. With no snippet, `out` is unchanged.
fn with_plugin_notes(out: String, notes: &[PluginNote]) -> String {
    if notes.is_empty() {
        return out;
    }
    let mut addition = format!(
        "{}\n",
        slopvac_messages::render(&PrimeText::PluginNotesHeading)
    );
    for note in notes {
        let label = PrimeText::PluginNotesLabel {
            plugin: code_span(&note.plugin),
            path: code_span(&note.path),
        };
        let _ = write!(
            addition,
            "\n{}\n\n{}",
            slopvac_messages::render(&label),
            fenced(&note.text.replace("\r\n", "\n"), PLUGIN_NOTES_INFO),
        );
    }
    let _ = writeln!(
        addition,
        "\n{}",
        slopvac_messages::render(&PrimeText::PluginNotesEnd)
    );
    appended(out, &addition)
}

/// After the built-in `out`, append the project's notes or the notice for a refused file.
fn with_project_notes(out: String, root: &Path, topic: &str) -> String {
    let addition = match project_notes(root, topic) {
        Notes::None => return out,
        Notes::Refused(notice) => format!("{}\n", slopvac_messages::render(&notice)),
        Notes::Text(text) => format!(
            "{}\n\n{}\n\n{}\n{}\n",
            slopvac_messages::render(&PrimeText::NotesHeading),
            slopvac_messages::render(&PrimeText::NotesLabel),
            fenced(&text, PROJECT_NOTES_INFO),
            slopvac_messages::render(&PrimeText::NotesEnd),
        ),
    };
    appended(out, &addition)
}

fn render_template(
    name: &str,
    source: &str,
    settings: &Settings,
    cli: &Command,
) -> Result<String, AgentsError> {
    let mut env = Environment::new();
    env.set_undefined_behavior(UndefinedBehavior::Strict);
    env.set_syntax(
        SyntaxConfig::builder()
            .trim_blocks(true)
            .lstrip_blocks(true)
            .keep_trailing_newline(true)
            .build()
            .map_err(|e| {
                AgentsError::usage(
                    AgentsText::PrimeSyntaxFailed {
                        detail: e.to_string(),
                    }
                    .to_string(),
                )
            })?,
    );
    let commands: Vec<Value> = command_lines(cli)
        .into_iter()
        .map(|c| context! { usage => c.usage, about => c.about })
        .collect();
    // A topic whose control is "off" leaves the index; the index line is the pointer to each
    // enabled step, so the base guide stays within its word budget.
    let topics: Vec<Value> = TOPICS
        .iter()
        .filter(|(n, _)| settings.guidance.topic_enabled(n))
        .map(|(n, s)| {
            let ask = *n == "review" && settings.guidance.review == Review::Ask;
            context! { name => *n, summary => split_summary(s).0, ask => ask }
        })
        .collect();
    let ctx = context! {
        version => env!("CARGO_PKG_VERSION"),
        level => settings.level.name(),
        exit_ok => EXIT_OK,
        exit_findings => EXIT_FINDINGS,
        exit_incomplete => EXIT_INCOMPLETE,
        schema_version => SCHEMA_VERSION,
        harnesses => harness::names(),
        model_guidance => models::prime_guidance(&Evals::embedded()?, settings.review_type),
        migrate_guide => slopvac_migrate::prime_migrate(),
        review_type => settings.review_type.map_or("auto", ReviewType::name),
        write => settings.guidance.write == Write::Auto,
        review => match settings.guidance.review {
            Review::Auto => "auto",
            Review::Ask => "ask",
            Review::Off => "off",
        },
        review_depth => match settings.guidance.review_depth {
            ReviewDepth::SelfReview => "self",
            ReviewDepth::Subagent => "subagent",
            ReviewDepth::Adversary => "adversary",
        },
        report => settings.guidance.report == Report::Ask,
        report_channel => settings.report_channel.name(),
        report_consent => settings.report_consent.name(),
        commands => commands,
        topics => topics,
    };
    let body = split_summary(source).1.replace("\r\n", "\n");
    env.render_str(&body, ctx).map_err(|e| {
        AgentsError::usage(
            AgentsText::PrimeTopicRenderFailed {
                topic: quoted(name),
                detail: e.to_string(),
            }
            .to_string(),
        )
    })
}

/// Render a topic (`None` is the base topic) for `cli`. The base topic then shows the plugin
/// snippets of `settings`. Last come the project notes that `.slopvac/PRIME.md` under `root`
/// holds for the topic. With `settings.built_in_only`, the render stops after the built-in
/// guidance.
pub fn render(
    topic: Option<&str>,
    settings: &Settings,
    cli: &Command,
    root: &Path,
) -> Result<String, AgentsError> {
    let name = topic.unwrap_or("");
    if let Some(notice) = settings.guidance.disabled_notice(name) {
        return Ok(notice);
    }
    let source = if name.is_empty() {
        BASE
    } else {
        TOPICS
            .iter()
            .find(|(n, _)| *n == name)
            .map(|(_, s)| *s)
            .ok_or_else(|| {
                AgentsError::usage(
                    AgentsText::PrimeTopicUnknown {
                        topic: quoted(name),
                        choices: topic_names().join(", "),
                    }
                    .to_string(),
                )
            })?
    };
    let mut out = render_template(name, source, settings, cli)?;
    while out.contains("\n\n\n") {
        out = out.replace("\n\n\n", "\n\n");
    }
    if settings.built_in_only {
        return Ok(out);
    }
    if name.is_empty() {
        out = with_plugin_notes(out, &settings.plugin_notes);
    }
    Ok(with_project_notes(out, root, name))
}

/// Check that every `slopvac <command>` and `--flag` that a topic names in a
/// code span exists in `cli`. Returns one message per problem. The CLI crate
/// runs this against the real tree.
#[must_use]
pub fn check_topics(cli: &Command) -> Vec<String> {
    let mut problems = Vec::new();
    let names = std::iter::once(None).chain(topic_names().into_iter().map(Some));
    let variants = [
        None,
        Some(ReviewType::Mechanical),
        Some(ReviewType::Update),
        Some(ReviewType::Rewrite),
    ];
    // Every branch of the `report` topic: not opted in, attended and unattended.
    let reports = [
        (ReportChannel::Stable, ReportConsent::Unset),
        (ReportChannel::Stable, ReportConsent::On),
        (ReportChannel::Candidate, ReportConsent::On),
    ];
    for topic in names {
        for review_type in variants {
            for (report_channel, report_consent) in reports {
                let settings = Settings {
                    level: Level::Full,
                    review_type,
                    report_channel,
                    report_consent,
                    ..Settings::default()
                };
                let Ok(text) = render(topic, &settings, cli, Path::new("/nonexistent")) else {
                    problems.push(
                        AgentsText::PrimeCheckNotRendered {
                            topic: quoted(topic),
                        }
                        .to_string(),
                    );
                    continue;
                };
                for span in text.split('`').skip(1).step_by(2) {
                    problems.extend(check_span(span, cli, topic));
                }
            }
        }
    }
    problems.sort();
    problems.dedup();
    problems
}

fn check_span(span: &str, cli: &Command, topic: Option<&str>) -> Vec<String> {
    let mut words = span.split_whitespace();
    if words.next() != Some("slopvac") {
        return Vec::new();
    }
    let Some(first) = words.next() else {
        return Vec::new();
    };
    let at = topic.unwrap_or("base");
    if first.starts_with('-') {
        return Vec::new();
    }
    let Some(sub) = cli.find_subcommand(first) else {
        return vec![
            AgentsText::PrimeCheckUnknownCommand {
                at: at.to_owned(),
                span: span.to_owned(),
                command: quoted(first),
            }
            .to_string(),
        ];
    };
    words
        .filter(|w| w.starts_with("--"))
        .filter(|w| {
            let flag = w.trim_end_matches(['.', ',']);
            let flag = flag.trim_start_matches("--");
            !sub.get_arguments().any(|a| a.get_long() == Some(flag))
                && !cli.get_arguments().any(|a| a.get_long() == Some(flag))
        })
        .map(|w| {
            AgentsText::PrimeCheckUnknownFlag {
                at: at.to_owned(),
                span: span.to_owned(),
                flag: w.to_owned(),
            }
            .to_string()
        })
        .collect()
}

/// The `prime` subcommand, for the CLI epic to mount.
#[must_use]
pub fn command() -> Command {
    Command::new("prime")
        .about(AgentsPhrase::PrimeAbout.as_static())
        .arg(
            Arg::new("topic")
                .value_name("TOPIC")
                .value_parser(clap::builder::PossibleValuesParser::new(topic_names()))
                .help(AgentsPhrase::PrimeTopic.as_static()),
        )
        .arg(
            Arg::new("level")
                .long("level")
                .value_parser(["minimal", "default", "full"])
                .help(AgentsPhrase::PrimeLevel.as_static()),
        )
        .arg(
            Arg::new("type")
                .long("type")
                .value_parser(["mechanical", "update", "rewrite"])
                .help(AgentsPhrase::PrimeType.as_static()),
        )
        .arg(
            Arg::new("config")
                .long("config")
                .value_name("FILE")
                .value_parser(clap::value_parser!(PathBuf))
                .help(AgentsPhrase::PrimeConfig.as_static()),
        )
}

/// Run the parsed `prime` command. `cli` is the root command, so the base
/// topic lists its subcommands. `root` is the project directory. The caller supplies the
/// build channel and the recorded consent that the `report` topic follows, and what the
/// checked load of the synced plugins gave: the snippets that the base topic shows, or a
/// refusal, after which the topic prints the built-in guidance only.
pub fn run(
    matches: &ArgMatches,
    cli: &Command,
    root: &Path,
    report_channel: ReportChannel,
    report_consent: ReportConsent,
    plugins: PluginLoad,
) -> Result<String, AgentsError> {
    let config = matches.get_one::<PathBuf>("config").map(PathBuf::as_path);
    let guidance = Guidance::load(root, config)?;
    let level = match matches.get_one::<String>("level").map(String::as_str) {
        Some("minimal") => Level::Minimal,
        Some("full") => Level::Full,
        Some(_) => Level::Default,
        None => guidance.level,
    };
    let (plugin_notes, built_in_only) = match plugins {
        PluginLoad::Notes(notes) => (notes, false),
        PluginLoad::Refused => (Vec::new(), true),
    };
    let settings = Settings {
        level,
        guidance,
        review_type: matches
            .get_one::<String>("type")
            .and_then(|t| ReviewType::parse(t)),
        report_channel,
        report_consent,
        plugin_notes,
        built_in_only,
    };
    let mut out = render(
        matches.get_one::<String>("topic").map(String::as_str),
        &settings,
        cli,
        root,
    )?;
    if !out.ends_with('\n') {
        let _ = writeln!(out);
    }
    Ok(out)
}

#[cfg(test)]
mod tests {
    use pulldown_cmark::{Event, Parser};
    use rstest::rstest;

    use super::code_span;

    /// The text of each code span that a `CommonMark` parser reads in `markdown`.
    fn parsed_spans(markdown: &str) -> Vec<String> {
        Parser::new(markdown)
            .filter_map(|e| match e {
                Event::Code(c) => Some(c.into_string()),
                _ => None,
            })
            .collect()
    }

    /// A parser reads back exactly the value: a value of only spaces keeps its length, a value
    /// with a space at each end keeps both, and a backtick at either end stays data.
    #[rstest]
    #[case::one_space(" ")]
    #[case::three_spaces("   ")]
    #[case::spaces_around(" a ")]
    #[case::two_spaces_around("  a  ")]
    #[case::leading_space(" a")]
    #[case::trailing_space("a ")]
    #[case::plain("prime/notes.md")]
    #[case::inner_space("a b")]
    #[case::leading_backtick("`a")]
    #[case::trailing_backtick("a`")]
    #[case::only_backticks("``")]
    #[case::inner_backticks("a``b`c")]
    fn code_span_parses_back_to_the_value(#[case] value: &str) {
        let span = code_span(value);
        assert_eq!(parsed_spans(&span), [value], "{span:?}");
    }
}
