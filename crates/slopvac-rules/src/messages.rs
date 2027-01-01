//! The messages `slopvac-rules` reports, as one catalog that the binary registers through
//! [`message_entries`].
//!
//! [`RulesMessage`] holds the text of each [`crate::LoadErrorKind`] variant. The first three
//! entries are errors with a stable code that also shows in the text; the rest are plain
//! sentences.

use slopvac_messages::{Catalog, Entry};

use crate::PluginBudget;

/// The text of each [`crate::LoadErrorKind`] variant.
#[derive(Debug, Clone, PartialEq, Eq, Catalog)]
pub(crate) enum RulesMessage {
    /// A rule or category file or directory could not be read.
    #[code("rules-read-failed")]
    #[text("cannot read: {reason}")]
    ReadFailed { reason: String },
    /// A rule or category file is larger than the file cap.
    #[code("rules-file-too-large")]
    #[message("file is larger than {cap} bytes")]
    FileTooLarge {
        #[count]
        cap: u64,
    },
    /// A load passed one of the plugin budgets: files, entries, bytes, or entries in one rule.
    #[code("rules-budget-exceeded")]
    #[message("the input passes the limit of {limit} {unit} ({budget})")]
    BudgetExceeded {
        #[count]
        limit: u64,
        unit: String,
        budget: String,
    },
    /// An authored pattern is longer than the pattern cap.
    #[code("rules-pattern-too-long")]
    #[message("a pattern is {len} bytes, over the {limit}-byte limit")]
    PatternTooLong {
        #[count]
        len: usize,
        #[count]
        limit: usize,
    },
    /// An authored plugin pattern scans a long run inside one counted step.
    #[code("rules-pattern-unbounded-scan")]
    #[message(
        "a pattern repeats one item without a bound of {limit} inside {construct} at byte {offset}, so one match could take time quadratic in the text; bound the repeat or move it out"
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
        "a pattern uses {syntax} at byte {offset}, which the check for repeats that could take time quadratic in the text does not read; rewrite the pattern without it"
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
        "only a diagram label check reads the `diagram-label` scope; give the rule another scope"
    )]
    DiagramLabelScopeKind,
    /// A diagram label check outside the `diagram-label` scope.
    #[code("rules-label-check-scope")]
    #[message("the check `{check}` reads diagram labels; set `scope` to `diagram-label`")]
    LabelCheckScope { check: String },
    /// A check of the prose beside a diagram outside the `prose` scope.
    #[code("rules-prose-check-scope")]
    #[message("the check `{check}` reads the prose beside a diagram; set `scope` to `prose`")]
    ProseCheckScope { check: String },
    /// A `diagram-label` rule sets a field that a label cannot satisfy.
    #[code("rules-diagram-label-field")]
    #[message(
        "a `diagram-label` rule cannot set `{field}`, because a label has no blocks and no sentences; remove it"
    )]
    DiagramLabelField { field: String },
    /// A rule of the restatement check sets a field that a check of whole paragraphs cannot
    /// honour.
    #[code("rules-restatement-field")]
    #[message(
        "a rule of the check `diagram-prose-restates-labels` cannot set `{field}`, because the check weighs whole paragraphs; remove it"
    )]
    RestatementField { field: String },
    /// A `pattern_per_1000_words` metric has no `pattern` to count.
    #[code("rules-metric-pattern-missing")]
    #[text("the metric `pattern_per_1000_words` needs a `pattern`")]
    MetricPatternMissing,
    /// A metric other than `pattern_per_1000_words` sets a `pattern`.
    #[code("rules-metric-pattern-unread")]
    #[text("only the metric `pattern_per_1000_words` reads a `pattern`")]
    MetricPatternUnread,
    /// A `pos` entry names a tag the English part-of-speech model never gives.
    #[code("rules-pos-tag-unknown")]
    #[text(
        "unknown part-of-speech tag `{tag}`; use a Penn Treebank tag that the English tagger gives, such as `NN`, `VBZ` or `JJ`"
    )]
    PosTagUnknown { tag: String },
    /// A `pos` entry names both of `tags` and `not_tags`, or neither.
    #[code("rules-pos-test-count")]
    #[text("a `pos` entry names exactly one of `tags` and `not_tags`")]
    PosTestCount,
    /// A `pos` entry sets `skip` without `token`.
    #[code("rules-pos-skip-without-token")]
    #[text(
        "a `pos` entry that sets `skip` needs `token`: `skip` names the tags passed over on the way to the previous or next token"
    )]
    PosSkipWithoutToken,
    /// A `pos` entry names a group that the rule's pattern does not define once.
    #[code("rules-pos-group-unknown")]
    #[message(
        "a `pos` entry names the group `{group}`, which the pattern does not define exactly once; name the group in the pattern with `(?<{group}>...)`"
    )]
    PosGroupUnknown { group: String },
    /// A list built in code has fewer items than it needs.
    #[code("rules-list-too-short")]
    #[text("{count} items, at least {min} needed")]
    UniqueTooShort {
        #[count]
        count: usize,
        #[count]
        min: usize,
    },
    /// A list built in code repeats an item.
    #[code("rules-list-item-repeats")]
    #[text("item {index} repeats an earlier one")]
    UniqueRepeats {
        #[count]
        index: usize,
    },
    /// A list in a file has fewer items than it needs.
    #[code("rules-list-expected-minimum")]
    #[text("expected at least {min} item(s), got {count}")]
    ListTooShort {
        #[count]
        min: usize,
        #[count]
        count: usize,
    },
    /// A list in a file repeats an item.
    #[code("rules-list-items-not-unique")]
    #[text("items must be unique, item {index} repeats an earlier one")]
    ListRepeats {
        #[count]
        index: usize,
    },
    /// A substitutions map names one pattern twice.
    #[code("rules-substitution-key-twice")]
    #[text("substitution key {key} appears twice")]
    SubstitutionDuplicate { key: String },
    /// A substitutions map is empty.
    #[code("rules-substitutions-empty")]
    #[text("substitutions must name at least one")]
    SubstitutionsEmpty,
    /// What the substitutions reader expects.
    #[code("rules-substitutions-expected")]
    #[text("a map from pattern to replacement")]
    SubstitutionsExpected,
}

pub(crate) fn read_failed(reason: &str) -> RulesMessage {
    RulesMessage::ReadFailed {
        reason: reason.to_owned(),
    }
}

pub(crate) fn file_too_large(cap: u64) -> RulesMessage {
    RulesMessage::FileTooLarge { cap }
}

pub(crate) fn budget_exceeded(budget: PluginBudget, limit: u64) -> RulesMessage {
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

pub(crate) fn pos_group_unknown(group: &str) -> RulesMessage {
    RulesMessage::PosGroupUnknown {
        group: group.to_owned(),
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
    use super::*;

    /// Each adapter puts its argument in the message: the offending check, field and offset.
    #[test]
    fn the_adapters_name_the_offending_check_field_and_offset() {
        let text = scope_refusal(crate::ScopeRefusal::LabelCheckScope {
            check: "diagram-note-long",
        })
        .to_string();
        assert!(text.contains("diagram-note-long"), "{text}");
        let text = scope_refusal(crate::ScopeRefusal::ProseCheckScope {
            check: "diagram-meta-reference",
        })
        .to_string();
        assert!(text.contains("diagram-meta-reference"), "{text}");
        let text = scope_refusal(crate::ScopeRefusal::LabelField {
            field: crate::LabelField::TextType,
        })
        .to_string();
        assert!(text.contains("text_type"), "{text}");
        let text = scope_refusal(crate::ScopeRefusal::RestatementField {
            field: crate::LabelField::ExcludeBlocks,
        })
        .to_string();
        assert!(text.contains("exclude_blocks"), "{text}");
        let text = unbounded_scan(crate::ScanConstruct::Lookaround, 7).to_string();
        assert!(
            text.contains("lookaround") && text.contains("byte 7"),
            "{text}"
        );
        let text = unchecked_syntax(crate::UncheckedSyntax::Call, 3).to_string();
        assert!(
            text.contains("subroutine call") && text.contains("byte 3"),
            "{text}"
        );
    }
}

#[cfg(test)]
mod literal_tests {
    use super::RulesMessage::*;
    use super::*;

    /// The migrated literals keep their exact bytes.
    #[test]
    fn migrated_messages_render_their_former_text() {
        let cases: Vec<(RulesMessage, &str)> = vec![
            (
                UniqueTooShort { count: 1, min: 2 },
                "1 items, at least 2 needed",
            ),
            (UniqueRepeats { index: 3 }, "item 3 repeats an earlier one"),
            (
                ListTooShort { min: 2, count: 1 },
                "expected at least 2 item(s), got 1",
            ),
            (
                ListRepeats { index: 3 },
                "items must be unique, item 3 repeats an earlier one",
            ),
            (
                SubstitutionDuplicate {
                    key: r#""a""#.into(),
                },
                r#"substitution key "a" appears twice"#,
            ),
            (SubstitutionsEmpty, "substitutions must name at least one"),
            (SubstitutionsExpected, "a map from pattern to replacement"),
        ];
        for (message, text) in cases {
            assert_eq!(message.to_string(), text);
        }
    }
}
