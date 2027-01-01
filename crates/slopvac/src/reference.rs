//! `slopvac reference`: the Markdown reference of the rules that ship with slopvac
//! (compat rows `cmd:reference`, `opt:reference:--write`, `opt:reference:--check`,
//! `behavior:reference-write`, `behavior:reference-check`).
//!
//! The document is generated reference prose, which the prose gate covers in
//! `docs/reference/rules.md`, so its text stays in this file. The lines the command prints
//! about the file come from the catalog in `messages.rs`.
//!
//! The document lists every rule of [`Catalog::load`]: the core rules and the term-casing
//! rules. A category that two rule sets hold is one section. Categories sort by plugin and id, rules by their qualified id, and the checked
//! rules come before the judgement rules. Lines end in a line feed only.

use std::collections::BTreeSet;
use std::io::Write;
use std::path::{Component, Path, PathBuf};

use crate::guarded_write::write_guarded;
use clap::{Arg, ArgAction, ArgMatches, Command, value_parser};
use serde::Serialize;
use slopvac_config::{Presets as _, Resolved, Setting};
use slopvac_engine::{BuiltInMetrics, MetricFacts, disable_directive, enable_directive};
use slopvac_fs::{InputKind, MAX_DOCUMENT_BYTES, ReadOptions, WriteOptions};
use slopvac_messages::Catalog as _;
use slopvac_model::{CategoryName, NonEmptyString};
use slopvac_rules::{LoadedCategory, LoadedRule, Match, MatchKind};

use crate::cli_messages::{CliPhrase, IoMessage};
use crate::errors::CliError;
use crate::exit;
use crate::inspect::KINDS;
use crate::rule_catalog::Catalog;
use crate::run::write_stdout;

mod messages;

use messages::ReferenceText;
pub(crate) use messages::message_entries;

/// The `reference` subcommand.
pub(crate) fn command(removed: crate::cli::Removed) -> Command {
    let cmd = Command::new("reference")
        .about(CliPhrase::HelpReferenceAbout.as_static())
        .arg(
            Arg::new("write")
                .long("write")
                .value_name("FILE")
                .value_parser(value_parser!(PathBuf))
                .help(CliPhrase::HelpReferenceWrite.as_static()),
        )
        .arg(
            Arg::new("check")
                .long("check")
                .action(ArgAction::SetTrue)
                .help(CliPhrase::HelpReferenceCheck.as_static()),
        );
    crate::cli::with_removed(cmd, removed)
}

/// Run `slopvac reference`: print the document, write it to the `--write` file, or compare
/// that file with it under `--check`.
///
/// # Errors
/// `usage` for `--check` without `--write` and for a `--write` path that does not end in a
/// file name, `input-unreadable` when the file to check cannot be read, `output-failed` when a
/// write fails, and the load errors of [`Catalog::load`]. A stale file is not an error: the
/// command prints `reference-stale` and exits 1.
pub(crate) fn run(
    m: &ArgMatches,
    out: &mut dyn Write,
    err_out: &mut dyn Write,
) -> Result<u8, CliError> {
    let target = m.get_one::<PathBuf>("write");
    let check = m.get_flag("check");
    if check && target.is_none() {
        let entry = IoMessage::Usage {
            detail: ReferenceText::CheckNeedsWrite.text(),
        };
        return Err(CliError::from_catalog(&entry));
    }
    if target.is_some_and(|path| !ends_in_file_name(path)) {
        let entry = IoMessage::Usage {
            detail: ReferenceText::WriteNeedsFileName.text(),
        };
        return Err(CliError::from_catalog(&entry));
    }
    let catalog = Catalog::load()?;
    let doc = render(&catalog);
    let Some(path) = target else {
        return write_stdout(out, doc.as_bytes());
    };
    let root = std::env::current_dir().unwrap_or_default();
    let shown = PathBuf::from(slopvac_fs::display_under_root(path, &root));
    if check {
        return match first_difference(path, doc.as_bytes(), &shown)? {
            None => write_stdout(
                out,
                line(&ReferenceText::Current { path: shown }).as_bytes(),
            ),
            Some(at) => {
                let stale = ReferenceText::Stale {
                    path: shown,
                    line: at,
                };
                let err = CliError::escaping(stale.code(), &stale.text());
                writeln!(err_out, "{err}").map_err(|e| write_failed(e.kind()))?;
                Ok(exit::GATE_FAILED)
            }
        };
    }
    write_file(path, doc.as_bytes(), &shown)?;
    let wrote = ReferenceText::Wrote {
        path: shown,
        count: catalog.rules().count(),
    };
    write_stdout(out, line(&wrote).as_bytes())
}

/// Whether the last component of `path`, as the user wrote it, is a file name: not `.` or
/// `..`, and with no `/` after it. `Path::components` drops a trailing `/` and a trailing `/.`,
/// so the bytes are read as well.
fn ends_in_file_name(path: &Path) -> bool {
    let bytes = path.as_os_str().as_encoded_bytes();
    matches!(path.components().next_back(), Some(Component::Normal(_)))
        && !bytes.ends_with(b"/")
        && !bytes.ends_with(b"/.")
}

/// A stdout line that shows a path, escaped for the terminal.
fn line(text: &ReferenceText) -> String {
    format!("{}\n", slopvac_sanitize::line(&text.text()))
}

fn write_failed(kind: std::io::ErrorKind) -> CliError {
    IoMessage::output_failed(&IoMessage::RunOutputFailed {
        kind: kind.to_string(),
    })
}

/// The first line, counted from 1, where the file at `path` differs from `want`. `None` when
/// the two are equal byte for byte. A missing file differs at line 1.
///
/// The path resolves with `slopvac_fs::resolve_stepwise_existing`, which follows links and
/// `..` as `--write` does, so both options mean one file. It stops at the first directory that
/// does not exist, and such a path is a missing file. The read stops one byte past the length
/// of `want`, so a file of any size compares, and memory stays bounded by that length.
fn first_difference(path: &Path, want: &[u8], shown: &Path) -> Result<Option<usize>, CliError> {
    let unreadable = |reason: String| {
        let entry = IoMessage::InputUnreadable {
            detail: ReferenceText::ReadFailed {
                path: shown.to_path_buf(),
                reason,
            }
            .text(),
        };
        CliError::escaping(entry.code(), &entry.text())
    };
    // A path through a missing directory names no file, as the kernel would open it, even
    // when a later `..` leads back to one that exists. The resolution stops there, so nothing
    // after the missing directory, such as a link loop, can fail it. Only `--write` resolves
    // such a path by name.
    let resolved = match std::env::current_dir()
        .and_then(|cwd| slopvac_fs::resolve_stepwise_existing(&cwd, path))
    {
        Ok(resolved) if resolved.through_missing => None,
        Ok(resolved) => Some(resolved.path),
        Err(e) if e.kind() == std::io::ErrorKind::NotADirectory => None,
        Err(e) => return Err(unreadable(e.kind().to_string())),
    };
    let limit = u64::try_from(want.len()).map_or(MAX_DOCUMENT_BYTES, |len| len.saturating_add(1));
    let have =
        match resolved.map(|p| slopvac_fs::read_regular_prefix(&p, limit, ReadOptions::new())) {
            Some(Ok(bytes)) => bytes,
            None => Vec::new(),
            Some(Err(e)) if e.input_kind() == Some(InputKind::NotFound) => Vec::new(),
            Some(Err(e)) => {
                return Err(unreadable(
                    e.input_kind()
                        .map_or_else(|| e.to_string(), |kind| kind.as_str().to_owned()),
                ));
            }
        };
    let same = have.iter().zip(want).take_while(|(a, b)| a == b).count();
    if same == have.len() && same == want.len() {
        return Ok(None);
    }
    let newlines = want.iter().take(same).filter(|b| **b == b'\n').count();
    Ok(Some(newlines + 1))
}

/// Write `bytes` to `path` in one atomic replace, creating missing parent directories, under
/// the link rule of `crate::guarded_write`.
fn write_file(path: &Path, bytes: &[u8], shown: &Path) -> Result<(), CliError> {
    write_guarded(path, bytes, WriteOptions::new()).map_err(|err| {
        let entry = IoMessage::OutputFailed {
            detail: ReferenceText::WriteFailed {
                path: shown.to_path_buf(),
                reason: err.reason,
            }
            .text(),
        };
        CliError::escaping(entry.code(), &entry.text())
    })
}

/// The reference document for `catalog`.
pub(crate) fn render(catalog: &Catalog) -> String {
    render_with(catalog, &BuiltInMetrics)
}

/// [`render`], with what the reference says of each metric from `metrics`.
fn render_with(catalog: &Catalog, metrics: &dyn MetricFacts) -> String {
    let mut categories: Vec<(String, &LoadedCategory)> = catalog
        .plugin_categories()
        .map(|(plugin, c)| (format!("{plugin}:{}", c.id()), c))
        .collect();
    categories.sort_by(|a, b| a.0.cmp(&b.0));
    // `category_rules` pairs each rule with the one category value that `plugin_categories`
    // yields for its plugin and id, so a category that two sets hold collects both sets' rules.
    let held = catalog.category_rules();
    let part = |judgement: bool| -> Vec<(&str, &LoadedCategory, Vec<&LoadedRule>)> {
        categories
            .iter()
            .filter_map(|(id, c)| {
                let mut rules: Vec<&LoadedRule> = held
                    .iter()
                    .filter(|(held_in, _)| std::ptr::eq(*held_in, *c))
                    .map(|(_, r)| *r)
                    .filter(|r| (r.kind() == MatchKind::Judgement) == judgement)
                    .collect();
                rules.sort_by(|a, b| a.id().as_str().cmp(b.id().as_str()));
                (!rules.is_empty()).then_some((id.as_str(), *c, rules))
            })
            .collect()
    };
    let checked = part(false);
    let judgement = part(true);
    let off = catalog.off_by_default();
    let checked_count: usize = checked.iter().map(|(_, _, r)| r.len()).sum();
    let judgement_count: usize = judgement.iter().map(|(_, _, r)| r.len()).sum();

    let mut lines: Vec<String> = vec![
        "# Rules reference".into(),
        String::new(),
        "<!-- Generated by `slopvac reference`. Do not edit: run \
         `slopvac reference --write <path>`. -->"
            .into(),
        String::new(),
        format!(
            "This page lists the rules that ship with slopvac: **{}** in **{}**, and **{}**.",
            counted(checked_count, "checked rule", "checked rules"),
            counted(checked.len(), "category", "categories"),
            counted(judgement_count, "judgement rule", "judgement rules"),
        ),
        String::new(),
        "Checked rules run in the lint engine and can change the lint result. Judgement rules \
         need a reader, so lint never reports them. `slopvac rules --kind judgement --format \
         md` prints a checklist of the judgement rules that are not off, and `slopvac prime \
         write` tells an agent when to read them. `slopvac rules --kind judgement` and \
         `--format json` list every judgement rule with its level."
            .into(),
        String::new(),
        "Rules derived from ASD-STE100 cite a rule number only. This page copies no rule text, \
         worked example or word list entry from that specification. The project wrote every \
         example on this page."
            .into(),
        String::new(),
        "## Categories".into(),
        String::new(),
        disable_directive().into(),
        String::new(),
    ];
    lines.extend(summary_table(&categories, &checked, &judgement));
    lines.extend([
        String::new(),
        enable_directive().into(),
        String::new(),
        "Weight is how much the findings of a category count in the score, before a config \
         changes it. A category that a config or style sets to off, or that `--disable` or \
         `--category` turns off, has weight 0."
            .into(),
        String::new(),
        "**Ships as** is the level that the rule's definition and the core defaults give it. \
         **Genre levels** names each built-in genre that gives the rule another level. Both \
         come from the core defaults and the built-in genres, without any project \
         configuration. A genre marked `from` takes that level from a genre it extends. A document with no named or detected genre \
         is `consumer`. The ids `reference` and `reference-page` name two different genres."
            .into(),
        String::new(),
        "## Checked rules".into(),
        String::new(),
        format!("By kind: {}.", kind_counts(&checked)),
        String::new(),
    ]);
    lines.extend(part_body(&checked, off, metrics));
    lines.extend([
        "## Judgement rules".into(),
        String::new(),
        "These rules need a reader and never produce lint findings. Each one shows its review \
         question and up to two examples."
            .into(),
        String::new(),
    ]);
    lines.extend(part_body(&judgement, off, metrics));
    let mut doc = lines.join("\n");
    let end = doc.trim_end_matches('\n').len();
    doc.truncate(end);
    doc.push('\n');
    doc
}

type Part<'a> = [(&'a str, &'a LoadedCategory, Vec<&'a LoadedRule>)];

fn counted(n: usize, one: &str, many: &str) -> String {
    format!("{n} {}", if n == 1 { one } else { many })
}

/// A GitHub heading anchor: lower case, letters, digits, spaces, `-` and `_` kept, spaces
/// become hyphens.
fn anchor(text: &str) -> String {
    text.to_lowercase()
        .chars()
        .filter(|c| c.is_alphanumeric() || matches!(c, ' ' | '-' | '_'))
        .collect::<String>()
        .trim()
        .replace(' ', "-")
}

fn heading(id: &str, category: &LoadedCategory) -> String {
    format!("{} (`{id}`)", category.title())
}

fn weight(category: &LoadedCategory) -> String {
    format!("{:?}", category.weight().get())
}

fn genres(category: &LoadedCategory) -> Option<String> {
    let names: Vec<String> = category
        .recommended_for()
        .iter()
        .map(|g| format!("`{}`", g.as_str()))
        .collect();
    (!names.is_empty()).then(|| names.join(", "))
}

fn summary_table(
    categories: &[(String, &LoadedCategory)],
    checked: &Part<'_>,
    judgement: &Part<'_>,
) -> Vec<String> {
    let count = |part: &Part<'_>, id: &str| {
        part.iter()
            .find(|(i, _, _)| *i == id)
            .map_or(0, |(_, _, r)| r.len())
    };
    let mut rows = vec![
        "| Category | Checked | Judgement | Weight | Recommended for |".to_owned(),
        "| --- | --: | --: | --: | --- |".to_owned(),
    ];
    let (mut total_checked, mut total_judgement) = (0, 0);
    for (id, category) in categories {
        let (c, j) = (count(checked, id), count(judgement, id));
        if c + j == 0 {
            continue;
        }
        total_checked += c;
        total_judgement += j;
        rows.push(format!(
            "| [{}](#{}) | {c} | {j} | {} | {} |",
            category.title().as_str().replace('|', "\\|"),
            anchor(&heading(id, category)),
            weight(category),
            genres(category).unwrap_or_else(|| "none".to_owned()),
        ));
    }
    rows.push(format!(
        "| **Total** | **{total_checked}** | **{total_judgement}** | | |"
    ));
    rows
}

fn kind_name(kind: MatchKind) -> &'static str {
    KINDS
        .iter()
        .find(|(_, k)| *k == kind)
        .map_or("unknown", |(name, _)| *name)
}

fn kind_counts(part: &Part<'_>) -> String {
    let mut counts: Vec<(&str, usize)> = KINDS
        .iter()
        .map(|(name, kind)| {
            let n = part
                .iter()
                .flat_map(|(_, _, rules)| rules.iter())
                .filter(|r| r.kind() == *kind)
                .count();
            (*name, n)
        })
        .filter(|(_, n)| *n > 0)
        .collect();
    counts.sort_by_key(|(_, n)| std::cmp::Reverse(*n));
    counts
        .iter()
        .map(|(name, n)| format!("{n} {name}"))
        .collect::<Vec<_>>()
        .join(", ")
}

fn kind_blurb(kind: MatchKind) -> &'static str {
    match kind {
        MatchKind::Tokens => "literal phrases, matched on word boundaries",
        MatchKind::Pattern => "a regular expression",
        MatchKind::Substitution => "a from/to map; the message names the replacement",
        MatchKind::Metric => "a counted measurement against a threshold",
        MatchKind::Structure => "block-level shape",
        MatchKind::Capitalization => "a capitalization style",
        MatchKind::Vocabulary => {
            "a lookup in a word list: the project blocklist or the declared terms"
        }
        MatchKind::Judgement => "a reader or a reviewing agent settles it",
    }
}

/// The sections of `part`. A rule of a category in `off` ships off.
fn part_body(
    part: &Part<'_>,
    off: &BTreeSet<CategoryName>,
    metrics: &dyn MetricFacts,
) -> Vec<String> {
    // The core config layer turns some rules off, such as the STE categories. A category entry
    // never sets a judgement rule's level (docs/contract/profiles.md).
    let built_in = built_in_genres();
    let core_off = |rule: &LoadedRule| {
        let id = rule.id().as_str();
        let category = (rule.kind() != MatchKind::Judgement)
            .then(|| id.rsplit_once('.').map_or(id, |(c, _)| c));
        built_in
            .core
            .level(id, category)
            .is_some_and(|l| l.level == slopvac_config::ConfigLevel::Off)
    };
    let mut lines = vec![disable_directive().to_owned(), String::new()];
    for (id, category, rules) in part {
        lines.extend([
            format!("### {}", heading(id, category)),
            String::new(),
            clean(category.description().as_str()),
            String::new(),
        ]);
        let mut meta = format!("Weight **{}**.", weight(category));
        if let Some(genres) = genres(category) {
            meta = format!("{meta} Recommended for {genres}.");
        }
        lines.extend([meta, String::new()]);
        for rule in rules {
            let ships_off = off
                .contains(&CategoryName::of(&rule.id().plugin_id(), rule.category()))
                || core_off(rule);
            lines.extend(rule_section(rule, ships_off, &built_in, metrics));
        }
    }
    lines.extend([enable_directive().to_owned(), String::new()]);
    lines
}

/// The serde name of a plain value, such as a severity or a scope.
fn word<T: Serialize>(value: &T) -> String {
    serde_json::to_string(value).map_or_default(|quoted| quoted.trim_matches('"').to_owned())
}

fn clean(text: &str) -> String {
    text.split_whitespace().collect::<Vec<_>>().join(" ")
}

fn ticked<T: Serialize>(values: impl IntoIterator<Item = T>) -> String {
    values
        .into_iter()
        .map(|v| format!("`{}`", word(&v)))
        .collect::<Vec<_>>()
        .join(", ")
}

/// `text` as a code span, with a fence longer than any run of backticks inside it.
fn code_span(text: &str) -> String {
    let longest = text
        .split(|c| c != '`')
        .map(str::len)
        .max()
        .unwrap_or_default();
    let fence = "`".repeat(longest + 1);
    let pad = if text.starts_with('`') || text.ends_with('`') {
        " "
    } else {
        ""
    };
    format!("{fence}{pad}{text}{pad}{fence}")
}

/// The link to the page of a checked `core` rule, which shows its examples.
fn page_line(rule: &LoadedRule) -> Option<String> {
    if rule.kind() == MatchKind::Judgement {
        return None;
    }
    let base = slopvac_report::RenderOptions::default().docs_base?;
    let (category, name) = rule.id().as_str().strip_prefix("core:")?.rsplit_once('.')?;
    Some(format!(
        "- **Examples.** <{base}v3/rules/{category}/{name}/>"
    ))
}

fn reference_line(rule: &LoadedRule) -> Option<String> {
    let citation = &rule.rule().citation;
    let url = citation.url.as_deref();
    let with_url = |base: String| match url {
        Some(u) => format!("{base}, <{u}>"),
        None => base,
    };
    if let Some(ste) = &citation.ste_ref {
        let ste = ste.to_string();
        let (issue, number) = ste.split_once(':').unwrap_or(("", ste.as_str()));
        return Some(with_url(format!("ASD-STE100 issue {issue}, rule {number}")));
    }
    if let Some(orwell) = &citation.orwell_ref {
        return Some(with_url(format!("Orwell 1946, rule {orwell}")));
    }
    url.filter(|u| !u.contains("github.com/srobroek/slopvac"))
        .map(|u| format!("<{u}>"))
}

/// The level `rule` ships at: its definition's level, or `off` with that level as the one it
/// reports at once a config turns it on.
fn ships_as(rule: &LoadedRule, ships_off: bool) -> String {
    let level = word(&rule.rule().severity);
    if ships_off {
        format!("off ({level} when enabled)")
    } else {
        level
    }
}

/// One built-in genre, with the settings that its chain applies over the core defaults.
struct BuiltInGenre {
    /// The genre id, such as `reference`.
    id: &'static str,
    /// The ids of the genres of its chain, lowest first and the genre itself last, one for
    /// each of `layers`.
    chain: Vec<&'static str>,
    /// The settings of each genre of the chain, as a run applies them.
    layers: Vec<Vec<Setting>>,
    /// The core defaults with every layer of the chain applied.
    resolved: Resolved,
}

/// The core defaults, and the built-in genres in id order.
struct Genres {
    /// The core defaults alone.
    core: Resolved,
    /// The built-in genres, loaded at the first rule of the `core` plugin.
    genres: std::cell::OnceCell<Vec<BuiltInGenre>>,
}

/// The core defaults, and the built-in genres to load when a rule needs them.
fn built_in_genres() -> Genres {
    Genres {
        core: Resolved::from_layers([slopvac_config::core_defaults()]),
        genres: std::cell::OnceCell::new(),
    }
}

/// The built-in genres, in id order.
fn load_genres() -> Vec<BuiltInGenre> {
    let registry = crate::lint_settings::genre_registry();
    let presets = crate::lint_settings::core_presets();
    let mut out: Vec<BuiltInGenre> = registry
        .ids()
        .into_iter()
        .filter_map(|key| {
            let id = registry.spec(key)?.id.as_str();
            let chain: Vec<&str> = registry
                .chain(key)
                .ok()?
                .iter()
                .map(|g| g.id.as_str())
                .collect();
            let layers = presets.genre_chain(id);
            let resolved = Resolved::from_layers(
                std::iter::once(slopvac_config::core_defaults()).chain(layers.iter().cloned()),
            );
            Some(BuiltInGenre {
                id,
                chain,
                layers,
                resolved,
            })
        })
        .collect();
    out.sort_by_key(|g| g.id);
    out
}

/// A built-in genre that gives a rule another level than the one it ships at.
#[derive(Debug, PartialEq, Eq)]
struct GenreLevel {
    /// The genre id.
    genre: &'static str,
    /// The level the genre gives the rule, as config spells it.
    level: &'static str,
    /// The genre of the chain that sets the level, when it is a genre that `genre` extends.
    from: Option<&'static str>,
}

/// The built-in genres that give `rule` another level than it ships at, without project
/// overrides, in genre order. The level of each genre is the one its chain resolves over the
/// core defaults, inheritance included, as for a document of that genre.
fn genre_levels(rule: &LoadedRule, ships_off: bool, genres: &Genres) -> Vec<GenreLevel> {
    // The built-in genres are files of the core plugin, and a run qualifies their bare keys to
    // `core`, so they set the levels of core rules only.
    if rule.id().plugin_id().as_str() != slopvac_model::RESERVED_ID {
        return Vec::new();
    }
    let id = rule.id().as_str();
    let category =
        (rule.kind() != MatchKind::Judgement).then(|| id.rsplit_once('.').map_or(id, |(c, _)| c));
    let shipped = if ships_off {
        "off".to_owned()
    } else {
        word(&rule.rule().severity)
    };
    let named = |resolved: &Resolved| resolved.level(id, category).map(|l| l.level.as_str());
    // A rule that the core defaults name ships at their level.
    let shipped = named(&genres.core).map_or(shipped, str::to_owned);
    genres
        .genres
        .get_or_init(load_genres)
        .iter()
        .filter_map(|genre| {
            let level = named(&genre.resolved).filter(|level| *level != shipped)?;
            // The highest genre of the chain whose own settings name the rule or its category.
            let from = genre
                .layers
                .iter()
                .zip(&genre.chain)
                .rev()
                .find(|(layer, _)| named(&Resolved::from_layers([(*layer).clone()])).is_some())
                .map(|(_, from)| *from)
                .filter(|from| *from != genre.id);
            Some(GenreLevel {
                genre: genre.id,
                level,
                from,
            })
        })
        .collect()
}

/// The `Genre levels` item for `levels`: each level with the genres that give it.
fn genre_line(levels: &[GenreLevel]) -> Option<String> {
    let mut by_level: Vec<(&str, Vec<String>)> = Vec::new();
    for l in levels {
        let name = match l.from {
            Some(from) => format!("`{}` (from `{from}`)", l.genre),
            None => format!("`{}`", l.genre),
        };
        match by_level.iter_mut().find(|(level, _)| *level == l.level) {
            Some((_, names)) => names.push(name),
            None => by_level.push((l.level, vec![name])),
        }
    }
    let parts: Vec<String> = by_level
        .into_iter()
        .map(|(level, names)| format!("{level} in {}", names.join(", ")))
        .collect();
    (!parts.is_empty()).then(|| format!("- **Genre levels.** {}.", parts.join("; ")))
}

/// The What, Why and Fix items of `r`, each when the rule states it. What and Why go
/// through [`slopvac_sanitize::line`], which escapes a control or bidi character and leaves
/// the Markdown of the bundled text as written.
fn guidance(r: &slopvac_rules::Rule) -> impl Iterator<Item = String> {
    let escaped = |t: &NonEmptyString| slopvac_sanitize::line(&clean(t.as_str()));
    [
        ("What", r.what.as_ref().map(escaped)),
        ("Why", r.why.as_ref().map(escaped)),
        ("Fix", r.fix.as_deref().map(clean)),
    ]
    .into_iter()
    .filter_map(|(label, text)| text.map(|t| format!("- **{label}.** {t}")))
}

/// `tags` as code spans in a list: `` `A` ``, `` `A` or `B` `` or `` `A`, `B` or `C` ``. The open
/// quote tag, two backticks, gets a longer fence.
fn tag_list<'a>(tags: impl IntoIterator<Item = &'a slopvac_rules::PennTag>) -> String {
    let names: Vec<String> = tags.into_iter().map(|t| code_span(t.as_str())).collect();
    match names.split_last() {
        Some((last, [])) => last.clone(),
        Some((last, rest)) => format!("{} or {last}", rest.join(", ")),
        None => String::new(),
    }
}

/// One `pos` entry as a clause: which token it reads, and the tags it passes.
fn pos_clause(entry: &slopvac_rules::PosCondition) -> String {
    let group = format!("the `{}` group", entry.group.as_str());
    let token = match entry.token {
        None => group,
        Some(neighbour) => format!("the token {} {group}", neighbour.relation()),
    };
    let past = entry.skip.as_ref().map_or_else(String::new, |skip| {
        format!(", past tokens tagged {},", tag_list(skip.iter()))
    });
    let test = match (&entry.tags, &entry.not_tags) {
        (Some(tags), _) => format!("is tagged {}", tag_list(tags.iter())),
        (None, Some(tags)) => format!("is not tagged {}", tag_list(tags.iter())),
        (None, None) => String::new(),
    };
    format!("{token}{past} {test}")
}

/// The `pos` entries of a pattern rule as one line, or none for a rule without them. A match is
/// reported only when every entry passes, so the clauses are joined as one condition. An entry
/// whose group is optional passes when the group takes no part, which the last sentence says.
fn pos_line(entries: &[slopvac_rules::PosCondition]) -> Option<String> {
    let clauses: Vec<String> = entries.iter().map(pos_clause).collect();
    let text = clauses.join("; ");
    let mut chars = text.chars();
    let first = chars.next()?;
    Some(format!(
        "- **Part of speech.** {}{}. An entry whose group takes no part in the match passes.",
        first.to_uppercase(),
        chars.as_str()
    ))
}

/// The part-of-speech line of a metric rule, when `metrics` says that its metric reads the tags.
fn metric_pos_line(rule: &Match, metrics: &dyn MetricFacts) -> Option<String> {
    let Match::Metric(metric) = rule else {
        return None;
    };
    let name = metric.metric.as_str();
    metrics.reads_tags(name).then(|| {
        format!(
            "- **Part of speech.** The `{name}` metric reads the part-of-speech tags of the text."
        )
    })
}

/// The section of `rule`.
fn rule_section(
    rule: &LoadedRule,
    ships_off: bool,
    genres: &Genres,
    metrics: &dyn MetricFacts,
) -> Vec<String> {
    let r = rule.rule();
    let mut lines = vec![
        format!("#### `{}`", rule.id()),
        String::new(),
        clean(r.name.as_str()),
        String::new(),
        format!(
            "- **Kind.** {} ({})",
            kind_name(rule.kind()),
            kind_blurb(rule.kind())
        ),
    ];
    lines.extend(pos_line(rule.pos_conditions()).or_else(|| metric_pos_line(&r.match_, metrics)));
    lines.push(format!("- **Ships as.** {}", ships_as(rule, ships_off)));
    lines.extend(genre_line(&genre_levels(rule, ships_off, genres)));
    lines.push(format!("- **Scope.** {}", word(&r.scope)));
    if r.text_type != slopvac_text::TextType::Any {
        lines.push(format!("- **Applies to.** {} text", word(&r.text_type)));
    }
    if let Some(applies) = &r.applies_to {
        if let Some(genres) = &applies.genres {
            lines.push(format!("- **Genres.** {}", ticked(genres.iter())));
        }
        if let Some(modes) = &applies.modes {
            lines.push(format!("- **Modes.** {}", ticked(modes.iter())));
        }
    }
    if let Some(gate) = &r.contexts {
        let mut parts = Vec::new();
        if let Some(only) = &gate.only {
            parts.push(format!("only {}", ticked(only.iter())));
        }
        if let Some(skip) = &gate.skip {
            parts.push(format!("skip {}", ticked(skip.iter())));
        }
        lines.push(format!("- **Contexts.** {}", parts.join("; ")));
    }
    lines.extend(guidance(r));
    if let Some(exceptions) = &r.exceptions {
        let names: Vec<String> = exceptions.iter().map(|e| format!("`{}`", e.name)).collect();
        lines.push(format!(
            "- **Suppressible with.** {}. Any other reason is reported, not honoured.",
            names.join(", ")
        ));
    }
    if let Match::Judgement(j) = &r.match_ {
        lines.push(format!("- **Question.** {}", clean(j.question.as_str())));
    }
    if let Some(reference) = reference_line(rule) {
        lines.push(format!("- **Reference.** {reference}"));
    }
    lines.extend(page_line(rule));
    lines.push(format!(
        "- **AI register signal.** `{}` ({})",
        word(&r.ai_signal),
        word(&r.ai_signal_source)
    ));
    if rule.kind() == MatchKind::Judgement {
        for example in r.examples().iter().take(2) {
            let good = example
                .good
                .as_deref()
                .map(clean)
                .filter(|g| !g.is_empty())
                .map_or_else(|| "*(delete it)*".to_owned(), |g| code_span(&g));
            let mut item = format!(
                "- **Not this.** {} **This.** {good}",
                code_span(&clean(&example.bad))
            );
            if let Some(note) = &example.note {
                item.push(' ');
                item.push_str(&clean(note));
            }
            lines.push(item);
        }
    }
    lines.push(String::new());
    lines
}

#[cfg(test)]
mod tests {
    use std::path::PathBuf;

    use slopvac_model::PluginId;
    use slopvac_rules::{CompileOptions, RuleSet};

    use super::*;

    const ABC: &str = r#"{"schema_version":3,"id":"abc","title":"Abc title",
        "description":"Abc description.","weight":0.8,"rules":[
        {"id":"solo","name":"Solo name","message":"m","severity":"warning","scope":"prose",
         "match":{"kind":"tokens","tokens":["zzz"]},
         "ai_signal":"none","ai_signal_source":"unmeasured","citation":{"source":"s"}}]}"#;

    const CAT: &str = r#"{"schema_version":3,"id":"cat","title":"Cat's | title",
        "description":"Cat description.","weight":1.5,
        "recommended_for":["consumer","reference"],"rules":[
        {"id":"zeta","name":"Zeta name","message":"m","severity":"suggestion",
         "scope":"document","match":{"kind":"judgement","question":"Is it so?"},
         "examples":[{"bad":"Bad one.","good":"","note":"A note."},
                     {"bad":"Bad `two`.","good":"Good two."},
                     {"bad":"Bad three.","good":"Good three."}],
         "ai_signal":"weak","ai_signal_source":"catalog",
         "citation":{"source":"s","url":"https://example.com/z"}},
        {"id":"beta","name":"Beta name","message":"m","severity":"warning","scope":"prose",
         "text_type":"procedural","applies_to":{"genres":["reference"]},
         "match":{"kind":"tokens","tokens":["yyy"]},"fix":"Fix beta.",
         "exceptions":[{"name":"quoted"}],
         "ai_signal":"none","ai_signal_source":"unmeasured",
         "citation":{"source":"s","orwell_ref":"2"}},
        {"id":"alpha","name":"Alpha name","message":"m","severity":"error",
         "scope":"sentence","match":{"kind":"tokens","tokens":["xxx"]},
         "ai_signal":"strong","ai_signal_source":"measured",
         "citation":{"source":"s","ste_ref":"9:4.2","url":"https://example.com/ste"}}]}"#;

    fn fixture() -> Catalog {
        let set = RuleSet::from_sources(
            &PluginId::new("t").expect("a plugin id"),
            [
                (PathBuf::from("cat.json"), CAT.to_owned()),
                (PathBuf::from("abc.json"), ABC.to_owned()),
            ],
            &CompileOptions::default(),
        )
        .expect("the fixture loads");
        Catalog::from_sets(vec![set])
    }

    #[test]
    fn the_fixture_catalog_renders_as_the_hand_written_reference() {
        let want = include_str!("../tests/fixtures/reference/fixture.md");
        assert_eq!(render(&fixture()), want);
    }

    /// A pattern rule with a `pos` list names each tag test in its section, after its kind: the
    /// group's own token, and the token before or after it with the tags passed over. A tag
    /// with backticks, such as the open quote, stays one code span.
    #[test]
    fn a_pattern_rule_shows_its_part_of_speech_tests() {
        const POS: &str = r#"{"schema_version":3,"id":"pos","title":"Pos",
            "description":"Pos.","rules":[
            {"id":"tagged","name":"Tagged","message":"m","severity":"warning","scope":"prose",
             "match":{"kind":"pattern","pattern":"\\b(?<only>only)\\s+(?<verb>[a-z]+s)\\b",
               "pos":[{"group":"verb","tags":["VBZ"]},
                      {"group":"only","token":"previous","not_tags":["MD","VB","VBZ","``"]},
                      {"group":"verb","token":"next","skip":["RB","RBR"],"tags":["VBN"]}]},
             "ai_signal":"none","ai_signal_source":"unmeasured","citation":{"source":"s"}}]}"#;
        let set = RuleSet::from_sources(
            &PluginId::new("t").expect("a plugin id"),
            [(PathBuf::from("pos.json"), POS.to_owned())],
            &CompileOptions::default(),
        )
        .expect("the fixture loads");
        let doc = render(&Catalog::from_sets(vec![set]));
        let kind = "- **Kind.** pattern (a regular expression)\n";
        let start = doc.find(kind).expect("the rule has a kind line") + kind.len();
        let line = doc[start..].lines().next().unwrap_or_default();
        assert_eq!(
            line,
            "- **Part of speech.** The `verb` group is tagged `VBZ`; the token before the \
             `only` group is not tagged `MD`, `VB`, `VBZ` or ``` `` ```; the token after the \
             `verb` group, past tokens tagged `RB` or `RBR`, is tagged `VBN`. An entry whose \
             group takes no part in the match passes.",
            "{doc}"
        );
    }

    /// Each shipped rule that reads part-of-speech tags says so after its kind: a pattern rule
    /// by its `pos` tests, and a metric rule when the metrics say that the metric reads tags.
    /// A metric reads none unless they say so.
    #[test]
    fn a_shipped_rule_that_reads_part_of_speech_tags_says_so_after_its_kind() {
        struct Nouns;
        impl MetricFacts for Nouns {
            fn reads_tags(&self, metric: &str) -> bool {
                metric == "multiword_noun_words"
            }
        }
        struct Silent;
        impl MetricFacts for Silent {}

        // The one rule of a shipped category file, with its category. The plugin is not
        // `core`, so the render loads no genre.
        let shipped = |file: &str, rule: &str| {
            let path = Path::new(env!("CARGO_MANIFEST_DIR"))
                .join("../slopvac-plugin-loader/core/categories")
                .join(file);
            let source = std::fs::read_to_string(&path).expect("a shipped category");
            let mut category: serde_json::Value =
                serde_json::from_str(&source).expect("a JSON category");
            let rules = category["rules"].as_array_mut().expect("rules");
            rules.retain(|entry| entry["id"] == rule);
            (PathBuf::from(file), category.to_string())
        };
        let set = RuleSet::from_sources(
            &PluginId::new("t").expect("a plugin id"),
            [
                shipped("ai-tells-structure.json", "only-verb-restriction"),
                shipped("ste-nouns.json", "multiword-noun-too-long"),
            ],
            // The shipped rules hold patterns that only a trusted load compiles.
            &CompileOptions {
                trusted_patterns: true,
                skip_example_check: true,
                ..CompileOptions::default()
            },
        )
        .expect("the shipped rules load");
        let catalog = Catalog::from_sets(vec![set]);
        let after_kind = |doc: &str, id: &str| {
            let mut lines = doc
                .lines()
                .skip_while(|line| *line != format!("#### `{id}`"))
                .skip_while(|line| !line.starts_with("- **Kind.**"));
            lines.next().expect("the rule has a kind line");
            lines.next().unwrap_or_default().to_owned()
        };
        let verb = "t:ai-tells-structure.only-verb-restriction";
        let noun = "t:ste-nouns.multiword-noun-too-long";

        let doc = render_with(&catalog, &Nouns);
        let line = after_kind(&doc, verb);
        assert!(
            line.starts_with("- **Part of speech.**") && line.contains("`VBZ`"),
            "{line}"
        );
        let line = after_kind(&doc, noun);
        assert!(
            line.starts_with("- **Part of speech.**") && line.contains("`multiword_noun_words`"),
            "{line}"
        );

        let line = after_kind(&render_with(&catalog, &Silent), noun);
        assert!(line.starts_with("- **Ships as.**"), "{line}");
    }

    /// A rule of a category that ships off shows `off` with the level it reports at once
    /// enabled. The rules of the other categories keep their shipped level.
    #[test]
    fn a_rule_that_ships_off_shows_off_and_its_enabled_level() {
        let off = CategoryName::new("t:abc").expect("a category name");
        let doc = render(&fixture().with_off_by_default([off].into()));
        let section = |id: &str| {
            let start = doc
                .find(&format!("#### `{id}`"))
                .expect("the rule has a section");
            doc[start..]
                .split("\n- **Scope.**")
                .next()
                .unwrap_or_default()
                .to_owned()
        };
        assert!(
            section("t:abc.solo").ends_with("- **Ships as.** off (warning when enabled)"),
            "{doc}"
        );
        assert!(
            section("t:cat.alpha").ends_with("- **Ships as.** error"),
            "{doc}"
        );
        // The rendering without an off category is the hand-written reference.
        assert_eq!(
            render(&fixture()),
            include_str!("../tests/fixtures/reference/fixture.md")
        );
    }

    /// A genre whose chain sets another level than the rule ships at is listed with it, and
    /// with the genre of the chain whose own entry sets it when that is a genre it extends. A
    /// genre that keeps the shipped level is not listed.
    #[test]
    fn a_genre_that_changes_a_level_is_listed_with_the_genre_it_takes_it_from() {
        let cat = r#"{"schema_version":3,"id":"c","title":"T","description":"d",
            "rules":[{"id":"r","name":"N","message":"m","severity":"suggestion",
             "scope":"prose","match":{"kind":"tokens","tokens":["zzz"]},
             "ai_signal":"none","ai_signal_source":"unmeasured","citation":{"source":"s"}}]}"#;
        let set = RuleSet::from_sources(
            &PluginId::new(slopvac_model::RESERVED_ID).expect("a plugin id"),
            [(PathBuf::from("c.json"), cat.to_owned())],
            &CompileOptions::default(),
        )
        .expect("the fixture loads");
        let catalog = Catalog::from_sets(vec![set]);
        let rule = catalog.rules().next().expect("the fixture has a rule");
        let entry = |key: &str, level: &str| Setting {
            path: key.split(' ').map(str::to_owned).collect(),
            value: serde_json::Value::String(level.to_owned()),
            source: slopvac_config::bare_source(slopvac_model::ConfigLayer::Genre),
            renamed: None,
        };
        let genre = |id, chain: Vec<&'static str>, layers: Vec<Vec<Setting>>| BuiltInGenre {
            id,
            chain,
            resolved: Resolved::from_layers(layers.iter().cloned()),
            layers,
        };
        let genres = Genres {
            core: Resolved::from_layers([slopvac_config::core_defaults()]),
            genres: [
                genre(
                    "base",
                    vec!["base"],
                    vec![vec![entry("rules core:c.r", "warning")]],
                ),
                genre(
                    "child",
                    vec!["base", "child"],
                    vec![vec![entry("rules core:c.r", "warning")], vec![]],
                ),
                genre("plain", vec!["plain"], vec![vec![]]),
                genre(
                    "quiet",
                    vec!["quiet"],
                    vec![vec![entry("categories core:c severity", "off")]],
                ),
                genre(
                    "same",
                    vec!["same"],
                    vec![vec![entry("rules core:c.r", "suggestion")]],
                ),
            ]
            .into_iter()
            .collect::<Vec<_>>()
            .into(),
        };
        let level = |genre, level, from| GenreLevel { genre, level, from };
        assert_eq!(
            genre_levels(rule, false, &genres),
            [
                level("base", "warning", None),
                level("child", "warning", Some("base")),
                level("quiet", "off", None),
            ]
        );
    }

    #[test]
    fn a_control_in_what_or_why_is_escaped_and_markdown_is_kept() {
        let cat = r#"{"schema_version":3,"id":"cat","title":"Cat","description":"d","rules":[
            {"id":"bidi","name":"Bidi","message":"m","severity":"warning","scope":"sentence",
             "match":{"kind":"tokens","tokens":["zzz"]},
             "what":"Flags \u202e `zzz`.","why":"It pads \u2066 the sentence.",
             "ai_signal":"none","ai_signal_source":"unmeasured","citation":{"source":"s"}}]}"#;
        let set = RuleSet::from_sources(
            &PluginId::new("t").expect("a plugin id"),
            [(PathBuf::from("cat.json"), cat.to_owned())],
            &CompileOptions::default(),
        )
        .expect("the fixture loads");
        let doc = render(&Catalog::from_sets(vec![set]));
        let items = |label: &str| -> Vec<&str> {
            doc.lines().filter_map(|l| l.strip_prefix(label)).collect()
        };
        assert_eq!(items("- **What.** "), ["Flags \\u{202e} `zzz`."]);
        assert_eq!(items("- **Why.** "), ["It pads \\u{2066} the sentence."]);
        assert!(!doc.contains(['\u{202e}', '\u{2066}']), "{doc:?}");
    }
}
