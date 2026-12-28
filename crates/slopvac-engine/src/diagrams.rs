//! Diagram rules: rules that read the labels of a diagram instead of prose.
//!
//! Diagram text is short labels, not sentences, so the prose pipeline does not read it.
//! `slopvac-diagrams` extracts `Fragment`s from a diagram file or from a fenced
//! `mermaid` or `plantuml` block, and a [`DiagramChecker`] turns them into hits. The engine
//! owns what a hit becomes: its level, the `slopvac-allow` directives, the position and the
//! score.

use std::ops::Range;
use std::path::PathBuf;

use slopvac_diagrams::{Extraction, ProseAnalysis, ProseBlock, Signal, SignalHit};
use slopvac_model::{PackId, RuleId, Severity};
use slopvac_rules::{CompileOptions, LoadErrors, RuleSet, StructureMatch};

/// A rule a checker reports.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct DiagramRule {
    /// The qualified id, such as `core:diagram.label-run-on`. The part of the local id
    /// before the first dot is the category.
    pub id: RuleId,
    /// The level when the settings set none.
    pub severity: Severity,
}

/// One diagram handed to a checker.
#[derive(Debug, Clone, Copy)]
pub struct DiagramInput<'a> {
    /// The format the diagram is written in.
    pub format: slopvac_diagrams::Format,
    /// The whole host file. Fragment spans address it.
    pub source: &'a str,
    /// What `slopvac-diagrams` extracted.
    pub extraction: &'a Extraction,
    /// The nearest paragraph before and after a fenced diagram. A diagram file has none.
    pub prose: &'a [ProseBlock<'a>],
    /// What the prose checks read from each paragraph of `prose`, in the same order. The
    /// engine shares one analysis among all the diagrams beside a paragraph. A checker that
    /// reads the paragraph's words can use it instead of tokenising the text again.
    pub prose_analysis: &'a [&'a ProseAnalysis<'a>],
}

/// A problem a checker found.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct DiagramHit {
    /// The rule. It is one of [`DiagramChecker::rules`].
    pub rule: RuleId,
    /// Source bytes of the label or paragraph.
    pub span: Range<usize>,
    /// What is wrong and what to do.
    pub message: String,
    /// The text the hit is about, when the span's source bytes do not show it, such as a
    /// label decoded from a compressed draw.io page. `None` means the span's text.
    pub matched: Option<String>,
    /// Source bytes of the paragraph the hit belongs to, when it is reported once per
    /// paragraph, in the same terms as `span`, whether that lies in the source or in nearby
    /// prose: the diagrams beside one paragraph report it once, whatever part of it each
    /// span quotes, and the first diagram's span is kept. `None` means the span identifies it.
    pub paragraph: Option<Range<usize>>,
}

/// A group of diagram rules that run together.
pub trait DiagramChecker: Send + Sync {
    /// The rules this checker can report.
    fn rules(&self) -> Vec<DiagramRule>;
    /// Check one diagram.
    fn check(&self, input: &DiagramInput<'_>) -> Vec<DiagramHit>;
}

/// The diagram rule pack that ships with `slopvac-diagrams` as a rule set under `pack`:
/// `diagram.label-run-on`, `diagram.label-title-plus-gloss`, `diagram.note-long`,
/// `diagram.meta-reference` and `diagram.prose-restates-labels`, plus three judgement rules.
///
/// The rules are experimental and no default pack includes them. Pass this set to
/// [`crate::Engine::new`] with the other sets. The engine runs each rule whose
/// `match.check` names a [`Signal`], and applies its level, `applies_to`, category and
/// suppression settings to it like any other rule.
///
/// # Errors
/// The shipped pack fails to load, which the tests rule out.
pub fn diagram_rule_set(pack: &PackId) -> Result<RuleSet, LoadErrors> {
    RuleSet::from_sources(
        pack,
        slopvac_diagrams::PACK
            .iter()
            .map(|&(file, text)| (PathBuf::from(file), text.to_owned())),
        &CompileOptions::default(),
    )
}

/// The signal a structure rule selects, if it selects one.
pub(crate) fn signal_of(m: &StructureMatch) -> Option<Signal> {
    Signal::from_check(m.check.as_str())
}

/// The deterministic signals of `slopvac-diagrams` as one checker, for the rules that name
/// them in `match.check`.
///
/// [`crate::Engine::new`] builds one from the rules that run, so callers rarely need this.
/// A hit carries the signal's own message. The engine reports the message of the loaded rule
/// instead.
#[derive(Debug, Clone)]
pub struct SignalChecker {
    rules: Vec<(Signal, DiagramRule)>,
}

impl SignalChecker {
    /// A checker that reports each signal under every rule listed for it.
    #[must_use]
    pub const fn from_rules(rules: Vec<(Signal, DiagramRule)>) -> Self {
        Self { rules }
    }
}

impl DiagramChecker for SignalChecker {
    fn rules(&self) -> Vec<DiagramRule> {
        self.rules.iter().map(|(_, rule)| rule.clone()).collect()
    }

    fn check(&self, input: &DiagramInput<'_>) -> Vec<DiagramHit> {
        let fragments = &input.extraction.fragments;
        let mut found = slopvac_diagrams::check_labels(input.source, fragments, input.format);
        found.extend(slopvac_diagrams::check_prose_analysed(
            input.source,
            fragments,
            input.prose,
            input.prose_analysis,
            input.format,
        ));
        found
            .into_iter()
            .flat_map(|hit: SignalHit| {
                // Every rule that names the signal gets the hit. The engine drops it for a rule
                // that is off or does not apply, so an inactive rule never hides an active one.
                self.rules
                    .iter()
                    .filter(move |(s, _)| *s == hit.signal)
                    .map(|(_, rule)| DiagramHit {
                        rule: rule.id.clone(),
                        span: hit.span.clone(),
                        message: hit.message.clone(),
                        matched: hit.matched.clone(),
                        paragraph: hit.paragraph.clone(),
                    })
                    .collect::<Vec<_>>()
            })
            .collect()
    }
}
