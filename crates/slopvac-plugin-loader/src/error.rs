//! Why a plugin failed to load.

use crate::problem::{ArtifactFault, RuleProblem, render_problems};
use crate::{ManifestError, NameError, RegistryError, SourceError};

/// A location suffix when line and column are known, else nothing.
fn at(line: Option<usize>, column: Option<usize>) -> String {
    match (line, column) {
        (Some(line), Some(column)) => format!(" (line {line}, column {column})"),
        _ => String::new(),
    }
}

impl From<slopvac_rules::BudgetHit> for PluginLoadError {
    fn from(hit: slopvac_rules::BudgetHit) -> Self {
        Self::Budget {
            budget: hit.budget,
            limit: hit.limit,
            plugin: None,
            tree: None,
        }
    }
}

/// Where in a plugin tree a load crossed a budget: the tree directory, or a file under it.
///
/// It is for the caller, which redacts it before it leaves the process (policies.md, section
/// 1.7): no message names it, and `Debug` shows no path.
#[derive(Clone, PartialEq, Eq)]
pub struct TreePath(std::path::PathBuf);

impl TreePath {
    /// The tree at `dir`.
    #[must_use]
    pub fn new(dir: impl Into<std::path::PathBuf>) -> Self {
        Self(dir.into())
    }

    /// The directory, as the load found it. Redact it before it leaves the process.
    #[must_use]
    pub fn as_path(&self) -> &std::path::Path {
        &self.0
    }
}

impl std::fmt::Debug for TreePath {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str("TreePath(..)")
    }
}

impl PluginLoadError {
    /// The budget this refusal crossed and its limit, which are the `data.budget` and
    /// `data.limit` of a `rules-budget-exceeded` report. `None` for any other error.
    #[must_use]
    pub const fn budget(&self) -> Option<(slopvac_rules::PluginBudget, u64)> {
        match self {
            Self::Budget { budget, limit, .. } => Some((*budget, *limit)),
            _ => None,
        }
    }

    /// The id of the plugin whose load crossed the budget, when the refusal names one.
    /// `None` for any other error, and for a budget crossed before the manifest was read.
    #[must_use]
    pub fn budget_plugin(&self) -> Option<&str> {
        match self {
            Self::Budget { plugin, .. } => plugin.as_deref(),
            _ => None,
        }
    }

    /// Where in a plugin tree the load crossed the budget: the tree directory, or for
    /// `rule-entries` the rule file under it. A synced plugin's load always names it. A caller
    /// shows it as the `data.path` of a `rules-budget-exceeded` report, redacted. `None` for any
    /// other error and for a plugin that no tree holds, such as the embedded core, except that a
    /// `rule-entries` refusal there keeps its rule file relative to the plugin.
    #[must_use]
    pub fn tree(&self) -> Option<&std::path::Path> {
        match self {
            Self::Budget { tree, .. } => tree.as_ref().map(TreePath::as_path),
            _ => None,
        }
    }

    /// Name `plugin` in a budget refusal that does not name one yet.
    #[must_use]
    pub(crate) fn in_plugin(self, plugin: &slopvac_model::PluginId) -> Self {
        match self {
            Self::Budget {
                budget,
                limit,
                plugin: None,
                tree,
            } => Self::Budget {
                budget,
                limit,
                plugin: Some(plugin.to_string()),
                tree,
            },
            other => other,
        }
    }

    /// Name `plugin`, when the refusal names none yet, and `dir`, the tree its load read, in a
    /// budget refusal. A refusal that already holds a file inside the tree keeps that file,
    /// now under `dir`.
    #[must_use]
    pub(crate) fn in_tree(self, plugin: &str, dir: &std::path::Path) -> Self {
        match self {
            Self::Budget {
                budget,
                limit,
                plugin: named,
                tree,
            } => Self::Budget {
                budget,
                limit,
                plugin: Some(named.unwrap_or_else(|| plugin.to_owned())),
                tree: Some(TreePath::new(match tree {
                    Some(file) => dir.join(file.as_path()),
                    None => dir.to_path_buf(),
                })),
            },
            other => other,
        }
    }

    /// Keep `file`, a path inside the plugin, as the place a budget refusal tripped: the rule file
    /// of a `rule-entries` refusal.
    #[must_use]
    pub(crate) fn at_file(self, file: &std::path::Path) -> Self {
        match self {
            Self::Budget {
                budget,
                limit,
                plugin,
                ..
            } => Self::Budget {
                budget,
                limit,
                plugin,
                tree: Some(TreePath::new(file)),
            },
            other => other,
        }
    }

    /// The stable code of this error, for the variants that have one. A wrapped error reports
    /// its own code, and a rules error the code of its first problem
    /// ([`crate::RuleFault::code`]), or none when that problem has none. The code names no
    /// file text.
    #[must_use]
    pub fn code(&self) -> Option<&'static str> {
        use crate::messages::code_of;
        match self {
            Self::Source(e) => e.code(),
            Self::Registry(e) => e.code(),
            Self::Budget { budget, .. } => Some(budget.code()),
            Self::Rules { problems } => problems.first().and_then(|p| p.fault.code()),
            Self::TaggerPatternTooLong { len, max, .. } => Some(
                slopvac_context::Error::PatternTooLong {
                    len: *len,
                    max: *max,
                }
                .code(),
            ),
            Self::RuleIdCollision { .. } => Some(code_of!(RuleIdCollision { plugin, rule })),
            Self::PresetParentForeign { .. } => {
                Some(code_of!(PresetParentForeign { plugin, path }))
            }
            Self::TaggerCollision { .. } => Some(code_of!(TaggerCollision { plugin, tagger })),
            Self::Style { code, .. } => Some(code),
            Self::GlobTooComplex => Some(code_of!(GlobTooComplex {
                depth,
                alternatives,
                bytes
            })),
            _ => None,
        }
    }
}

/// Why a plugin failed to load. Text from plugin files reaches `Display` only through
/// `slopvac_sanitize::line`.
#[derive(Debug, thiserror::Error)]
#[non_exhaustive]
pub enum PluginLoadError {
    /// A plugin file could not be read.
    #[error(transparent)]
    Source(#[from] SourceError),
    /// The manifest breaks the contract.
    #[error(transparent)]
    Manifest(#[from] ManifestError),
    /// The core plugin's manifest names another id.
    #[error("the core plugin's manifest must have the id `core`")]
    NotCore,
    /// The binary's own version is not valid semver.
    #[error("the binary's version is not valid semver")]
    BinaryVersion,
    /// A plugin other than the built-in core uses the reserved id `core`.
    #[error("the id `core` is reserved for the built-in plugin")]
    ReservedId,
    /// A `provides` entry is a glob that does not parse.
    #[error("`{}` is not a valid glob", slopvac_sanitize::line(.path))]
    Glob {
        /// The `provides` entry.
        path: String,
    },
    /// The category files do not load. The problems hold locations and fixed reasons only.
    #[error("the rules do not load: {}", slopvac_sanitize::line(&render_problems(.problems)))]
    Rules {
        /// Every problem found, in order.
        problems: Vec<RuleProblem>,
    },
    /// A genre or tagger file does not load. The file's own text never reaches the error.
    #[error("`{}` does not load: {fault}", slopvac_sanitize::line(.path))]
    Artifact {
        /// The plugin-relative path.
        path: String,
        /// What went wrong, without file text.
        fault: ArtifactFault,
    },
    /// A tagger file of a plugin holds a pattern over the pattern cap (policies, section 1.9),
    /// found while the plugin loads. The code is `tagger-pattern-too-long`, that of the context
    /// crate's refusal. The text is the plugin's file-not-loaded sentence for the file, with
    /// that refusal as the reason. It holds the two sizes and never the pattern.
    #[error("{}", crate::messages::PackMessage::FileNotLoaded {
        path: slopvac_sanitize::line(.path),
        reason: slopvac_context::Error::PatternTooLong { len: *.len, max: *.max }.to_string(),
    })]
    TaggerPatternTooLong {
        /// The plugin-relative path.
        path: String,
        /// The length of the pattern, in bytes.
        len: usize,
        /// The cap, in bytes.
        max: usize,
    },
    /// Two plugins supply the same name.
    #[error(transparent)]
    Registry(#[from] RegistryError),
    /// A genre extends itself, directly or through other genres. The error names the file of a
    /// genre on the cycle, never the genre's id.
    #[error("`{}`{}: the genre extends itself through its parents", slopvac_sanitize::line(.path), at(*.line, *.column))]
    GenreCycle {
        /// The plugin-relative file of a genre on the cycle.
        path: String,
        /// The one-based line of its `extends` key.
        line: Option<usize>,
        /// The one-based column of its `extends` key.
        column: Option<usize>,
    },
    /// A genre extends a genre that no loaded plugin supplies. The parent is not repeated.
    #[error("`{}`{}: the genre extends a genre that no loaded plugin supplies", slopvac_sanitize::line(.path), at(*.line, *.column))]
    MissingParent {
        /// The plugin-relative file of the genre.
        path: String,
        /// The one-based line of its `extends` key.
        line: Option<usize>,
        /// The one-based column of its `extends` key.
        column: Option<usize>,
    },
    /// A plugin genre's `styles` do not resolve: a style or one of its parents is one that no
    /// loaded plugin supplies or that two supply, or the parents form a cycle. No style is
    /// repeated.
    #[error("`{}`{}: the genre activates a style that does not resolve: it or a parent is missing or ambiguous, or its parents form a cycle", slopvac_sanitize::line(.path), at(*.line, *.column))]
    UnresolvedStyle {
        /// The plugin-relative file of the genre.
        path: String,
        /// The one-based line of its `styles` key.
        line: Option<usize>,
        /// The one-based column of its `styles` key.
        column: Option<usize>,
    },
    /// A `provides` glob is over the limits of the loader (X3).
    #[error(
        "{}",
        crate::messages::glob_too_complex(
            crate::GLOB_MAX_DEPTH,
            crate::GLOB_MAX_ALTERNATIVES,
            crate::GLOB_MAX_BYTES
        )
    )]
    GlobTooComplex,
    /// A plugin supplies a rule whose id an earlier plugin supplies already. The engine keys
    /// scoring by the local id, so a merge would change the earlier plugin's metadata. The load
    /// refuses the plugin whole.
    #[error("{}", crate::messages::PackMessage::RuleIdCollision {
        plugin: slopvac_sanitize::line(.plugin),
        rule: slopvac_sanitize::line(.rule),
    })]
    RuleIdCollision {
        /// The plugin id.
        plugin: String,
        /// The colliding id without the plugin part: `<category>.<rule>`.
        rule: String,
    },
    /// A plugin genre or style extends a genre or style that another plugin or the core supplies,
    /// or a plugin genre activates such a style.
    /// The parent's settings would apply in the plugin's name, past the rule that a plugin's
    /// preset sets only its own plugin's keys (threat-model.md, X6). The message names the plugin
    /// and the file, never the parent. The load refuses the plugin whole.
    #[error("{}", crate::messages::PackMessage::PresetParentForeign {
        plugin: slopvac_sanitize::line(.plugin),
        path: slopvac_sanitize::line(.path),
    })]
    PresetParentForeign {
        /// The plugin id.
        plugin: String,
        /// The genre or style file, relative to the plugin root.
        path: String,
    },
    /// A plugin tagger takes the id of a core, built-in or earlier plugin tagger, or sets a
    /// context tag that the core, a built-in genre or `reserved` sets. A synced plugin may add
    /// tags and taggers, never stand in for the core's. The message names the plugin and the
    /// tagger id and never a pattern (policies.md, section 1.7). The load refuses the plugin
    /// whole.
    #[error("{}", crate::messages::PackMessage::TaggerCollision {
        plugin: slopvac_sanitize::line(.plugin),
        tagger: slopvac_sanitize::line(.tagger),
    })]
    TaggerCollision {
        /// The plugin id.
        plugin: String,
        /// The id of the refused tagger, as its file states it.
        tagger: String,
    },
    /// A plugin style does not load as a plugin style: its TOML is malformed, it breaks the
    /// style schema, or it sets a core-only key such as `genre_settings`. The code is the config
    /// code of the first problem, such as `config-unknown-key`. The message names the plugin and
    /// the file and holds no file text. The load refuses the plugin whole.
    #[error("{}", crate::messages::PackMessage::StyleRefused {
        plugin: slopvac_sanitize::line(.plugin),
        path: slopvac_sanitize::line(.path),
    })]
    Style {
        /// The plugin id.
        plugin: String,
        /// The style file, relative to the plugin root.
        path: String,
        /// The config code of the first problem.
        code: &'static str,
    },
    /// A plugin or the run is over a budget (X3). The code is `rules-budget-exceeded`, with
    /// `data.budget` the name of the budget (`plugin-files`, `plugin-bytes`, `plugin-run-bytes`,
    /// `plugin-run-rules` or `plugin-run-pattern-bytes`) and `data.limit` the limit.
    #[error("{}", .budget.message(*.limit))]
    Budget {
        /// The budget that was crossed.
        budget: slopvac_rules::PluginBudget,
        /// Its limit, in the unit of the budget.
        limit: u64,
        /// The id of the plugin whose load crossed it, when known.
        plugin: Option<String>,
        /// Where in a plugin tree the load crossed it (see [`PluginLoadError::tree`]). No message
        /// names it.
        tree: Option<TreePath>,
    },
    /// An artifact name is not valid.
    #[error(transparent)]
    Name(#[from] NameError),
}
