//! The `report` command's error codes, as a message catalog.
//!
//! Every failure of `slopvac report` exits 2 with one of these codes. The parameters hold fixed
//! phrases and form field ids. They never hold what the user typed or the contents of a file.

use slopvac_messages::Catalog;

/// Why `slopvac report` stopped.
#[derive(Debug, Catalog)]
pub enum ReportError {
    /// A required form field is missing.
    #[code("report-incomplete")]
    #[message(
        "required fields are missing: {fields}. Pass each as --field ID=VALUE (tick a box with ID=true)."
    )]
    Incomplete {
        /// The ids of the missing fields.
        fields: String,
    },
    /// The `--body-file` path cannot be used or written.
    #[code("report-body-file")]
    #[message("--body-file: {reason}")]
    BodyFile {
        /// A fixed phrase that names the problem.
        reason: String,
    },
    /// No trusted `PATH` directory holds the GitHub CLI (`gh`).
    #[code("report-gh-missing")]
    #[message(
        "the GitHub CLI `gh` was not found in a trusted PATH directory. Nothing was created. Install it in a directory that only you or root can write, from https://cli.github.com/, or run the printed command yourself."
    )]
    GhMissing,
    /// The GitHub CLI is not logged in to github.com.
    #[code("report-gh-not-logged-in")]
    #[message("`gh auth status` failed; run `gh auth login`. Nothing was created.")]
    GhNotLoggedIn,
    /// `gh issue create` failed or ran longer than 60 seconds.
    #[code("report-gh-failed")]
    #[message("`gh issue create` failed: {reason}")]
    GhFailed {
        /// The exit status, or that the command timed out.
        reason: String,
    },
    /// A title, field or document sample holds a control character, or an argument is malformed.
    #[code("report-invalid")]
    #[message("invalid report input: {detail}")]
    Invalid {
        /// A fixed phrase that names the problem and the field id, never the value.
        detail: String,
    },
    /// The `--include-text` file cannot be read.
    #[code("report-sample-unreadable")]
    #[message("--include-text: {reason}")]
    SampleUnreadable {
        /// A fixed phrase that names the problem, never the file contents.
        reason: String,
    },
    /// The reporting record cannot be read or written, so it was left as it was.
    #[code("report-state-failed")]
    #[message(
        "the issue reporting record cannot be used: {reason}. It holds your earlier unattended filings, so slopvac keeps it as it was. Do not delete or empty `reporting.json`, because that would reset the limit of three unattended filings in 24 hours. Check that the slopvac state directory is writable, has free space and holds a regular `reporting.json` that you own, repair the file by hand if it is damaged and keep every timestamp in its `unattended` list, then run the command again. If the list cannot be recovered, file no unattended report until 24 hours have passed since the latest attempt that may have taken a slot, a failed one included. If you do not know when that was, wait 24 hours from when you stop trying."
    )]
    StateFailed {
        /// A fixed phrase that names the problem, never a path.
        reason: String,
    },
    /// A failed write may have left the reporting record changed, and it cannot be checked.
    #[code("report-state-unknown")]
    #[message(
        "no issue was filed, but the issue reporting record may be out of date: a write failed and the old record could not be confirmed. Do not delete `reporting.json`, because that would reset the limit of three unattended filings in 24 hours. Check that the state directory is writable and has free space, then run the command again. Until then, assume the limit may already be used."
    )]
    StateUnknown,
    /// `report consent on` or `off`, or `report --unattended`, ran in CI.
    #[code("report-ci-refused")]
    #[message(
        "issue reporting is not available in CI (`CI` or `GITHUB_ACTIONS` is set): the consent cannot be changed and no unattended report is filed. Nothing was changed or filed. Run the command on your own machine."
    )]
    CiRefused,
    /// `--unattended` ran on a build that does not file without approval, such as a release.
    #[code("report-unattended-stable")]
    #[message(
        "this build does not file with --unattended. Nothing was filed. Run the command without --unattended and --yes to preview the post, and file it after the user approves the exact post."
    )]
    UnattendedStable,
    /// `--unattended` ran while the consent is unset or off.
    #[code("report-consent-missing")]
    #[message(
        "issue reporting is not turned on for this user. Nothing was filed. Run `slopvac report consent on` after the user agrees."
    )]
    ConsentMissing,
    /// `--unattended` ran in a project that sets `guidance.report = "off"`.
    #[code("report-project-off")]
    #[message("the project sets `guidance.report = \"off\"`. Nothing was filed.")]
    ProjectOff,
    /// `--unattended` ran while `DO_NOT_TRACK` has a value.
    #[code("report-do-not-track")]
    #[message("`DO_NOT_TRACK` is set. Nothing was filed.")]
    DoNotTrack,
    /// The search for an open issue with the same title failed or timed out.
    #[code("report-search-failed")]
    #[message(
        "the search for an open issue with the same title failed: {reason}. Nothing was filed."
    )]
    SearchFailed {
        /// The exit status, or that the command timed out or answered with something unreadable.
        reason: String,
    },
    /// An open issue has the same title.
    #[code("report-duplicate")]
    #[message("an open issue has the same title: {url}. Nothing was filed.")]
    Duplicate {
        /// The URL of that issue, which is public.
        url: String,
    },
    /// Three unattended reports were filed in the last 24 hours.
    #[code("report-rate-limited")]
    #[message("three unattended reports were filed in the last 24 hours. Nothing was filed.")]
    RateLimited,
    /// Text in an unattended report may hold private data.
    #[code("report-private-data")]
    #[message(
        "text in the report may hold private data ({found}). Nothing was filed. Remove it and run the command again."
    )]
    PrivateData {
        /// Each kind of finding and the field that holds it, never the text.
        found: String,
    },
}

/// Fixed phrases of `slopvac report`: command help, the reasons a failure gives, and short labels.
/// Each reads as a `&'static str`.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Catalog)]
pub enum ReportPhrase {
    /// Command help for `report`.
    #[code("cli-report-about")]
    #[text("Preview an issue report, and file it with the GitHub CLI.")]
    About,
    /// Long command help for `report`.
    #[code("cli-report-long-about")]
    #[text(
        "Preview an issue report for the slopvac repository. The command prints the exact target, title and body, with paths, user and host names and secrets removed as far as it can tell, and warns about text that may still hold a credential. It posts nothing. It prints a prefilled issue-form URL. --body-file writes the body to a file, --gh prints the exact `gh issue create` command for that file, and --gh --yes runs it through the GitHub CLI after you have read the preview. Slopvac never reads a token: `gh` holds the login. Run `slopvac prime report` for the workflow an agent follows, including the user's approval of the exact text."
    )]
    LongAbout,
    /// Help for the category argument.
    #[code("cli-report-category-help")]
    #[text("The kind of report; it picks the issue form.")]
    CategoryHelp,
    /// Help for `--title`.
    #[code("cli-report-title-help")]
    #[text("The issue title, without the category prefix.")]
    TitleHelp,
    /// Help for `--field`.
    #[code("cli-report-field-help")]
    #[text("A form field. Repeat for several fields, or several dropdown options.")]
    FieldHelp,
    /// Help for `--include-text`.
    #[code("cli-report-include-text-help")]
    #[text("Read the document sample for the `input` field from this file.")]
    IncludeTextHelp,
    /// Help for `--body-file`.
    #[code("cli-report-body-file-help")]
    #[text("Write the previewed body to this file. The write replaces the file in one step.")]
    BodyFileHelp,
    /// Help for `--gh`.
    #[code("cli-report-gh-help")]
    #[text("Print the exact `gh issue create` command for the body file. It needs --body-file.")]
    GhHelp,
    /// Help for `--yes`.
    #[code("cli-report-yes-help")]
    #[text("With --gh: run that command after the preview. Offline mode refuses it.")]
    YesHelp,
    /// Help for `--unattended`.
    #[code("cli-report-unattended-help")]
    #[text(
        "With --gh: file without a preview step. A released build refuses it and files nothing: preview the post and get the user's approval first."
    )]
    UnattendedHelp,
    /// Help for `--open`.
    #[code("cli-report-open-help")]
    #[text("Open the prefilled issue form in a browser.")]
    OpenHelp,
    /// Command help for `report consent`.
    #[code("cli-report-consent-about")]
    #[text("Record whether agents may report slopvac problems for you.")]
    ConsentAbout,
    /// Long command help for `report consent`.
    #[code("cli-report-consent-long-about")]
    #[text(
        "Record, for your user account, whether an agent may report slopvac problems. `on` and `off` write the answer to a file in the state directory, and `show` prints it with the time it was recorded. The answer is unset until you record one. The command refuses to change the answer in CI."
    )]
    ConsentLongAbout,
    /// Command help for `report consent on`.
    #[code("cli-report-consent-on-about")]
    #[text("Allow agents to report slopvac problems.")]
    ConsentOnAbout,
    /// Command help for `report consent off`.
    #[code("cli-report-consent-off-about")]
    #[text("Do not allow agents to report slopvac problems.")]
    ConsentOffAbout,
    /// Command help for `report consent show`.
    #[code("cli-report-consent-show-about")]
    #[text("Print the recorded answer and when it was recorded.")]
    ConsentShowAbout,
    /// `--body-file -` was given.
    #[code("cli-report-body-file-stdin")]
    #[text("`-` means standard input to gh; write ./- for a file of that name")]
    BodyFileStdin,
    /// The body file path cannot be printed in a command.
    #[code("cli-report-body-file-not-utf8")]
    #[text("the path must be UTF-8 without control characters, so the command can be printed")]
    BodyFileNotUtf8,
    /// The temporary file for the body cannot be created.
    #[code("cli-report-body-file-create")]
    #[text("cannot create a file there")]
    BodyFileCreate,
    /// The body cannot be written.
    #[code("cli-report-body-file-write")]
    #[text("cannot write the file")]
    BodyFileWrite,
    /// The body file cannot replace the path.
    #[code("cli-report-body-file-replace")]
    #[text("cannot replace that path")]
    BodyFileReplace,
    /// The body file is the record of the report settings or its guard file.
    #[code("cli-report-body-file-state")]
    #[text("that path is a file of the report settings")]
    BodyFileState,
    /// `gh issue create` failed with no exit status.
    #[code("cli-report-gh-timed-out")]
    #[text("it failed or timed out")]
    GhTimedOut,
    /// No trusted `PATH` directory holds `gh`, as a short phrase.
    #[code("cli-report-gh-missing-short")]
    #[text("the GitHub CLI `gh` was not found in a trusted PATH directory")]
    GhMissingShort,
    /// `gh` is not logged in, as a short phrase.
    #[code("cli-report-gh-not-logged-in-short")]
    #[text("`gh auth status` failed; run `gh auth login`")]
    GhNotLoggedInShort,
    /// `gh issue create` failed with no exit status, as a short phrase.
    #[code("cli-report-gh-failed-timeout")]
    #[text("`gh issue create` failed or timed out")]
    GhFailedTimeout,
    /// `gh issue list` answered with text that is not a list of issues, as a short phrase.
    #[code("cli-report-gh-failed-unreadable")]
    #[text("`gh issue list` gave an answer that is not a list of issues")]
    GhFailedUnreadable,
    /// The sample file cannot be opened.
    #[code("cli-report-sample-open")]
    #[text("cannot open the file")]
    SampleOpen,
    /// The sample is not a regular file.
    #[code("cli-report-sample-not-regular")]
    #[text("not a regular file")]
    SampleNotRegular,
    /// The sample cannot be read.
    #[code("cli-report-sample-read")]
    #[text("cannot read the file")]
    SampleRead,
    /// The sample is over the size limit.
    #[code("cli-report-sample-too-large")]
    #[text("the file is larger than 256 KiB")]
    SampleTooLarge,
    /// The sample is not UTF-8.
    #[code("cli-report-sample-not-utf8")]
    #[text("the file is not valid UTF-8")]
    SampleNotUtf8,
    /// A `--field` argument has no `=`.
    #[code("cli-report-invalid-field-syntax")]
    #[text("--field takes ID=VALUE")]
    InvalidFieldSyntax,
    /// The `input` field was given on the command line.
    #[code("cli-report-invalid-input-field")]
    #[text(
        "the `input` field holds document text; pass it with --include-text FILE so the preview shows it"
    )]
    InvalidInputField,
    /// A field or the sample holds a control character.
    #[code("cli-report-invalid-control")]
    #[text("a field or the document text holds a control character such as an escape sequence")]
    InvalidControl,
    /// The title is empty or has several lines.
    #[code("cli-report-invalid-title-line")]
    #[text("--title takes one non-empty line")]
    InvalidTitleLine,
    /// The title holds a control character.
    #[code("cli-report-invalid-title-control")]
    #[text("--title holds a control character")]
    InvalidTitleControl,
    /// A gate finding: a credential.
    #[code("cli-report-kind-credential")]
    #[text("credential")]
    KindCredential,
    /// A gate finding: a repository that is not slopvac.
    #[code("cli-report-kind-repository")]
    #[text("private repository")]
    KindRepository,
    /// A gate finding: an absolute path.
    #[code("cli-report-kind-path")]
    #[text("private path")]
    KindPath,
    /// A gate finding: a name from this machine.
    #[code("cli-report-kind-local-name")]
    #[text("local name")]
    KindLocalName,
    /// The text GitHub writes for an empty optional field.
    // `_No response_` copies the placeholder that GitHub's own issue forms use, so it must stay
    // byte-identical.
    #[code("cli-report-no-response")]
    #[text("_No response_")]
    NoResponse,
    /// The body file was written.
    #[code("cli-report-body-written")]
    #[text("Wrote the body to the file you named.")]
    BodyWritten,
    /// The first line of the footer.
    #[code("cli-report-footer-not-posted")]
    #[text(
        "Nothing was posted. Add --body-file FILE --gh to print the GitHub CLI command, and --yes to run it."
    )]
    FooterNotPosted,
}

/// Text of `slopvac report` with parameters: details of a refusal, warnings and output lines.
#[derive(Debug, Catalog)]
pub enum ReportText {
    /// `gh issue create` exited with a status.
    #[code("cli-report-gh-exit")]
    #[text("exit {code}")]
    GhExit {
        /// The exit status, as digits.
        code: String,
    },
    /// `gh issue create` failed with a status, as a short phrase.
    #[code("cli-report-gh-failed-exit")]
    #[text("`gh issue create` failed (exit {code})")]
    GhFailedExit {
        /// The exit status, as digits.
        code: String,
    },
    /// The answer of `gh issue list` did not decode: the kind of failure and where it is.
    #[code("cli-report-decode-failure")]
    #[text("{category} error at line {line}, column {column}")]
    DecodeFailure {
        /// The kind of failure: `io`, `syntax`, `data` or `end of input`.
        category: String,
        /// The line of the failure, as digits.
        line: String,
        /// The column of the failure, as digits.
        column: String,
    },
    /// The answer of `gh issue list` is not UTF-8: where it stops being valid.
    #[code("cli-report-utf8-failure")]
    #[text("not UTF-8: valid up to byte {valid_up_to}, bad sequence length {error_len}")]
    Utf8Failure {
        /// The count of valid bytes before the failure, as digits.
        valid_up_to: String,
        /// The length of the bad sequence, as digits, or `cut off at the end`.
        error_len: String,
    },
    /// Waiting for `gh` or reading its answer failed.
    #[code("cli-report-read-failure")]
    #[text("{step} failed: {kind} (OS error {code})")]
    ReadFailure {
        /// The step: `wait` or `read`.
        step: String,
        /// The kind of the I/O error, in the words of the standard library.
        kind: String,
        /// The OS error code, as digits, or `none`.
        code: String,
    },
    /// A `--field` id the category does not have.
    #[code("cli-report-invalid-unknown-field")]
    #[text("unknown field id for `{category}`; its fields are: {known}")]
    InvalidUnknownField {
        /// The category key.
        category: String,
        /// The field ids of the category, comma separated.
        known: String,
    },
    /// A dropdown given more than one option.
    #[code("cli-report-invalid-one-option")]
    #[text("`{id}` takes one option")]
    InvalidOneOption {
        /// The field id.
        id: String,
    },
    /// A dropdown option that is not offered.
    #[code("cli-report-invalid-options")]
    #[text("`{id}` must be one of: {options}")]
    InvalidOptions {
        /// The field id.
        id: String,
        /// The options, separated by a bar.
        options: String,
    },
    /// An input field with several lines.
    #[code("cli-report-invalid-single-line")]
    #[text("`{id}` is a single line")]
    InvalidSingleLine {
        /// The field id.
        id: String,
    },
    /// A field given more than once.
    #[code("cli-report-invalid-repeated")]
    #[text("`{id}` was given more than once")]
    InvalidRepeated {
        /// The field id.
        id: String,
    },
    /// The title is over the limit.
    #[code("cli-report-invalid-title-long")]
    #[text("--title is longer than {max} characters; GitHub caps a title at 256 with its prefix")]
    InvalidTitleLong {
        /// The limit.
        #[count]
        max: usize,
    },
    /// `--include-text` for a category with no document field.
    #[code("cli-report-invalid-no-text-field")]
    #[text("`{category}` has no document text field, so --include-text does not apply")]
    InvalidNoTextField {
        /// The category key.
        category: String,
    },
    /// One finding of the gate as a kind and a field id, for a refusal.
    #[code("cli-report-hit")]
    #[text("{kind} in field `{field}`")]
    Hit {
        /// What the gate found, from [`ReportPhrase`].
        kind: String,
        /// The field id.
        field: String,
    },
    /// Text that may hold private data.
    #[code("cli-report-possible")]
    #[text("possible {kind} in field `{field}`: review it before posting")]
    Possible {
        /// What the gate found, from [`ReportPhrase`].
        kind: String,
        /// The field id.
        field: String,
    },
    /// The first two heading words of the preview. The cleaned title and body follow as written,
    /// never as arguments: the body can hold the document sample.
    #[code("cli-report-preview")]
    #[text("Target: {repository}\nTitle:")]
    Preview {
        /// The repository.
        repository: String,
    },
    /// A warning line.
    #[code("cli-report-warning")]
    #[text("warning: {text}")]
    Warning {
        /// The warning, from [`ReportText::Possible`].
        text: String,
    },
    /// The heading of the `gh issue create` command line. The quoted command follows as written,
    /// never as an argument: it can hold an absolute `--body-file` path.
    #[code("cli-report-gh-command")]
    #[text("GitHub CLI command:")]
    GhCommand,
    /// The heading of what `gh` printed after it created the issue. The text follows as written.
    #[code("cli-report-created")]
    #[text("Created:")]
    Created,
    /// The heading of the prefilled form URL. The URL follows as written, because it carries the
    /// cleaned answers.
    #[code("cli-report-footer-url")]
    #[text("Prefilled issue form:")]
    FooterUrl,
    /// The labels the form sets.
    #[code("cli-report-footer-labels")]
    #[text("The issue form adds the labels: {labels}")]
    FooterLabels {
        /// The labels, comma separated.
        labels: String,
    },
    /// Fields the URL could not hold.
    #[code("cli-report-footer-omitted")]
    #[text("The URL is too long to hold these fields; paste them from the preview: {fields}")]
    FooterOmitted {
        /// The field ids, comma separated.
        fields: String,
    },
    /// Standard output cannot be written. The code `output-failed` is spelled where it is raised.
    #[code("cli-report-output-failed")]
    #[text("cannot write output: {kind}")]
    OutputFailed {
        /// The kind of the I/O error.
        kind: String,
    },
}

/// The catalog entries of the fixed phrases, for the message registry.
#[must_use]
pub fn phrase_entries() -> &'static [slopvac_messages::Entry] {
    <ReportPhrase as Catalog>::entries()
}

/// The catalog entries of the text with parameters, for the message registry.
#[must_use]
pub fn text_entries() -> &'static [slopvac_messages::Entry] {
    <ReportText as Catalog>::entries()
}

/// The phrase as owned text.
pub(super) fn phrase(phrase: ReportPhrase) -> String {
    slopvac_messages::render(&phrase)
}

/// The text of `text`.
pub(super) fn say(text: &ReportText) -> String {
    slopvac_messages::render(text)
}
impl From<ReportError> for crate::errors::CliError {
    /// The code and the text both come from the catalog entry.
    fn from(error: ReportError) -> Self {
        Self::from_catalog(&error)
    }
}
