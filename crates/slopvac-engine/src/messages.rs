//! Catalogs for engine notices and text.

use slopvac_messages::{Catalog, Entry};

macro_rules! reason_helpers {
    ($($name:ident => $variant:ident),+ $(,)?) => {
        $(pub(crate) fn $name(reason: &impl ToString) -> EngineText {
            EngineText::$variant { reason: reason.to_string() }
        })+
    };
}

reason_helpers! {
    context => Context, bad_range => BadRange, terms => Terms, comments => Comments,
    internal => Internal, fix_rst => FixRst, git_spawn => GitSpawn,
    git_repository => GitRepository, git_error => GitError, git_revision => GitRevision,
    git_malformed => GitMalformed, git_object_missing => GitObjectMissing,
    exclude_invalid => ExcludeInvalid,
}

pub(crate) fn detector(name: &str) -> EngineText {
    EngineText::DuplicateDetector { name: name.into() }
}
pub(crate) fn binary_unsupported(format: Option<&str>) -> EngineText {
    format.map_or(EngineText::BinaryNotBinary, |format| {
        EngineText::BinaryUnsupported {
            format: format.into(),
        }
    })
}
pub(crate) fn binary_resolved_not_read(format: &str) -> EngineText {
    EngineText::BinaryResolvedNotRead {
        format: format.into(),
    }
}
pub(crate) fn rule_match(
    rule: &slopvac_model::RuleId,
    source: &slopvac_text::TextError,
) -> EngineText {
    EngineText::RuleMatchFailed {
        rule: rule.as_str().to_owned(),
        reason: source.reason().to_owned(),
    }
}
pub(crate) fn term_pattern_match(
    place: &crate::TermPatternPlace,
    source: &slopvac_text::TextError,
) -> EngineText {
    EngineText::TermPatternMatchFailed {
        entry: place.entry,
        file: place.file.clone(),
        reason: source.reason().to_owned(),
    }
}
pub(crate) fn term_pattern_work(place: &crate::TermPatternPlace, limit: u64) -> EngineText {
    EngineText::TermPatternWorkBudget {
        entry: place.entry,
        file: place.file.clone(),
        limit,
    }
}
pub(crate) fn no_rule(rule: &impl ToString) -> EngineText {
    EngineText::NoRule {
        rule: rule.to_string(),
    }
}
pub(crate) fn path_error(path: &str, reason: &impl ToString) -> EngineText {
    EngineText::PathError {
        path: path.into(),
        reason: reason.to_string(),
    }
}
pub(crate) fn not_utf8(path: &str) -> EngineText {
    EngineText::NotUtf8 { path: path.into() }
}
pub(crate) fn git_timeout(timeout: &std::time::Duration) -> EngineText {
    EngineText::GitTimeout {
        timeout: format!("{timeout:?}"),
    }
}
pub(crate) fn git_not_regular(path: &std::path::Path) -> EngineText {
    EngineText::GitNotRegular {
        path: path.display().to_string(),
    }
}
pub(crate) fn git_symlink(path: &std::path::Path) -> EngineText {
    EngineText::GitSymlink {
        path: path.display().to_string(),
    }
}
pub(crate) fn git_escape(path: &std::path::Path) -> EngineText {
    EngineText::GitEscape {
        path: path.display().to_string(),
    }
}
pub(crate) fn changed_file_too_large(path: &std::path::Path, cap: u64) -> String {
    document_too_large(
        EngineText::ChangedFileLabel {
            path: path.display().to_string(),
        }
        .to_string(),
        cap,
    )
}
pub(crate) fn discover_missing(path: &str) -> EngineText {
    EngineText::DiscoverMissing { path: path.into() }
}
pub(crate) fn glob_invalid(pattern: &str, reason: &impl ToString) -> EngineText {
    EngineText::GlobInvalid {
        pattern: pattern.into(),
        reason: reason.to_string(),
    }
}
pub(crate) fn walk_error(path: &std::path::Path, reason: &impl ToString) -> EngineText {
    EngineText::WalkError {
        path: path.display().to_string(),
        reason: reason.to_string(),
    }
}

pub(crate) fn unsupported_source(path: &std::path::Path, reason: &str) -> EngineText {
    EngineText::PathError {
        path: path.display().to_string(),
        reason: reason.into(),
    }
}

pub(crate) fn glob_limit(pattern: &str, limit: usize) -> EngineText {
    EngineText::GlobLimit {
        pattern: pattern.into(),
        limit,
    }
}
pub(crate) fn rst_missing(detail: &str) -> EngineText {
    EngineText::RstMissing {
        detail: detail.into(),
    }
}
pub(crate) fn rst_spawn(converter: &std::path::Path, reason: &impl ToString) -> EngineText {
    EngineText::RstSpawn {
        converter: converter.display().to_string(),
        reason: reason.to_string(),
    }
}
pub(crate) fn rst_timeout(
    converter: &std::path::Path,
    timeout: &std::time::Duration,
) -> EngineText {
    EngineText::RstTimeout {
        converter: converter.display().to_string(),
        timeout: format!("{timeout:?}"),
    }
}
pub(crate) fn rst_output_limit(converter: &std::path::Path, limit: usize) -> EngineText {
    EngineText::RstOutputLimit {
        converter: converter.display().to_string(),
        limit,
    }
}
pub(crate) fn rst_failed(converter: &std::path::Path, status: &str, stderr: &str) -> EngineText {
    EngineText::RstFailed {
        converter: converter.display().to_string(),
        status: status.into(),
        stderr: stderr.into(),
    }
}
pub(crate) fn rst_invalid_output(converter: &std::path::Path, reason: &str) -> EngineText {
    EngineText::RstInvalidOutput {
        converter: converter.display().to_string(),
        reason: reason.into(),
    }
}
pub(crate) fn override_inside(root: &std::path::Path) -> EngineDetails {
    EngineDetails::RstOverrideInside {
        root: root.display().to_string(),
    }
}

#[derive(Debug, Catalog)]
pub(crate) enum EngineText {
    /// A reader reports a coded size-cap failure.
    #[code("engine-coded-size-error")]
    #[text("[{code}] {message}")]
    CodedSizeError { code: String, message: String },
    /// A changed-file label for a size-cap failure.
    #[code("engine-changed-file-label")]
    #[text("changed file {path}")]
    ChangedFileLabel { path: String },
    /// A context tagger failed.
    #[code("engine-context-error")]
    #[text("context tagger failed: {reason}")]
    Context { reason: String },
    /// A diagram checker returned an invalid range.
    #[code("engine-bad-range")]
    #[text("diagram checker returned a bad range: {reason}")]
    BadRange { reason: String },
    /// A rule's pattern failed while matching, for example at the match limit.
    #[code("engine-rule-match-failed")]
    #[text("rule `{rule}` failed while matching: {reason}")]
    RuleMatchFailed { rule: String, reason: String },
    /// A rule's pattern with the settings' allowed words behind its placeholder did not compile,
    /// so the document is not checked. The text names the rule and the reason, never the pattern
    /// or the words.
    #[code("engine-allowed-words-compile")]
    #[text(
        "the pattern of rule `{rule}` does not compile with the `terms.allow` words behind its placeholder, so the document is not checked: {reason}"
    )]
    AllowedWordsCompile { rule: String, reason: String },
    /// The terms files of one engine, for one settings group, hold more patterns than the cap.
    #[code("engine-term-pattern-count")]
    #[text(
        "the terms patterns pass their cap of {limit} patterns at pattern {pattern}: the run stops before the documents of this settings group are checked"
    )]
    TermPatternCount {
        #[count]
        limit: usize,
        pattern: usize,
    },
    /// The compiled terms patterns of one engine, for one settings group, would pass their
    /// byte budget.
    #[code("engine-term-pattern-bytes")]
    #[text(
        "the terms patterns pass their budget of {limit} compiled bytes at pattern {pattern}: the run stops before the documents of this settings group are checked"
    )]
    TermPatternBytes {
        #[count]
        limit: usize,
        pattern: usize,
    },
    /// A terms pattern failed while matching, for example at the match limit.
    #[code("engine-term-pattern-match-failed")]
    #[text(
        "terms pattern {entry} of {file} failed while matching: {reason}: the document is not checked"
    )]
    TermPatternMatchFailed {
        entry: usize,
        file: String,
        reason: String,
    },
    /// A document's terms patterns match more often than its budget allows.
    #[code("engine-term-pattern-budget")]
    #[text(
        "the terms patterns match more than {limit} times in the document: the document is not checked"
    )]
    TermPatternBudget {
        #[count]
        limit: usize,
    },
    /// A terms pattern's search spent the work budget of the document.
    #[code("engine-term-pattern-work-budget")]
    #[text(
        "terms pattern {entry} of {file} spent the work budget of {limit} units that the terms patterns have on the document: the document is not checked"
    )]
    TermPatternWorkBudget {
        entry: usize,
        file: String,
        #[count]
        limit: u64,
    },
    /// The slow shape of a terms pattern: a nested repeat.
    #[code("engine-term-pattern-shape-nested-repeat")]
    #[text("a nested repeat")]
    ShapeNestedRepeat,
    /// The slow shape of a terms pattern: a backreference.
    #[code("engine-term-pattern-shape-backreference")]
    #[text("a backreference")]
    ShapeBackreference,
    /// Context lookups passed their work budget.
    #[code("engine-tag-lookup-budget")]
    #[text("context lookups passed their budget of {limit} tag looks: the document is not checked")]
    TagLookupBudget {
        #[count]
        limit: usize,
    },
    /// Building context tags passed its work budget.
    #[code("engine-tag-build-budget")]
    #[text("the document has more than {limit} context tags: the document is not checked")]
    TagBuildBudget {
        #[count]
        limit: usize,
    },
    /// A document holds more sentences than its size allows.
    #[code("engine-sentence-budget")]
    #[text("the document has more than {limit} sentences: the document is not checked")]
    SentenceBudget {
        #[count]
        limit: usize,
    },
    /// A document holds more table cells than its size allows.
    #[code("engine-cell-budget")]
    #[text("the document has more than {limit} table cells: the document is not checked")]
    CellBudget {
        #[count]
        limit: usize,
    },
    /// No extractor of the engine reads a binary format, or slopvac reads none of it.
    #[code("engine-binary-unsupported")]
    #[text("no extractor reads the {format} format, so the file is not checked")]
    BinaryUnsupported { format: String },
    /// The extractor the host resolved for a binary format does not list that format.
    #[code("engine-binary-resolved-not-read")]
    #[text(
        "the extractor resolved for the {format} format does not list it, so it is not installed"
    )]
    BinaryResolvedNotRead { format: String },
    /// A file handed to the binary pipeline has a name that gives no binary format.
    #[code("engine-binary-not-binary")]
    #[text("the file name gives no binary format, so the file is not a binary input")]
    BinaryNotBinary,
    /// A binary file breaks its format.
    #[code("engine-binary-malformed")]
    #[text("{reason}; the file was not checked")]
    BinaryMalformed { reason: String },
    /// Reading a binary file reached a limit.
    #[code("engine-binary-budget")]
    #[text("the {budget} limit of {limit} was reached; the file was not checked")]
    BinaryBudget {
        budget: String,
        #[count]
        limit: u64,
    },
    /// A binary extractor returned output that the shared validator refused.
    #[code("engine-binary-output-invalid")]
    #[text("the extractor returned invalid output ({reason}); the file was not checked")]
    BinaryOutputInvalid { reason: String },
    /// The host of a binary extractor failed the request before the extractor answered, such
    /// as a plugin hook that timed out or a request too large for the plugin.
    #[code("engine-binary-hook-failed")]
    #[text("the extractor's host failed the request, so the file was not checked")]
    BinaryHookFailed,
    /// The host of a plugin hook failed the request, so the hook's part of the check is missing.
    #[code("engine-hook-failed")]
    #[text("the plugin hook `{hook}` failed, so the document was not fully checked")]
    HookFailed { hook: String },
    /// A scorer's score is under the configured minimum.
    #[code("engine-gate-plugin-score")]
    #[text("plugin score {score} from `{hook}`, minimum {minimum}")]
    GatePluginScore {
        hook: String,
        score: String,
        minimum: String,
    },
    /// A binary extractor skipped a part of the file.
    #[code("engine-binary-part-skipped")]
    #[text("the part {part} holds content that no extractor reads, so it was skipped")]
    BinaryPartSkipped { part: String },
    /// A terms file failed.
    #[code("engine-terms-error")]
    #[text("terms file: {reason}")]
    Terms { reason: String },
    /// Comment extraction failed.
    #[code("engine-comments-error")]
    #[text("comment extraction: {reason}")]
    Comments { reason: String },
    /// A constructed value broke a model invariant.
    #[code("engine-internal-error")]
    #[text("internal error: {reason}")]
    Internal { reason: String },
    /// Masked comment text failed validation.
    #[code("engine-masked-comment-error")]
    #[text("masked comment text: {reason}")]
    MaskedComment { reason: String },
    /// Context tags exceeded their limit.
    #[code("engine-tag-limit")]
    #[text("the document has more than {limit} context tags")]
    TagLimit {
        #[count]
        limit: usize,
    },
    /// Sentences do not map onto the projected text.
    #[code("engine-sentence-mapping")]
    #[text("the sentences of a block do not map onto its projected text")]
    SentenceMapping,
    /// A detector is registered twice.
    #[code("engine-duplicate-detector")]
    #[text("detector `{name}` is already registered")]
    DuplicateDetector { name: String },
    /// RST could not be read before fixing.
    #[code("engine-fix-rst")]
    #[text("cannot tell the code and links of an RST file apart: {reason}")]
    FixRst { reason: String },
    /// A file operation failed.
    #[code("engine-path-error")]
    #[text("{path}: {reason}")]
    PathError { path: String, reason: String },
    /// A file is not UTF-8.
    #[code("engine-not-utf8")]
    #[text("{path}: not valid UTF-8")]
    NotUtf8 { path: String },
    /// The requested rule does not exist.
    #[code("engine-cases-no-rule")]
    #[text("no rule {rule}")]
    NoRule { rule: String },
    /// No rules have executable cases.
    #[code("engine-cases-none")]
    #[text("no rule has cases or checkable examples to run")]
    #[expect(
        dead_code,
        reason = "the case runner no longer fails on an empty run; the code stays registered"
    )]
    NoCases,
    /// Git could not start.
    #[code("engine-git-spawn")]
    #[text("could not run git: {reason}")]
    GitSpawn { reason: String },
    /// Changed-line scope needs a repository.
    #[code("engine-git-repository")]
    #[text("Git repository required: {reason}")]
    GitRepository { reason: String },
    /// A Git command failed.
    #[code("engine-git-error")]
    #[text("{reason}")]
    GitError { reason: String },
    /// The revision cannot be used.
    #[code("engine-git-revision")]
    #[text("invalid Git revision: {reason}")]
    GitRevision { reason: String },
    /// The diff cannot be parsed.
    #[code("engine-git-malformed")]
    #[text("malformed Git diff: {reason}")]
    GitMalformed { reason: String },
    /// The clone lacks an object.
    #[code("engine-git-object-missing")]
    #[text("Git object missing from this clone: {reason}")]
    GitObjectMissing { reason: String },
    /// Git exceeded the output cap.
    #[code("engine-git-output-limit")]
    #[text("git output exceeded {limit} bytes")]
    GitOutputLimit {
        #[count]
        limit: usize,
    },
    /// Git exceeded its deadline.
    #[code("engine-git-timeout")]
    #[text("git did not finish within {timeout}")]
    GitTimeout { timeout: String },
    /// A changed file is not regular.
    #[code("engine-git-not-regular")]
    #[text("changed path is not a regular file: {path}")]
    GitNotRegular { path: String },
    /// A changed path is a symlink.
    #[code("engine-git-symlink")]
    #[text("symlinked changed path is not supported: {path}")]
    GitSymlink { path: String },
    /// A changed path escapes the root.
    #[code("engine-git-escape")]
    #[text("changed path escapes Git root: {path}")]
    GitEscape { path: String },
    /// Git root resolution failed.
    #[code("engine-git-resolve-root")]
    #[text("cannot resolve the Git root: {reason}")]
    GitResolveRoot { reason: String },
    /// An input is missing.
    #[code("engine-discover-missing")]
    #[text("no such file or directory: {path}")]
    DiscoverMissing { path: String },
    /// A glob expands beyond its cap.
    #[code("engine-glob-limit")]
    #[text("glob {pattern} expands to more than {limit} alternatives")]
    GlobLimit {
        pattern: String,
        #[count]
        limit: usize,
    },
    /// The edit limit that a fixer plugin's result would pass, in the `fix-plugin-budget`
    /// notice.
    #[code("engine-fix-plugin-limit-edits")]
    #[text("{max} edits")]
    FixPluginLimitEdits {
        #[count]
        max: usize,
    },
    /// The inserted-text limit that a fixer plugin's result would pass, in the
    /// `fix-plugin-budget` notice.
    #[code("engine-fix-plugin-limit-inserted")]
    #[text("{max} MiB of inserted text")]
    FixPluginLimitInserted {
        #[count]
        max: usize,
    },
    /// A glob is invalid.
    #[code("engine-glob-invalid")]
    #[text("invalid glob {pattern}: {reason}")]
    GlobInvalid { pattern: String, reason: String },
    /// Directory walking failed.
    #[code("engine-walk-error")]
    #[text("walking {path}: {reason}")]
    WalkError { path: String, reason: String },
    /// An exclude pattern is invalid.
    #[code("engine-exclude-invalid")]
    #[text("invalid exclude pattern: {reason}")]
    ExcludeInvalid { reason: String },
    /// No suitable Python interpreter exists.
    #[code("engine-rst-missing")]
    #[text("no Python interpreter with docutils 0.21 or later: {detail}")]
    RstMissing { detail: String },
    /// The converter could not start.
    #[code("engine-rst-spawn")]
    #[text("cannot run the RST converter {converter}: {reason}")]
    RstSpawn { converter: String, reason: String },
    /// The converter timed out.
    #[code("engine-rst-timeout")]
    #[text("the RST converter {converter} took longer than {timeout}")]
    RstTimeout { converter: String, timeout: String },
    /// The converter exceeded its output cap.
    #[code("engine-rst-output-limit")]
    #[text("the RST converter {converter} wrote more than {limit} bytes")]
    RstOutputLimit {
        converter: String,
        #[count]
        limit: usize,
    },
    /// The converter failed.
    #[code("engine-rst-failed")]
    #[text("the RST converter {converter} failed ({status}): {stderr}")]
    RstFailed {
        converter: String,
        status: String,
        stderr: String,
    },
    /// Converter output is invalid.
    #[code("engine-rst-invalid-output")]
    #[text("the RST converter {converter} wrote output that is not valid: {reason}")]
    RstInvalidOutput { converter: String, reason: String },
    /// An incomplete check prevents a pass.
    #[code("engine-gate-incomplete")]
    #[text("incomplete check: {reasons}")]
    GateIncomplete { reasons: String },
    /// Errors exceed the gate limit.
    #[code("engine-gate-errors")]
    #[text("{errors} error(s), limit {limit}")]
    GateErrors {
        #[count]
        errors: usize,
        #[count]
        limit: usize,
    },
    /// Warnings exceed the gate limit.
    #[code("engine-gate-warnings")]
    #[text("{warnings} warning(s), limit {limit}")]
    GateWarnings {
        #[count]
        warnings: usize,
        #[count]
        limit: usize,
    },
    /// Dashes exceed the gate limit.
    #[code("engine-gate-dashes")]
    #[text("{dashes} Unicode dash(es), limit {limit}")]
    GateDashes {
        #[count]
        dashes: usize,
        #[count]
        limit: usize,
    },
    /// Weighted density exceeds the budget.
    #[code("engine-gate-density")]
    #[text("{density} severity-weighted findings per 100 words, budget {budget}")]
    GateDensity { density: String, budget: String },
    /// The score is below the minimum.
    #[code("engine-gate-score")]
    #[text("score {score}, minimum {minimum}")]
    GateScore { score: String, minimum: String },
    /// A category exceeds its density budget.
    #[code("engine-gate-category")]
    #[text("{category} at {density} severity-weighted findings per 100 words, budget {budget}")]
    GateCategory {
        category: String,
        density: String,
        budget: String,
    },
}

#[derive(Debug, Catalog)]
pub(crate) enum EngineDetails {
    /// A diff repeats a path.
    #[code("engine-diff-duplicate-path")]
    #[text("ambiguous Git diff: duplicate path {path}")]
    DiffDuplicatePath { path: String },
    /// A hunk header is malformed.
    #[code("engine-diff-hunk-header")]
    #[text("malformed hunk header: {header}")]
    DiffHunkHeader { header: String },
    /// A hunk range is invalid.
    #[code("engine-diff-hunk-range")]
    #[text("invalid hunk range: {header}")]
    DiffHunkRange { header: String },
    /// A path marker is malformed.
    #[code("engine-diff-path-marker")]
    #[text("malformed path marker: {marker}")]
    DiffPathMarker { marker: String },
    /// A path escape is ambiguous.
    #[code("engine-diff-path-escape")]
    #[text("ambiguous path escape: {path}")]
    DiffPathEscape { path: String },
    /// RST nodes have no usable source lines.
    #[code("engine-rst-unplaced-detail")]
    #[text(
        "{count} RST node(s) have no usable source lines, so their prose was not checked (first: {first})"
    )]
    RstUnplaced {
        #[count]
        count: usize,
        first: String,
    },
    /// RST blocks could only be placed by line.
    #[code("engine-rst-line-precise-detail")]
    #[text(
        "{count} RST block(s) could not be matched word by word, so findings in them point at the whole block"
    )]
    RstLinePrecise {
        #[count]
        count: usize,
    },
    /// A rule case found the wrong count.
    #[code("engine-case-count")]
    #[text("want {want} finding(s), got {got}")]
    CaseCount {
        #[count]
        want: u32,
        #[count]
        got: usize,
    },
    /// A rule case found a count outside the range.
    #[code("engine-case-range")]
    #[text("want {min}..={max} finding(s), got {got}")]
    CaseRange {
        min: String,
        max: String,
        #[count]
        got: usize,
    },
    /// No finding contains the expected text.
    #[code("engine-case-contains")]
    #[text("no finding contains {needle}")]
    CaseContains { needle: String },
    /// A finding contains forbidden text.
    #[code("engine-case-absent")]
    #[text("a finding contains {needle}")]
    CaseAbsent { needle: String },
    /// A good example produced findings.
    #[code("engine-case-good-count")]
    #[text("the good text has {count} finding(s)")]
    CaseGoodCount {
        #[count]
        count: usize,
    },
    /// The engine failed during a case.
    #[code("engine-case-engine-failed")]
    #[text("the engine failed: {reason}")]
    CaseEngineFailed { reason: String },
    /// One rule case failed.
    #[code("engine-case-failed-line")]
    #[text("{rule} {origin}: {reason}")]
    CaseFailedLine {
        rule: String,
        origin: String,
        reason: String,
    },
    /// One rule case was incomplete.
    #[code("engine-case-incomplete-line")]
    #[text("{rule} {origin}: incomplete: {reason}")]
    CaseIncompleteLine {
        rule: String,
        origin: String,
        reason: String,
    },
    /// The totals of a case run.
    #[code("engine-case-summary")]
    #[text("{passed} passed, {failed} failed, {incomplete} incomplete")]
    CaseSummary {
        #[count]
        passed: usize,
        #[count]
        failed: usize,
        #[count]
        incomplete: usize,
    },
    /// A rule matched no corpus text.
    #[code("engine-coverage-unmatched")]
    #[text("{rule}: matched nothing")]
    CoverageUnmatched { rule: String },
    /// Corpus coverage totals.
    #[code("engine-coverage-summary")]
    #[text(
        "{matched} of {total} rules matched in {documents} document(s); {unmatched} matched nothing"
    )]
    CoverageSummary {
        #[count]
        matched: usize,
        #[count]
        total: usize,
        #[count]
        documents: usize,
        #[count]
        unmatched: usize,
    },
    /// A command-line argument is invalid.
    #[code("engine-case-argument")]
    #[text("{argument}: {reason}")]
    CaseArgument { argument: String, reason: String },
    /// A suppression uses an old rule identifier.
    #[code("engine-suppression-legacy")]
    #[text(
        "suppression names {rule}, a 2.x rule id with no plugin. Run `slopvac migrate` to qualify it as <plugin>:{rule}."
    )]
    SuppressionLegacy { rule: String },
    /// A suppression names an unknown rule.
    #[code("engine-suppression-unknown")]
    #[text("suppression names unknown rule {rule}.")]
    SuppressionUnknown { rule: String },
    /// A suppression lacks a reason.
    #[code("engine-suppression-no-reason")]
    #[text("suppression of {rule} names no reason. Add reason=<one of: {valid}>.")]
    SuppressionNoReason { rule: String, valid: String },
    /// A suppression reason is invalid.
    #[code("engine-suppression-reason")]
    #[text("reason \"{reason}\" is not an exception of {rule}. Valid: {valid}.")]
    SuppressionReason {
        reason: String,
        rule: String,
        valid: String,
    },
    /// A vocabulary match is on the blocklist.
    #[code("engine-vocabulary-match")]
    #[text("\"{matched}\" is on this project's word blocklist as {article} {pos}.")]
    VocabularyMatch {
        matched: String,
        article: String,
        pos: String,
    },
    /// A source language is unsupported.
    #[code("engine-discover-unsupported")]
    #[text("unsupported source language for '{path}'; supported extensions: {extensions}")]
    DiscoverUnsupported { path: String, extensions: String },
    /// An unsupported language was skipped.
    #[code("engine-discover-skipped")]
    #[text("unsupported source language skipped: {path} ({extensions})")]
    DiscoverSkipped { path: String, extensions: String },
    /// RST targets need a converter.
    #[code("engine-rst-missing-targets")]
    #[text(
        "RST target(s) skipped ({paths}): no trusted Python interpreter can import docutils 0.21 or later ({detail}). Install docutils 0.21 or later in a virtual environment outside the project, and set {variable} to the absolute path of its Python interpreter."
    )]
    RstMissingTargets {
        paths: String,
        detail: String,
        variable: String,
    },
    /// RST targets could not be checked.
    #[code("engine-rst-unchecked-targets")]
    #[text("RST target(s) not checked ({paths}): {reason}")]
    RstUncheckedTargets { paths: String, reason: String },
    /// The configured interpreter is unusable.
    #[code("engine-rst-override")]
    #[text("{variable} is unusable: {reason}")]
    RstOverride { variable: String, reason: String },
    /// An interpreter lacks docutils.
    #[code("engine-rst-no-docutils")]
    #[text("{path} has no docutils")]
    RstNoDocutils { path: String },
    /// An interpreter candidate was skipped.
    #[code("engine-rst-skipped")]
    #[text("skipped {path}: {reason}")]
    RstSkipped { path: String, reason: String },
    /// Docutils is not installed.
    #[code("engine-rst-docutils-absent")]
    #[text("docutils is not installed for {path}")]
    RstDocutilsAbsent { path: String },
    /// Docutils is too old.
    #[code("engine-rst-docutils-old")]
    #[text("docutils for {path} is older than 0.21")]
    RstDocutilsOld { path: String },
    /// The converter exited with a code.
    #[code("engine-rst-exit")]
    #[text("exit status {code}")]
    RstExit { code: String },
    /// An interpreter lives inside the project.
    #[code("engine-rst-inside-project")]
    #[text("inside the project {root}")]
    RstInsideProject { root: String },
    /// An explicit interpreter lives inside the project.
    #[code("engine-rst-override-inside")]
    #[text("it is inside the project {root}")]
    RstOverrideInside { root: String },
    /// A diagram range failed validation.
    #[code("engine-range-invalid")]
    #[text("{range}: {reason}")]
    RangeInvalid { range: String, reason: String },
}

#[derive(Debug, Catalog)]
pub(crate) enum EnginePhrase {
    /// A hunk has no body.
    #[code("engine-diff-no-body")]
    #[text("hunk has no body")]
    DiffNoBody,
    /// A file section lacks its new path.
    #[code("engine-diff-no-new-path")]
    #[text("file section has no new path")]
    DiffNoNewPath,
    /// The diff format is ambiguous.
    #[code("engine-diff-format")]
    #[text("ambiguous Git diff format")]
    DiffFormat,
    /// Content precedes the file header.
    #[code("engine-diff-before-header")]
    #[text("content before file header")]
    DiffBeforeHeader,
    /// A hunk precedes its paths.
    #[code("engine-diff-before-paths")]
    #[text("hunk before file paths")]
    DiffBeforePaths,
    /// A hunk range overflows.
    #[code("engine-diff-range-overflow")]
    #[text("hunk range overflows")]
    DiffRangeOverflow,
    /// A newline marker has no hunk.
    #[code("engine-diff-newline-marker")]
    #[text("newline marker without hunk")]
    DiffNewlineMarker,
    /// A diff repeats its old path.
    #[code("engine-diff-old-path")]
    #[text("duplicate old path")]
    DiffOldPath,
    /// A new path is misplaced.
    #[code("engine-diff-new-path")]
    #[text("misplaced new path")]
    DiffNewPath,
    /// A quoted path is malformed.
    #[code("engine-diff-quoted-path")]
    #[text("malformed quoted path")]
    DiffQuotedPath,
    /// A path escape exceeds the byte range.
    #[code("engine-diff-escape-range")]
    #[text("path escape out of range")]
    DiffEscapeRange,
    /// A path is not UTF-8.
    #[code("engine-diff-not-utf8")]
    #[text("path is not valid UTF-8")]
    #[cfg_attr(
        unix,
        expect(
            dead_code,
            reason = "the existing non-Unix path reader rejects non-UTF-8 paths"
        )
    )]
    DiffNotUtf8,
    /// Interpreter discovery lacks project boundaries.
    #[code("engine-rst-unknown-boundaries")]
    #[text(
        "the project boundaries are unknown, so no PATH entry can be trusted; the caller must give the project and target directories"
    )]
    RstUnknownBoundaries,
    /// Help for the cases command.
    #[code("engine-cases-about")]
    #[text("Run the test cases of the rules in a plugin")]
    CasesAbout,
    /// Help for the category directory.
    #[code("engine-cases-dir-help")]
    #[text("Directory of category files")]
    CasesDirHelp,
    /// Help for the plugin argument.
    #[code("engine-cases-plugin-help")]
    #[text("Plugin id of the rules")]
    CasesPluginHelp,
    /// Help for the rule argument.
    #[code("engine-cases-rule-help")]
    #[text("Run one rule only")]
    CasesRuleHelp,
    /// Help for the coverage argument.
    #[code("engine-cases-coverage-help")]
    #[text("Also report the rules that match nothing in these Markdown files")]
    CasesCoverageHelp,
    /// A bad example produced no finding.
    #[code("engine-case-bad-empty")]
    #[text("the bad text has no finding")]
    CaseBadEmpty,
    /// A rule has no executable examples.
    #[code("engine-case-no-examples")]
    #[text("the rule has no cases or checkable examples")]
    CaseNoExamples,
    /// A judgement rule cannot be executed.
    #[code("engine-case-judgement")]
    #[text("a judgement rule has nothing to execute")]
    #[expect(
        dead_code,
        reason = "the case runner no longer reports a judgement rule; the code stays registered"
    )]
    CaseJudgement,
    /// A suppression has invalid syntax.
    #[code("engine-suppression-syntax")]
    #[text(
        "invalid suppression; expected <!-- slopvac-allow: rule=<plugin>:<rule-id> reason=<reason> -->."
    )]
    SuppressionSyntax,
    /// No exceptions are defined.
    #[code("engine-suppression-no-exceptions")]
    #[text("none defined")]
    NoExceptions,
    /// A rule is inactive.
    #[code("engine-rule-inactive")]
    #[text("the rule is switched off or does not apply under the engine settings")]
    RuleInactive,
    /// A vocabulary rule lacks usable words.
    #[code("engine-rule-needs-blocklist")]
    #[text("a vocabulary rule needs a usable word blocklist")]
    RuleNeedsBlocklist,
    /// The engine cannot execute a rule.
    #[code("engine-rule-not-run")]
    #[text("the engine does not run this kind, style or metric of rule")]
    RuleNotRun,
    /// A diagram rule's case holds no diagram that was read in full, so no checker saw labels.
    #[code("engine-case-no-diagram")]
    #[text("the text holds no diagram that could be read, so the diagram rule did not run")]
    CaseNoDiagram,
    /// A target matches an exclude pattern.
    #[code("engine-discover-excluded")]
    #[text("matches an exclude pattern")]
    DiscoverExcluded,
    /// A target is not lintable in this run.
    #[code("engine-discover-kind-skipped")]
    #[text("not a file kind this run lints")]
    DiscoverKindSkipped,
    /// Interpreter discovery found no usable candidate.
    #[code("engine-rst-search-empty")]
    #[text("no python3 or python with docutils on a trusted PATH entry")]
    RstSearchEmpty,
    /// A PATH entry is empty.
    #[code("engine-rst-path-empty")]
    #[text("empty PATH entry")]
    RstPathEmpty,
    /// A PATH entry is relative.
    #[code("engine-rst-path-relative")]
    #[text("relative PATH entry")]
    RstPathRelative,
    /// A candidate directory is writable by everyone.
    #[code("engine-rst-world-writable")]
    #[text("world-writable directory")]
    RstWorldWritable,
    /// Docutils cannot be imported.
    #[code("engine-rst-not-importable")]
    #[text("docutils 0.21 or later is not importable")]
    RstNotImportable,
    /// An override path is relative.
    #[code("engine-rst-override-relative")]
    #[text("it is not an absolute path")]
    RstOverrideRelative,
    /// An override path is not executable.
    #[code("engine-rst-override-not-executable")]
    #[text("it is not an executable file")]
    RstOverrideNotExecutable,
    /// Converter pipes were unavailable.
    #[code("engine-rst-no-pipes")]
    #[text("no pipes")]
    RstNoPipes,
    /// The converter was terminated.
    #[code("engine-rst-signal")]
    #[text("terminated by a signal")]
    RstSignal,
    /// Diagram extraction failed.
    #[code("engine-extraction-failed")]
    #[text("diagram extraction failed")]
    ExtractionFailed,
    /// A checker range is reversed.
    #[code("engine-range-reversed")]
    #[text("the range is reversed")]
    RangeReversed,
    /// A checker range exceeds the file.
    #[code("engine-range-past-end")]
    #[text("the range ends past the file")]
    RangePastEnd,
    /// A checker range is outside the prose.
    #[code("engine-range-outside")]
    #[text("the range is outside the prose")]
    RangeOutside,
    /// A checker range splits a character.
    #[code("engine-range-character")]
    #[text("the range splits a character")]
    RangeCharacter,
    /// Git output could not be read.
    #[code("engine-git-unreadable")]
    #[text("git output could not be read")]
    GitUnreadable,
    /// `Engine::with_genres` was called for settings that choose one genre for the run.
    #[code("engine-genres-need-assignments")]
    #[text("per-document genres need genre assignments in the settings")]
    GenresNeedAssignments,
    /// A preparsed document was handed to the engine with another input.
    #[code("engine-preparsed-mismatch")]
    #[text("a preparsed document was read from other text or another kind of file")]
    PreparsedMismatch,
    /// Two binary extractors handed to one engine read the same format.
    #[code("engine-binary-extractor-twice")]
    #[text("two binary extractors read the same format")]
    BinaryExtractorTwice,
    /// A binary read was handed to the engine with another input.
    #[code("engine-binary-read-mismatch")]
    #[text("a binary read was made from another input")]
    BinaryReadMismatch,
    /// A finding of a binary segment has a range outside the segment text.
    #[code("engine-binary-range")]
    #[text("a finding's range is not inside the text of its segment")]
    BinaryRange,
    /// A binary extractor reported malformed bytes without a reason.
    #[code("engine-binary-not-read")]
    #[text("the extractor could not read the bytes of the file")]
    BinaryNotRead,
    /// The host description of the decline reason `unknown-format`.
    #[code("engine-binary-declined-format")]
    #[text("the extractor does not read this format")]
    BinaryDeclinedFormat,
    /// The host description of the decline reason `variant-unsupported`.
    #[code("engine-binary-declined-variant")]
    #[text("the extractor reads this format, but not this variant of it")]
    BinaryDeclinedVariant,
    /// A rule asked for text units of the `diagram-label` scope, which only diagram label
    /// checks read and the loader gives no other rule.
    #[code("engine-scope-no-units")]
    #[text("the diagram-label scope has no text units for a lexical or metric rule")]
    ScopeNoUnits,
}

impl EnginePhrase {
    pub(crate) fn text(self) -> String {
        self.as_static().to_owned()
    }
}

macro_rules! notices {
    ($unsupported:literal, $malformed:literal, $budget:literal, $invalid:literal) => {
#[derive(Debug, Catalog)]
pub(crate) enum EngineNotice {
    /// Active capitalization rules use an unsupported style.
    #[code("rule-style-not-implemented")]
    #[notice("{count} active {kind} rule(s) did not run: the engine runs only the sentence style")]
    RuleStyle {
        #[count]
        count: usize,
        kind: String,
    },
    /// Active rules use an unsupported kind.
    #[code("rule-kind-not-implemented")]
    #[notice("{count} active {kind} rule(s) did not run: the engine does not run {kind} rules yet")]
    RuleKind {
        #[count]
        count: usize,
        kind: String,
    },
    /// Nonlexical rules do not run on comments.
    #[code("comment-rules-not-run")]
    #[notice(
        "{count} active rule(s) do not run on code comments, which only the tokens, pattern, substitution, capitalization and term-casing rules read: {rules}"
    )]
    CommentRules {
        #[count]
        count: usize,
        rules: String,
    },
    /// Rules the user enabled by name cannot run on comments.
    #[code("comment-rule-named-not-run")]
    #[notice(
        "{count} rule(s) you enabled by name do not run on code comments, which only the tokens, pattern, substitution, capitalization and term-casing rules read: {rules}"
    )]
    CommentRuleNamed {
        #[count]
        count: usize,
        rules: String,
    },
    /// The case runner could not check rules of a checkable kind.
    #[code("cases-rule-unchecked")]
    #[notice("{count} rule(s) of a mechanically checkable kind were not checked by the case runner")]
    CasesRuleUnchecked {
        #[count]
        count: usize,
    },
    /// Vocabulary rules lack a blocklist.
    #[code("vocabulary-no-blocklist")]
    #[notice("{count} active vocabulary rule(s) did not run: no word blocklist is set")]
    VocabularyNoBlocklist {
        #[count]
        count: usize,
    },
    /// The blocklist has no usable entries.
    #[code("vocabulary-no-taggable-entries")]
    #[notice(
        "{count} active vocabulary rule(s) did not run: the blocklist holds no noun, verb, adjective or adverb entry of three or more letters"
    )]
    VocabularyNoTaggable {
        #[count]
        count: usize,
    },
    /// Vocabulary rules share one sweep.
    #[code("vocabulary-sweep-shared")]
    #[notice(
        "{count} other vocabulary rule(s) did not run separately: the blocklist sweep runs once, under {owner}"
    )]
    VocabularyShared {
        #[count]
        count: usize,
        owner: String,
    },
    /// A terms pattern has a shape whose search work can grow fast with a document.
    #[code("term-pattern-slow")]
    #[notice(
        "terms pattern {entry} of {file} has {shape}, so its search work can grow fast with the document: a document whose terms patterns spend its work budget is not checked"
    )]
    TermPatternSlow {
        entry: usize,
        file: String,
        shape: String,
    },
    /// Lowercase single-word terms exempt no span from lexical rules.
    #[code("term-exemption-refused")]
    #[notice(
        "{count} declared term spelling(s) exempt no span from lexical rules, because each is a lowercase single word: {terms}"
    )]
    TermExemptionRefused {
        #[count]
        count: usize,
        terms: String,
    },
    /// RST nodes have no usable source lines.
    #[code("rst-prose-unplaced")]
    #[notice("{message}")]
    RstUnplaced { message: String },
    /// RST blocks could only be placed by line.
    #[code("rst-line-precise")]
    #[notice("{message}")]
    RstLinePrecise { message: String },
    /// No RST converter was available.
    #[code("rst-converter-missing")]
    #[notice("{message}")]
    RstConverterMissing { message: String },
    /// The RST converter failed.
    #[code("rst-unchecked")]
    #[notice("{message}")]
    RstUnchecked { message: String },
    /// `--fix` read a standalone HTML file whose findings would carry a fix, and applied
    /// none: findings in such a file carry no fix.
    #[code("fix-html-unavailable")]
    #[notice("{path}: fixes are not applied in HTML files")]
    FixHtmlUnavailable { path: String },
    /// `--fix` left the comment fixes of a source file alone because slopvac could not show
    /// that they keep the code as it was: the file does not read cleanly, or the checks ran
    /// past their budget.
    #[code("fix-comment-unverified")]
    #[notice("{path}: comment fixes are not applied, because slopvac cannot show that they leave the code unchanged")]
    FixCommentUnverified { path: String },
    /// A file read through an extractor hook has no fix.
    #[code("fix-extracted-unavailable")]
    #[notice("{path}: fixes are not applied in files read through an extractor")]
    FixExtractedUnavailable { path: String },
    /// The edits of a fixer plugin were withheld because the file is a protected target.
    #[code("fix-plugin-protected")]
    #[notice("{path}: fixer plugins do not edit this file, because it is a protected path")]
    FixPluginProtected { path: String },
    /// The result of a fixer plugin was dropped whole because it would push the document's
    /// edits or inserted text over a limit.
    #[code("fix-plugin-budget")]
    #[notice("{path}: the fixes of `{hook}` were dropped, because they would pass the limit of {limit} for one document")]
    FixPluginBudget { path: String, hook: String, limit: String },
    /// An extractor returned no segments.
    #[code("extract-empty")]
    #[notice("{path}: the extractor returned no segments, so no text was checked")]
    ExtractEmpty { path: String },
    /// A scorer answered for the document with no score, while the config sets a minimum.
    #[code("scorer-score-missing")]
    #[notice("the scorer `{hook}` returned no score, so its minimum was not checked")]
    ScorerScoreMissing { hook: String },
    /// A binary container holds no embedded source.
    #[code("binary-no-source")]
    #[notice("the file holds no embedded diagram source")]
    BinaryNoSource,
    /// The bytes of a binary file do not match the format its name gives.
    #[code("binary-format-mismatch")]
    #[notice("the bytes of the file do not match the format its name gives, so it was not checked")]
    BinaryFormatMismatch,
    /// Two or more enabled hooks claim the format of a binary file, and the config maps it to
    /// none of them.
    #[code("binary-format-ambiguous")]
    #[notice("the hooks {hooks} all read this format, so the file was not checked. Set the config key `{key}` to one of them to pick it")]
    BinaryFormatAmbiguous { hooks: String, key: String },
    /// A binary container is encrypted or protected by a password.
    #[code("binary-encrypted")]
    #[notice("the file is encrypted or protected by a password, so it was not checked")]
    BinaryEncrypted,
    /// A binary extractor declined a whole document.
    #[code("binary-input-declined")]
    #[notice("{reason}, so the file was not checked")]
    BinaryInputDeclined { reason: String },
    /// Valid diagram content is unsupported.
    #[code($unsupported)]
    #[notice("{reason}; the diagram was not checked")]
    ExtractUnsupported { reason: String },
    /// A diagram that no diagram rule read, so its labels were not checked.
    #[code("diagram-unchecked")]
    #[notice("no diagram rule ran on this `{kind}` diagram, so its labels were not checked")]
    DiagramUnchecked { kind: String },
    /// A diagram is malformed.
    #[code($malformed)]
    #[notice("{reason}; the diagram was not fully checked")]
    ExtractMalformed { reason: String },
    /// A diagram extractor reached a limit.
    #[code($budget)]
    #[notice("the {cap} limit of {limit} was reached; the diagram was not fully checked")]
    ExtractBudget {
        cap: String,
        #[count]
        limit: u64,
    },
    /// A built-in extractor returned output that the host validator rejects, a slopvac bug.
    /// Plugin output that fails the validator gets `plugin-output-invalid`.
    #[code($invalid)]
    #[notice("{reason}")]
    #[expect(dead_code, reason = "the binary path reports the code with `EngineText::BinaryOutputInvalid`; this entry registers the code and its summary")]
    ExtractOutputInvalid { reason: String },
}

/// Notice codes for input an extractor could not read in full.
pub mod extract_code {
    /// Valid content that the extractor does not support; the run stays complete.
    pub const UNSUPPORTED: &str = $unsupported;
    /// Malformed input; the run is incomplete.
    pub const MALFORMED: &str = $malformed;
    /// A size or work limit stopped extraction; the run is incomplete.
    pub const BUDGET: &str = $budget;
    /// A plugin returned invalid output. Reserved for plugin extractors.
    pub const OUTPUT_INVALID: &str = $invalid;
}
    };
}

notices!(
    "extract-unsupported",
    "extract-malformed",
    "extract-budget",
    "extract-output-invalid"
);

/// Engine text registered by the binary.
#[must_use]
pub fn text_entries() -> &'static [Entry] {
    EngineText::entries()
}

/// Engine notices registered by the binary.
#[must_use]
pub fn notice_entries() -> &'static [Entry] {
    EngineNotice::entries()
}

/// Engine detail text registered by the binary.
#[must_use]
pub fn detail_entries() -> &'static [Entry] {
    EngineDetails::entries()
}

/// Engine fixed phrases registered by the binary.
#[must_use]
pub fn phrase_entries() -> &'static [Entry] {
    EnginePhrase::entries()
}

pub(crate) fn document_too_large(path: String, cap: u64) -> String {
    let message = slopvac_config::document_size_message(path, cap);
    EngineText::CodedSizeError {
        code: message.code().into(),
        message: message.to_string(),
    }
    .to_string()
}

#[derive(Debug, Catalog)]
pub(crate) enum FixRefusal {
    /// A fix target is outside the project root.
    #[code("fix-outside-root")]
    #[message("fix-outside-root")]
    OutsideRoot,
    /// A fix target is a symlink.
    #[code("fix-symlink")]
    #[message("fix-symlink")]
    Symlink,
    /// A fix target is not regular.
    #[code("fix-not-regular")]
    #[message("fix-not-regular")]
    NotRegular,
    /// A fix target has multiple hard links.
    #[code("fix-hardlinked")]
    #[message("fix-hardlinked")]
    Hardlinked,
    /// A fix target has a different owner.
    #[code("fix-not-owner")]
    #[message("fix-not-owner")]
    NotOwner,
    /// A fix target directory is writable by others.
    #[code("fix-unsafe-directory")]
    #[message("fix-unsafe-directory")]
    UnsafeDirectory,
    /// A replacement cannot retain the group.
    #[code("fix-group-mismatch")]
    #[message("fix-group-mismatch")]
    GroupMismatch,
    /// A fix target has an access control list.
    #[code("fix-acl-present")]
    #[message("fix-acl-present")]
    AclPresent,
    /// This platform lacks safe in-place writes.
    #[code("fix-unsupported-platform")]
    #[message("fix-unsupported-platform")]
    UnsupportedPlatform,
    /// A fix target changed before commit.
    #[code("fix-changed")]
    #[message("fix-changed")]
    Changed,
}

/// Fix refusal codes registered by the binary.
#[must_use]
pub fn refusal_entries() -> &'static [Entry] {
    FixRefusal::entries()
}
