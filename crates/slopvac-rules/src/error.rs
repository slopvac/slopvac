//! Errors that name the file and line they come from.

use std::fmt;
use std::path::PathBuf;

use crate::messages;

/// Which plugin budget a load passed. The list can grow.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
#[non_exhaustive]
pub enum PluginBudget {
    /// Rule and category files, in files: [`MAX_PLUGIN_FILES`](crate::MAX_PLUGIN_FILES).
    Files,
    /// Directory entries of any kind, in entries: [`MAX_PLUGIN_ENTRIES`](crate::MAX_PLUGIN_ENTRIES).
    Entries,
    /// Bytes read, in bytes: [`MAX_PLUGIN_BYTES`](crate::MAX_PLUGIN_BYTES).
    Bytes,
    /// Tokens or substitutions in one rule, in entries:
    /// [`MAX_RULE_ENTRIES`](crate::MAX_RULE_ENTRIES).
    RuleEntries,
    /// Bytes of plugin files that all plugins of one run supply together. The host sets the limit.
    RunBytes,
    /// Rules that all plugins of one run declare together. The host sets the limit.
    RunRules,
    /// Bytes of compiled patterns that all plugins of one run hold together: the size PCRE2
    /// reports for each pattern. The host sets the limit.
    RunPatternBytes,
}

impl PluginBudget {
    /// The `data.budget` text, such as `plugin-files`.
    #[must_use]
    pub fn as_str(self) -> &'static str {
        match self {
            Self::Files => "plugin-files",
            Self::Entries => "plugin-entries",
            Self::Bytes => "plugin-bytes",
            Self::RuleEntries => "rule-entries",
            Self::RunBytes => "plugin-run-bytes",
            Self::RunRules => "plugin-run-rules",
            Self::RunPatternBytes => "plugin-run-pattern-bytes",
        }
    }

    /// The stable error code of a refusal over this budget, read from the message catalog.
    #[must_use]
    pub fn code(self) -> &'static str {
        use slopvac_messages::Catalog as _;
        crate::messages::budget_exceeded(self, 0).code()
    }

    /// The text of a refusal over this budget, with `limit` in the unit of the budget.
    #[must_use]
    pub fn message(self, limit: u64) -> String {
        crate::messages::budget_exceeded(self, limit).to_string()
    }

    /// The unit of the limit.
    #[must_use]
    pub fn unit(self) -> &'static str {
        match self {
            Self::Files => "files",
            Self::Entries | Self::RuleEntries => "entries",
            Self::Bytes | Self::RunBytes | Self::RunPatternBytes => "bytes",
            Self::RunRules => "rules",
        }
    }
}

/// What went wrong with one file or rule.
#[derive(Debug, Clone, PartialEq, Eq, thiserror::Error)]
#[non_exhaustive]
pub enum LoadErrorKind {
    /// The file or directory could not be read.
    #[error("{}", messages::read_failed(.0))]
    Read(String),
    /// The file is larger than [`MAX_RULE_FILE_BYTES`](crate::MAX_RULE_FILE_BYTES), the given
    /// number of bytes. Its stable code is `rules-file-too-large`.
    #[error("{}", messages::file_too_large(*.0))]
    TooLarge(u64),
    /// The plugin directory holds more files, or more bytes in total, than
    /// [`MAX_PLUGIN_FILES`](crate::MAX_PLUGIN_FILES) or [`MAX_PLUGIN_BYTES`](crate::MAX_PLUGIN_BYTES)
    /// allow, or one rule lists more than [`MAX_RULE_ENTRIES`](crate::MAX_RULE_ENTRIES) tokens or
    /// substitutions. Its stable code is `rules-budget-exceeded`.
    #[error("{}", messages::budget_exceeded(*.budget, *.limit))]
    BudgetExceeded {
        /// The budget that was passed.
        budget: PluginBudget,
        /// The limit, in the unit of `budget`.
        limit: u64,
        /// The plugin directory, or for `rule-entries` the rule file, as a display path, never
        /// absolute: relative to the working directory, or `<external>/<name>` outside it.
        path: String,
    },
    /// An authored pattern is longer than
    /// [`MAX_AUTHORED_PATTERN_BYTES`](crate::MAX_AUTHORED_PATTERN_BYTES). The loader refuses the
    /// whole load, as for [`LoadErrorKind::TooLarge`]. Its stable code is
    /// `rules-pattern-too-long`. The error never holds the pattern text. Its line is the line where
    /// the rule starts, because the loader keeps no position for a value inside a rule.
    #[error("{}", messages::pattern_too_long(*.len, *.limit))]
    PatternTooLong {
        /// The pattern length as written, in UTF-8 bytes.
        len: usize,
        /// The limit in bytes, `data.limit`.
        limit: usize,
    },
    /// An authored plugin pattern holds a long greedy or possessive repeat of one item in a
    /// possessive quantifier, an atomic group or a lookaround. The match limit counts such a
    /// scan as one step, so one call could cost time quadratic in the text (threat-model.md,
    /// X1). Its stable code is `rules-pattern-unbounded-scan`. Its line is the line where the
    /// rule starts.
    #[error("{}", messages::unbounded_scan(*.construct, *.offset))]
    UnboundedScan {
        /// The construct that holds the repeat.
        construct: crate::ScanConstruct,
        /// Byte offset of the construct in the authored pattern.
        offset: usize,
    },
    /// An authored plugin pattern uses syntax that the check for
    /// [`LoadErrorKind::UnboundedScan`] does not model: the `x` or `U` option, or a
    /// subroutine call or recursion. The check refuses it instead of guessing what it scans
    /// (threat-model.md, X1). Its stable code is `rules-pattern-unchecked-syntax`. Its line
    /// is the line where the rule starts.
    #[error("{}", messages::unchecked_syntax(*.syntax, *.offset))]
    UncheckedSyntax {
        /// The syntax the check does not model.
        syntax: crate::UncheckedSyntax,
        /// Byte offset of the syntax in the authored pattern.
        offset: usize,
    },
    /// The file does not parse as a rule or category file.
    #[error("{}", messages::parse_failed(.0))]
    Parse(String),
    /// A table of the file has a key it does not define and that is no `x-` extension key.
    /// The error's line and column are those of the key when the loader finds it in the text,
    /// and otherwise those of the table.
    #[error("{}", messages::unknown_key(.key, .nearest.as_deref()))]
    UnknownKey {
        /// The key as written.
        key: String,
        /// The valid key of that table nearest to `key`, when one is close enough to be a
        /// typo of it.
        nearest: Option<String>,
    },
    /// The extension names no supported format (`json`, `yaml`, `yml`, `toml`).
    #[error("{}", messages::RulesMessage::UnsupportedFormat)]
    UnsupportedFormat,
    /// Two files define the same category.
    #[error("{}", messages::duplicate_category(.0))]
    DuplicateCategory(String),
    /// Two rules of one category share an id.
    #[error("{}", messages::duplicate_rule(.0))]
    DuplicateRule(String),
    /// A lexical rule's pattern does not compile.
    #[error("{}", messages::pattern_invalid(.0))]
    Compile(String),
    /// An example's `bad` text does not match its rule.
    #[error("{}", messages::bad_example(*.index, .text))]
    BadExampleDoesNotMatch {
        /// Zero-based example index.
        index: usize,
        /// The example text.
        text: String,
    },
    /// An example's `good` text matches its rule.
    #[error("{}", messages::good_example(*.index, .text))]
    GoodExampleMatches {
        /// Zero-based example index.
        index: usize,
        /// The example text.
        text: String,
    },
    /// Matching an example hit a limit.
    #[error("{}", messages::match_failed(.0))]
    Match(String),
    /// The rule's scope does not fit its check: a diagram check outside the scope it reads, a
    /// `diagram-label` rule that is no diagram label check, or a `diagram-label` rule that sets
    /// a field a label cannot satisfy. The loader refuses the rule. Each refusal has its own
    /// stable code ([`crate::ScopeRefusal::code`]). Its line is the line where the rule starts.
    #[error("{}", messages::scope_refusal(*.0))]
    Scope(crate::ScopeRefusal),
    /// A `pos` entry of a pattern rule names a capture group that the compiled pattern does
    /// not define, or defines more than once. The loader refuses the rule. Its stable code is
    /// `rules-pos-group-unknown`. Its line is the line where the rule starts.
    #[error("{}", messages::pos_group_unknown(.group))]
    PosGroupUnknown {
        /// The group name as the entry writes it.
        group: String,
    },
    /// A `pos` entry breaks the schema of an entry, so the file does not parse. The message is
    /// the parser's, as for [`LoadErrorKind::Parse`], and has no code of its own. The error's
    /// line and column are those of the rule's `pos` key when the loader finds it in the text,
    /// and otherwise the parser's.
    #[error("{}", messages::parse_failed(.reason))]
    PosEntry {
        /// What is wrong with the entry.
        refusal: crate::PosEntryRefusal,
        /// The parser's message, which can quote the entry.
        reason: String,
    },
}

impl LoadErrorKind {
    /// The stable code of a refusal that has one of its own: a file over the size cap, a
    /// pattern that scans without a bound or uses syntax the scan check does not read, a rule
    /// whose scope does not fit its check, or a `pos` entry whose group the pattern lacks.
    #[must_use]
    pub fn code(&self) -> Option<&'static str> {
        use slopvac_messages::Catalog as _;
        match self {
            Self::TooLarge(cap) => Some(messages::file_too_large(*cap).code()),
            Self::PatternTooLong { len, limit } => {
                Some(messages::pattern_too_long(*len, *limit).code())
            }
            Self::UnboundedScan { construct, offset } => {
                Some(messages::unbounded_scan(*construct, *offset).code())
            }
            Self::UncheckedSyntax { syntax, offset } => {
                Some(messages::unchecked_syntax(*syntax, *offset).code())
            }
            Self::Scope(refusal) => Some(refusal.code()),
            Self::PosGroupUnknown { group } => Some(messages::pos_group_unknown(group).code()),
            _ => None,
        }
    }
}

/// One problem, with where it is.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct LoadError {
    /// The file.
    pub file: PathBuf,
    /// The one-based line, when it is known. A minified one-line file reports line 1 for
    /// parse errors and none for a rule.
    pub line: Option<u32>,
    /// The one-based column of a parse error, in code points, when it is known. It is set
    /// only together with `line`, and the loader keeps none for a rule.
    pub column: Option<u32>,
    /// The rule (`<category>.<rule>`), when the problem belongs to one.
    pub rule: Option<String>,
    /// What went wrong.
    pub kind: LoadErrorKind,
}

impl fmt::Display for LoadError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(f, "{}", self.file.display())?;
        if let Some(line) = self.line {
            write!(f, ":{line}")?;
            if let Some(column) = self.column {
                write!(f, ":{column}")?;
            }
        }
        f.write_str(": ")?;
        if let Some(rule) = &self.rule {
            write!(f, "{rule}: ")?;
        }
        write!(f, "{}", self.kind)
    }
}

impl std::error::Error for LoadError {}

/// Every problem found while loading, so one broken rule reports next to the others.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct LoadErrors(pub Vec<LoadError>);

impl LoadErrors {
    /// The problems, in the order found.
    #[must_use]
    pub fn errors(&self) -> &[LoadError] {
        &self.0
    }
}

impl fmt::Display for LoadErrors {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        for (i, e) in self.0.iter().enumerate() {
            if i > 0 {
                f.write_str("\n")?;
            }
            write!(f, "{e}")?;
        }
        Ok(())
    }
}

impl std::error::Error for LoadErrors {}

impl From<LoadError> for LoadErrors {
    fn from(e: LoadError) -> Self {
        Self(vec![e])
    }
}
