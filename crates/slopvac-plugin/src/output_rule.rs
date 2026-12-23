//! The rules a hook's output can break, each with the stable id of the host's message for it.
//!
//! The driver refuses output that breaks a rule and writes one line to standard error,
//! `slopvac-plugin: output-invalid[<code>]`, so a plugin author can see which rule failed. The
//! line carries the code only: no document id and no text, because both come from the host's
//! input (policies section 1.7). The wording lives in the host's message registry, where each
//! code is an entry; `slopvac-plugins` checks that every code here has one.

/// One rule of hook output (plugin-protocol.md sections 5 and 8.2) that the driver checks.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
#[non_exhaustive]
pub enum OutputRule {
    /// A tag span is outside the document text or not on a character boundary.
    TagSpan,
    /// A tag kind is not kebab-case.
    TagKind,
    /// A tag confidence is not a number from 0 to 1.
    TagConfidence,
    /// A segment span is outside the document text or not on a character boundary.
    SegmentSpan,
    /// A segment context is not kebab-case.
    SegmentContext,
    /// An edit span is outside the document text or not on a character boundary.
    EditSpan,
    /// An edit names a finding the request did not select.
    EditMissingFinding,
    /// An edit lies outside the span of its finding.
    EditOutsideFinding,
    /// Two edits overlap.
    EditsOverlap,
    /// A fixer sent more edits than the per-document cap.
    EditsExceed,
    /// The edits insert more bytes than the per-document cap.
    InsertedExceed,
    /// A score is not a finite number.
    ScoreNotNumber,
    /// A score is negative.
    ScoreNegative,
    /// A recipe path is not a relative path the schema accepts.
    RecipePath,
    /// A recipe write or merge has no content.
    RecipeNoContent,
    /// Two recipe paths fold to one collision key.
    RecipePathTwice,
    /// A provider answer has no model name.
    ProviderEntry,
    /// Any other rule: a binary outcome that breaks section 5.5, or a result that does not
    /// encode.
    Other,
}

impl OutputRule {
    /// Every rule, in declaration order.
    pub const ALL: &'static [Self] = &[
        Self::TagSpan,
        Self::TagKind,
        Self::TagConfidence,
        Self::SegmentSpan,
        Self::SegmentContext,
        Self::EditSpan,
        Self::EditMissingFinding,
        Self::EditOutsideFinding,
        Self::EditsOverlap,
        Self::EditsExceed,
        Self::InsertedExceed,
        Self::ScoreNotNumber,
        Self::ScoreNegative,
        Self::RecipePath,
        Self::RecipeNoContent,
        Self::RecipePathTwice,
        Self::ProviderEntry,
        Self::Other,
    ];

    /// The stable id of the host's message for this rule.
    #[must_use]
    pub const fn code(self) -> &'static str {
        match self {
            Self::TagSpan => "plugins-hooks-tag-span",
            Self::TagKind => "plugins-hooks-tag-kind",
            Self::TagConfidence => "plugins-hooks-tag-confidence",
            Self::SegmentSpan => "plugins-hooks-segment-span",
            Self::SegmentContext => "plugins-hooks-segment-context",
            Self::EditSpan => "plugins-hooks-edit-span",
            Self::EditMissingFinding => "plugins-hooks-edit-missing-finding",
            Self::EditOutsideFinding => "plugins-hooks-edit-outside-finding",
            Self::EditsOverlap => "plugins-hooks-edits-overlap",
            Self::EditsExceed => "plugins-hooks-edits-exceed",
            Self::InsertedExceed => "plugins-hooks-inserted-exceed",
            Self::ScoreNotNumber => "plugins-hooks-score-not-number",
            Self::ScoreNegative => "plugins-hooks-score-negative",
            Self::RecipePath => "plugins-hooks-recipe-path",
            Self::RecipeNoContent => "plugins-hooks-recipe-no-content",
            Self::RecipePathTwice => "plugins-hooks-recipe-path-twice",
            Self::ProviderEntry => "plugins-hooks-provider-entry",
            Self::Other => "plugin-output-invalid",
        }
    }
}

#[cfg(test)]
mod tests {
    use std::collections::HashSet;

    use super::OutputRule;

    #[test]
    fn every_rule_is_listed_once_with_a_distinct_kebab_code() {
        let codes: HashSet<&str> = OutputRule::ALL.iter().map(|r| r.code()).collect();
        assert_eq!(codes.len(), OutputRule::ALL.len());
        assert!(codes.iter().all(|c| crate::is_kebab(c)), "{codes:?}");
    }
}
