//! The message catalogs of the report crate: render errors and the labels, titles and
//! headings of the human-readable formats.
//!
//! The machine-readable writers (SARIF, `JUnit`, Checkstyle, Code Climate, rdjsonl, GitHub
//! annotations) keep their field names and schema-fixed strings as literals.

use std::sync::OnceLock;

use slopvac_messages::{Catalog, Entry};

/// Why a report could not be rendered.
#[derive(Debug, Catalog)]
pub enum RenderError {
    /// The format needs the document text and the caller gave none.
    #[code("render-missing-source")]
    #[message("{format} output needs the text of {path}")]
    MissingSource {
        /// Format that needs it.
        format: &'static str,
        /// Document path.
        path: String,
    },
    /// A span does not fit the document text.
    #[code("render-position")]
    #[message("{path}: {reason}")]
    Position {
        /// Document path.
        path: String,
        /// The problem, as text.
        reason: String,
        /// The underlying position error.
        #[source]
        source: slopvac_model::PositionError,
    },
    /// Serialisation failed.
    #[code("render-json")]
    #[message("cannot serialise the report: {reason}")]
    Json {
        /// The serialiser's message.
        reason: String,
        /// The underlying serialiser error.
        #[source]
        source: serde_json::Error,
    },
}

impl From<serde_json::Error> for RenderError {
    fn from(source: serde_json::Error) -> Self {
        Self::Json {
            reason: source.to_string(),
            source,
        }
    }
}

/// Fixed words used in several formats.
#[derive(Debug, Catalog)]
pub(crate) enum Label {
    /// A category table density for a document too short to measure one.
    #[code("report-density-unmeasured")]
    #[text("-")]
    DensityUnmeasured,
    /// The verdict of a run or document that passed.
    #[code("report-verdict-pass")]
    #[text("PASS")]
    Pass,
    /// The verdict of a run or document that failed.
    #[code("report-verdict-fail")]
    #[text("FAIL")]
    Fail,
    /// The word for error severity.
    #[code("report-severity-error")]
    #[text("error")]
    SeverityError,
    /// The word for warning severity.
    #[code("report-severity-warning")]
    #[text("warning")]
    SeverityWarning,
    /// The word for suggestion severity.
    #[code("report-severity-suggestion")]
    #[text("suggestion")]
    SeveritySuggestion,
    /// Column title for a finding's position.
    #[code("report-column-location")]
    #[text("Location")]
    ColumnLocation,
    /// Column title for a finding's severity.
    #[code("report-column-severity")]
    #[text("Severity")]
    ColumnSeverity,
    /// Column title for a finding's rule.
    #[code("report-column-rule")]
    #[text("Rule")]
    ColumnRule,
    /// Column title for a finding's message.
    #[code("report-column-message")]
    #[text("Message")]
    ColumnMessage,
    /// Column title for a document.
    #[code("report-column-document")]
    #[text("Document")]
    ColumnDocument,
    /// Column title for a document's verdict.
    #[code("report-column-verdict")]
    #[text("Verdict")]
    ColumnVerdict,
    /// Column title for a document's score.
    #[code("report-column-score")]
    #[text("Score")]
    ColumnScore,
    /// Column title for a document's finding count.
    #[code("report-column-findings")]
    #[text("Findings")]
    ColumnFindings,
    /// The Markdown report title.
    #[code("report-markdown-title")]
    #[text("# slopvac report")]
    MarkdownTitle,
    /// The Markdown heading above the notice list.
    #[code("report-markdown-notices-heading")]
    #[text("## Notices")]
    MarkdownNoticesHeading,
    /// The Markdown table header and separator row for findings.
    #[code("report-markdown-table-header")]
    #[text("| Location | Severity | Rule | Message |\n| --- | --- | --- | --- |")]
    MarkdownTableHeader,
    /// The HTML report title and heading.
    #[code("report-html-title")]
    #[text("slopvac report")]
    HtmlTitle,
    /// The HTML link that skips to the findings.
    #[code("report-html-skip")]
    #[text("Skip to findings")]
    HtmlSkip,
    /// The HTML heading above the notice list.
    #[code("report-html-notices-heading")]
    #[text("Notices")]
    HtmlNoticesHeading,
    /// The HTML heading above the document table.
    #[code("report-html-documents-heading")]
    #[text("Documents")]
    HtmlDocumentsHeading,
    /// The HTML caption of the document table.
    #[code("report-html-documents-caption")]
    #[text("Result for each document")]
    HtmlDocumentsCaption,
    /// The HTML text for a document with no findings.
    #[code("report-html-no-findings")]
    #[text("No findings.")]
    HtmlNoFindings,
}

/// Lines and sentences of the human-readable formats.
#[derive(Debug, Catalog)]
pub(crate) enum Line {
    /// A notice in the text format.
    #[code("report-text-notice")]
    #[text("notice[{code}]: {message}")]
    TextNotice { code: String, message: String },
    /// A finding in the text format.
    #[code("report-text-finding")]
    #[text("{path}:{line}:{column} {severity} {rule} {message}")]
    TextFinding {
        #[display_path]
        path: String,
        #[count]
        line: usize,
        #[count]
        column: usize,
        severity: String,
        rule: String,
        message: String,
    },
    /// Where a finding in a binary host sits: the container path and the segment locator,
    /// each with `%` and `!` percent-encoded, then the line and column in the segment text
    /// (positions.md, Binary hosts).
    #[code("report-binary-location")]
    #[text("{path}!{locator}:{line}:{column}")]
    BinaryLocation {
        #[display_path]
        path: String,
        locator: String,
        #[count]
        line: usize,
        #[count]
        column: usize,
    },
    /// A finding's message, then where it sits in a binary host, for a format whose own
    /// position fields only anchor the container.
    #[code("report-binary-message")]
    #[text("{message} {location}")]
    BinaryMessage { message: String, location: String },
    /// A finding in a binary host, in the text format.
    #[code("report-text-binary-finding")]
    #[text("{location} {severity} {rule} {message}")]
    TextBinaryFinding {
        location: String,
        severity: String,
        rule: String,
        message: String,
    },
    /// A check that did not run, in the text format.
    #[code("report-text-unchecked")]
    #[text("{path}: UNCHECKED [{code}] {message}")]
    TextUnchecked {
        #[display_path]
        path: String,
        code: String,
        message: String,
    },
    /// The lead of a document in the text format: its path, verdict and counts of errors,
    /// warnings, suggestions, notices and words, each one of the counted phrases below.
    #[code("report-text-document")]
    #[text("{path}: {verdict}, {errors}, {warnings}, {suggestions}, {notices}, {words}")]
    TextDocument {
        #[display_path]
        path: String,
        verdict: String,
        errors: String,
        warnings: String,
        suggestions: String,
        notices: String,
        words: String,
    },
    /// The second line of a document's lead in the text format: its score and density.
    #[code("report-text-document-score")]
    #[text("{path}: score {score}, {density}")]
    TextDocumentScore {
        #[display_path]
        path: String,
        score: String,
        density: String,
    },
    /// The second line of a document's lead in the text format when a warning budget
    /// applies: the density as a whole percent of `max_total_per_100_words`.
    #[code("report-text-document-budget")]
    #[text("{path}: {percent}% of the warning budget")]
    TextDocumentBudget {
        #[display_path]
        path: String,
        percent: u64,
    },
    /// The second line of the run's lead in the text format when one warning budget applies
    /// to every document: the run density as a whole percent of `max_total_per_100_words`.
    #[code("report-text-budget")]
    #[text("{percent}% of the warning budget")]
    TextBudget { percent: u64 },
    /// A reason the gate failed, in the text format.
    #[code("report-text-reason")]
    #[text("{path}: {reason}")]
    TextReason {
        #[display_path]
        path: String,
        reason: String,
    },
    /// The density cell of a category table row: findings per 100 words.
    #[code("report-density-per-100-words")]
    #[text("{value} per 100 words")]
    Density { value: String },
    /// One row of a document's category table, listed by `--verbose` in the text format.
    #[code("report-text-category")]
    #[text(
        "{path}: {category}: {findings} findings, {errors} errors, {warnings} warnings, {density}, score {score}"
    )]
    TextCategory {
        #[display_path]
        path: String,
        category: String,
        #[count]
        findings: usize,
        #[count]
        errors: usize,
        #[count]
        warnings: usize,
        density: String,
        score: String,
    },
    /// The lead of the text format: the verdict and the counts of the run, each count one of
    /// the counted phrases below.
    #[code("report-text-summary")]
    #[text("{verdict}: {documents}, {errors}, {warnings}, {suggestions}, {notices}, {words}")]
    TextSummary {
        verdict: String,
        documents: String,
        errors: String,
        warnings: String,
        suggestions: String,
        notices: String,
        words: String,
    },
    /// The totals sentence of the Markdown report.
    #[code("report-markdown-summary")]
    #[text(
        "**{verdict}**: {documents} documents, {findings} findings ({errors} errors, {warnings} warnings, {suggestions} suggestions), score {score}."
    )]
    MarkdownSummary {
        verdict: String,
        #[count]
        documents: usize,
        #[count]
        findings: usize,
        #[count]
        errors: usize,
        #[count]
        warnings: usize,
        #[count]
        suggestions: usize,
        score: String,
    },
    /// A notice in the Markdown report.
    #[code("report-markdown-notice")]
    #[text("- {level} `{code}`: {message}")]
    MarkdownNotice {
        level: String,
        code: String,
        message: String,
    },
    /// A document heading in the Markdown report.
    #[code("report-markdown-document-heading")]
    #[text("## {path} {verdict}")]
    MarkdownDocumentHeading {
        #[display_path]
        path: String,
        verdict: String,
    },
    /// A document's statistics in the Markdown report.
    #[code("report-markdown-document-stats")]
    #[text("Score {score}, {words} words, {findings} findings.")]
    MarkdownDocumentStats {
        score: String,
        #[count]
        words: usize,
        #[count]
        findings: usize,
    },
    /// A reason the gate failed, in the Markdown report.
    #[code("report-markdown-reason")]
    #[text("- {reason}")]
    MarkdownReason { reason: String },
    /// A check that did not run, in the Markdown report.
    #[code("report-markdown-unchecked")]
    #[text("- UNCHECKED `{code}`: {message}")]
    MarkdownUnchecked { code: String, message: String },
    /// A finding row of the Markdown table.
    #[code("report-markdown-row")]
    #[text("| {line}:{column} | {severity} | {rule} | {message} |")]
    MarkdownRow {
        #[count]
        line: usize,
        #[count]
        column: usize,
        severity: String,
        rule: String,
        message: String,
    },
    /// A finding row of the Markdown table for a finding in a binary host.
    #[code("report-markdown-binary-row")]
    #[text("| {location} | {severity} | {rule} | {message} |")]
    MarkdownBinaryRow {
        location: String,
        severity: String,
        rule: String,
        message: String,
    },
    /// The HTML page title.
    #[code("report-html-page-title")]
    #[text("slopvac report: {verdict}")]
    HtmlPageTitle { verdict: String },
    /// The totals paragraph of the HTML report, after the verdict.
    #[code("report-html-summary")]
    #[text(
        "{documents} documents, {findings} findings ({errors} errors, {warnings} warnings, {suggestions} suggestions), score {score}. slopvac {version}."
    )]
    HtmlSummary {
        #[count]
        documents: usize,
        #[count]
        findings: usize,
        #[count]
        errors: usize,
        #[count]
        warnings: usize,
        #[count]
        suggestions: usize,
        score: String,
        version: String,
    },
    /// A check that did not run, in the HTML report, after the `UNCHECKED` marker.
    #[code("report-html-unchecked")]
    #[text("UNCHECKED <code>{code}</code>: {message}")]
    HtmlUnchecked { code: String, message: String },
    /// The caption of one document's findings table.
    #[code("report-html-findings-caption")]
    #[text("Findings in {path}")]
    HtmlFindingsCaption {
        #[display_path]
        path: String,
    },
    /// The header of one document in the pretty format: its verdict, its path and its counts of
    /// errors, warnings, suggestions, notices and words.
    #[code("report-pretty-document")]
    #[text("{verdict}  {path}: {errors}, {warnings}, {suggestions}, {notices}, {words}")]
    PrettyDocument {
        verdict: String,
        #[display_path]
        path: String,
        errors: String,
        warnings: String,
        suggestions: String,
        notices: String,
        words: String,
    },
    /// The second line of a document header and of the totals in the pretty format: the score
    /// and the density.
    #[code("report-pretty-score")]
    #[text("score {score}, {density}")]
    PrettyScore { score: String, density: String },
    /// One row of a document's category table, listed by `--verbose` in the pretty format.
    #[code("report-pretty-category")]
    #[text("{category} {findings}, {errors}, {warnings}, {density}, score {score}")]
    PrettyCategory {
        category: String,
        findings: String,
        errors: String,
        warnings: String,
        density: String,
        score: String,
    },
    /// Where a finding sits in its document, in the pretty format.
    #[code("report-pretty-location")]
    #[text("{line}:{column}")]
    PrettyLocation {
        #[count]
        line: usize,
        #[count]
        column: usize,
    },
    /// A finding row of the pretty format when it is not laid out as a table.
    #[code("report-pretty-row")]
    #[text("{location} {severity} {message} {rule}")]
    PrettyRow {
        location: String,
        severity: String,
        message: String,
        rule: String,
    },
    /// The first line of a finding in the pretty format when its row does not fit the
    /// width: the location and the severity. The message and the rule ID follow on lines of
    /// their own.
    #[code("report-pretty-stacked")]
    #[text("{location} {severity}")]
    PrettyStacked { location: String, severity: String },
    /// The totals line of the pretty format. Each count is one of the counted phrases below.
    #[code("report-pretty-summary")]
    #[text("{verdict}  {documents}: {errors}, {warnings}, {suggestions}, {notices}, {words}")]
    PrettySummary {
        verdict: String,
        documents: String,
        errors: String,
        warnings: String,
        suggestions: String,
        notices: String,
        words: String,
    },
    /// One document, counted.
    #[code("report-pretty-documents-one")]
    #[text("{count} document")]
    PrettyDocumentsOne {
        #[count]
        count: usize,
    },
    /// Any other number of documents, counted.
    #[code("report-pretty-documents-other")]
    #[text("{count} documents")]
    PrettyDocumentsOther {
        #[count]
        count: usize,
    },
    /// One finding, counted.
    #[code("report-pretty-findings-one")]
    #[text("{count} finding")]
    PrettyFindingsOne {
        #[count]
        count: usize,
    },
    /// Any other number of findings, counted.
    #[code("report-pretty-findings-other")]
    #[text("{count} findings")]
    PrettyFindingsOther {
        #[count]
        count: usize,
    },
    /// One error, counted.
    #[code("report-pretty-errors-one")]
    #[text("{count} error")]
    PrettyErrorsOne {
        #[count]
        count: usize,
    },
    /// Any other number of errors, counted.
    #[code("report-pretty-errors-other")]
    #[text("{count} errors")]
    PrettyErrorsOther {
        #[count]
        count: usize,
    },
    /// One warning, counted.
    #[code("report-pretty-warnings-one")]
    #[text("{count} warning")]
    PrettyWarningsOne {
        #[count]
        count: usize,
    },
    /// Any other number of warnings, counted.
    #[code("report-pretty-warnings-other")]
    #[text("{count} warnings")]
    PrettyWarningsOther {
        #[count]
        count: usize,
    },
    /// One suggestion, counted.
    #[code("report-pretty-suggestions-one")]
    #[text("{count} suggestion")]
    PrettySuggestionsOne {
        #[count]
        count: usize,
    },
    /// Any other number of suggestions, counted.
    #[code("report-pretty-suggestions-other")]
    #[text("{count} suggestions")]
    PrettySuggestionsOther {
        #[count]
        count: usize,
    },
    /// One notice, counted.
    #[code("report-pretty-notices-one")]
    #[text("{count} notice")]
    PrettyNoticesOne {
        #[count]
        count: usize,
    },
    /// Any other number of notices, counted.
    #[code("report-pretty-notices-other")]
    #[text("{count} notices")]
    PrettyNoticesOther {
        #[count]
        count: usize,
    },
    /// One word, counted.
    #[code("report-pretty-words-one")]
    #[text("{count} word")]
    PrettyWordsOne {
        #[count]
        count: usize,
    },
    /// Any other number of words, counted.
    #[code("report-pretty-words-other")]
    #[text("{count} words")]
    PrettyWordsOther {
        #[count]
        count: usize,
    },
}

/// Every entry of the report crate's catalogs, for the workspace registry.
#[must_use]
pub fn entries() -> &'static [Entry] {
    static ENTRIES: OnceLock<Vec<Entry>> = OnceLock::new();
    ENTRIES.get_or_init(|| [RenderError::entries(), Label::entries(), Line::entries()].concat())
}
