//! The messages of the lint backend: the codes of an input that was not checked, the sentences
//! that fill their text, and the pieces of a refused config and of a bad `slopvac:` block.
//!
//! A path, a glob or a name in an argument is already shown as policies section 1.7 says:
//! root-relative, or `<external>/<file name>`. The error text is escaped once for the terminal
//! by the caller (`slopvac-8l4.21.27` tracks escaping in the other commands), and a report
//! notice keeps the raw text. A payload that can quote the document, such as the message of a
//! notice, is never an argument: it follows its heading and the call site writes the space.

use slopvac_messages::{Catalog, Entry};

/// The codes of an input that was not checked, and the text behind their details.
#[derive(Debug, Clone, PartialEq, Eq, Catalog)]
pub(crate) enum EngineMessage {
    /// The engine failed on a file. A refused budget has the same text under the code of its
    /// data.
    #[code("lint-failed")]
    #[message("{shown}: {detail}")]
    LintFailed {
        /// The input, as shown in the report.
        shown: String,
        /// The engine's own text for the failure.
        detail: String,
    },
    /// No reader handles the input.
    #[code("input-unsupported")]
    #[message("{shown}: {reason}")]
    InputUnsupported {
        /// The input, as shown in the report.
        shown: String,
        /// Why no reader takes it: the discovery's reason or [`InputPhrase::NoParser`].
        reason: String,
    },
    /// An input that the command line names, and that an `exclude` pattern covers.
    #[code("input-excluded")]
    #[text("{shown}: not checked, the `exclude` pattern `{pattern}` covers it")]
    InputExcluded {
        /// The input, as shown in the report.
        shown: String,
        /// The pattern of `exclude`, as the config states it.
        pattern: String,
    },
    /// A named directory whose files the `exclude` patterns cover between them, when no one
    /// pattern decides every file: each is the last match for one of them. The notice keeps the
    /// code `input-excluded`.
    #[code("input-excluded-patterns")]
    #[text("{shown}: not checked, the `exclude` patterns {patterns} cover each file in it")]
    InputExcludedPatterns {
        /// The directory, as shown in the report.
        shown: String,
        /// Each pattern, as the config states it, in backticks and separated by commas.
        patterns: String,
    },
    /// Part of the check of a document did not run. The heading of the error. The notice message
    /// follows it, after a space the call site writes.
    #[code("check-incomplete")]
    #[message("{path}: {notice}:")]
    CheckIncomplete {
        /// The document, as shown in the report.
        path: String,
        /// The code of the notice that says what did not run.
        notice: String,
    },
    /// The input is not UTF-8.
    #[code("cli-input-not-utf8")]
    #[text("{shown}: not valid UTF-8")]
    InputNotUtf8 {
        /// The input, as shown in the report.
        shown: String,
    },
    /// The target is not found.
    #[code("cli-discover-not-found")]
    #[text("{path}: not found")]
    DiscoverNotFound {
        /// The target, as shown.
        path: String,
    },
    /// A source file that discovery cannot take.
    #[code("cli-discover-source-unsupported")]
    #[text("{path}: {reason}")]
    DiscoverSourceUnsupported {
        /// The file, as shown.
        path: String,
        /// Discovery's own reason.
        reason: String,
    },
    /// A glob expands to more alternatives than the cap.
    #[code("cli-discover-glob-too-many")]
    #[text("glob {pattern} expands to more than {limit} alternatives")]
    DiscoverGlobTooMany {
        /// The glob, as shown.
        pattern: String,
        /// The expansion cap.
        #[count]
        limit: usize,
    },
    /// A glob does not parse.
    #[code("cli-discover-glob-invalid")]
    #[text("invalid glob {pattern}")]
    DiscoverGlobInvalid {
        /// The glob, as shown.
        pattern: String,
    },
    /// A directory cannot be walked.
    #[code("cli-discover-walk-failed")]
    #[text("{path}: cannot walk the directory")]
    DiscoverWalkFailed {
        /// The directory, as shown.
        path: String,
    },
    /// A config past the run's limit of configs whose plugins load. The error carries the code
    /// `config-budget-exceeded` with `data.budget = "plugin-sets"`.
    #[code("cli-plugin-sets-exceeded")]
    #[text(
        "{path}: not checked, the run loads the plugins of at most {limit} configs and this config is past that limit"
    )]
    PluginSetsExceeded {
        /// The config file, as shown.
        path: String,
        /// The limit of configs whose plugins load.
        #[count]
        limit: usize,
    },
    /// A config that routes more code plugins than one config may. The error carries the code
    /// `config-budget-exceeded` with `data.budget = "plugin-hosts"`.
    #[code("cli-plugin-hosts-exceeded")]
    #[text(
        "{path}: not linted, a config routes the hooks of at most {limit} code plugins and this config routes {routed}"
    )]
    PluginHostsExceeded {
        /// The config file, as shown.
        path: String,
        /// The limit of code plugins that one config routes.
        #[count]
        limit: usize,
        /// The code plugins this config routes.
        routed: usize,
    },
    /// A plugin reporter selected without `--config` in a run whose report takes more than one
    /// config (per-file config design, section 2.3, option A).
    #[code("reporter-config-ambiguous")]
    #[message(
        "--format {format} runs under one config, and this run takes {count} configs: {configs}; pass --config to choose the config of the reporter"
    )]
    ReporterConfigAmbiguous {
        /// The `--format` value.
        format: String,
        /// How many configs the run takes.
        #[count]
        count: usize,
        /// The configs, as shown, at most five and then a count of the rest.
        configs: String,
    },
    /// The configs that a `reporter-config-ambiguous` message leaves unnamed.
    #[code("cli-reporter-configs-more")]
    #[text("{count} more")]
    ReporterConfigsMore {
        /// How many configs the message does not name.
        #[count]
        count: usize,
    },
    /// What is wrong with the `slopvac:` block of a document: the place and the key path.
    #[code("cli-block-error")]
    #[text("{shown}:{line}:{column}: {pointer}")]
    BlockError {
        /// The document, as shown.
        shown: String,
        /// The line of the diagnostic.
        #[count]
        line: usize,
        /// The column of the diagnostic.
        #[count]
        column: usize,
        /// The key path, cut at the first segment the schema does not own.
        pointer: String,
    },
    /// [`EngineMessage::BlockError`] for a block over its cap, which also says how many entries
    /// fit.
    #[code("cli-block-error-limit")]
    #[text("{shown}:{line}:{column}: {pointer}: {limit}")]
    BlockErrorLimit {
        /// The document, as shown.
        shown: String,
        /// The line of the diagnostic.
        #[count]
        line: usize,
        /// The column of the diagnostic.
        #[count]
        column: usize,
        /// The key path, cut at the first segment the schema does not own.
        pointer: String,
        /// The cap refusal's own message, which holds no value of the document.
        limit: String,
    },
}

/// Fixed phrases of the lint backend, read as `&'static str`.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Catalog)]
pub(crate) enum InputPhrase {
    /// A source language that has no parser in the engine.
    #[code("cli-input-no-parser")]
    #[text("this language has no engine parser yet")]
    NoParser,
    /// An input that `lint` reads through an extractor, which `slopvac genre` does not run.
    #[code("cli-input-text-only")]
    #[text("genre classifies plain-text files only, and lint reads this one through an extractor")]
    TextOnly,
    /// The text of a failure notice whose own message is empty.
    #[code("cli-failure-notice-fallback")]
    #[text("lint failed")]
    FailureNoticeFallback,
    /// The core defaults, as a config that a `reporter-config-ambiguous` message names.
    #[code("cli-reporter-core-defaults")]
    #[text("the core defaults")]
    CoreDefaults,
}

/// Entries of `EngineMessage`, for the registry.
#[must_use]
pub fn message_entries() -> &'static [Entry] {
    <EngineMessage as Catalog>::entries()
}

/// Entries of `InputPhrase`, for the registry.
#[must_use]
pub fn phrase_entries() -> &'static [Entry] {
    <InputPhrase as Catalog>::entries()
}
