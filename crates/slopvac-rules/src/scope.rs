//! Which scope the check of a rule reads, and why a rule whose scope does not fit it is
//! refused at load.
//!
//! The diagram signals of `slopvac-diagrams` read one of two texts: the labels and notes of a
//! diagram, or the prose beside a fenced diagram. A rule of a label signal has the
//! `diagram-label` scope, and a rule of a prose signal has the `prose` scope. No other rule
//! reads diagram labels, so no other rule may name `diagram-label`, and a label has no blocks
//! and no sentences, so a `diagram-label` rule sets neither `exclude_blocks` nor a
//! `text_type`. The restatement check (`diagram-prose-restates-labels`) weighs the words of
//! the whole paragraphs beside a diagram, so its rule sets neither field either.

use slopvac_diagrams::Signal;
use slopvac_text::TextType;

use crate::model::{Match, Rule, Scope};

/// Why the scope or a field of a rule does not fit its check.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
#[non_exhaustive]
pub enum ScopeRefusal {
    /// The rule names the `diagram-label` scope, but its check is no diagram label check: a
    /// lexical, metric, judgement or other rule, or a structure rule of another check. Its
    /// stable code is `rules-diagram-label-scope-kind`.
    NotLabelCheck,
    /// A label check outside the `diagram-label` scope. Its stable code is
    /// `rules-label-check-scope`.
    LabelCheckScope {
        /// The `match.check` name.
        check: &'static str,
    },
    /// A check of the prose beside a diagram outside the `prose` scope. Its stable code is
    /// `rules-prose-check-scope`.
    ProseCheckScope {
        /// The `match.check` name.
        check: &'static str,
    },
    /// A `diagram-label` rule sets a field that a label cannot satisfy. Its stable code is
    /// `rules-diagram-label-field`.
    LabelField {
        /// The field.
        field: LabelField,
    },
    /// A rule of the restatement check (`diagram-prose-restates-labels`) sets a field that a
    /// check of whole paragraphs cannot honour. Its stable code is `rules-restatement-field`.
    RestatementField {
        /// The field.
        field: LabelField,
    },
}

/// A rule field that has no meaning for diagram labels, or for the restatement check.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
#[non_exhaustive]
pub enum LabelField {
    /// `exclude_blocks`: a label sits in no prose block, and a restatement weighs whole
    /// paragraphs.
    ExcludeBlocks,
    /// A `text_type` other than `any`: a label is no sentence, and a restatement weighs whole
    /// paragraphs, not sentences.
    TextType,
}

impl LabelField {
    /// The field name as a rule file writes it.
    #[must_use]
    pub const fn as_str(self) -> &'static str {
        match self {
            Self::ExcludeBlocks => "exclude_blocks",
            Self::TextType => "text_type",
        }
    }
}

impl ScopeRefusal {
    /// The stable code of the refusal, read from the message catalog.
    #[must_use]
    pub fn code(self) -> &'static str {
        use slopvac_messages::Catalog as _;
        crate::messages::scope_refusal(self).code()
    }
}

/// The `match.check` names of the diagram label checks, in signal order.
pub(crate) fn label_checks() -> Vec<&'static str> {
    checks(true)
}

/// The `match.check` names of the checks of the prose beside a diagram, in signal order.
pub(crate) fn prose_checks() -> Vec<&'static str> {
    checks(false)
}

fn checks(labels: bool) -> Vec<&'static str> {
    Signal::ALL
        .into_iter()
        .filter(|s| s.reads_labels() == labels)
        .map(Signal::check)
        .collect()
}

/// Whether the scope of `rule` fits its check.
///
/// # Errors
/// The first refusal that holds: a diagram check outside its scope, then a `diagram-label`
/// rule that is no label check, then a field a label or a restatement cannot satisfy.
pub(crate) fn check(rule: &Rule) -> Result<(), ScopeRefusal> {
    let signal = match &rule.match_ {
        Match::Structure(m) => Signal::from_check(m.check.as_str()),
        _ => None,
    };
    match signal {
        Some(s) if s.reads_labels() && rule.scope != Scope::DiagramLabel => {
            return Err(ScopeRefusal::LabelCheckScope { check: s.check() });
        }
        Some(s) if !s.reads_labels() && rule.scope != Scope::Prose => {
            return Err(ScopeRefusal::ProseCheckScope { check: s.check() });
        }
        None if rule.scope == Scope::DiagramLabel => return Err(ScopeRefusal::NotLabelCheck),
        _ => {}
    }
    let refuse: Option<fn(LabelField) -> ScopeRefusal> = if rule.scope == Scope::DiagramLabel {
        Some(|field| ScopeRefusal::LabelField { field })
    } else if signal == Some(Signal::ProseRestatesLabels) {
        Some(|field| ScopeRefusal::RestatementField { field })
    } else {
        None
    };
    if let Some(refuse) = refuse {
        if rule.exclude_blocks.is_some() {
            return Err(refuse(LabelField::ExcludeBlocks));
        }
        if rule.text_type != TextType::Any {
            return Err(refuse(LabelField::TextType));
        }
    }
    Ok(())
}
