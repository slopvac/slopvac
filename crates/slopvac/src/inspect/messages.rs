//! The messages of `slopvac rules` and `slopvac explain`.
//!
//! A payload from a rule file (a name, message, fix, question, example, note, citation source or
//! category title) is never an argument. It follows its catalog label, and the call site writes
//! the space between them, the indents and the newlines as layout.
//!
//! `md-count` carries the number as a `#[count]`, and `md-count-one` is its `one` variant
//! written out. The registry cannot select a plural yet. When the messages move to Fluent the
//! two fold into one select message, and `cli-inspect-md-count-one` retires.

use slopvac_messages::{Catalog, Entry};

use crate::errors::CliError;

/// The text of the inspection commands and the one error code they add.
#[derive(Debug, Clone, PartialEq, Eq, Catalog)]
pub(crate) enum InspectMessage {
    /// The rule id names no shipped rule. The detail is one of the two `RuleUnknown` texts.
    #[code("unknown-rule")]
    #[message("{detail}")]
    UnknownRule {
        /// The sentence that says which rule is unknown.
        detail: String,
    },

    /// `--genre` is not a genre id.
    #[code("cli-inspect-genre-invalid")]
    #[text("--genre {genre} is not a genre id.")]
    GenreInvalid {
        /// The value as the user wrote it, debug-quoted.
        genre: String,
    },
    /// `--category` names no category of the catalogue.
    #[code("cli-inspect-category-unknown")]
    #[text("--category {category} names no category; the categories are {known}.")]
    CategoryUnknown {
        /// The value as the user wrote it, debug-quoted.
        category: String,
        /// Every category as `<plugin>:<id>`, comma-separated.
        known: String,
    },
    /// The output could not be written.
    #[code("cli-inspect-output-failed")]
    #[text("cannot write output: {kind}")]
    OutputFailed {
        /// The kind of the I/O error, in the system's words.
        kind: String,
    },
    /// The rule id has a plugin prefix and no shipped rule has it.
    #[code("cli-inspect-rule-unknown")]
    #[text("unknown rule: {id}.")]
    RuleUnknown {
        /// The rule id as the user wrote it.
        id: String,
    },
    /// The rule id has no plugin prefix, as a 2.x id has not.
    #[code("cli-inspect-rule-unknown-hint")]
    #[text(
        "unknown rule: {id}. Rule IDs carry a plugin prefix in 3.0, such as `core:spelling.locale-variant`; `slopvac migrate` rewrites 2.x IDs."
    )]
    RuleUnknownHint {
        /// The rule id as the user wrote it.
        id: String,
    },

    /// The last line of `rules` in text form.
    #[code("cli-inspect-rules-summary")]
    #[text("{rules} rule(s) in {categories} category(ies)")]
    RulesSummary {
        /// How many rules are listed.
        #[count]
        rules: usize,
        /// How many categories they belong to.
        #[count]
        categories: usize,
    },

    /// The title of the Markdown list.
    #[code("cli-inspect-md-title")]
    #[text("# Slopvac rules")]
    MdTitle,
    /// The intro of the Markdown list when it holds one rule.
    #[code("cli-inspect-md-count-one")]
    #[text("This list has 1 rule, with the severities your config gives them.")]
    MdCountOne,
    /// The intro of the Markdown list for any other number of rules.
    #[code("cli-inspect-md-count")]
    #[text("This list has {count} rules, with the severities your config gives them.")]
    MdCount {
        /// How many rules are listed.
        #[count]
        count: usize,
    },
    /// The part of a category heading that follows the category title.
    #[code("cli-inspect-md-category-heading")]
    #[text("(`{category}`), recommended for: {genres}")]
    MdCategoryHeading {
        /// The category id.
        category: String,
        /// The genres, comma separated, or the `MdNoGenre` text.
        genres: String,
    },
    /// A category that no genre recommends.
    #[code("cli-inspect-md-no-genre")]
    #[text("no genre")]
    MdNoGenre,
    /// The category line of a rule.
    #[code("cli-inspect-md-category")]
    #[text("- Category: `{category}`")]
    MdCategory {
        /// The qualified category.
        category: String,
    },
    /// The scope line of a rule.
    #[code("cli-inspect-md-scope")]
    #[text("- Scope: `{scope}`")]
    MdScope {
        /// The scope, one of a fixed list.
        scope: String,
    },
    /// The kind line of a rule.
    #[code("cli-inspect-md-kind")]
    #[text("- Kind: `{kind}`")]
    MdKind {
        /// The match kind, one of a fixed list.
        kind: String,
    },
    /// The severity line of a rule the config left alone.
    #[code("cli-inspect-md-severity")]
    #[text("- Severity: `{level}`")]
    MdSeverity {
        /// The level.
        level: String,
    },
    /// The severity line of a rule the config moved.
    #[code("cli-inspect-md-severity-configured")]
    #[text("- Severity: `{shipped}`; configured: `{level}` ({from})")]
    MdSeverityConfigured {
        /// The level the rule ships with.
        shipped: String,
        /// The configured level.
        level: String,
        /// The config layer and the file label that set it.
        from: String,
    },
    /// The label before a judgement rule's question.
    #[code("cli-inspect-md-question")]
    #[text("- Question:")]
    MdQuestion,
    /// The label before a rule's message.
    #[code("cli-inspect-md-message")]
    #[text("- Message:")]
    MdMessage,
    /// The label before what a rule flags.
    #[code("cli-inspect-md-what")]
    #[text("- What:")]
    MdWhat,
    /// The label before what the flagged text costs the reader.
    #[code("cli-inspect-md-why")]
    #[text("- Why:")]
    MdWhy,
    /// The label before a rule's fix.
    #[code("cli-inspect-md-fix")]
    #[text("- Fix:")]
    MdFix,
    /// The label before a rule's named exceptions.
    #[code("cli-inspect-md-exceptions")]
    #[text("- Exceptions:")]
    MdExceptions,
    /// The label before a rule's source.
    #[code("cli-inspect-md-source")]
    #[text("- Source:")]
    MdSource,
    /// The label before the note on a rule's citation.
    #[code("cli-inspect-md-source-note")]
    #[text("- Source note:")]
    MdSourceNote,
    /// The line that links a rule's page.
    #[code("cli-inspect-md-page")]
    #[text("- Page: <{url}>")]
    MdPage {
        /// The page address.
        url: String,
    },
    /// The label of one example.
    #[code("cli-inspect-md-example")]
    #[text("- Example {number}, `bad`:")]
    MdExample {
        /// The one-based position of the example.
        #[count]
        number: usize,
    },
    /// An example with no `good` text.
    #[code("cli-inspect-md-good-none")]
    #[text("`good`: none.")]
    MdGoodNone,
    /// An example whose `good` text is empty.
    #[code("cli-inspect-md-good-empty")]
    #[text("`good`: empty, so the fix deletes the text.")]
    MdGoodEmpty,
    /// The label before the `good` text of an example.
    #[code("cli-inspect-md-good")]
    #[text("`good`:")]
    MdGood,
    /// The label before the note of an example.
    #[code("cli-inspect-md-note")]
    #[text("Note:")]
    MdNote,

    /// The facts line of `explain` in text form.
    #[code("cli-inspect-explain-facts")]
    #[text("kind: {kind}   severity: {severity}   scope: {scope}")]
    ExplainFacts {
        /// The match kind, one of a fixed list.
        kind: String,
        /// The effective level.
        severity: String,
        /// The scope, one of a fixed list.
        scope: String,
    },
    /// The line that says the config moved the severity.
    #[code("cli-inspect-explain-configured")]
    #[text("configured: {level} ({from}); it ships as {shipped}")]
    ExplainConfigured {
        /// The configured level.
        level: String,
        /// The config layer and the file label that set it.
        from: String,
        /// The level the rule ships with.
        shipped: String,
    },
    /// The label before what a rule flags.
    #[code("cli-inspect-explain-what")]
    #[text("What:")]
    ExplainWhat,
    /// The label before what the flagged text costs the reader.
    #[code("cli-inspect-explain-why")]
    #[text("Why:")]
    ExplainWhy,
    /// The label before a rule's fix.
    #[code("cli-inspect-explain-fix")]
    #[text("Fix:")]
    ExplainFix,
    /// The label before a judgement rule's question.
    #[code("cli-inspect-explain-question")]
    #[text("Decide by asking:")]
    ExplainQuestion,
    /// The line that says lint never reports a judgement rule.
    #[code("cli-inspect-explain-judgement")]
    #[text("Lint never reports this rule; `slopvac prime review` applies it.")]
    ExplainJudgement,
    /// The heading of the named exceptions.
    #[code("cli-inspect-explain-exceptions")]
    #[text("Named exceptions (a suppression must cite one):")]
    ExplainExceptions,
    /// The heading of the examples.
    #[code("cli-inspect-explain-examples")]
    #[text("Examples")]
    ExplainExamples,
    /// The label before a rule's source.
    #[code("cli-inspect-explain-source")]
    #[text("Source:")]
    ExplainSource,
    /// The label before a rule's page address.
    #[code("cli-inspect-explain-page")]
    #[text("Page:")]
    ExplainPage,
}

impl InspectMessage {
    /// The rendered text.
    pub(crate) fn text(&self) -> String {
        slopvac_messages::render(self)
    }

    /// This label, a space, then `payload`.
    pub(crate) fn then(&self, payload: &str) -> String {
        format!("{} {payload}", self.text())
    }

    /// An `unknown-rule` error whose detail is `sentence`.
    pub(crate) fn unknown_rule(sentence: &Self) -> CliError {
        let entry = Self::UnknownRule {
            detail: sentence.text(),
        };
        CliError::escaping(entry.code(), &entry.text())
    }
}

/// The entries of `InspectMessage`, for the registry.
#[must_use]
pub fn message_entries() -> &'static [Entry] {
    <InspectMessage as Catalog>::entries()
}
