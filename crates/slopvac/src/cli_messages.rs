//! The messages of the CLI's input and output layer: the general error codes, the text of
//! `--stdin` and `--out`, and the fixed phrases of the command tree.
//!
//! [`IoMessage`] holds the codes that many commands share, each with the detail of its site, which
//! never holds document text or an absolute path outside the project root. It also holds the
//! sentences that fill those details. The binary registers it in [`crate::messages::ALL`].

use std::path::PathBuf;

use slopvac_messages::{Catalog, Entry};

use crate::errors::{Cause, CliError};

/// The general error codes of the CLI, each of which exits 2, and the sentences behind their
/// details.
#[derive(Debug, Clone, PartialEq, Eq, Catalog)]
pub(crate) enum IoMessage {
    /// An argument value or a combination of options that slopvac refuses after parsing.
    #[code("usage")]
    #[message("{detail}")]
    Usage {
        /// What is wrong and how to fix it.
        detail: String,
    },
    /// A 2.x option that 3.0 removed.
    #[code("removed-option")]
    #[message("{detail}")]
    RemovedOption {
        /// The pointer to what replaces the option.
        detail: String,
    },
    /// The output cannot be rendered in the requested format.
    #[code("render-failed")]
    #[message("{detail}")]
    RenderFailed {
        /// Why the renderer refused.
        detail: String,
    },
    /// The output cannot be written.
    #[code("output-failed")]
    #[message("{detail}")]
    OutputFailed {
        /// What could not be written.
        detail: String,
    },
    /// An input cannot be read.
    #[code("input-unreadable")]
    #[message("{detail}")]
    InputUnreadable {
        /// Which input, as shown to the user.
        detail: String,
    },
    /// An input is not valid UTF-8.
    #[code("input-not-utf8")]
    #[message("{detail}")]
    InputNotUtf8 {
        /// Which input and where the first bad byte is.
        detail: String,
    },

    /// An option of the dropped 2.x `compile` command, which has no lint counterpart.
    #[code("cli-removed-compile-option")]
    #[text(
        "{option} is removed in 3.0 with `slopvac compile`: Vale styles are gone. Delete the compile call."
    )]
    RemovedCompileOption {
        /// The option as written, one of a fixed list.
        option: String,
    },
    /// `--profile` of the dropped 2.x `compile` command.
    #[code("cli-removed-compile-profile")]
    #[text(
        "--profile is removed in 3.0 with `slopvac compile`: Vale styles are gone. Delete the compile call. To pick a style preset for lint, set it in slopvac.toml."
    )]
    RemovedCompileProfile,
    /// `--rules-dir` of the dropped 2.x `compile` command.
    #[code("cli-removed-compile-rules-dir")]
    #[text(
        "--rules-dir is removed in 3.0 with `slopvac compile`: Vale styles are gone. Delete the compile call. To lint with your own rules, declare the directory as a local plugin in slopvac.toml."
    )]
    RemovedCompileRulesDir,
    /// An option of the dropped 2.x `cache` command.
    #[code("cli-removed-cache-option")]
    #[text(
        "{option} is removed in 3.0 with `slopvac cache`: the Vale cache is gone. Delete the cache call."
    )]
    RemovedCacheOption {
        /// The option as written, one of a fixed list.
        option: String,
    },

    /// A rule's effective level is none of the levels, so its `rules` or `explain` entry
    /// cannot be written.
    #[code("cli-rule-level-invalid")]
    #[text("cannot render rule {rule}: its effective level is not a level")]
    RuleLevelInvalid {
        /// The qualified rule id.
        rule: String,
    },

    /// The first line of a panic report whose location is known, as the default panic hook
    /// of Rust writes it. The message of the panic follows on its own line.
    #[code("cli-panic-at")]
    #[text("thread '{thread}' panicked at {location}:")]
    PanicAt {
        /// The name of the thread, or `<unnamed>`.
        thread: String,
        /// The file, line and column of the panic.
        location: String,
    },
    /// The first line of a panic report with no location, as the default panic hook writes it.
    #[code("cli-panic")]
    #[text("thread '{thread}' panicked:")]
    Panic {
        /// The name of the thread, or `<unnamed>`.
        thread: String,
    },
    /// The line before the backtrace of a panic report.
    #[code("cli-panic-backtrace")]
    #[text("stack backtrace:")]
    PanicBacktrace,
    /// The last line of a panic report when `RUST_BACKTRACE` turns capture off, as the default
    /// panic hook writes it.
    #[code("cli-panic-backtrace-note")]
    #[text("note: run with `RUST_BACKTRACE=1` environment variable to display a backtrace")]
    PanicBacktraceNote,

    /// A `terms` command that changes a file, given without `--files` in a working directory
    /// under no config: no default terms file applies there.
    #[code("cli-terms-no-config")]
    #[text(
        "No slopvac.toml applies to the working directory, so there is no default terms file. Pass --files, or run `slopvac init` first."
    )]
    TermsNoConfig,
    /// A `terms` command that changes a file, given without `--files` under a config whose
    /// `terms.files` lists two or more files: no one file is the target.
    #[code("cli-terms-files-listed")]
    #[text(
        "{config} sets terms.files to {files}, so there is no one terms file to change. Pass --files with the file to change."
    )]
    TermsFilesListed {
        /// The config, as shown.
        config: String,
        /// The listed files, as shown and separated by `, `.
        files: String,
    },
    /// A `terms` command that changes a file, given without `--files` under a config that sets
    /// `terms.files` to an empty list: lint reads no terms file.
    #[code("cli-terms-files-empty")]
    #[text(
        "{config} sets terms.files to an empty list, so lint reads no terms file and there is no default file to change. Pass --files with the file to change."
    )]
    TermsFilesEmpty {
        /// The config, as shown.
        config: String,
    },
    /// `terms add`, `remove` or `import`, given without `--files` under a config whose
    /// `[[overrides]]` or `[[genres]]` block sets `terms.files`, where the default file or the
    /// one listed file would be the target: the documents that block matches read another
    /// dictionary, so no one file is the target.
    #[code("cli-terms-files-scoped")]
    #[text(
        "{config} scopes terms.files to {files} in {block}, so there is no one terms file to change. Pass --files with the file to change."
    )]
    TermsFilesScoped {
        /// The config file that holds the block, as shown.
        config: String,
        /// The block, as the refusal names it: `an [[overrides]] block` or `a [[genres]] block`.
        block: String,
        /// The `files` patterns of the block, separated by `, `.
        files: String,
    },
    /// `terms suggest --accept` without `--files` reads a file whose config does not read the
    /// default terms file that the command would change.
    #[code("cli-terms-accept-other-dictionary")]
    #[text(
        "{file} does not read {dictionary}, the terms file that --accept would change, so nothing was written. Pass --files with the terms file to change, or run the command in the directory of the file's own config."
    )]
    TermsAcceptOtherDictionary {
        /// The file that suggest read, as shown.
        file: String,
        /// The default terms file, as shown.
        dictionary: String,
    },

    /// `--stdin` was given with paths.
    #[code("cli-stdin-path-given")]
    #[text("PATH must be empty when --stdin is set.")]
    StdinPathGiven,
    /// `--stdin-filename` keeps a `..` after its existing part is resolved.
    #[code("cli-stdin-filename-parent")]
    #[text(
        "--stdin-filename {path} keeps a .. after the part of it that exists; name the path without it."
    )]
    StdinFilenameParent {
        /// The path as given.
        path: String,
    },
    /// A part of `--stdin-filename` cannot be resolved for a reason other than its absence.
    #[code("cli-stdin-filename-unresolved")]
    #[text("--stdin-filename {path} cannot be resolved: {reason}.")]
    StdinFilenameUnresolved {
        /// The path as given.
        path: String,
        /// The kind of the failure.
        reason: String,
    },
    /// `--stdin` was given with an option that needs a file on disk.
    #[code("cli-stdin-option-unsupported")]
    #[text("--{option} is not supported with --stdin.")]
    StdinOptionUnsupported {
        /// The option name, one of a fixed list.
        option: String,
    },
    /// `--stdin` was given with `--fix`.
    #[code("cli-stdin-fix-unsupported")]
    #[text("--fix is not supported with --stdin because stdin has no file to write back to.")]
    StdinFixUnsupported,
    /// `--stdin` in code-comments mode has no `--language`.
    #[code("cli-stdin-language-required")]
    #[text("--language is required with --stdin in code-comments mode, set by {origin}.")]
    StdinLanguageRequired {
        /// What set the mode: `--mode`, the config key or the default.
        origin: String,
    },
    /// `--language` does not fit the mode of the run.
    #[code("cli-stdin-language-invalid")]
    #[text(
        "--language {language} is not valid for mode {mode}, set by {origin}. Valid values: {valid}."
    )]
    StdinLanguageInvalid {
        /// The value as the user wrote it, debug-quoted.
        language: String,
        /// The mode, one of two fixed names.
        mode: String,
        /// What set the mode: `--mode`, the config key or the default.
        origin: String,
        /// The accepted languages, comma separated.
        valid: String,
    },
    /// `--language` fits no mode, so the mode need not be known to refuse it.
    #[code("cli-stdin-language-unknown")]
    #[text("--language {language} is not valid for any mode. Valid values: {valid}.")]
    StdinLanguageUnknown {
        /// The value as the user wrote it, debug-quoted.
        language: String,
        /// The languages of both modes, comma separated.
        valid: String,
    },
    /// Standard input is over the document size cap.
    #[code("cli-stdin-document-too-large")]
    #[text("{shown}: larger than the 64 MiB document limit")]
    StdinDocumentTooLarge {
        /// The name of the input.
        shown: String,
    },
    /// A file changed between the read that chose its settings and the read that linted it.
    #[code("cli-input-changed")]
    #[text("{shown}: the file changed during the run")]
    InputChanged {
        /// The name of the input.
        shown: String,
    },
    /// Reading standard input failed.
    #[code("cli-stdin-not-readable")]
    #[text("{shown}: cannot read")]
    StdinNotReadable {
        /// The name of the input.
        shown: String,
    },
    /// Standard input is not UTF-8.
    #[code("cli-stdin-not-utf8")]
    #[text("{shown}: not valid UTF-8 (byte {offset})")]
    StdinNotUtf8 {
        /// The name of the input.
        shown: String,
        /// The offset of the first bad byte.
        #[count]
        offset: usize,
    },
    /// `--open` was combined with a format other than HTML.
    #[code("cli-open-needs-html")]
    #[text("--open shows an HTML report; remove {flag}, or use --html or --format html.")]
    OpenNeedsHtml {
        /// The option that named another format, as the user wrote it.
        flag: String,
    },
    /// The spelling of `--format` with a value, as an error names it.
    #[code("cli-format-option")]
    #[text("--format {format}")]
    FormatOption {
        /// The format name, one of a fixed list, or `plugin:<plugin>:<hook>`.
        format: String,
    },
    /// Help for a format shorthand such as `--json`.
    #[code("cli-help-format-alias")]
    #[text("Alias for `--format {format}`.")]
    HelpFormatAlias {
        /// The `--format` value the shorthand stands for, one of a fixed list.
        format: String,
    },
    /// The line `--out` prints on standard output after it writes the report.
    #[code("cli-output-report-path")]
    #[text("report: {path}")]
    OutputReportPath {
        /// The report file: the `--out` spelling when it reaches the file, else the resolved path.
        #[display_path]
        path: PathBuf,
    },
    /// Writing the report failed.
    #[code("cli-report-write-failed")]
    #[text("cannot write the report: {kind}")]
    ReportWriteFailed {
        /// The kind of the I/O error, in the system's words.
        kind: String,
    },
    /// `--open` did nothing because CI is on.
    #[code("cli-open-skipped-ci")]
    #[text("not opening the report: CI is set.")]
    OpenSkippedCi,
    /// The opener failed. The report is already written.
    #[code("cli-open-failed")]
    #[text("warning: could not open the report: {detail}")]
    OpenFailed {
        /// The opener's own failure text.
        detail: String,
    },
    /// A warning notice of a run whose report no reporter rendered.
    #[code("cli-notice-warning")]
    #[text("warning: {text}")]
    NoticeWarning {
        /// The notice's message, escaped for one line.
        text: String,
    },
    /// No opener is known for this platform.
    #[code("cli-open-no-opener")]
    #[text("no opener is known for this platform")]
    OpenNoOpener,
    /// The opener program ran and failed.
    #[code("cli-open-exited")]
    #[text("{program} exited with {status}")]
    OpenExited {
        /// The opener program, `open` or `xdg-open`.
        program: String,
        /// The exit status, in the system's words.
        status: String,
    },
    /// A `--category` or `--disable` name that is no category and no rule. The text of a `usage`
    /// error.
    #[code("cli-selection-unknown")]
    #[text("unknown category or rule {name}; see `slopvac rules`")]
    SelectionUnknown {
        /// The name as written, quoted.
        name: String,
    },
    /// `lint` got no path and no `--stdin`.
    #[code("no-input")]
    #[message("pass paths or use --stdin")]
    NoInput,
    /// `--out` names a file that the lint run reads, so the report would replace it.
    #[code("out-names-input")]
    #[message("--out {path} names a lint input; write the report to another file")]
    OutNamesInput {
        /// The `--out` path, as shown.
        path: String,
    },
    /// Writing a command's output to standard output failed.
    #[code("cli-run-output-failed")]
    #[text("cannot write output: {kind}")]
    RunOutputFailed {
        /// The kind of the I/O error, in the system's words.
        kind: String,
    },
    /// Writing the man pages failed.
    #[code("cli-man-write-failed")]
    #[text("cannot write man pages: {kind}")]
    ManWriteFailed {
        /// The kind of the I/O error, in the system's words.
        kind: String,
    },
    /// The arguments of `slopvac report` do not parse. The text names the kind of the parse
    /// failure and never what the user typed, because the arguments may hold a secret.
    #[code("cli-usage-report-invalid")]
    #[text("invalid arguments for `slopvac report` ({kind}). Run `slopvac report --help`.")]
    UsageReportInvalid {
        /// The name of the parse failure kind.
        kind: String,
    },
    /// A variable that names a per-user directory is not valid UTF-8. The text names the
    /// variable and never its value.
    #[code("cli-dir-env-not-utf8")]
    #[text("environment variable {var} is not valid UTF-8")]
    DirEnvNotUtf8 {
        /// The variable name, one of a fixed list.
        var: String,
    },
}

impl IoMessage {
    /// The rendered sentence, for the `detail` of an error.
    pub(crate) fn text(&self) -> String {
        slopvac_messages::render(self)
    }

    /// The detail of a per-user directory that cannot be resolved: the text of
    /// `cli-dir-env-not-utf8` for a variable that is not UTF-8, the error's own text otherwise.
    /// It is not escaped, so the caller escapes it at its output.
    pub(crate) fn dir_failed(err: &slopvac_fs::Error) -> String {
        match err {
            slopvac_fs::Error::NotUtf8Env { var } => Self::DirEnvNotUtf8 {
                var: (*var).to_owned(),
            }
            .text(),
            other => other.to_string(),
        }
    }

    /// An error with this entry's code and its text.
    fn into_error(self) -> CliError {
        CliError::from_catalog(&self)
    }

    /// A `usage` error whose detail is `sentence`.
    pub(crate) fn usage(sentence: &Self) -> CliError {
        Self::Usage {
            detail: sentence.text(),
        }
        .into_error()
    }

    /// An `output-failed` error whose detail is `sentence`.
    pub(crate) fn output_failed(sentence: &Self) -> CliError {
        Self::OutputFailed {
            detail: sentence.text(),
        }
        .into_error()
    }

    /// A `render-failed` error whose detail is `detail`, the renderer's own text.
    pub(crate) fn render_failed(detail: String) -> CliError {
        Self::RenderFailed { detail }.into_error()
    }

    /// A `render-failed` error for a renderer failure: its text as the detail and its catalog
    /// code as the [`Cause`], so the error chain keeps the typed source.
    pub(crate) fn render_error(err: &slopvac_report::RenderError) -> CliError {
        Self::render_failed(err.to_string()).with_cause(Cause::Render { code: err.code() })
    }

    /// The JSON report of a refused command, rendered as a lint run's failure report is. A
    /// serialiser failure is a `render-failed` error that keeps its cause.
    pub(crate) fn render_failure_json(error: &CliError) -> Result<String, CliError> {
        let rendered = slopvac_report::render(
            slopvac_report::Format::Json,
            &crate::engine::failure_report(error),
            &slopvac_report::NoSources,
        );
        // A test swaps in the serialiser's own error, so it passes through the mapper below.
        #[cfg(test)]
        let rendered = if tests::FAIL_JSON_RENDER.get() {
            let source = serde_json::from_str::<()>("{").expect_err("not JSON");
            Err(slopvac_report::RenderError::from(source))
        } else {
            rendered
        };
        rendered.map_err(|err| Self::render_error(&err))
    }

    /// A `render-failed` error whose detail is `sentence`.
    pub(crate) fn render_refused(sentence: &Self) -> CliError {
        Self::render_failed(sentence.text())
    }

    /// An `input-unreadable` error whose detail is `sentence`.
    pub(crate) fn input_unreadable(sentence: &Self) -> CliError {
        Self::InputUnreadable {
            detail: sentence.text(),
        }
        .into_error()
    }

    /// An `input-not-utf8` error whose detail is `sentence`.
    pub(crate) fn input_not_utf8(sentence: &Self) -> CliError {
        Self::InputNotUtf8 {
            detail: sentence.text(),
        }
        .into_error()
    }

    /// A `removed-option` error whose detail is `pointer`, the text of a [`CliPhrase`].
    pub(crate) fn removed_option(pointer: &str) -> CliError {
        Self::RemovedOption {
            detail: pointer.to_owned(),
        }
        .into_error()
    }

    /// A `removed-option` error for `option` of the dropped 2.x command `command`.
    pub(crate) fn removed_command_option(command: &str, option: &str) -> CliError {
        let option = option.to_owned();
        let message = match (command, option.as_str()) {
            ("cache", _) => Self::RemovedCacheOption { option },
            (_, "--profile") => Self::RemovedCompileProfile,
            (_, "--rules-dir") => Self::RemovedCompileRulesDir,
            _ => Self::RemovedCompileOption { option },
        };
        Self::removed_option(&message.text())
    }

    /// The `no-input` error.
    pub(crate) fn no_input() -> CliError {
        Self::NoInput.into_error()
    }

    /// The `out-names-input` error for the `--out` path `path`, as shown.
    pub(crate) fn out_names_input(path: String) -> CliError {
        Self::OutNamesInput { path }.into_error()
    }

    /// The `document-too-large` error of standard input. The code is the one `slopvac-config`
    /// owns.
    pub(crate) fn stdin_too_large(shown: &str) -> CliError {
        CliError::under_code(
            slopvac_config::Code::DocumentTooLarge.as_str(),
            &Self::StdinDocumentTooLarge {
                shown: shown.to_owned(),
            },
        )
    }
}

/// Entries of [`IoMessage`], for the registry.
pub(crate) fn entries() -> &'static [Entry] {
    <IoMessage as Catalog>::entries()
}

/// Fixed phrases of the command tree: the help of each command and option, and the pointers
/// for removed 2.x options. Each reads as a `&'static str`.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Catalog)]
pub(crate) enum CliPhrase {
    /// Introduces the accepted values of an argument in the command reference.
    #[code("cli-reference-values")]
    #[text("Values:")]
    ReferenceValues,
    /// Introduces the default of an argument in the command reference.
    #[code("cli-reference-default")]
    #[text("Default:")]
    ReferenceDefault,
    /// Marks a required argument in the command reference.
    #[code("cli-reference-required")]
    #[text("Required.")]
    ReferenceRequired,
    /// Marks an option that takes one value per occurrence in the command reference.
    #[code("cli-reference-repeatable")]
    #[text("Repeatable.")]
    ReferenceRepeatable,
    /// Command help for `cli-reference`.
    #[code("cli-help-cli-reference-about")]
    #[text("Print the Markdown CLI reference.")]
    HelpCliReferenceAbout,
    /// Help for `--color`.
    #[code("cli-help-color")]
    #[text("Colour output. NO_COLOR turns colour off unless --color or --no-color is given.")]
    HelpColor,
    /// Command help for `completions`.
    #[code("cli-help-completions-about")]
    #[text("Print a shell completion script.")]
    HelpCompletionsAbout,
    /// Help for `--config`.
    #[code("cli-help-config")]
    #[text("Use this slopvac.toml instead of the nearest one.")]
    HelpConfig,
    /// Command help for `doctor`.
    #[code("cli-help-doctor-about")]
    #[text("Check the binary, configuration, plugins, reviewer agents and the revocation list.")]
    HelpDoctorAbout,
    /// Command help for `explain`.
    #[code("cli-help-explain-about")]
    #[text("Explain a rule.")]
    HelpExplainAbout,
    /// Help for the `explain` rule argument.
    #[code("cli-help-explain-rule")]
    #[text("Qualified rule ID.")]
    HelpExplainRule,
    /// Command help for `init`.
    #[code("cli-help-init-about")]
    #[text("Write a commented slopvac.toml and set up agent steering.")]
    HelpInitAbout,
    /// Help for `init --force`.
    #[code("cli-help-init-force")]
    #[text("Overwrite an existing config file.")]
    HelpInitForce,
    /// Help for `init --harness`.
    #[code("cli-help-init-harness")]
    #[text("Set up steering for this harness. Repeatable. Default: agents.")]
    HelpInitHarness,
    /// Help for `init --no-skills`.
    #[code("cli-help-init-no-skills")]
    #[text("Write the steering blocks but no slopvac-prose skill.")]
    HelpInitNoSkills,
    /// Help for `init --path`.
    #[code("cli-help-init-path")]
    #[text("Config file to write.")]
    HelpInitPath,
    /// Help for `init --skip-agents`.
    #[code("cli-help-init-skip-agents")]
    #[text("Write the config only: no steering block and no skill.")]
    HelpInitSkipAgents,
    /// Command help for `lint`.
    #[code("cli-help-lint-about")]
    #[text("Lint prose and source comments. Bare paths run this command.")]
    HelpLintAbout,
    /// Help for `lint --category`.
    #[code("cli-help-lint-category")]
    #[text(
        "Run only these categories or rules. Repeatable. A category that is not selected, directly or through one of its rules, counts for nothing in the score."
    )]
    HelpLintCategory,
    /// Help for `lint --diff-base`.
    #[code("cli-help-lint-diff-base")]
    #[text(
        "Scope findings to lines added in REV...HEAD. A target with no changed line, or outside the git work tree, is left out without a notice. A changed target that cannot be read as git reported it (a symbolic link, a file that is no longer regular, or one over the size cap) is skipped and makes the run incomplete. A scope that git cannot resolve refuses the whole run with `diff-scope-failed`. Cannot be combined with --diff-working-tree or --stdin."
    )]
    HelpLintDiffBase,
    /// Help for `lint --diff-working-tree`.
    #[code("cli-help-lint-diff-working-tree")]
    #[text(
        "Scope findings to staged, unstaged and untracked changes. Targets are left out, skipped or refused as with --diff-base. Cannot be combined with --diff-base or --stdin."
    )]
    HelpLintDiffWorkingTree,
    /// Help for `lint --disable`.
    #[code("cli-help-lint-disable")]
    #[text(
        "Disable a category or a qualified rule ID. Repeatable. A disabled category counts for nothing in the score."
    )]
    HelpLintDisable,
    /// Help for `lint --explain-config`.
    #[code("cli-help-lint-explain-config")]
    #[text(
        "Print each resolved setting with its source, then exit. It needs a path or --stdin, as in `slopvac lint --explain-config README.md`. Takes `--format text` or `--format json`."
    )]
    HelpLintExplainConfig,
    /// Help for `lint --fix`.
    #[code("cli-help-lint-fix")]
    #[text(
        "Apply safe replacements: the fixes of the built-in rules and the edits of a trusted fixer plugin that `[[hooks.fixers]]` routes. A comment fix in source code is withheld, with the `fix-comment-unverified` notice, when slopvac cannot show that it leaves the code unchanged."
    )]
    HelpLintFix,
    /// Help for `lint --dry-run`.
    #[code("cli-help-lint-dry-run")]
    #[text(
        "With `--fix`, print the diff of each fix and leave the linted files unchanged. The update check can still write its per-user cache. It takes `--format` `text`, `pretty` or `full`, and refuses `--out` and `--open`."
    )]
    HelpLintDryRun,
    /// Help for `lint --format`.
    #[code("cli-help-lint-format")]
    #[text(
        "Report format. Without --format or a shorthand such as `--json`, the output decides. --out and --open write `html`, a terminal gets `pretty`, and other output gets `text`. `full` is `pretty` with the source line quoted under a caret. `json`, `codeclimate` and `rdjsonl` spell C1 controls and bidirectional characters as `\\uXXXX` escapes (`docs/contract/lint-report.md`). `plugin:<PLUGIN>:<HOOK>` renders with a reporter hook that `[hooks] reporters` lists. On standard output a reporter's output is escaped for the terminal; `--out FILE` writes it unchanged."
    )]
    HelpLintFormat,
    /// Help for `lint --language`.
    #[code("cli-help-lint-language")]
    #[text("Name the parser for standard input.")]
    HelpLintLanguage,
    /// Introduces the `lint --language` values of `code-comments` mode, after the prose ones.
    #[code("cli-help-lint-language-comments")]
    #[text("with --mode code-comments:")]
    HelpLintLanguageComments,
    /// Help for `lint --locale`.
    #[code("cli-help-lint-locale")]
    #[text("Deprecated, no effect: slopvac 3.0 has no spelling rule.")]
    HelpLintLocale,
    /// Help for `lint --max-per-100-words`.
    #[code("cli-help-lint-max-per-100-words")]
    #[text(
        "Fail above this severity-weighted density. A document under 60 words has no density and never fails it."
    )]
    HelpLintMaxPer100Words,
    /// Help for `lint --min-score`.
    #[code("cli-help-lint-min-score")]
    #[text("Fail below this 0-100 score.")]
    HelpLintMinScore,
    /// Help for `lint --mode`.
    #[code("cli-help-lint-mode")]
    #[text("Input surface.")]
    HelpLintMode,
    /// Help for `lint --open`.
    #[code("cli-help-lint-open")]
    #[text(
        "Open the report with the platform opener, `open` on macOS or `xdg-open` on Linux. It needs the `html` format, which is then the default. Without --out the page goes to a temporary `slopvac-report-*.html` file that stays after the run. When `CI` is set, or the opener fails, it prints a warning and the exit code stays as it is."
    )]
    HelpLintOpen,
    /// Help for `lint --out`.
    #[code("cli-help-lint-out")]
    #[text(
        "Write the report to this file instead of standard output, which then gets one `report: <path>` line."
    )]
    HelpLintOut,
    /// Help for `lint --stdin`.
    #[code("cli-help-lint-stdin")]
    #[text(
        "Lint one document from standard input. It is read as Markdown unless --language names another parser, and --mode code-comments needs --language. It takes no path, --diff-base, --diff-working-tree, --fix or --open. The input is UTF-8 and at most 64 MiB."
    )]
    HelpLintStdin,
    /// Help for `lint --stdin-filename`.
    #[code("cli-help-lint-stdin-filename")]
    #[text(
        "Take the config of standard input from this path, which need not exist. Nothing is written to it. Standard input is read and checked first. When `exclude` covers the path, the input is then dropped with an input-excluded notice."
    )]
    HelpLintStdinFilename,
    /// Help for the `lint` paths.
    #[code("cli-help-lint-targets")]
    #[text("Files or directories to lint.")]
    HelpLintTargets,
    /// Help for `lint --verbose`.
    #[code("cli-help-lint-verbose")]
    #[text(
        "Print a category table for each document, with findings, errors, warnings, density and score, in the text, pretty and full formats."
    )]
    HelpLintVerbose,
    /// Command help for `man`.
    #[code("cli-help-man-about")]
    #[text("Write man pages.")]
    HelpManAbout,
    /// Help for `man --out-dir`.
    #[code("cli-help-man-out-dir")]
    #[text("Write one page per command into this directory. Default: print the main page.")]
    HelpManOutDir,
    /// Help for `--no-color`.
    #[code("cli-help-no-color")]
    #[text("Alias for --color never.")]
    HelpNoColor,
    /// Help for `--offline`.
    #[code("cli-help-offline")]
    #[text(
        "Slopvac opens no network connection. A plugin that declares network use does not start. A plugin that does start is not network-sandboxed. SLOPVAC_OFFLINE=1 and `[network] offline = true` do the same. Nothing turns it off."
    )]
    HelpOffline,
    /// Command help for `onboard`.
    #[code("cli-help-onboard-about")]
    #[text("Print the agent onboarding text.")]
    HelpOnboardAbout,
    /// Help for `--format` of `explain`, `rules` and `doctor`.
    #[code("cli-help-output-format")]
    #[text(
        "Output format. JSON spells C1 controls and bidirectional characters as `\\uXXXX` escapes (`docs/contract/lint-report.md`)."
    )]
    HelpOutputFormat,
    /// Command help for `reference`.
    #[code("cli-help-reference-about")]
    #[text("Generate or check the rules reference.")]
    HelpReferenceAbout,
    /// Help for `reference --check`.
    #[code("cli-help-reference-check")]
    #[text("Compare the --write file with the reference; exit 1 when it is missing or differs.")]
    HelpReferenceCheck,
    /// Help for `reference --write`.
    #[code("cli-help-reference-write")]
    #[text("Write the reference to this file instead of standard output.")]
    HelpReferenceWrite,
    /// Command help for the root command.
    #[code("cli-help-root-about")]
    #[text("Lint prose for AI-generated text patterns.")]
    HelpRootAbout,
    /// Long command help for the root command.
    #[code("cli-help-root-long-about")]
    #[text(
        "Lint prose and source comments. `slopvac PATH...` lints, as does `slopvac lint PATH...`.\n\n\
         Exit codes: 0 pass, 1 a gate failed, 2 the run was incomplete or the invocation was invalid."
    )]
    HelpRootLongAbout,
    /// Command help for `rules`.
    #[code("cli-help-rules-about")]
    #[text("List rules.")]
    HelpRulesAbout,
    /// Help for `rules --category`.
    #[code("cli-help-rules-category")]
    #[text(
        "Only this category. Repeatable. A value that names no category is a usage error (exit 2)."
    )]
    HelpRulesCategory,
    /// Help for `rules --genre`.
    #[code("cli-help-rules-genre")]
    #[text(
        "Only rules in categories recommended for this genre or a genre it extends, at the levels the genre gives; an override for some files only does not apply."
    )]
    HelpRulesGenre,
    /// Help for `rules --include-excluded`.
    #[code("cli-help-rules-include-excluded")]
    #[text("With --genre, keep rules whose applies_to excludes the genre.")]
    HelpRulesIncludeExcluded,
    /// Help for `rules --kind`.
    #[code("cli-help-rules-kind")]
    #[text("Only this match kind.")]
    HelpRulesKind,
    /// The pointer for the removed `--comments` option.
    #[code("cli-removed-comments")]
    #[text("--comments is removed in 3.0. Use --mode code-comments.")]
    RemovedComments,
    /// The pointer for the removed `--no-vale` option.
    #[code("cli-removed-no-vale")]
    #[text("--no-vale is removed in 3.0. Vale is gone.")]
    RemovedNoVale,
    /// The pointer for the removed `doctor --binary` option.
    #[code("cli-removed-binary")]
    #[text("--binary is removed in 3.0. Vale is gone.")]
    RemovedBinary,
    /// The pointer for the removed `--profile` option.
    #[code("cli-removed-profile")]
    #[text(
        "--profile is removed in 3.0. In slopvac.toml, set `profile` for the thresholds and `styles = [\"core:legacy-<profile>\"]` for the 2.x rule levels; `slopvac migrate --preserve-behavior` previews both from a 2.x config; add `--write` to apply them after review."
    )]
    RemovedProfile,
    /// The pointer for the removed `--rules-dir` option.
    #[code("cli-removed-rules-dir")]
    #[text(
        "--rules-dir is removed in 3.0. Delete the flag from the command or script, and declare the directory as a local plugin in slopvac.toml by hand; `slopvac migrate` does not rewrite scripts."
    )]
    RemovedRulesDir,
}

/// Entries of [`CliPhrase`], for the registry.
pub(crate) fn phrase_entries() -> &'static [Entry] {
    <CliPhrase as Catalog>::entries()
}

#[cfg(test)]
mod tests {
    use std::error::Error as _;

    use super::*;

    thread_local! {
        /// Makes [`IoMessage::render_failure_json`] fail as the JSON serialiser would.
        pub(super) static FAIL_JSON_RENDER: std::cell::Cell<bool> = const { std::cell::Cell::new(false) };
    }

    /// The `render-failed` error of a failed JSON render, with the `render-json` cause.
    fn assert_json_render_failure(err: &CliError) {
        assert_eq!(err.code, "render-failed");
        assert_eq!(
            err.cause.as_deref(),
            Some(&Cause::Render {
                code: "render-json"
            })
        );
        assert_eq!(err.source().expect("a cause").to_string(), "render-json");
    }

    #[test]
    fn a_failed_json_render_of_a_refused_out_report_keeps_the_render_json_cause() {
        let m = crate::cli::command()
            .try_get_matches_from(["slopvac", "lint", "--format", "json", "a.md"])
            .expect("parses");
        let (_, lint) = m.subcommand().expect("lint");
        FAIL_JSON_RENDER.set(true);
        let mut out = Vec::new();
        let err = crate::run::out_refused(lint, IoMessage::render_failed(String::new()), &mut out);
        FAIL_JSON_RENDER.set(false);
        assert_json_render_failure(&err.expect_err("the render fails"));
        assert_eq!(out, b"", "nothing reaches stdout");
    }

    #[test]
    fn a_failed_json_render_of_a_refused_claims_report_keeps_the_render_json_cause() {
        let dir = tempfile::tempdir().expect("tempdir");
        let (old, new) = (dir.path().join("old.md"), dir.path().join("new.md"));
        // As the claims integration test does: past the alignment work budget.
        std::fs::write(&old, "Word. ".repeat(3_000)).expect("old");
        std::fs::write(&new, "Word two. ".repeat(3_000)).expect("new");
        let m = crate::cli::command()
            .try_get_matches_from([
                "slopvac",
                "claims",
                new.to_str().expect("utf-8"),
                "--original",
                old.to_str().expect("utf-8"),
                "--format",
                "json",
            ])
            .expect("parses");
        let (_, claims) = m.subcommand().expect("claims");
        FAIL_JSON_RENDER.set(true);
        let err = crate::owners::claims(claims, &mut Vec::new());
        FAIL_JSON_RENDER.set(false);
        assert_json_render_failure(&err.expect_err("the render fails"));
    }

    #[test]
    fn a_render_error_keeps_its_catalog_code_as_the_typed_cause() {
        let render = slopvac_report::RenderError::MissingSource {
            format: "sarif",
            path: "a.md".to_owned(),
        };
        let err = IoMessage::render_error(&render);
        assert_eq!(err.code, "render-failed");
        assert_eq!(
            err.cause.as_deref(),
            Some(&Cause::Render {
                code: "render-missing-source"
            })
        );
        assert_eq!(
            err.source().expect("a cause").to_string(),
            "render-missing-source"
        );
    }
}
