//! Safe summaries of plugin-file problems: a location and a fixed reason, never file text.

use std::fmt;

/// What is wrong with one category file or rule, in words that hold no file text.
#[derive(Debug, Clone, PartialEq, Eq, thiserror::Error)]
#[non_exhaustive]
pub enum RuleFault {
    /// The file could not be read.
    #[error("cannot read the file")]
    Read,
    /// The file is over the size limit.
    #[error("the file is over the size limit")]
    TooLarge,
    /// The plugin is over a budget.
    #[error("the plugin is over a budget")]
    Budget,
    /// The file does not parse as a category file.
    #[error("the file does not parse")]
    Parse,
    /// A table has a key that its schema does not define. The key as written is file text,
    /// so the fault leaves it out.
    #[error("{}", crate::messages::rule_key_unknown(.nearest.as_deref()))]
    UnknownKey {
        /// The valid key of that table nearest to the one written, when one is close. It is a
        /// schema name, never file text.
        nearest: Option<String>,
    },
    /// The file type is not supported.
    #[error("unsupported file type")]
    UnsupportedFormat,
    /// Two files define the same category.
    #[error("duplicate category")]
    DuplicateCategory,
    /// Two rules of a category share an id.
    #[error("duplicate rule id")]
    DuplicateRule,
    /// A pattern does not compile.
    #[error("a pattern does not compile")]
    Compile,
    /// A pattern is longer than the pattern cap. The length and the cap are not file text.
    #[error("{}", slopvac_rules::LoadErrorKind::PatternTooLong { len: *.len, limit: *.limit })]
    PatternTooLong {
        /// The pattern length as written, in UTF-8 bytes.
        len: usize,
        /// The limit in bytes.
        limit: usize,
    },
    /// A pattern repeats one item without a short bound inside a possessive quantifier, an
    /// atomic group or a lookaround, so one match could take time quadratic in the text. The
    /// construct and the byte offset are not file text.
    #[error("{}", slopvac_rules::LoadErrorKind::UnboundedScan { construct: *.construct, offset: *.offset })]
    UnboundedScan {
        /// The construct that holds the repeat.
        construct: slopvac_rules::ScanConstruct,
        /// Byte offset of the construct in the authored pattern.
        offset: usize,
    },
    /// A pattern uses syntax that the check for unbounded scans does not model: the `x` or `U`
    /// option, or a subroutine call or recursion. The syntax and the byte offset are not file
    /// text.
    #[error("{}", slopvac_rules::LoadErrorKind::UncheckedSyntax { syntax: *.syntax, offset: *.offset })]
    UncheckedSyntax {
        /// The syntax the check does not model.
        syntax: slopvac_rules::UncheckedSyntax,
        /// Byte offset of the syntax in the authored pattern.
        offset: usize,
    },
    /// A rule's scope does not fit its check, such as a diagram label check outside the
    /// `diagram-label` scope. The refusal names only a check or a field of the rule schema,
    /// never file text.
    #[error("{}", slopvac_rules::LoadErrorKind::Scope(*.refusal))]
    Scope {
        /// Why the loader refused the rule.
        refusal: slopvac_rules::ScopeRefusal,
    },
    /// A problem in the embedded core plugin, in the rules loader's own words: the rule id and
    /// the cause, such as the compiler's message and its remedy for an old linked PCRE2. The
    /// core is the binary's own data, so its text may be shown; a plugin's never is.
    #[error("{detail}")]
    Core {
        /// The rule (`<category>.<rule>`), when the problem has one, and the loader's cause.
        detail: String,
        /// The loader's stable code for the cause, when it has one.
        code: Option<&'static str>,
    },
    /// A `bad` example does not match its rule.
    #[error("example {index}: the bad text does not match the rule")]
    BadExample {
        /// Zero-based example index.
        index: usize,
    },
    /// A `good` example matches its rule.
    #[error("example {index}: the good text matches the rule")]
    GoodExample {
        /// Zero-based example index.
        index: usize,
    },
    /// Matching hit a limit.
    #[error("matching hit a limit")]
    Match,
    /// A rule sets `pos`, which a later extension API than the manifest declares added. The
    /// two versions are not file text.
    #[error("{}", crate::messages::PackMessage::PosNeedsApi { declared: *.declared, needed: *.needed })]
    PosNeedsApi {
        /// The `slopvac_api` of the manifest.
        declared: u32,
        /// The API that added `pos` ([`slopvac_model::ApiVersion::POS`]).
        needed: u32,
    },
    /// A rule's `pos` entry names a group that its pattern does not define exactly once. The
    /// group name is file text, so the fault leaves it out. Its stable code is
    /// `rules-pos-group-unknown`.
    #[error("{}", crate::messages::PackMessage::RulePosGroupUnknown)]
    PosGroupUnknown,
    /// A rule's `pos` entry breaks the schema of an entry. The entry is file text, so the fault
    /// names only what is wrong with it.
    #[error("{}", crate::messages::rule_pos_entry(*.refusal).map_or_else(|| RuleFault::Parse.to_string(), |m| m.to_string()))]
    PosEntry {
        /// What is wrong with the entry.
        refusal: slopvac_rules::PosEntryRefusal,
    },
}

impl RuleFault {
    /// The stable code of a fault that has one of its own: a pattern the scan check refuses
    /// (`rules-pattern-too-long`, `rules-pattern-unbounded-scan`, `rules-pattern-unchecked-syntax`) or a rule whose scope
    /// does not fit its check (`rules-label-check-scope` and the like), a `pos` entry whose group
    /// the pattern lacks (`rules-pos-group-unknown`), a rule that sets `pos` below the API that
    /// added it (`plugin-api-too-low`), or a core problem whose cause has one. `None` for every
    /// other fault.
    #[must_use]
    pub fn code(&self) -> Option<&'static str> {
        match self {
            Self::PatternTooLong { len, limit } => slopvac_rules::LoadErrorKind::PatternTooLong {
                len: *len,
                limit: *limit,
            }
            .code(),
            Self::UnboundedScan { construct, offset } => {
                slopvac_rules::LoadErrorKind::UnboundedScan {
                    construct: *construct,
                    offset: *offset,
                }
                .code()
            }
            Self::UncheckedSyntax { syntax, offset } => {
                slopvac_rules::LoadErrorKind::UncheckedSyntax {
                    syntax: *syntax,
                    offset: *offset,
                }
                .code()
            }
            Self::Scope { refusal } => Some(refusal.code()),
            Self::Core { code, .. } => *code,
            Self::PosNeedsApi { .. } => {
                Some(crate::messages::code_of!(PosNeedsApi { declared, needed }))
            }
            Self::PosGroupUnknown => slopvac_rules::LoadErrorKind::PosGroupUnknown {
                group: String::new(),
            }
            .code(),
            _ => None,
        }
    }
}

impl From<&slopvac_rules::LoadErrorKind> for RuleFault {
    fn from(kind: &slopvac_rules::LoadErrorKind) -> Self {
        use slopvac_rules::LoadErrorKind as K;
        match kind {
            K::Read(_) => Self::Read,
            K::TooLarge(_) => Self::TooLarge,
            K::BudgetExceeded { .. } => Self::Budget,
            K::UnsupportedFormat => Self::UnsupportedFormat,
            K::DuplicateCategory(_) => Self::DuplicateCategory,
            K::DuplicateRule(_) => Self::DuplicateRule,
            K::Compile(_) => Self::Compile,
            K::PatternTooLong { len, limit } => Self::PatternTooLong {
                len: *len,
                limit: *limit,
            },
            K::UnboundedScan { construct, offset } => Self::UnboundedScan {
                construct: *construct,
                offset: *offset,
            },
            K::UncheckedSyntax { syntax, offset } => Self::UncheckedSyntax {
                syntax: *syntax,
                offset: *offset,
            },
            K::BadExampleDoesNotMatch { index, .. } => Self::BadExample { index: *index },
            K::GoodExampleMatches { index, .. } => Self::GoodExample { index: *index },
            K::Match(_) => Self::Match,
            K::Scope(refusal) => Self::Scope { refusal: *refusal },
            K::UnknownKey { nearest, .. } => Self::UnknownKey {
                nearest: nearest.clone().filter(|n| is_schema_name(n)),
            },
            K::PosGroupUnknown { .. } => Self::PosGroupUnknown,
            K::PosEntry { refusal, .. } if crate::messages::rule_pos_entry(*refusal).is_some() => {
                Self::PosEntry { refusal: *refusal }
            }
            _ => Self::Parse,
        }
    }
}

/// Whether `name` has the shape of a schema member name: lowercase ASCII letters, digits and
/// underscores. The loader takes the nearest key from the parser's list of expected names, so
/// this keeps any other text out of the fault.
fn is_schema_name(name: &str) -> bool {
    !name.is_empty()
        && name
            .bytes()
            .all(|b| b.is_ascii_lowercase() || b.is_ascii_digit() || b == b'_')
}

/// One problem in a category file: where, and a fixed reason.
#[derive(Debug, Clone, PartialEq, Eq)]
#[non_exhaustive]
pub struct RuleProblem {
    /// The plugin-relative file.
    pub file: String,
    /// The one-based line, when known.
    pub line: Option<u32>,
    /// The one-based column in code points, when known, and only together with `line`.
    pub column: Option<u32>,
    /// What is wrong.
    pub fault: RuleFault,
}

impl RuleProblem {
    /// A problem at `file` and `line`.
    #[must_use]
    pub fn new(file: impl Into<String>, line: Option<u32>, fault: RuleFault) -> Self {
        Self {
            file: file.into(),
            line,
            column: None,
            fault,
        }
    }

    /// The same problem at `column` of its line. A problem without a line keeps no column.
    #[must_use]
    pub fn with_column(mut self, column: Option<u32>) -> Self {
        self.column = column.filter(|_| self.line.is_some());
        self
    }
}

impl fmt::Display for RuleProblem {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(f, "{}", self.file)?;
        if let Some(line) = self.line {
            write!(f, ":{line}")?;
            if let Some(column) = self.column {
                write!(f, ":{column}")?;
            }
        }
        write!(f, ": {}", self.fault)
    }
}

pub(crate) fn render_problems(problems: &[RuleProblem]) -> String {
    problems
        .iter()
        .map(ToString::to_string)
        .collect::<Vec<_>>()
        .join("; ")
}

/// What is wrong with a genre or tagger file, in words that hold no file text.
#[derive(Debug, Clone, Copy, PartialEq, Eq, thiserror::Error)]
#[non_exhaustive]
pub enum ArtifactFault {
    /// The text is not well-formed YAML.
    #[error("the YAML is malformed at line {line}, column {column}")]
    Syntax {
        /// One-based line.
        line: usize,
        /// One-based column.
        column: usize,
    },
    /// The YAML does not fit the schema. The reader's own reason is dropped, because it can
    /// quote file text; its position stays.
    #[error("{}", schema_text(*.at))]
    Schema {
        /// The one-based line and column that the reader points at, when it has them.
        at: Option<(u64, u64)>,
    },
    /// A pattern does not compile or is over the size limit.
    #[error("a pattern is not valid")]
    Pattern,
    /// A glob is not valid.
    #[error("a glob is not valid")]
    Glob,
    /// The file breaks a rule that the schema states beyond field types.
    #[error("the file breaks a schema rule")]
    Invalid,
}

/// The sentence of a schema refusal, from the catalog.
fn schema_text(at: Option<(u64, u64)>) -> String {
    match at {
        Some((line, column)) => crate::messages::PackMessage::ArtifactSchemaAt { line, column },
        None => crate::messages::PackMessage::ArtifactSchema,
    }
    .to_string()
}
