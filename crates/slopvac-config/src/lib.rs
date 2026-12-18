//! Configuration loading and resolution.
//!
//! The crate parses `slopvac.toml` and front matter into a tree where every key
//! and value keeps its byte span, validates that tree against the v3 schemas,
//! merges the layers for one file with per-value provenance, and renders
//! failures as coded diagnostics.
#![allow(
    clippy::allow_attributes_without_reason,
    reason = "TEMPORARY: burn-down in slopvac-8l4.2.32"
)]

mod contain;
pub mod diag;
pub mod directives;
pub mod discover;
pub mod error;
pub mod files;
pub mod flatten;
pub mod frontmatter;
mod level;
pub mod load;
mod messages;
pub mod presets;
mod read;
mod renamed_rule;
pub mod resolve;
pub mod schema;
pub mod source;
pub mod tree;
mod unknown_rule;
pub mod validate;
pub mod version;
mod wire;

pub use contain::panic_is_contained;
pub use diag::{BudgetData, Code, ConfigBudget, Diagnostic, SourceFile, render};
pub use discover::Discovery;
pub use error::{ConfigError, Rejected};
pub use files::{FilesError, FilesMatcher};
pub use flatten::rename_rules;
pub use level::Level;
pub use load::{
    LoadedConfig, ReadExtended, check_text, load, load_labeled, load_text, load_text_reading,
};
pub use messages::{
    config_size_message, document_size_message, error_entries, help_migrate, phrase_entries,
    text_entries,
};
pub use presets::{PackFile, PresetFailure, Presets};
pub use read::{
    MAX_CONFIG_BYTES, MAX_DOCUMENT_BYTES, MAX_EXTENDS_APPLIED_BYTES, MAX_EXTENDS_BYTES,
    MAX_EXTENDS_DEPTH, MAX_EXTENDS_FILES, MAX_FILE_BLOCKS, MAX_INDEX_EXTRA,
};
pub use renamed_rule::{RenamedRule, renamed_rules};
pub use resolve::{
    ConfigLevel, Contribution, Explained, GroupedKey, Inputs, LevelFrom, Resolved, ResolvedLevel,
    core_defaults, describe, render_explain,
};
pub use schema::{validate_config, validate_frontmatter, validate_plugin_style, validate_style};
pub use slopvac_model::{ConfigLayer, ConfigSource, Severity};
pub use source::{
    Renamed, Setting, bare_source, foreign_path_key, layer_name, located_source, qualify_path,
};
pub use unknown_rule::{UnknownRule, unknown_rules};
pub use wire::{MinString, config_schema, frontmatter_schema, style_schema};

/// The spellings of [`Level::ALL`], in the same order: `error`, `warning`, `suggestion` and
/// `off`. It follows the `Level` declaration, and the config reader and the `RuleLevel`
/// definition in the schemas read the same list.
pub const RULE_LEVELS: &[&str] = level::NAMES;

/// The category density budget that clears a budget a lower layer set. This is the one source
/// for the config and style readers and for the budget definition in the schemas.
pub const BUDGET_NONE: &str = schema::BUDGET_NONE;

/// The default of a style's `genre_settings`: the genre chain adds its settings. The style
/// reader and the `default` keyword of the style schema both read this constant.
pub const DEFAULT_GENRE_SETTINGS: bool = schema::DEFAULT_GENRE_SETTINGS;

/// The spelling target when no layer sets `locale`: `en-US`. The engine's default locale and
/// the `default` keyword of the `Locale` definition in the schemas both read this constant.
pub const DEFAULT_LOCALE: &str = schema::DEFAULT_LOCALE;

/// The default of `guidance.level`.
pub const DEFAULT_GUIDANCE_LEVEL: &str = schema::DEFAULT_GUIDANCE_LEVEL;
/// The default of `guidance.write`.
pub const DEFAULT_GUIDANCE_WRITE: &str = schema::DEFAULT_GUIDANCE_WRITE;
/// The default of `guidance.review`.
pub const DEFAULT_GUIDANCE_REVIEW: &str = schema::DEFAULT_GUIDANCE_REVIEW;
/// The default of `guidance.review_depth`.
pub const DEFAULT_GUIDANCE_DEPTH: &str = schema::DEFAULT_GUIDANCE_DEPTH;
/// The default of `guidance.report`.
pub const DEFAULT_GUIDANCE_REPORT: &str = schema::DEFAULT_GUIDANCE_REPORT;

/// The least value of a density budget. It also bounds a count and a weight. The bound is
/// inclusive: the value itself is accepted. This is the one source for the config and style
/// readers and for the `minimum` keyword of the schemas.
pub const BUDGET_MINIMUM: u32 = schema::MINIMUM;

/// Whether `s` meets the length floor of [`MinString`], the `minLength` of the config, style and
/// genre schemas. This is the one length check for a string that may not be empty, for the
/// config reader and every other reader of such a string.
#[must_use]
pub fn has_min_length(s: &str) -> bool {
    schema::has_min_length(s)
}

/// Whether `s` is a `Ref` of `config.schema.json`: a style or genre name, bare or qualified as
/// `<plugin>:<name>`. This is the one check for every reader of such a name.
#[must_use]
pub fn is_ref(s: &str) -> bool {
    schema::is_ref(s)
}

/// Whether `s` is a `RuleKey` of `config.schema.json`: a rule or category name, bare or
/// qualified as `<plugin>:<id>`. This is the one check for every reader of such a name.
#[must_use]
pub fn is_rule_key(s: &str) -> bool {
    schema::is_rule_key(s)
}
