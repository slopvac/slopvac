//! `slopvac rules` and `slopvac explain`: list and show the shipped rules
//! (compat rows `cmd:rules`, `cmd:explain`, `opt:rules:*`, `opt:explain:*`,
//! `behavior:inspection-filters`, `behavior:inspection-formats`).
//!
//! Output order is deterministic: category, then rule, as the plugin lists them.

use std::fmt::Write as _;

use clap::ArgMatches;
use serde::Serialize;
use slopvac_engine::{allow_directive, disable_directive, enable_directive};
use slopvac_model::{GenreId, GenreRef};
use slopvac_report::RenderOptions;
use slopvac_rules::{Example, LoadedCategory, LoadedRule, Match, MatchKind};

use crate::cli_messages::IoMessage;
use crate::errors::CliError;
use crate::exit;
use crate::inspect::messages::InspectMessage;
use crate::inspect_output::{ExplainOutput, RuleOutput, RulesOutput};
use crate::lint_settings::category_of;
use crate::rule_catalog::Catalog;
use crate::severity::{Effective, Severities};

mod messages;

/// The entries of the inspection messages, for the registry.
pub use messages::message_entries;

/// The `--kind` values and the match kinds they select.
pub const KINDS: [(&str, MatchKind); 8] = [
    ("tokens", MatchKind::Tokens),
    ("pattern", MatchKind::Pattern),
    ("substitution", MatchKind::Substitution),
    ("metric", MatchKind::Metric),
    ("structure", MatchKind::Structure),
    ("capitalization", MatchKind::Capitalization),
    ("vocabulary", MatchKind::Vocabulary),
    ("judgement", MatchKind::Judgement),
];

/// The `--kind` names, for the clap value parser.
#[must_use]
pub fn kind_names() -> Vec<&'static str> {
    KINDS.iter().map(|(name, _)| *name).collect()
}

fn kind_name(kind: MatchKind) -> &'static str {
    KINDS
        .iter()
        .find(|(_, k)| *k == kind)
        .map_or("unknown", |(name, _)| *name)
}

/// The serde name of a plain enum value such as a severity: a lowercase or kebab-case word,
/// so the JSON string needs no escapes.
fn word<T: Serialize>(value: &T) -> String {
    serde_json::to_string(value).map_or_default(|quoted| quoted.trim_matches('"').to_owned())
}

/// The part of a message a reader sees: slots read as `<name>`, not `{name}`.
fn message_text(message: &str) -> String {
    message.replace('{', "<").replace('}', ">")
}

fn clean(text: &str) -> String {
    text.split_whitespace().collect::<Vec<_>>().join(" ")
}

/// The catalogue as the config of the command describes it: the rules of the synced plugins
/// that the config lists.
fn load(m: &ArgMatches, err: &mut dyn std::io::Write) -> Result<(Catalog, Severities), CliError> {
    let (severities, catalog) = Severities::load(m, err)?;
    let sev = severities.for_catalog(&catalog);
    Ok((catalog, sev))
}

fn url_of(rule: &LoadedRule) -> Option<String> {
    RenderOptions::default().rule_page(rule.id(), rule.category().as_str())
}

fn source_of(rule: &LoadedRule) -> String {
    let c = &rule.rule().citation;
    c.ste_ref
        .as_ref()
        .map(ToString::to_string)
        .or_else(|| c.orwell_ref.clone())
        .unwrap_or_else(|| c.source.to_string())
}

struct Filter {
    categories: Vec<String>,
    kind: Option<MatchKind>,
    genre: Option<GenreRef>,
    /// The keys of the genre and the genres it extends. `resolved` fills it in.
    lineage: Vec<String>,
    include_excluded: bool,
}

impl Filter {
    fn from_matches(m: &ArgMatches) -> Result<Self, CliError> {
        let genre = m
            .get_one::<String>("genre")
            .map(|g| {
                GenreRef::new(g.clone()).map_err(|_| {
                    let detail = InspectMessage::GenreInvalid {
                        genre: format!("{g:?}"),
                    }
                    .text();
                    let entry = IoMessage::Usage { detail };
                    CliError::from_catalog(&entry)
                })
            })
            .transpose()?;
        let kind = m
            .get_one::<String>("kind")
            .and_then(|k| KINDS.iter().find(|(name, _)| name == k).map(|(_, k)| *k));
        Ok(Self {
            categories: m
                .get_many::<String>("category")
                .map_or_default(|v| v.cloned().collect()),
            kind,
            genre,
            lineage: Vec::new(),
            include_excluded: m.get_flag("include-excluded"),
        })
    }

    /// Resolve each `--category` value against the catalogue, so that one value names one
    /// category: a qualified value names that plugin's category, a bare value names the one
    /// category with that id, and a bare value that two plugins share is an error. A value no
    /// category has is a usage error that lists the categories.
    fn resolved(mut self, set: &Catalog) -> Result<Self, CliError> {
        for value in &mut self.categories {
            category_of(set, value)?;
            match set.categories_named(value).as_slice() {
                [(plugin, category)] => *value = format!("{plugin}:{}", category.id()),
                [] => return Err(unknown_category(set, value)),
                _ => {}
            }
        }
        if let Some(genre) = &mut self.genre {
            // The run's genres, its plugins' included, so a bare name that two of its plugins
            // define is refused and a plugin genre goes by its key `<plugin>:<genre>`.
            let genres = match set.context() {
                Some(context) => {
                    crate::lint_settings::check_unambiguous(
                        context.genre_names(),
                        genre.as_str(),
                        None,
                    )?;
                    context.genres()
                }
                None => crate::lint_settings::genre_registry(),
            };
            if let Some(key) = genres.key(genre.as_str())
                && let Ok(key) = GenreRef::new(key.to_owned())
            {
                *genre = key;
            }
            self.lineage = genres.chain_keys(genre.as_str()).map_or_else(
                |_| vec![genre.to_string()],
                |keys| keys.into_iter().map(str::to_owned).collect(),
            );
        }
        Ok(self)
    }

    /// A rule is kept when its category is recommended for the genre, whether or not the rule
    /// ships off (`docs/contract/rules.md`). A rule that names other genres in `applies_to` is
    /// dropped too, unless `--include-excluded`.
    fn keeps(&self, category: &LoadedCategory, rule: &LoadedRule) -> bool {
        // `resolved` made each value the plugin and the category id.
        let own = format!("{}:{}", rule.id().plugin(), category.id());
        if !self.categories.is_empty() && !self.categories.contains(&own) {
            return false;
        }
        if self.kind.is_some_and(|k| k != rule.kind()) {
            return false;
        }
        let Some(genre) = &self.genre else {
            return true;
        };
        // A genre matches by its key, as lint matches `applies_to`: a plugin genre is
        // `<plugin>:<genre>`, which no bare entry names.
        let lists = |genres: &[GenreId]| genres.iter().any(|g| g.as_str() == genre.as_str());
        // A genre inherits the recommendations of the genres it extends (`how-to` extends
        // `consumer`), as it inherits their settings.
        let recommended = category
            .recommended_for()
            .iter()
            .any(|g| self.lineage.iter().any(|k| k == g.as_str()));
        if !recommended {
            return false;
        }
        let excluded = rule
            .rule()
            .applies_to
            .as_ref()
            .and_then(|a| a.genres.as_ref())
            .is_some_and(|genres| !lists(genres));
        self.include_excluded || !excluded
    }
}

fn selected<'a>(set: &'a Catalog, filter: &Filter) -> Vec<(&'a LoadedCategory, &'a LoadedRule)> {
    set.category_rules()
        .into_iter()
        .filter(|(c, r)| filter.keeps(c, r))
        .collect()
}

/// `slopvac rules`.
///
/// # Errors
/// A usage error for a bad `--genre`, or a load error.
pub fn rules(
    m: &ArgMatches,
    out: &mut dyn std::io::Write,
    err: &mut dyn std::io::Write,
) -> Result<u8, CliError> {
    let (set, sev) = load(m, err)?;
    rules_in(&set, &sev, m, out)
}

/// `slopvac rules` over a given catalogue and severities.
fn rules_in(
    set: &Catalog,
    sev: &Severities,
    m: &ArgMatches,
    out: &mut dyn std::io::Write,
) -> Result<u8, CliError> {
    let filter = Filter::from_matches(m)?.resolved(set)?;
    // A genre's checklist and listing show the levels its genre chain gives, as lint applies
    // them to a document of that genre (`docs/contract/profiles.md`, "Judgement rules").
    let in_genre = filter
        .genre
        .as_ref()
        .map(|genre| sev.in_genre(genre.as_str(), set.presets()));
    let sev = in_genre.as_ref().unwrap_or(sev);
    let picked = selected(set, &filter);
    let text = match format_of(m) {
        "json" => rules_json(set, &picked, sev)?,
        "md" => rules_md(&picked, sev),
        _ => rules_text(&picked, sev),
    };
    emit(out, &text)
}

/// The usage error for a `--category` value that no category has.
fn unknown_category(set: &Catalog, value: &str) -> CliError {
    let known = set
        .plugin_categories()
        .map(|(plugin, category)| format!("{plugin}:{}", category.id()))
        .collect::<Vec<_>>()
        .join(", ");
    let detail = InspectMessage::CategoryUnknown {
        category: format!("{value:?}"),
        known,
    }
    .text();
    let entry = IoMessage::Usage { detail };
    CliError::from_catalog(&entry)
}

fn format_of(m: &ArgMatches) -> &str {
    crate::output::format_value(m).unwrap_or("text")
}

fn emit(out: &mut dyn std::io::Write, text: &str) -> Result<u8, CliError> {
    out.write_all(text.as_bytes())
        .and_then(|()| out.flush())
        .map_err(|err| output_failed(err.kind()))?;
    Ok(exit::PASS)
}

fn output_failed(kind: std::io::ErrorKind) -> CliError {
    let detail = InspectMessage::OutputFailed {
        kind: kind.to_string(),
    }
    .text();
    let entry = IoMessage::OutputFailed { detail };
    CliError::from_catalog(&entry)
}

fn rules_text(picked: &[(&LoadedCategory, &LoadedRule)], sev: &Severities) -> String {
    let rows: Vec<[String; 5]> = picked
        .iter()
        .map(|(_, r)| {
            [
                r.id().to_string(),
                kind_name(r.kind()).to_owned(),
                effective(sev, r).level,
                word(&r.rule().scope),
                source_of(r),
            ]
        })
        .collect();
    let mut widths = [0usize; 4];
    for row in &rows {
        for (w, cell) in widths.iter_mut().zip(row) {
            *w = (*w).max(cell.chars().count());
        }
    }
    let mut out = String::new();
    for row in &rows {
        let _ = writeln!(
            out,
            "{:<w0$}  {:<w1$}  {:<w2$}  {:<w3$}  {}",
            row[0],
            row[1],
            row[2],
            row[3],
            row[4],
            w0 = widths[0],
            w1 = widths[1],
            w2 = widths[2],
            w3 = widths[3],
        );
    }
    let categories = picked
        .iter()
        .map(|(c, _)| c.id())
        .collect::<std::collections::BTreeSet<_>>()
        .len();
    let summary = InspectMessage::RulesSummary {
        rules: rows.len(),
        categories,
    };
    let _ = writeln!(out, "{}", summary.text());
    out
}

/// The JSON entry of `rule` at `eff`. A level that is none of the levels cannot be written as
/// a valid document, so it stops the output as `render-failed`, naming the rule and not the
/// configured value.
fn rule_output<'a>(rule: &'a LoadedRule, eff: &Effective) -> Result<RuleOutput<'a>, CliError> {
    RuleOutput::new(rule, eff, url_of(rule)).ok_or_else(|| {
        IoMessage::render_refused(&IoMessage::RuleLevelInvalid {
            rule: rule.id().to_string(),
        })
    })
}

fn rules_json(
    set: &Catalog,
    picked: &[(&LoadedCategory, &LoadedRule)],
    sev: &Severities,
) -> Result<String, CliError> {
    let rules = picked
        .iter()
        .map(|(_, r)| rule_output(r, &effective(sev, r)))
        .collect::<Result<Vec<_>, _>>()?;
    Ok(RulesOutput::new(set, rules).render())
}

/// The Markdown form is the review checklist. It leaves out a judgement rule whose effective
/// level is `off` (`docs/contract/profiles.md`, "Judgement rules"); the text and JSON listings
/// keep every rule with its level.
fn rules_md(picked: &[(&LoadedCategory, &LoadedRule)], sev: &Severities) -> String {
    let listed: Vec<_> = picked
        .iter()
        .filter(|(_, r)| r.kind() != MatchKind::Judgement || effective(sev, r).level != "off")
        .copied()
        .collect();
    let picked = listed.as_slice();
    let intro = if picked.len() == 1 {
        InspectMessage::MdCountOne
    } else {
        InspectMessage::MdCount {
            count: picked.len(),
        }
    };
    let mut out = format!("{}\n\n{}\n", InspectMessage::MdTitle.text(), intro.text());
    let mut body = Vec::new();
    let mut last: Option<&str> = None;
    for (category, rule) in picked {
        if last != Some(category.id().as_str()) {
            let genres: Vec<_> = category
                .recommended_for()
                .iter()
                .map(GenreId::as_str)
                .collect();
            let genres = if genres.is_empty() {
                InspectMessage::MdNoGenre.text()
            } else {
                genres.join(", ")
            };
            let heading = InspectMessage::MdCategoryHeading {
                category: category.id().to_string(),
                genres,
            };
            body.push(format!("## {} {}", category.title(), heading.text()));
            body.push(String::new());
            last = Some(category.id().as_str());
        }
        body.extend(rule_block(rule, sev));
        body.push(String::new());
    }
    if !body.is_empty() {
        body.pop();
        let _ = write!(
            out,
            "\n{}\n{}\n{}\n",
            disable_directive(),
            body.join("\n"),
            enable_directive()
        );
    }
    out
}

fn fenced(text: &str) -> Vec<String> {
    let longest = text
        .split(|c| c != '`')
        .map(str::len)
        .max()
        .unwrap_or_default();
    let fence = "`".repeat((longest + 1).max(3));
    let mut lines = vec![format!("  {fence}text")];
    lines.extend(text.trim_matches('\n').lines().map(|l| {
        if l.is_empty() {
            String::new()
        } else {
            format!("  {l}")
        }
    }));
    lines.push(format!("  {fence}"));
    lines
}

fn example_lines(number: usize, example: &Example) -> Vec<String> {
    let label = InspectMessage::MdExample { number };
    let mut lines = vec![label.text(), String::new()];
    lines.extend(fenced(&example.bad));
    lines.push(String::new());
    match example.good.as_deref() {
        None => lines.push(format!("  {}", InspectMessage::MdGoodNone.text())),
        Some(g) if g.trim().is_empty() => {
            lines.push(format!("  {}", InspectMessage::MdGoodEmpty.text()));
        }
        Some(g) => {
            lines.extend([
                format!("  {}", InspectMessage::MdGood.text()),
                String::new(),
            ]);
            lines.extend(fenced(g));
        }
    }
    if let Some(note) = &example.note {
        lines.extend([
            String::new(),
            format!("  {}", InspectMessage::MdNote.then(&clean(note))),
        ]);
    }
    lines
}

/// The severity after the config layers.
fn effective(sev: &Severities, rule: &LoadedRule) -> Effective {
    let shipped = word(&rule.rule().severity);
    sev.of(rule, &shipped)
}

fn severity_line(eff: &Effective) -> String {
    match (&eff.from, eff.changed()) {
        (Some(from), true) => InspectMessage::MdSeverityConfigured {
            shipped: eff.shipped.clone(),
            level: eff.level.clone(),
            from: slopvac_sanitize::markdown_line(from),
        },
        _ => InspectMessage::MdSeverity {
            level: eff.level.clone(),
        },
    }
    .text()
}

fn question_of(rule: &LoadedRule) -> Option<&str> {
    match &rule.rule().match_ {
        Match::Judgement(j) => Some(j.question.as_str()),
        _ => None,
    }
}

fn source_line(rule: &LoadedRule) -> String {
    let c = &rule.rule().citation;
    let mut parts = vec![clean(c.source.as_str())];
    if let Some(v) = &c.ste_ref {
        // `ste_ref` is the field name in the rule files, which is interface, not prose.
        parts.push(format!("ste_ref `{v}`"));
    }
    if let Some(v) = &c.orwell_ref {
        // `orwell_ref` is the field name in the rule files, which is interface, not prose.
        parts.push(format!("orwell_ref `{v}`"));
    }
    if let Some(v) = &c.url {
        // `url` is the field name in the rule files, which is interface, not prose.
        parts.push(format!("url <{v}>"));
    }
    // The joiner is layout between the fields above.
    parts.join("; ")
}

fn rule_block(rule: &LoadedRule, sev: &Severities) -> Vec<String> {
    let r = rule.rule();
    let mut lines = vec![
        format!("### `{}`: {}", rule.id(), clean(r.name.as_str())),
        String::new(),
        InspectMessage::MdCategory {
            category: rule.category().to_string(),
        }
        .text(),
        InspectMessage::MdScope {
            scope: word(&r.scope),
        }
        .text(),
        InspectMessage::MdKind {
            kind: kind_name(rule.kind()).to_owned(),
        }
        .text(),
        severity_line(&effective(sev, rule)),
    ];
    let described = match question_of(rule) {
        Some(q) => InspectMessage::MdQuestion.then(&clean(q)),
        None => InspectMessage::MdMessage.then(&clean(&message_text(r.message.as_str()))),
    };
    lines.push(described);
    // A rule that states what it flags and why reads what, why, examples, then fix. Any
    // other rule keeps the fix right after its message.
    let reasoned = r.what.is_some() || r.why.is_some();
    if let Some(what) = &r.what {
        let what = slopvac_sanitize::markdown_line(&clean(what.as_str()));
        lines.push(InspectMessage::MdWhat.then(&what));
    }
    if let Some(why) = &r.why {
        let why = slopvac_sanitize::markdown_line(&clean(why.as_str()));
        lines.push(InspectMessage::MdWhy.then(&why));
    }
    let fix = r
        .fix
        .as_deref()
        .map(|f| InspectMessage::MdFix.then(&clean(f)));
    if !reasoned {
        lines.extend(fix.clone());
    }
    for (i, example) in r.examples().iter().enumerate() {
        lines.extend(example_lines(i + 1, example));
    }
    if reasoned {
        lines.extend(fix);
    }
    if let Some(exceptions) = &r.exceptions {
        let names: Vec<_> = exceptions.iter().map(|e| format!("`{}`", e.name)).collect();
        lines.push(InspectMessage::MdExceptions.then(&names.join(", ")));
    }
    lines.push(InspectMessage::MdSource.then(&source_line(rule)));
    if let Some(note) = &r.citation.note {
        lines.push(InspectMessage::MdSourceNote.then(&clean(note)));
    }
    if let Some(url) = url_of(rule) {
        lines.push(InspectMessage::MdPage { url }.text());
    }
    lines
}

fn suppression(rule: &LoadedRule) -> Option<String> {
    let first = rule.rule().exceptions.as_ref()?.iter().next()?;
    Some(allow_directive(
        &rule.id().to_string(),
        &first.name.to_string(),
    ))
}

/// `slopvac explain RULE`.
///
/// # Errors
/// `unknown-rule` when the ID matches no shipped rule; a bare 2.x ID gets a pointer to
/// `slopvac migrate`.
pub fn explain(
    m: &ArgMatches,
    out: &mut dyn std::io::Write,
    err: &mut dyn std::io::Write,
) -> Result<u8, CliError> {
    let (set, sev) = load(m, err)?;
    let asked = m.get_one::<String>("rule").expect("required");
    if let Some(notice) = crate::lint_settings::renamed_on_command_line(asked)? {
        writeln!(err, "{}", slopvac_report::render_notice(&notice)).map_err(|e| {
            IoMessage::output_failed(&IoMessage::RunOutputFailed {
                kind: e.kind().to_string(),
            })
        })?;
    }
    explain_in(&set, &sev, m, out)
}

/// `slopvac explain RULE` over a given catalog and severities.
fn explain_in(
    set: &Catalog,
    sev: &Severities,
    m: &ArgMatches,
    out: &mut dyn std::io::Write,
) -> Result<u8, CliError> {
    let asked = m.get_one::<String>("rule").expect("required");
    // A renamed id explains the rule it became; `explain` reports the rename on stderr.
    let id = slopvac_model::renamed_rule(asked).map_or(asked.as_str(), |new| new);
    let found = slopvac_model::RuleId::new(id.to_owned())
        .ok()
        .and_then(|rid| set.get(&rid));
    let Some(rule) = found else {
        let sentence = if id.contains(':') {
            InspectMessage::RuleUnknown { id: id.to_owned() }
        } else {
            InspectMessage::RuleUnknownHint { id: id.to_owned() }
        };
        return Err(InspectMessage::unknown_rule(&sentence));
    };
    let text = match format_of(m) {
        "json" => {
            let entry = rule_output(rule, &effective(sev, rule))?;
            ExplainOutput::new(entry, suppression(rule)).render()
        }
        "md" => format!(
            "{}\n{}\n{}\n",
            disable_directive(),
            rule_block(rule, sev).join("\n"),
            enable_directive()
        ),
        _ => explain_text(rule, sev),
    };
    emit(out, &text)
}

/// The `What:` and `Why:` lines of `explain`, each when the rule states it. Plugin data
/// supplies both, so each goes through [`slopvac_sanitize::line`].
fn explain_reasons(out: &mut String, r: &slopvac_rules::Rule) {
    if let Some(what) = &r.what {
        let what = slopvac_sanitize::line(what.as_str());
        let _ = writeln!(out, "\n{}", InspectMessage::ExplainWhat.then(&what));
    }
    if let Some(why) = &r.why {
        let why = slopvac_sanitize::line(why.as_str());
        let _ = writeln!(out, "\n{}", InspectMessage::ExplainWhy.then(&why));
    }
}

/// The `Fix:` line of `explain`, unless the message already says it.
fn explain_fix(out: &mut String, r: &slopvac_rules::Rule) {
    if let Some(fix) = &r.fix
        && !message_text(r.message.as_str())
            .to_lowercase()
            .contains(&fix.trim_end_matches('.').to_lowercase())
    {
        let _ = writeln!(out, "\n{}", InspectMessage::ExplainFix.then(fix));
    }
}

/// The examples of `explain`, as `-` bad and `+` good lines.
fn explain_examples(out: &mut String, r: &slopvac_rules::Rule) {
    if r.examples().is_empty() {
        return;
    }
    let _ = writeln!(out, "\n{}", InspectMessage::ExplainExamples.text());
    for e in r.examples() {
        let _ = writeln!(out, "  - {}", e.bad);
        if let Some(good) = e.good.as_deref().filter(|g| !g.is_empty()) {
            let _ = writeln!(out, "  + {good}");
        }
        if let Some(note) = &e.note {
            let _ = writeln!(out, "    {note}");
        }
    }
}

fn explain_text(rule: &LoadedRule, sev: &Severities) -> String {
    let r = rule.rule();
    let mut out = String::new();
    let _ = writeln!(out, "{} -- {}", rule.id(), clean(r.name.as_str()));
    let eff = effective(sev, rule);
    let facts = InspectMessage::ExplainFacts {
        kind: kind_name(rule.kind()).to_owned(),
        severity: eff.level.clone(),
        scope: word(&r.scope),
    };
    let _ = writeln!(out, "{}", facts.text());
    if let (Some(from), true) = (&eff.from, eff.changed()) {
        let configured = InspectMessage::ExplainConfigured {
            level: eff.level.clone(),
            from: slopvac_sanitize::line(from),
            shipped: eff.shipped.clone(),
        };
        let _ = writeln!(out, "{}", configured.text());
    }
    let _ = writeln!(out, "\n{}", message_text(r.message.as_str()));
    // A rule that states what it flags and why reads what, why, examples, then fix. Any
    // other rule keeps the fix right after its message.
    let reasoned = r.what.is_some() || r.why.is_some();
    if reasoned {
        explain_reasons(&mut out, r);
    } else {
        explain_fix(&mut out, r);
    }
    if let Some(q) = question_of(rule) {
        let _ = writeln!(out, "\n{}", InspectMessage::ExplainQuestion.then(q));
        let _ = writeln!(out, "{}", InspectMessage::ExplainJudgement.text());
    }
    if let Some(exceptions) = &r.exceptions {
        let _ = writeln!(out, "\n{}", InspectMessage::ExplainExceptions.text());
        for e in exceptions {
            let _ = writeln!(out, "  - {}", e.name);
        }
        if let Some(s) = suppression(rule) {
            let _ = writeln!(out, "\n  {s}");
        }
    }
    explain_examples(&mut out, r);
    if reasoned {
        explain_fix(&mut out, r);
    }
    let source = InspectMessage::ExplainSource.then(&source_line(rule));
    let _ = writeln!(out, "\n{source}");
    if let Some(note) = &r.citation.note {
        let _ = writeln!(out, "  {note}");
    }
    if let Some(url) = url_of(rule) {
        let _ = writeln!(out, "{}", InspectMessage::ExplainPage.then(&url));
    }
    out
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::rule_catalog::catalog_of;
    use serde_json::{Value, json};
    use slopvac_model::PluginId;
    use slopvac_rules::{CompileOptions, RuleSet};
    use std::path::PathBuf;

    /// A category recommended for `consumer`, with one rule limited to `reference`.
    fn set() -> RuleSet {
        let rule = |id: &str, applies: &str| {
            format!(
                r#"{{"id":"{id}","name":"n","message":"m","severity":"warning","scope":"prose",
                "match":{{"kind":"tokens","tokens":["zzz"]}},{applies}
                "ai_signal":"none","ai_signal_source":"unmeasured","citation":{{"source":"s"}}}}"#
            )
        };
        let text = format!(
            r#"{{"schema_version":3,"id":"cat","title":"T","description":"D","weight":1.0,
            "recommended_for":["consumer"],"rules":[{},{}]}}"#,
            rule("open", ""),
            rule("narrow", r#""applies_to":{"genres":["reference"]},"#)
        );
        RuleSet::from_sources(
            &PluginId::new("t").unwrap(),
            [(PathBuf::from("cat.json"), text)],
            &CompileOptions::default(),
        )
        .expect("loads")
    }

    fn count(include_excluded: bool) -> usize {
        let filter = Filter {
            categories: vec![],
            kind: None,
            genre: Some(GenreRef::new("consumer").unwrap()),
            lineage: vec!["consumer".to_owned()],
            include_excluded,
        };
        selected(&Catalog::from_sets(vec![set()]), &filter).len()
    }

    #[test]
    fn a_rule_limited_to_other_genres_is_dropped_by_the_genre_filter() {
        assert_eq!(count(false), 1);
    }

    #[test]
    fn include_excluded_brings_back_rules_the_genre_excludes() {
        assert_eq!(count(true), 2);
    }

    /// profiles.md, "Judgement rules": the review checklist lists a core judgement rule at its
    /// default level and leaves it out under `explanation`, the genre that turns it off.
    #[test]
    fn the_checklist_leaves_out_a_judgement_rule_only_where_the_genre_turns_it_off() {
        const RULE: &str = "ai-tells-structure.contrastive-inversion-remainder";
        let core = crate::rule_catalog::core(crate::rule_catalog::Purpose::Describe).unwrap();
        let catalog = Catalog::from_sets(vec![core]);
        let picked: Vec<_> = catalog
            .category_rules()
            .into_iter()
            .filter(|(_, r)| r.id().to_string().ends_with(RULE))
            .collect();
        assert_eq!(picked.len(), 1, "the core ships {RULE}");
        let presets = crate::lint_settings::presets();
        let default = Severities::unconfigured(presets);
        assert!(
            rules_md(&picked, &default).contains(RULE),
            "listed at its default level"
        );
        let explanation = default.in_genre("explanation", presets);
        assert!(
            !rules_md(&picked, &explanation).contains(RULE),
            "left out where it is off"
        );
    }

    /// A rule set of `plugin` with one category `style` that has no rules.
    fn empty_category_of(plugin: &str) -> RuleSet {
        let text = r#"{"schema_version":3,"id":"style","title":"T","description":"D","rules":[]}"#;
        RuleSet::from_sources(
            &PluginId::new(plugin).unwrap(),
            [(PathBuf::from("style.json"), text.to_owned())],
            &CompileOptions::default(),
        )
        .expect("loads")
    }

    #[test]
    fn a_category_with_no_rules_names_the_plugin_that_ships_it() {
        let catalog =
            Catalog::from_sets(vec![empty_category_of("alpha"), empty_category_of("beta")]);
        let emitted = rules_json(
            &catalog,
            &[],
            &Severities::unconfigured(crate::lint_settings::presets()),
        )
        .unwrap();
        let json: Value = serde_json::from_str(&emitted).unwrap();
        let listed: Vec<(&str, &str)> = json["categories"]
            .as_array()
            .unwrap()
            .iter()
            .map(|c| (c["id"].as_str().unwrap(), c["plugin"].as_str().unwrap()))
            .collect();
        assert_eq!(listed, [("style", "alpha"), ("style", "beta")]);
    }

    /// Run `slopvac rules` with `args` over two plugins that each ship a category `style`.
    fn run_rules(args: &[&str]) -> Result<String, CliError> {
        let catalog = catalog_of(&[("alpha", "style"), ("beta", "style")]);
        let mut words = vec!["slopvac", "rules"];
        words.extend_from_slice(args);
        let matches = crate::cli::command().try_get_matches_from(words).unwrap();
        let (_, m) = matches.subcommand().unwrap();
        let mut out = Vec::new();
        rules_in(
            &catalog,
            &Severities::unconfigured(crate::lint_settings::presets()),
            m,
            &mut out,
        )?;
        Ok(String::from_utf8(out).unwrap())
    }

    #[test]
    fn the_rules_command_refuses_a_bare_category_that_two_plugins_share() {
        let error = run_rules(&["--category", "style"]).unwrap_err();
        assert_eq!(error.code, "ambiguous-category");
    }

    #[test]
    fn the_help_of_the_category_option_names_the_usage_error() {
        let command = crate::cli::command();
        let rules = command.find_subcommand("rules").unwrap();
        let category = rules
            .get_arguments()
            .find(|a| a.get_id() == "category")
            .unwrap();
        let help = category.get_help().unwrap().to_string();
        assert!(help.contains("usage error"), "{help}");
        assert!(help.contains("exit 2"), "{help}");
    }

    #[test]
    fn the_rules_command_lists_one_category_for_a_qualified_value() {
        let text = run_rules(&["--category", "alpha:style"]).unwrap();
        assert_eq!(text.lines().count(), 2, "{text}");
        assert!(text.contains("alpha:style.hit"), "{text}");
    }

    #[rstest::rstest]
    #[case::unknown("nothing")]
    #[case::qualified_unknown("beta:other")]
    fn the_rules_command_refuses_a_category_no_plugin_has(#[case] value: &str) {
        let error = run_rules(&["--category", value]).unwrap_err();
        assert_eq!(error.code, "usage");
        let listed = error
            .message
            .split_once("the categories are ")
            .and_then(|(_, rest)| rest.strip_suffix('.'));
        assert_eq!(listed, Some("alpha:style, beta:style"), "{}", error.message);
    }

    /// A catalogue of two plugins, built here so no shipped rule changes what the tests see.
    /// Both ship a category `terms`, which the contract allows, and the rule ids differ, which
    /// it requires. `core` also ships a category `other`, and `acme` has none of that id.
    fn core_and_acme() -> Catalog {
        crate::rule_catalog::catalog_with_rules(&[
            ("core", "terms", "casing"),
            ("core", "other", "hit"),
            ("acme", "terms", "spelling"),
        ])
    }

    fn run(command: &str, args: &[&str]) -> String {
        try_run(command, args).unwrap()
    }

    fn try_run(command: &str, args: &[&str]) -> Result<String, CliError> {
        let mut words = vec!["slopvac", command];
        words.extend_from_slice(args);
        let matches = crate::cli::command().try_get_matches_from(words).unwrap();
        let (_, m) = matches.subcommand().unwrap();
        let catalog = core_and_acme();
        let sev = Severities::unconfigured(crate::lint_settings::presets()).for_catalog(&catalog);
        let mut out = Vec::new();
        if command == "rules" {
            rules_in(&catalog, &sev, m, &mut out)?;
        } else {
            explain_in(&catalog, &sev, m, &mut out)?;
        }
        Ok(String::from_utf8(out).unwrap())
    }

    fn run_json(command: &str, args: &[&str]) -> Value {
        let mut words = args.to_vec();
        words.extend(["--format", "json"]);
        serde_json::from_str(&run(command, &words)).unwrap()
    }

    const ACME_RULE: &str = "acme:terms.spelling";
    const CORE_RULE: &str = "core:terms.casing";

    #[test]
    fn a_listing_of_one_other_plugin_names_that_plugin() {
        let v = run_json("rules", &["--category", "acme:terms"]);
        assert_eq!(v["plugin"], "acme");
        assert_eq!(v["plugins"], json!(["acme"]));
        let rules = v["rules"].as_array().unwrap();
        assert_eq!(rules.len(), 1);
        assert_eq!(rules[0]["id"], ACME_RULE);
        assert_eq!(rules[0]["plugin"], "acme");
    }

    #[test]
    fn a_mixed_listing_names_every_plugin_and_each_entry_its_own() {
        let v = run_json("rules", &[]);
        assert_eq!(v["plugins"], json!(["core", "acme"]));
        let plugin_of = |id: &str| {
            v["rules"]
                .as_array()
                .unwrap()
                .iter()
                .find(|e| e["id"] == id)
                .unwrap_or_else(|| panic!("{id} is listed"))["plugin"]
                .clone()
        };
        assert_eq!(plugin_of(CORE_RULE), "core");
        assert_eq!(plugin_of(ACME_RULE), "acme");
        let categories: Vec<(&str, &str)> = v["categories"]
            .as_array()
            .unwrap()
            .iter()
            .filter(|c| c["id"] == "terms")
            .map(|c| ("terms", c["plugin"].as_str().unwrap()))
            .collect();
        assert_eq!(categories, [("terms", "core"), ("terms", "acme")]);
    }

    #[test]
    fn a_qualified_category_filter_does_not_match_a_category_of_another_plugin() {
        // `terms` exists in `core` and `acme`; each qualified filter lists only its own rule.
        let ids = |value: &str| -> Vec<String> {
            run_json("rules", &["--category", value])["rules"]
                .as_array()
                .unwrap()
                .iter()
                .map(|r| r["id"].as_str().unwrap().to_owned())
                .collect()
        };
        assert_eq!(ids("core:terms"), [CORE_RULE]);
        assert_eq!(ids("acme:terms"), [ACME_RULE]);
        // `other` exists in `core` only, so the filter has something to leave out.
        assert_eq!(ids("core:other"), ["core:other.hit"]);
        // `acme` has no `other`, so the qualified value names no category, and the run does not
        // fall back to the `other` of `core`.
        let error = try_run("rules", &["--category", "acme:other"]).unwrap_err();
        assert_eq!(error.code, "usage", "{}", error.message);
    }

    #[test]
    fn a_rule_of_another_plugin_has_no_url_in_json_and_a_core_rule_keeps_its_page() {
        let listed = run_json("rules", &["--category", "acme:terms"]);
        assert_eq!(listed["rules"][0]["id"], ACME_RULE, "{listed}");
        assert!(listed["rules"][0].get("url").is_none(), "{listed}");
        let explained = run_json("explain", &[ACME_RULE]);
        assert_eq!(explained["id"], ACME_RULE, "{explained}");
        assert!(explained.get("url").is_none(), "{explained}");
        let core = run_json("explain", &[CORE_RULE]);
        assert!(core["url"].as_str().is_some(), "{core}");
    }

    #[rstest::rstest]
    #[case::rules_text("rules", &["--category", "acme:terms"])]
    #[case::rules_markdown("rules", &["--category", "acme:terms", "--format", "md"])]
    #[case::explain_text("explain", &[ACME_RULE])]
    #[case::explain_markdown("explain", &[ACME_RULE, "--format", "md"])]
    fn a_rule_of_another_plugin_has_no_page_link_in_text_and_markdown(
        #[case] command: &str,
        #[case] args: &[&str],
    ) {
        let out = run(command, args);
        assert!(out.contains(ACME_RULE), "the rule is listed: {out}");
        assert!(!out.contains("Page:"), "{out}");
    }

    /// The output entry of `core:terms.casing` at a severity whose level is `loud`.
    fn output_at_a_level_that_is_no_level() -> CliError {
        let catalog = core_and_acme();
        let id = slopvac_model::RuleId::new(CORE_RULE.to_owned()).unwrap();
        let rule = catalog.get(&id).unwrap();
        let eff = Effective {
            level: "loud".to_owned(),
            shipped: "warning".to_owned(),
            from: None,
        };
        rule_output(rule, &eff).err().unwrap()
    }

    #[test]
    fn a_rule_whose_effective_level_is_no_level_stops_the_output_as_render_failed() {
        assert_eq!(output_at_a_level_that_is_no_level().code, "render-failed");
    }

    #[test]
    fn the_render_failed_message_names_the_rule_and_not_the_configured_value() {
        let message = output_at_a_level_that_is_no_level().message;
        assert!(message.contains(CORE_RULE), "{message}");
        assert!(
            message.contains("effective level is not a level"),
            "{message}"
        );
        assert!(!message.contains("loud"), "{message}");
    }

    /// A rule set of the plugin `acme`, which has no pages, with a category `cat` that holds
    /// `plain`, a rule with no `what` or `why`, `reasoned`, the same rule with both, and
    /// `bidi`, whose `what` and `why` each hold a bidi control.
    fn reasoned_catalog() -> Catalog {
        let rule = |id: &str, reasons: &str| {
            format!(
                r#"{{"id":"{id}","name":"Cut the word","message":"word: {{match}} -- it pads. Cut it.",
                {reasons}"severity":"warning","scope":"prose",
                "match":{{"kind":"tokens","tokens":["zzz"]}},"fix":"Delete the word.",
                "examples":[{{"bad":"a zzz b","good":"a b"}}],
                "ai_signal":"none","ai_signal_source":"unmeasured","citation":{{"source":"S."}}}}"#
            )
        };
        let text = format!(
            r#"{{"schema_version":3,"id":"cat","title":"T","description":"D","rules":[{},{},{}]}}"#,
            rule("plain", ""),
            rule(
                "reasoned",
                r#""what":"Flags the word zzz.","why":"The word pads the sentence.","#
            ),
            rule(
                "bidi",
                r#""what":"Flags \u202e zzz.","why":"It pads \u2066 the sentence.","#
            )
        );
        let set = RuleSet::from_sources(
            &PluginId::new("acme").unwrap(),
            [(PathBuf::from("cat.json"), text)],
            &CompileOptions::default(),
        )
        .expect("loads");
        Catalog::from_sets(vec![set])
    }

    fn explained(id: &str, format: &str) -> String {
        let words = ["slopvac", "explain", id, "--format", format];
        let matches = crate::cli::command().try_get_matches_from(words).unwrap();
        let (_, m) = matches.subcommand().unwrap();
        let catalog = reasoned_catalog();
        let sev = Severities::unconfigured(crate::lint_settings::presets()).for_catalog(&catalog);
        let mut out = Vec::new();
        explain_in(&catalog, &sev, m, &mut out).unwrap();
        String::from_utf8(out).unwrap()
    }

    /// The text `explain` prints for a rule of [`reasoned_catalog`] with the lines in
    /// `middle` between the facts and the source.
    fn explain_golden(id: &str, middle: &str) -> String {
        format!(
            "acme:cat.{id} -- Cut the word\nkind: tokens   severity: warning   scope: prose\n\n\
             word: <match> -- it pads. Cut it.\n{middle}\nSource: S.\n"
        )
    }

    #[test]
    fn explain_text_of_a_rule_without_what_or_why_keeps_the_fix_before_the_examples() {
        let middle = "\nFix: Delete the word.\n\nExamples\n  - a zzz b\n  + a b\n";
        assert_eq!(
            explained("acme:cat.plain", "text"),
            explain_golden("plain", middle)
        );
    }

    #[test]
    fn explain_text_reads_what_why_examples_then_fix() {
        let middle = "\nWhat: Flags the word zzz.\n\nWhy: The word pads the sentence.\n\n\
                      Examples\n  - a zzz b\n  + a b\n\nFix: Delete the word.\n";
        assert_eq!(
            explained("acme:cat.reasoned", "text"),
            explain_golden("reasoned", middle)
        );
    }

    /// The markdown block of a rule of [`reasoned_catalog`], as label lines. The example
    /// lines are one label each.
    fn md_labels(id: &str) -> Vec<String> {
        explained(id, "md")
            .lines()
            .filter_map(|l| l.strip_prefix("- "))
            .map(|l| l.split(':').next().unwrap_or(l).to_owned())
            .collect()
    }

    #[test]
    fn explain_markdown_of_a_rule_without_what_or_why_keeps_the_fix_before_the_examples() {
        let labels = md_labels("acme:cat.plain");
        let at = |label: &str| labels.iter().position(|l| l == label);
        assert!(at("What").is_none() && at("Why").is_none(), "{labels:?}");
        let order = [at("Message"), at("Fix"), at("Example 1, `bad`")];
        assert!(
            order.iter().all(Option::is_some) && order.is_sorted(),
            "{labels:?}"
        );
    }

    #[test]
    fn explain_markdown_reads_what_why_examples_then_fix() {
        let labels = md_labels("acme:cat.reasoned");
        let at = |label: &str| labels.iter().position(|l| l == label).unwrap_or(usize::MAX);
        let order = [
            at("Message"),
            at("What"),
            at("Why"),
            at("Example 1, `bad`"),
            at("Fix"),
        ];
        assert!(order.is_sorted() && order[4] != usize::MAX, "{labels:?}");
        let out = explained("acme:cat.reasoned", "md");
        assert_eq!(labelled(&out, "- What: "), ["Flags the word zzz\\."]);
        assert_eq!(labelled(&out, "- Why: "), ["The word pads the sentence\\."]);
    }

    #[test]
    fn explain_json_carries_what_and_why_only_when_the_rule_states_them() {
        let reasoned: Value =
            serde_json::from_str(&explained("acme:cat.reasoned", "json")).unwrap();
        assert_eq!(reasoned["what"], "Flags the word zzz.");
        assert_eq!(reasoned["why"], "The word pads the sentence.");
        let plain: Value = serde_json::from_str(&explained("acme:cat.plain", "json")).unwrap();
        assert!(
            plain.get("what").is_none() && plain.get("why").is_none(),
            "{plain}"
        );
    }

    /// The text after `label` on each line of `output` that starts with it.
    fn labelled<'a>(output: &'a str, label: &str) -> Vec<&'a str> {
        output
            .lines()
            .filter_map(|l| l.strip_prefix(label))
            .collect()
    }

    #[test]
    fn explain_text_escapes_a_control_in_what_and_why() {
        let out = explained("acme:cat.bidi", "text");
        assert_eq!(labelled(&out, "What: "), ["Flags \\u{202e} zzz."]);
        assert_eq!(labelled(&out, "Why: "), ["It pads \\u{2066} the sentence."]);
        assert!(!out.contains(['\u{202e}', '\u{2066}']), "{out:?}");
    }

    #[test]
    fn explain_markdown_escapes_a_control_in_what_and_why() {
        let out = explained("acme:cat.bidi", "md");
        assert_eq!(labelled(&out, "- What: "), ["Flags \\\\u\\{202e\\} zzz\\."]);
        assert_eq!(
            labelled(&out, "- Why: "),
            ["It pads \\\\u\\{2066\\} the sentence\\."]
        );
        assert!(!out.contains(['\u{202e}', '\u{2066}']), "{out:?}");
    }

    /// An example's `good` text is absent, empty or present, and each prints its own line. The
    /// expected lines are written out here, not read from the message registry, so a change
    /// to the deletion copy fails this test.
    #[test]
    fn an_example_tells_an_absent_good_from_an_empty_one() {
        let lines = |good: Option<&str>| {
            example_lines(1, &Example::new("bad".to_owned(), good.map(str::to_owned)))
        };
        let head = ["- Example 1, `bad`:", "", "  ```text", "  bad", "  ```", ""];
        let expect = |tail: &[&str]| -> Vec<String> {
            head.iter().chain(tail).map(|l| (*l).to_owned()).collect()
        };
        assert_eq!(lines(None), expect(&["  `good`: none."]));
        assert_eq!(
            lines(Some(" ")),
            expect(&["  `good`: empty, so the fix deletes the text."])
        );
        assert_eq!(
            lines(Some("good")),
            expect(&["  `good`:", "", "  ```text", "  good", "  ```"])
        );
    }
}
