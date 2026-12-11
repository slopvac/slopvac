//! The messages `slopvac-rules` reports, as one catalog that the binary registers through
//! [`message_entries`].
//!
//! [`RulesMessage`] holds the text of each [`crate::LoadErrorKind`] variant. The first three
//! entries are errors with a stable code that also shows in the text; the rest are plain
//! sentences.

use slopvac_messages::{Catalog, Entry};

use crate::PackBudget;

/// The text of each [`crate::LoadErrorKind`] variant.
#[derive(Debug, Clone, PartialEq, Eq, Catalog)]
pub(crate) enum RulesMessage {
    /// A rule or category file or directory could not be read.
    #[code("rules-read-failed")]
    #[text("cannot read: {reason}")]
    ReadFailed { reason: String },
    /// A rule or category file is larger than the file cap.
    #[code("rules-file-too-large")]
    #[message("[rules-file-too-large] file is larger than {cap} bytes")]
    FileTooLarge {
        #[count]
        cap: u64,
    },
    /// A load passed one of the plugin budgets: files, entries, bytes, or entries in one rule.
    #[code("rules-budget-exceeded")]
    #[message("[rules-budget-exceeded] the input passes the limit of {limit} {unit} ({budget})")]
    BudgetExceeded {
        #[count]
        limit: u64,
        unit: String,
        budget: String,
    },
    /// An authored pattern is longer than the pattern cap.
    #[code("rules-pattern-too-long")]
    #[message("[rules-pattern-too-long] a pattern is {len} bytes, over the {limit}-byte limit")]
    PatternTooLong {
        #[count]
        len: usize,
        #[count]
        limit: usize,
    },
    /// An authored plugin pattern scans a long run inside one counted step.
    #[code("rules-pattern-unbounded-scan")]
    #[message(
        "[rules-pattern-unbounded-scan] a pattern repeats one item without a bound of {limit} inside {construct} at byte {offset}, so one match could take time quadratic in the text; bound the repeat or move it out"
    )]
    UnboundedScan {
        construct: String,
        #[count]
        offset: usize,
        #[count]
        limit: u32,
    },
    /// An authored plugin pattern uses syntax that the scan check does not model.
    #[code("rules-pattern-unchecked-syntax")]
    #[message(
        "[rules-pattern-unchecked-syntax] a pattern uses {syntax} at byte {offset}, which the check for repeats that could take time quadratic in the text does not read; rewrite the pattern without it"
    )]
    UncheckedSyntax {
        syntax: String,
        #[count]
        offset: usize,
    },
    /// A rule or category file does not parse. The reason is the parser's own message.
    #[code("rules-parse-failed")]
    #[text("{reason}")]
    ParseFailed { reason: String },
    /// A rule or category file has a key its table does not define, and no valid key is near it.
    #[code("rules-unknown-key")]
    #[text("unknown field `{key}`")]
    UnknownKey { key: String },
    /// A rule or category file has a key its table does not define. The text names the valid
    /// key of that table nearest to it.
    #[code("rules-unknown-key-nearest")]
    #[text("unknown field `{key}`; the nearest valid key is `{nearest}`")]
    UnknownKeyNearest { key: String, nearest: String },
    /// A rule file has an extension that names no supported format.
    #[code("rules-unsupported-format")]
    #[text("unsupported file type (expected json, yaml, yml or toml)")]
    UnsupportedFormat,
    /// Two files define the same category.
    #[code("rules-duplicate-category")]
    #[text("duplicate category `{id}`")]
    DuplicateCategory { id: String },
    /// Two rules of one category share an id.
    #[code("rules-duplicate-rule")]
    #[text("duplicate rule id `{id}` in its category")]
    DuplicateRule { id: String },
    /// A lexical rule's pattern does not compile.
    #[code("rules-pattern-invalid")]
    #[text("pattern does not compile: {reason}")]
    PatternInvalid { reason: String },
    /// An example's `bad` text does not match its rule. The text shows quoted.
    #[code("rules-example-bad-no-match")]
    #[text("example {index} 'bad' text does not match its own pattern: {text}")]
    BadExampleNoMatch {
        #[count]
        index: usize,
        text: String,
    },
    /// An example's `good` text matches its rule. The text shows quoted.
    #[code("rules-example-good-matches")]
    #[text(
        "example {index} 'good' text matches the pattern, so the rule fires on its own fix: {text}"
    )]
    GoodExampleMatches {
        #[count]
        index: usize,
        text: String,
    },
    /// Matching an example hit a limit.
    #[code("rules-match-failed")]
    #[text("matching failed: {reason}")]
    MatchFailed { reason: String },
    /// A rule names the `diagram-label` scope, but its check is no diagram label check.
    #[code("rules-diagram-label-scope-kind")]
    #[message(
        "[rules-diagram-label-scope-kind] only a diagram label check reads the `diagram-label` scope; give the rule another scope"
    )]
    DiagramLabelScopeKind,
    /// A diagram label check outside the `diagram-label` scope.
    #[code("rules-label-check-scope")]
    #[message(
        "[rules-label-check-scope] the check `{check}` reads diagram labels; set `scope` to `diagram-label`"
    )]
    LabelCheckScope { check: String },
    /// A check of the prose beside a diagram outside the `prose` scope.
    #[code("rules-prose-check-scope")]
    #[message(
        "[rules-prose-check-scope] the check `{check}` reads the prose beside a diagram; set `scope` to `prose`"
    )]
    ProseCheckScope { check: String },
    /// A `diagram-label` rule sets a field that a label cannot satisfy.
    #[code("rules-diagram-label-field")]
    #[message(
        "[rules-diagram-label-field] a `diagram-label` rule cannot set `{field}`, because a label has no blocks and no sentences; remove it"
    )]
    DiagramLabelField { field: String },
    /// A rule of the restatement check sets a field that a check of whole paragraphs cannot
    /// honour.
    #[code("rules-restatement-field")]
    #[message(
        "[rules-restatement-field] a rule of the check `diagram-prose-restates-labels` cannot set `{field}`, because the check weighs whole paragraphs; remove it"
    )]
    RestatementField { field: String },
}

pub(crate) fn read_failed(reason: &str) -> RulesMessage {
    RulesMessage::ReadFailed {
        reason: reason.to_owned(),
    }
}

pub(crate) fn file_too_large(cap: u64) -> RulesMessage {
    RulesMessage::FileTooLarge { cap }
}

pub(crate) fn budget_exceeded(budget: PackBudget, limit: u64) -> RulesMessage {
    RulesMessage::BudgetExceeded {
        limit,
        unit: budget.unit().to_owned(),
        budget: budget.as_str().to_owned(),
    }
}

pub(crate) fn pattern_too_long(len: usize, limit: usize) -> RulesMessage {
    RulesMessage::PatternTooLong { len, limit }
}

pub(crate) fn unbounded_scan(construct: crate::ScanConstruct, offset: usize) -> RulesMessage {
    RulesMessage::UnboundedScan {
        construct: construct.as_str().to_owned(),
        offset,
        limit: crate::scan_cost::MAX_SHORT_REPEAT,
    }
}

pub(crate) fn unchecked_syntax(syntax: crate::UncheckedSyntax, offset: usize) -> RulesMessage {
    RulesMessage::UncheckedSyntax {
        syntax: syntax.as_str().to_owned(),
        offset,
    }
}

pub(crate) fn parse_failed(reason: &str) -> RulesMessage {
    RulesMessage::ParseFailed {
        reason: reason.to_owned(),
    }
}

pub(crate) fn unknown_key(key: &str, nearest: Option<&str>) -> RulesMessage {
    match nearest {
        Some(nearest) => RulesMessage::UnknownKeyNearest {
            key: key.to_owned(),
            nearest: nearest.to_owned(),
        },
        None => RulesMessage::UnknownKey {
            key: key.to_owned(),
        },
    }
}

pub(crate) fn duplicate_category(id: &str) -> RulesMessage {
    RulesMessage::DuplicateCategory { id: id.to_owned() }
}

pub(crate) fn duplicate_rule(id: &str) -> RulesMessage {
    RulesMessage::DuplicateRule { id: id.to_owned() }
}

pub(crate) fn pattern_invalid(reason: &str) -> RulesMessage {
    RulesMessage::PatternInvalid {
        reason: reason.to_owned(),
    }
}

/// The example text shows quoted, as a string literal.
pub(crate) fn bad_example(index: usize, text: &str) -> RulesMessage {
    RulesMessage::BadExampleNoMatch {
        index,
        text: format!("{text:?}"),
    }
}

/// The example text shows quoted, as a string literal.
pub(crate) fn good_example(index: usize, text: &str) -> RulesMessage {
    RulesMessage::GoodExampleMatches {
        index,
        text: format!("{text:?}"),
    }
}

pub(crate) fn match_failed(reason: &str) -> RulesMessage {
    RulesMessage::MatchFailed {
        reason: reason.to_owned(),
    }
}

pub(crate) fn scope_refusal(refusal: crate::ScopeRefusal) -> RulesMessage {
    use crate::ScopeRefusal as R;
    match refusal {
        R::NotLabelCheck => RulesMessage::DiagramLabelScopeKind,
        R::LabelCheckScope { check } => RulesMessage::LabelCheckScope {
            check: check.to_owned(),
        },
        R::ProseCheckScope { check } => RulesMessage::ProseCheckScope {
            check: check.to_owned(),
        },
        R::LabelField { field } => RulesMessage::DiagramLabelField {
            field: field.as_str().to_owned(),
        },
        R::RestatementField { field } => RulesMessage::RestatementField {
            field: field.as_str().to_owned(),
        },
    }
}

/// The entries of the rules catalog.
#[must_use]
pub fn message_entries() -> &'static [Entry] {
    RulesMessage::entries()
}

#[cfg(test)]
mod tests {
    use rstest::rstest;
    use slopvac_messages::Kind;

    use super::*;

    #[rstest]
    #[case::read_failed(
        RulesMessage::ReadFailed { reason: "denied".to_owned() },
        "cannot read: denied"
    )]
    #[case::file_too_large(
        RulesMessage::FileTooLarge { cap: 2_097_152 },
        "[rules-file-too-large] file is larger than 2097152 bytes"
    )]
    #[case::budget_exceeded(
        RulesMessage::BudgetExceeded {
            limit: 256,
            unit: "files".to_owned(),
            budget: "plugin-files".to_owned(),
        },
        "[rules-budget-exceeded] the input passes the limit of 256 files (plugin-files)"
    )]
    #[case::pattern_too_long(
        RulesMessage::PatternTooLong { len: 9000, limit: 8192 },
        "[rules-pattern-too-long] a pattern is 9000 bytes, over the 8192-byte limit"
    )]
    #[case::unbounded_scan(
        unbounded_scan(crate::ScanConstruct::Lookaround, 7),
        "[rules-pattern-unbounded-scan] a pattern repeats one item without a bound of 255 inside a lookaround at byte 7, so one match could take time quadratic in the text; bound the repeat or move it out"
    )]
    #[case::unchecked_syntax(
        unchecked_syntax(crate::UncheckedSyntax::Call, 3),
        "[rules-pattern-unchecked-syntax] a pattern uses a subroutine call or recursion at byte 3, which the check for repeats that could take time quadratic in the text does not read; rewrite the pattern without it"
    )]
    #[case::parse_failed(
        RulesMessage::ParseFailed { reason: "line 3: bad key".to_owned() },
        "line 3: bad key"
    )]
    #[case::unknown_key(
        RulesMessage::UnknownKey { key: "colour".to_owned() },
        "unknown field `colour`"
    )]
    #[case::unknown_key_nearest(
        RulesMessage::UnknownKeyNearest {
            key: "severty".to_owned(),
            nearest: "severity".to_owned(),
        },
        "unknown field `severty`; the nearest valid key is `severity`"
    )]
    #[case::unsupported_format(
        RulesMessage::UnsupportedFormat,
        "unsupported file type (expected json, yaml, yml or toml)"
    )]
    #[case::duplicate_category(
        RulesMessage::DuplicateCategory { id: "voice".to_owned() },
        "duplicate category `voice`"
    )]
    #[case::duplicate_rule(
        RulesMessage::DuplicateRule { id: "passive".to_owned() },
        "duplicate rule id `passive` in its category"
    )]
    #[case::pattern_invalid(
        RulesMessage::PatternInvalid { reason: "missing )".to_owned() },
        "pattern does not compile: missing )"
    )]
    #[case::bad_example(
        RulesMessage::BadExampleNoMatch { index: 2, text: "\"x\"".to_owned() },
        "example 2 'bad' text does not match its own pattern: \"x\""
    )]
    #[case::good_example(
        RulesMessage::GoodExampleMatches { index: 0, text: "\"y\"".to_owned() },
        "example 0 'good' text matches the pattern, so the rule fires on its own fix: \"y\""
    )]
    #[case::match_failed(
        RulesMessage::MatchFailed { reason: "match limit".to_owned() },
        "matching failed: match limit"
    )]
    #[case::diagram_label_scope_kind(
        scope_refusal(crate::ScopeRefusal::NotLabelCheck),
        "[rules-diagram-label-scope-kind] only a diagram label check reads the `diagram-label` scope; give the rule another scope"
    )]
    #[case::label_check_scope(
        scope_refusal(crate::ScopeRefusal::LabelCheckScope { check: "diagram-note-long" }),
        "[rules-label-check-scope] the check `diagram-note-long` reads diagram labels; set `scope` to `diagram-label`"
    )]
    #[case::prose_check_scope(
        scope_refusal(crate::ScopeRefusal::ProseCheckScope { check: "diagram-meta-reference" }),
        "[rules-prose-check-scope] the check `diagram-meta-reference` reads the prose beside a diagram; set `scope` to `prose`"
    )]
    #[case::diagram_label_field(
        scope_refusal(crate::ScopeRefusal::LabelField { field: crate::LabelField::TextType }),
        "[rules-diagram-label-field] a `diagram-label` rule cannot set `text_type`, because a label has no blocks and no sentences; remove it"
    )]
    #[case::restatement_field(
        scope_refusal(crate::ScopeRefusal::RestatementField { field: crate::LabelField::ExcludeBlocks }),
        "[rules-restatement-field] a rule of the check `diagram-prose-restates-labels` cannot set `exclude_blocks`, because the check weighs whole paragraphs; remove it"
    )]
    fn each_message_renders_its_published_text(
        #[case] message: RulesMessage,
        #[case] expected: &str,
    ) {
        assert_eq!(message.to_string(), expected);
    }

    #[test]
    fn the_catalog_registers_each_code_with_its_kind() {
        let entries: Vec<_> = message_entries().iter().map(|e| (e.code, e.kind)).collect();
        assert_eq!(
            entries,
            [
                ("rules-read-failed", Kind::Text),
                ("rules-file-too-large", Kind::Error),
                ("rules-budget-exceeded", Kind::Error),
                ("rules-pattern-too-long", Kind::Error),
                ("rules-pattern-unbounded-scan", Kind::Error),
                ("rules-pattern-unchecked-syntax", Kind::Error),
                ("rules-parse-failed", Kind::Text),
                ("rules-unknown-key", Kind::Text),
                ("rules-unknown-key-nearest", Kind::Text),
                ("rules-unsupported-format", Kind::Text),
                ("rules-duplicate-category", Kind::Text),
                ("rules-duplicate-rule", Kind::Text),
                ("rules-pattern-invalid", Kind::Text),
                ("rules-example-bad-no-match", Kind::Text),
                ("rules-example-good-matches", Kind::Text),
                ("rules-match-failed", Kind::Text),
                ("rules-diagram-label-scope-kind", Kind::Error),
                ("rules-label-check-scope", Kind::Error),
                ("rules-prose-check-scope", Kind::Error),
                ("rules-diagram-label-field", Kind::Error),
                ("rules-restatement-field", Kind::Error),
            ]
        );
    }
}
