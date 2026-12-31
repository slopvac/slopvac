//! The rule test-case runner.
//!
//! [`run_cases`] lints each rule's `cases` and, for a mechanical rule, its `examples`
//! through an [`Engine`], the way `vale test` does:
//!
//! - `want` is the finding count of the rule, or an inclusive range.
//! - `contains` lists strings that each appear in the matched text or message of some
//!   finding of the rule.
//! - `absent` lists strings that appear in no such finding.
//! - An example's `bad` must yield at least one finding and its `good` none.
//!
//! Each rule runs in an engine of its own with every other rule switched off
//! ([`Engine::isolate`]), so an unrelated rule cannot change or abort a case.
//!
//! A check passes only after the engine executed the rule. A rule that `applies_to` other
//! genres than the engine's runs its checks under the first genre it lists, and one that
//! `applies_to` other modes runs them in the first mode it lists, so its cases count. In
//! `code-comments` mode a check lints its text as the text of a code comment, as lint reads a
//! source file, and a rule that mode never runs reports [`Outcome::Incomplete`]. A rule
//! whose `applies_to.genres` names a genre no built-in genre answers to is invalid and
//! reports [`Outcome::Incomplete`], even when it is switched off. Any other switched-off rule
//! is skipped and reports nothing.
//! An active rule of a kind or style the engine does not implement, and one that has no
//! cases or checkable examples, report [`Outcome::Incomplete`], never [`Outcome::Passed`]. A
//! judgement rule is documentation only: it never runs and never reports. An id that
//! names no rule is a [`CasesError`].
//! A mechanically checkable rule is any rule that is not a judgement rule. An example of a
//! heading-scoped rule holds the heading text, so the runner lints it as a
//! Markdown heading (`# text`), as the Python reference does. Case inputs run as written.
//! A diagram rule runs where it runs in a lint, in the diagram dispatch over each fenced
//! diagram block, so its case and example texts hold the diagram as a fenced `mermaid` or
//! `plantuml` block, and a rule that reads the prose beside a diagram holds that prose too.
//! [`CaseReport::unchecked_notice`] names the incomplete rules in a warning notice.
//!
//! [`coverage`] lints a corpus once and lists the mechanically checkable rules that matched
//! nothing in it. [`cli`] wraps both as the `cases` command that the CLI mounts.

pub mod cli;

use std::collections::BTreeMap;
use std::fmt;

use slopvac_comments::Language;
use slopvac_context::GenreRegistry;
use slopvac_model::{GenreRef, Notice, NoticeData, NoticeLevel, RuleId};
use slopvac_rules::{ApplyMode, Case, LoadedRule, MatchKind, Scope, Want};

use crate::{Engine, EngineError, Input, Level, Mode};

/// Where a checked text comes from.
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord)]
pub enum Origin {
    /// The rule's `cases[i]`, counting from 0.
    Case(usize),
    /// The rule has nothing to run: no cases and no checkable examples.
    Missing,
    /// The `bad` text of the rule's `examples[i]`: at least one finding.
    ExampleBad(usize),
    /// The `good` text of the rule's `examples[i]`: no finding.
    ExampleGood(usize),
}

impl fmt::Display for Origin {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::Missing => f.write_str("cases"),
            Self::Case(i) => write!(f, "cases[{i}]"),
            Self::ExampleBad(i) => write!(f, "examples[{i}].bad"),
            Self::ExampleGood(i) => write!(f, "examples[{i}].good"),
        }
    }
}

/// How one check ended.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Outcome {
    /// Every expectation held.
    Passed,
    /// An expectation failed. Each entry says which and why.
    Failed(Vec<String>),
    /// Nothing was checked, and the reason says why. This is not a pass.
    Incomplete(String),
}

/// The result of one case or example text.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct CaseResult {
    /// The rule under test.
    pub rule: RuleId,
    /// Where the text comes from.
    pub origin: Origin,
    /// How the check ended.
    pub outcome: Outcome,
}

/// Every result of one run, in rule then source order.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct CaseReport {
    /// One entry per case and example text.
    pub results: Vec<CaseResult>,
}

impl CaseReport {
    /// The results that failed.
    pub fn failures(&self) -> impl Iterator<Item = &CaseResult> {
        self.results
            .iter()
            .filter(|r| matches!(r.outcome, Outcome::Failed(_)))
    }

    /// The results that checked nothing.
    pub fn incomplete(&self) -> impl Iterator<Item = &CaseResult> {
        self.results
            .iter()
            .filter(|r| matches!(r.outcome, Outcome::Incomplete(_)))
    }

    /// The number of passed results.
    #[must_use]
    pub fn passed(&self) -> usize {
        self.results
            .iter()
            .filter(|r| r.outcome == Outcome::Passed)
            .count()
    }

    /// The ids of rules with a failed result, sorted and without repeats.
    #[must_use]
    pub fn failing_rules(&self) -> Vec<&RuleId> {
        sorted_rules(self.failures())
    }

    /// The ids of rules with an incomplete result, sorted and without repeats.
    #[must_use]
    pub fn incomplete_rules(&self) -> Vec<&RuleId> {
        sorted_rules(self.incomplete())
    }

    /// True when no result failed or came out incomplete.
    #[must_use]
    pub fn is_clean(&self) -> bool {
        self.failures().next().is_none() && self.incomplete().next().is_none()
    }

    /// The warning notice for the rules the runner could not check, or `None` when it
    /// checked them all. `data.rules` lists their ids. Judgement rules never appear in it.
    #[must_use]
    pub fn unchecked_notice(&self) -> Option<Notice> {
        let rules = self.incomplete_rules();
        if rules.is_empty() {
            return None;
        }
        Some(crate::lint::notice_with_data(
            NoticeLevel::Warning,
            &crate::messages::EngineNotice::CasesRuleUnchecked { count: rules.len() },
            NoticeData::cases_rule_unchecked(rules.iter().map(ToString::to_string)),
        ))
    }

    /// The exit code, by the contract ruling in `docs/contract/rules.md`: 1 when a case or
    /// example failed, else 2 when a rule went unchecked, else 0. Judgement rules never
    /// reach a result, so they never change it.
    #[must_use]
    pub fn exit_code(&self) -> i32 {
        if self.failures().next().is_some() {
            1
        } else if self.incomplete().next().is_some() {
            2
        } else {
            0
        }
    }

    /// The report without the results of `rules`, to set aside a list of known problems.
    #[must_use]
    pub fn without(&self, rules: &[&str]) -> Self {
        Self {
            results: self
                .results
                .iter()
                .filter(|r| !rules.contains(&r.rule.as_str()))
                .cloned()
                .collect(),
        }
    }
}

fn sorted_rules<'a>(results: impl Iterator<Item = &'a CaseResult>) -> Vec<&'a RuleId> {
    let mut ids: Vec<&RuleId> = results.map(|r| &r.rule).collect();
    ids.sort();
    ids.dedup();
    ids
}

impl fmt::Display for CaseReport {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        for r in &self.results {
            match &r.outcome {
                Outcome::Failed(reasons) => {
                    for reason in reasons {
                        writeln!(
                            f,
                            "{}",
                            crate::messages::EngineDetails::CaseFailedLine {
                                rule: r.rule.to_string(),
                                origin: r.origin.to_string(),
                                reason: reason.clone()
                            }
                        )?;
                    }
                }
                Outcome::Incomplete(reason) => {
                    writeln!(
                        f,
                        "{}",
                        crate::messages::EngineDetails::CaseIncompleteLine {
                            rule: r.rule.to_string(),
                            origin: r.origin.to_string(),
                            reason: reason.clone()
                        }
                    )?;
                }
                Outcome::Passed => {}
            }
        }
        write!(
            f,
            "{}",
            crate::messages::EngineDetails::CaseSummary {
                passed: self.passed(),
                failed: self.failures().count(),
                incomplete: self.incomplete().count()
            }
        )
    }
}

/// Why a run could not start.
#[derive(Debug, Clone, PartialEq, Eq, thiserror::Error)]
#[non_exhaustive]
pub enum CasesError {
    /// The selected id names no rule of the engine.
    #[error("{}", crate::messages::no_rule(.0))]
    UnknownRule(RuleId),
    /// The engine failed.
    #[error(transparent)]
    Engine(#[from] EngineError),
}

impl Engine {
    /// An engine over the same rule sets and settings in which `rule` is the only rule that
    /// runs. Category weights and budgets stay, and so does the blocklist. Detectors,
    /// taggers, diagram checkers and RST options return to their defaults.
    pub fn isolate(&self, rule: &RuleId) -> Result<Self, EngineError> {
        self.isolate_in(rule, None, None)
    }

    /// [`Engine::isolate`], pinned to `genre` and `mode` when they are `Some`: every document
    /// lints under that genre and in that mode, even when the engine chooses a genre per
    /// document.
    fn isolate_in(
        &self,
        rule: &RuleId,
        genre: Option<&GenreRef>,
        mode: Option<Mode>,
    ) -> Result<Self, EngineError> {
        let mut settings = self.settings.clone();
        if let Some(genre) = genre {
            settings.genre.id = genre.clone();
            settings.genre_assignments = None;
        }
        if let Some(mode) = mode {
            settings.mode = mode;
        }
        for other in self.sets.iter().flat_map(|set| set.rules()) {
            if other.id() != rule {
                settings.rule_levels.insert(other.id().clone(), Level::Off);
            }
        }
        Self::new_shared(self.sets.clone(), settings)?
            .with_blocklist(&self.blocklist)
            .map(|engine| {
                let mut engine = engine.with_terms(self.terms.clone());
                engine.term_patterns = self.term_patterns.clone();
                engine
            })
    }
}

/// What the rule under test found in one text.
#[derive(Default)]
struct Seen {
    count: usize,
    /// The matched text and the message of each finding.
    texts: Vec<String>,
    /// Whether the diagram pass read at least one diagram in full. An unsupported, malformed or
    /// over-limit diagram yields no labels, so a diagram rule saw nothing there.
    diagram: bool,
    /// Whether the diagram pass handed at least one recognized fence to its checkers. The
    /// meta-reference check reads the prose beside a fence, so it ran even where no diagram
    /// was read.
    fence: bool,
}

impl Seen {
    fn has(&self, needle: &str) -> bool {
        self.texts.iter().any(|t| t.contains(needle))
    }
}

fn findings_of(engine: &Engine, rule: &RuleId, text: &str) -> Result<Seen, EngineError> {
    let comment;
    let input = if engine.settings.mode == Mode::CodeComments {
        comment = as_comment(text);
        Input::comments("case.toml", &comment, Language::Toml)
    } else {
        Input::markdown("case.md", text)
    };
    let linted = engine.lint_outcome(&input)?;
    let doc = linted.document;
    let mut seen = Seen {
        diagram: linted.diagrams_read > 0,
        fence: linted.diagrams_dispatched > 0,
        ..Seen::default()
    };
    for f in doc.findings.iter().filter(|f| f.rule_id() == rule) {
        seen.count += 1;
        seen.texts.push(f.matched_text().to_owned());
        seen.texts.push(f.message().as_str().to_owned());
    }
    Ok(seen)
}

/// `text` as the text of a TOML comment: each line that is not blank gets a `# ` marker, so
/// code-comment mode reads `text` the way it reads the comments of a source file.
fn as_comment(text: &str) -> String {
    text.split_inclusive('\n')
        .map(|line| {
            if line.trim().is_empty() {
                line.to_owned()
            } else {
                format!("# {line}")
            }
        })
        .collect()
}

fn check_case(case: &Case, seen: &Seen) -> Vec<String> {
    let mut why = Vec::new();
    match &case.want {
        Some(Want::Count(n)) if seen.count != *n as usize => {
            why.push(
                crate::messages::EngineDetails::CaseCount {
                    want: *n,
                    got: seen.count,
                }
                .to_string(),
            );
        }
        Some(Want::Range(r))
            if r.min.is_some_and(|min| seen.count < min as usize)
                || r.max.is_some_and(|max| seen.count > max as usize) =>
        {
            let bound = |b: Option<u32>| b.map_or_else(|| "-".into(), |v| v.to_string());
            why.push(
                crate::messages::EngineDetails::CaseRange {
                    min: bound(r.min),
                    max: bound(r.max),
                    got: seen.count,
                }
                .to_string(),
            );
        }
        _ => {}
    }
    for needle in case.contains.iter().flatten() {
        if !seen.has(needle.as_str()) {
            why.push(
                crate::messages::EngineDetails::CaseContains {
                    needle: format!("{:?}", needle.as_str()),
                }
                .to_string(),
            );
        }
    }
    for needle in case.absent.iter().flatten() {
        if seen.has(needle.as_str()) {
            why.push(
                crate::messages::EngineDetails::CaseAbsent {
                    needle: format!("{:?}", needle.as_str()),
                }
                .to_string(),
            );
        }
    }
    why
}

fn verdict(why: Vec<String>) -> Outcome {
    if why.is_empty() {
        Outcome::Passed
    } else {
        Outcome::Failed(why)
    }
}

/// Turns what the rule found into the reasons it failed, none when it passed.
type Judge<'a> = Box<dyn Fn(&Seen) -> Vec<String> + 'a>;

/// One text to lint and the check to apply to what the rule found in it.
struct Check<'a> {
    origin: Origin,
    text: String,
    judge: Judge<'a>,
}

fn checks_of(rule: &LoadedRule) -> Vec<Check<'_>> {
    let spec = rule.rule();
    let as_example = |text: &str| {
        if spec.scope == Scope::Heading && !text.trim_start().starts_with('#') {
            format!("# {text}")
        } else {
            text.to_owned()
        }
    };
    let mut checks: Vec<Check<'_>> = Vec::new();
    for (i, case) in spec.cases().iter().enumerate() {
        checks.push(Check {
            origin: Origin::Case(i),
            text: case.input.clone(),
            judge: Box::new(move |s| check_case(case, s)),
        });
    }
    if rule.kind() != MatchKind::Judgement {
        for (i, example) in spec.examples().iter().enumerate() {
            checks.push(Check {
                origin: Origin::ExampleBad(i),
                text: as_example(&example.bad),
                judge: Box::new(|s| {
                    if s.count == 0 {
                        vec![crate::messages::EnginePhrase::CaseBadEmpty.text()]
                    } else {
                        Vec::new()
                    }
                }),
            });
            if let Some(good) = &example.good {
                checks.push(Check {
                    origin: Origin::ExampleGood(i),
                    text: as_example(good),
                    judge: Box::new(|s| {
                        if s.count == 0 {
                            Vec::new()
                        } else {
                            vec![
                                crate::messages::EngineDetails::CaseGoodCount { count: s.count }
                                    .to_string(),
                            ]
                        }
                    }),
                });
            }
        }
    }
    checks
}

fn run_rule(
    engine: &Engine,
    genres: &GenreRegistry,
    rule: &LoadedRule,
    out: &mut Vec<CaseResult>,
) -> Result<(), EngineError> {
    let mut push = |origin, outcome| {
        out.push(CaseResult {
            rule: rule.id().clone(),
            origin,
            outcome,
        });
    };
    let checks = checks_of(rule);
    if checks.is_empty() && rule.kind() == MatchKind::Judgement {
        // A judgement rule with nothing to check is documentation only.
        return Ok(());
    }
    let unknown = unknown_genres(genres, rule);
    if !unknown.is_empty() {
        for genre in unknown {
            push(
                Origin::Missing,
                Outcome::Incomplete(slopvac_context::Error::UnknownGenre(genre).to_string()),
            );
        }
        return Ok(());
    }
    let Some(isolated) = case_engine(engine, rule)? else {
        return Ok(());
    };
    if checks.is_empty() {
        push(
            Origin::Missing,
            Outcome::Incomplete(crate::messages::EnginePhrase::CaseNoExamples.text()),
        );
        return Ok(());
    }
    for (origin, outcome) in run_checks(&isolated, rule, checks) {
        push(origin, outcome);
    }
    Ok(())
}

/// Lint each of `checks` with `isolated`, the engine of [`case_engine`], and judge what
/// `rule` found, in order.
fn run_checks(
    isolated: &Engine,
    rule: &LoadedRule,
    checks: Vec<Check<'_>>,
) -> Vec<(Origin, Outcome)> {
    let unexecuted = isolated.unexecuted(rule).or_else(|| {
        (isolated.settings.mode == Mode::CodeComments && !isolated.runs_on_comments(rule.id()))
            .then(|| crate::messages::EnginePhrase::RuleNotRun.as_static())
    });
    let diagram_rule = isolated.runs_diagram_rule(rule.id());
    let prose_only = reads_only_neighbour_prose(rule);
    let mut outcomes = Vec::with_capacity(checks.len());
    for check in checks {
        let outcome = if let Some(reason) = unexecuted {
            Outcome::Incomplete(reason.to_owned())
        } else {
            match findings_of(isolated, rule.id(), &check.text) {
                // A diagram rule needs a diagram read in full, so any other text proves nothing.
                // The meta-reference check needs only a fence beside its prose.
                Ok(seen) if diagram_rule && !(seen.diagram || prose_only && seen.fence) => {
                    Outcome::Incomplete(crate::messages::EnginePhrase::CaseNoDiagram.text())
                }
                Ok(seen) => verdict((check.judge)(&seen)),
                Err(e) => Outcome::Failed(vec![
                    crate::messages::EngineDetails::CaseEngineFailed {
                        reason: e.to_string(),
                    }
                    .to_string(),
                ]),
            }
        };
        outcomes.push((check.origin, outcome));
    }
    outcomes
}

/// The engine that runs `rule`'s checks: `rule` isolated, pinned to the genre of
/// [`case_genre`] and the mode of [`case_mode`] when it has them. `None` when the rule is
/// switched off, so nothing is expected of it: it neither runs nor counts as unchecked.
fn case_engine(engine: &Engine, rule: &LoadedRule) -> Result<Option<Engine>, EngineError> {
    let genre = case_genre(engine, rule);
    let mode = case_mode(engine, rule);
    if genre.is_none() && mode.is_none() && !engine.running.contains(rule.id().as_str()) {
        return Ok(None);
    }
    let isolated = engine.isolate_in(rule.id(), genre.as_ref(), mode)?;
    Ok(isolated
        .running
        .contains(rule.id().as_str())
        .then_some(isolated))
}

/// The genres in `rule`'s `applies_to.genres` that `genres` does not hold, in list order. A
/// rule that names one is invalid: no lint ever selects that genre.
fn unknown_genres(genres: &GenreRegistry, rule: &LoadedRule) -> Vec<String> {
    rule.rule()
        .applies_to
        .as_ref()
        .and_then(|a| a.genres.as_ref())
        .into_iter()
        .flat_map(|listed| listed.iter())
        .filter(|g| genres.spec(g.as_str()).is_none())
        .map(|g| g.as_str().to_owned())
        .collect()
}

/// The mode to run `rule`'s checks in when `applies_to` lists modes and leaves out the
/// engine's: the first mode listed. `None` when no mode needs to change.
fn case_mode(engine: &Engine, rule: &LoadedRule) -> Option<Mode> {
    let modes = rule.rule().applies_to.as_ref()?.modes.as_ref()?;
    if modes.contains(&engine.settings.mode.apply_mode()) {
        return None;
    }
    Some(match modes.first()? {
        ApplyMode::Prose => Mode::Prose,
        ApplyMode::CodeComments => Mode::CodeComments,
    })
}

/// The genre to run `rule`'s checks under when `applies_to` lists genres: the engine's genre
/// when the list holds it, else the first genre listed. It does not read `engine.running`,
/// because an engine that chooses a genre per document runs every genre-limited rule and
/// drops its findings later, by the genre it detects for the case text. `None` when the rule
/// names no genres.
fn case_genre(engine: &Engine, rule: &LoadedRule) -> Option<GenreRef> {
    let genres = rule.rule().applies_to.as_ref()?.genres.as_ref()?;
    let current = engine.settings.genre.id.as_str();
    let chosen = genres
        .iter()
        .find(|g| g.as_str() == current)
        .or_else(|| genres.first())?;
    GenreRef::new(chosen.as_str()).ok()
}

/// Whether `rule` is a diagram rule that reads only the prose beside a fence, never the
/// diagram's labels: the meta-reference signal.
fn reads_only_neighbour_prose(rule: &LoadedRule) -> bool {
    matches!(
        &rule.rule().match_,
        slopvac_rules::Match::Structure(m)
            if crate::diagrams::signal_of(m) == Some(slopvac_diagrams::Signal::MetaReference)
    )
}

/// Run the cases and examples of every mechanically checkable rule `engine` holds, or of
/// `only`.
///
/// A checkable rule that has no cases and no example reports
/// [`Outcome::Incomplete`], as does every check of a rule the engine does not execute, or does
/// not execute in the `code-comments` mode its checks run in, and a rule whose
/// `applies_to.genres` names a genre that no built-in genre answers to, switched off or not.
/// A judgement rule reports nothing, even when `only` selects it. A run whose rules are all
/// judgement or switched off is an empty report that exits 0. An id that names no rule is an
/// error.
pub fn run_cases(engine: &Engine, only: Option<&RuleId>) -> Result<CaseReport, CasesError> {
    // The isolated engine of each rule lints under the built-in genres.
    let genres = slopvac_context::builtin_genres().map_err(|e| EngineError::from_context(&e))?;
    let mut report = CaseReport::default();
    let mut found = false;
    for rule in effective_rules(engine).filter(|r| only.is_none_or(|o| o == r.id())) {
        found = true;
        run_rule(engine, &genres, rule, &mut report.results)?;
    }
    match only {
        Some(id) if !found => Err(CasesError::UnknownRule(id.clone())),
        _ => Ok(report),
    }
}

/// The rules the engine resolves: when several sets define an id, only the last set's
/// definition counts, as in `Engine::resolve`.
fn effective_rules(engine: &Engine) -> impl Iterator<Item = &LoadedRule> {
    let mut owner: BTreeMap<&RuleId, usize> = BTreeMap::new();
    for (s, set) in engine.sets.iter().enumerate() {
        for rule in set.rules() {
            owner.insert(rule.id(), s);
        }
    }
    engine.sets.iter().enumerate().flat_map(move |(s, set)| {
        let owner = owner.clone();
        set.rules().filter(move |r| owner.get(r.id()) == Some(&s))
    })
}

/// How often each mechanical rule matched in a corpus.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct Coverage {
    /// The number of documents linted.
    pub documents: usize,
    /// Findings per mechanical rule that the engine runs, zero for a rule that matched nothing.
    pub findings: BTreeMap<RuleId, usize>,
}

impl Coverage {
    /// The rules that matched nothing, in id order.
    pub fn unmatched(&self) -> impl Iterator<Item = &RuleId> {
        self.findings
            .iter()
            .filter(|(_, n)| **n == 0)
            .map(|(r, _)| r)
    }
}

impl fmt::Display for Coverage {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        let total = self.findings.len();
        let unmatched = self.unmatched().count();
        for rule in self.unmatched() {
            writeln!(
                f,
                "{}",
                crate::messages::EngineDetails::CoverageUnmatched {
                    rule: rule.to_string()
                }
            )?;
        }
        write!(
            f,
            "{}",
            crate::messages::EngineDetails::CoverageSummary {
                matched: total - unmatched,
                total,
                documents: self.documents,
                unmatched
            },
        )
    }
}

/// Lint `corpus` and count the findings of each mechanical rule the engine runs.
pub fn coverage(engine: &Engine, corpus: &[Input<'_>]) -> Result<Coverage, EngineError> {
    let mut findings: BTreeMap<RuleId, usize> = effective_rules(engine)
        .filter(|r| r.kind() != MatchKind::Judgement && engine.running.contains(r.id().as_str()))
        .map(|r| (r.id().clone(), 0))
        .collect();
    for doc in engine.lint_all(corpus) {
        for f in doc?.findings {
            if let Some(n) = findings.get_mut(f.rule_id()) {
                *n += 1;
            }
        }
    }
    Ok(Coverage {
        documents: corpus.len(),
        findings,
    })
}
