//! Core types shared by every slopvac crate.
//!
//! The shapes match `schemas/v3`. Positions follow `docs/contract/positions.md`: a
//! [`Span`] of byte offsets is the only stored position, and [`SourceIndex`] derives
//! line and column from it.
#![allow(
    clippy::expect_used,
    reason = "TEMPORARY: burn-down in slopvac-8l4.3.50"
)]

mod edit;
mod ids;
mod messages;
mod notice;
mod notice_data;
mod origin;
mod report;
mod reserved;
mod schema;
mod source;
mod span;
mod values;
mod whole;

pub use edit::{Edit, EditError, apply_edits};
pub use ids::{
    ApiVersion, CategoryName, ContextTag, Contexts, DuplicateContext, IdError, PluginId,
    RENAMED_RULES, RuleId, SchemaVersion, Severity, is_slug, renamed_rule,
    renamed_rule_allow_reasons,
};
pub use messages::{error_entries, message_entries, phrase_entries};
pub use notice::{NoticeError, NoticeMessage, Result as NoticeResult};
pub use notice_data::{
    AuthorSource, BudgetNoticeData, DiagramUncheckedNoticeData, InputFormat,
    InputUnsupportedNoticeData, ItemLocation, ItemRole, ModelMismatchNoticeData,
    ModelSameNoticeData, NoticeData, PathBudgetNoticeData, PluginContentKind,
    PluginContentNotAppliedNoticeData, PluginEnvNestedIgnoredNoticeData,
    PluginSettingIgnoredNoticeData, RenamedRuleNoticeData, RequestedSource, ReviewerSource,
    RulesNoticeData, TermsNoticeData, UnknownRuleNoticeData, UnsupportedNoticeData,
};
pub use origin::{
    Origin, OriginError, OriginKind, OriginLabel, OriginLocator, Result as OriginResult, SegmentId,
    SegmentRange,
};
pub use report::{
    AiRegister, AiRegisterSummary, AiSignal, CategoryScore, CategorySummary, ConfigLayer,
    ConfigSource, Document, Extent, Finding, FindingError, Fix, FixError, Gate, GateError,
    GenreReason, GenreResult, GenreSource, Notice, NoticeLevel, PluginScore, PluginScoreStatus,
    Report, RuleProvenance, RunSummary,
};
pub use reserved::{
    ExternalPluginId, FIRST_PARTY_NAMESPACE, RESERVED_ID, RESERVED_NAMESPACES,
    is_reserved_namespace, plugin_id_pattern,
};
pub use schema::{
    KEBAB, SLUG, absent_not_null, id as schema_id, if_then, number_at_most,
    settings as schema_settings, x_extensions,
};
#[cfg(feature = "test-counters")]
#[doc(hidden)]
pub use source::column_bytes_counted;
#[cfg(feature = "test-counters")]
#[doc(hidden)]
pub use source::indexes_built;
pub use source::{BomMode, ColumnUnit, PositionEncoding, SourceIndex};
pub use span::{LineCol, LineColError, PositionError, Span, SpanError};
pub use values::{
    CategoryId, Density, GenreId, GenreRef, KebabName, MIN_WORDS_FOR_DENSITY, NonEmptyString,
    Score, ValueError, density_measured,
};
