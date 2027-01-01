//! Rule definitions and rule loading.
//!
//! A plugin ships category files (`json`, `yaml`, `yml` or `toml`) in the v3 shape that
//! `schemas/v3/category.schema.json` describes. [`RuleSet::load_dir`] reads them, compiles
//! every lexical rule with PCRE2 through `slopvac-text`, and checks each rule's examples.
//! The engine then iterates [`RuleSet::rules`], [`RuleSet::rules_of_kind`] or
//! [`RuleSet::rules_in_scope`] and calls [`LoadedRule::find_all`].
//!
//! The types in [`Rule`] and [`Category`] reject what the schemas reject. The JSON Schemas
//! the types generate come from [`rule_schema`], [`rule_file_schema`] and [`category_schema`].
#![allow(
    clippy::allow_attributes_without_reason,
    clippy::expect_used,
    reason = "TEMPORARY: burn-down in slopvac-8l4.3.50"
)]

mod error;
mod ext;
mod matcher;
mod messages;
mod model;
mod parse_error;
mod pos;
mod ruleset;
mod scan_cost;
mod schema;
mod scope;

pub use error::{LoadError, LoadErrorKind, LoadErrors, PluginBudget};
pub use ext::{UniqueVec, ValueError};
pub use matcher::{CompileError, CompileOptions, LexicalMatcher};
pub use messages::message_entries;
pub use model::*;
pub use pos::{
    GroupName, PennTag, PosCandidate, PosCondition, PosEntryRefusal, PosNeighbour, PosTest,
};
pub use ruleset::{
    BudgetHit, CompileBudget, LoadedCategory, LoadedRule, MAX_AUTHORED_PATTERN_BYTES,
    MAX_PLUGIN_BYTES, MAX_PLUGIN_ENTRIES, MAX_PLUGIN_FILES, MAX_RULE_ENTRIES, MAX_RULE_FILE_BYTES,
    RuleSet, count_rules,
};
pub use scan_cost::{ScanConstruct, UncheckedSyntax};
pub use schema::{category_schema, rule_file_schema, rule_schema, schema_generator};
pub use scope::{LabelField, ScopeRefusal};
/// The capture-group reads of this thread's searches, for tests that bound them.
#[cfg(feature = "test-support")]
#[doc(hidden)]
pub use slopvac_text::group_reads;
