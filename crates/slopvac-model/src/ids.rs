use std::fmt;

use schemars::JsonSchema;
use serde::{Deserialize, Serialize};
use thiserror::Error;

use crate::schema;

/// A malformed identifier.
#[derive(Debug, Clone, PartialEq, Eq, Error)]
#[error("{}", crate::messages::invalid_id(.kind, .value))]
pub struct IdError {
    kind: &'static str,
    value: String,
}

/// Whether `s` is a slug, the name form of a plugin, category, genre or context tag. This is the
/// one check for such a name in `slopvac-config`, `slopvac-context` and the signed namespace and
/// plugin id of `slopvac-plugins`, and the property tests in the first two hold it to the pattern
/// [`SLUG`](crate::SLUG).
#[must_use]
pub fn is_slug(s: &str) -> bool {
    let mut chars = s.chars();
    chars.next().is_some_and(|c| c.is_ascii_lowercase())
        && chars.all(|c| c.is_ascii_lowercase() || c.is_ascii_digit() || c == '-')
}

/// `^[a-z][a-z0-9]*(-[a-z0-9]+)*(?![\s\S])`.
pub(crate) fn is_kebab(s: &str) -> bool {
    let mut parts = s.split('-');
    let first_ok = parts.next().is_some_and(|p| {
        p.chars().next().is_some_and(|c| c.is_ascii_lowercase())
            && p.chars()
                .all(|c| c.is_ascii_lowercase() || c.is_ascii_digit())
    });
    first_ok
        && parts.all(|p| {
            !p.is_empty()
                && p.chars()
                    .all(|c| c.is_ascii_lowercase() || c.is_ascii_digit())
        })
}

fn is_local(s: &str) -> bool {
    let mut chars = s.chars();
    chars.next().is_some_and(|c| c.is_ascii_alphanumeric())
        && chars.all(|c| c.is_ascii_alphanumeric() || matches!(c, '.' | '_' | '-'))
}

impl IdError {
    pub(crate) fn new(kind: &'static str, value: String) -> Self {
        Self { kind, value }
    }
}

/// Identifier of a plugin: the namespace of its rules. `core` names the built-in plugin that is
/// compiled into the binary. An installed or published plugin has an `ExternalPluginId`.
#[derive(
    Debug, Clone, PartialEq, Eq, Hash, PartialOrd, Ord, Serialize, Deserialize, JsonSchema,
)]
#[serde(try_from = "String", into = "String")]
#[schemars(rename = "PluginId", with = "String", extend("pattern" = schema::SLUG))]
pub struct PluginId(String);

impl PluginId {
    /// Validate and wrap a plugin id.
    pub fn new(value: impl Into<String>) -> Result<Self, IdError> {
        let value = value.into();
        if is_slug(&value) {
            Ok(Self(value))
        } else {
            Err(IdError {
                kind: crate::messages::ModelPhrase::PluginId.as_static(),
                value,
            })
        }
    }

    /// The id as text.
    #[must_use]
    pub fn as_str(&self) -> &str {
        &self.0
    }
}

impl TryFrom<String> for PluginId {
    type Error = IdError;
    fn try_from(value: String) -> Result<Self, IdError> {
        Self::new(value)
    }
}

impl From<PluginId> for String {
    fn from(id: PluginId) -> Self {
        id.0
    }
}

impl fmt::Display for PluginId {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(&self.0)
    }
}

/// How a report names a category: the bare id for a category of the built-in plugin `core`,
/// and `<plugin>:<category>` for a category of any other plugin. Two plugins may ship the same
/// bare category id, and the qualified form keeps them apart. A `core:` prefix is refused, so
/// one category has one spelling.
#[derive(
    Debug, Clone, PartialEq, Eq, Hash, PartialOrd, Ord, Serialize, Deserialize, JsonSchema,
)]
#[non_exhaustive]
#[serde(try_from = "String", into = "String")]
#[schemars(with = "String", extend("pattern" = schema::CATEGORY_NAME))]
pub struct CategoryName(String);

impl CategoryName {
    /// Validate and wrap a category name: `<category>` or `<plugin>:<category>`, where
    /// `<plugin>` is not `core`.
    pub fn new(value: impl Into<String>) -> Result<Self, IdError> {
        let value = value.into();
        let valid = match value.split_once(':') {
            None => is_slug(&value),
            Some((plugin, category)) => {
                plugin != crate::reserved::RESERVED_ID && is_slug(plugin) && is_slug(category)
            }
        };
        if valid {
            Ok(Self(value))
        } else {
            Err(IdError::new(
                crate::messages::ModelPhrase::CategoryId.as_static(),
                value,
            ))
        }
    }

    /// The name of `category` in `plugin`: bare for `core`, qualified for any other plugin.
    #[must_use]
    pub fn of(plugin: &PluginId, category: &crate::values::CategoryId) -> Self {
        if plugin.as_str() == crate::reserved::RESERVED_ID {
            Self(category.as_str().to_owned())
        } else {
            Self(format!("{plugin}:{category}"))
        }
    }

    /// The name as text.
    #[must_use]
    pub fn as_str(&self) -> &str {
        &self.0
    }

    /// The plugin of a qualified name. `None` for a bare name, which belongs to `core`.
    #[must_use]
    pub fn plugin(&self) -> Option<&str> {
        self.0.split_once(':').map(|(plugin, _)| plugin)
    }
}

impl From<crate::values::CategoryId> for CategoryName {
    /// The bare name, which is how a report names a category of the `core` plugin.
    fn from(category: crate::values::CategoryId) -> Self {
        Self(category.into())
    }
}

impl TryFrom<String> for CategoryName {
    type Error = IdError;
    fn try_from(value: String) -> Result<Self, IdError> {
        Self::new(value)
    }
}

impl From<CategoryName> for String {
    fn from(name: CategoryName) -> Self {
        name.0
    }
}

impl fmt::Display for CategoryName {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(&self.0)
    }
}

/// Qualified rule identifier `<plugin>:<id>`. A rule from a category file has the id
/// `<category>.<rule>`, for example `core:prose-craft.acronym-periods`; a rule a plugin reports
/// may use a bare id such as `core:passive-voice`. Short names resolve in configuration only
/// where they are unambiguous; every output carries the qualified form.
#[derive(
    Debug, Clone, PartialEq, Eq, Hash, PartialOrd, Ord, Serialize, Deserialize, JsonSchema,
)]
#[serde(try_from = "String", into = "String")]
#[schemars(with = "String", extend("pattern" = schema::RULE_ID))]
pub struct RuleId(String);

impl RuleId {
    /// Validate and wrap a qualified rule id.
    pub fn new(value: impl Into<String>) -> Result<Self, IdError> {
        let value = value.into();
        match value.split_once(':') {
            Some((plugin, local)) if is_slug(plugin) && is_local(local) => Ok(Self(value)),
            _ => Err(IdError {
                kind: crate::messages::ModelPhrase::RuleId.as_static(),
                value,
            }),
        }
    }

    /// The full `<plugin>:<id>` text.
    #[must_use]
    pub fn as_str(&self) -> &str {
        &self.0
    }

    /// The plugin part.
    #[must_use]
    pub fn plugin(&self) -> &str {
        self.0.split_once(':').map_or("", |(p, _)| p)
    }

    /// The part after the colon.
    #[must_use]
    pub fn local(&self) -> &str {
        self.0.split_once(':').map_or("", |(_, l)| l)
    }

    /// The plugin part as a [`PluginId`]. `RuleId::new` checks the part with the same rule
    /// as `PluginId::new`, so this cannot fail.
    #[must_use]
    pub fn plugin_id(&self) -> PluginId {
        PluginId(self.plugin().to_owned())
    }
}

impl TryFrom<String> for RuleId {
    type Error = IdError;
    fn try_from(value: String) -> Result<Self, IdError> {
        Self::new(value)
    }
}

impl From<RuleId> for String {
    fn from(id: RuleId) -> Self {
        id.0
    }
}

impl fmt::Display for RuleId {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(&self.0)
    }
}

/// Rule ids from earlier in 3.0, each with the id that replaced it. A config, front matter, directive or
/// command line that still names the old id is read as the new one, and a notice says so. The
/// bare form of a renamed id is listed too, since a bare rule key is legal in config.
///
/// A rule merged into another one (owner rule review 2026-12-25) is read as the rule that holds
/// its check now. Its old setting then applies to that rule, so the alias is a convenience and
/// not a promise that the merged rule's level carries over: `slopvac migrate` drops a 2.x entry
/// for it as a removed rule (`docs/contract/compat/removed-rules.toml`).
pub const RENAMED_RULES: &[(&str, &str)] = &[
    (
        "core:ste-practices.word-sense-incorrect",
        "core:ste-words.word-used-outside-permitted-sense",
    ),
    (
        "ste-practices.word-sense-incorrect",
        "core:ste-words.word-used-outside-permitted-sense",
    ),
    (
        "core:ste-verbs.nominalized-action",
        "core:prose-inflation.nominalized-verb",
    ),
    (
        "ste-verbs.nominalized-action",
        "core:prose-inflation.nominalized-verb",
    ),
    (
        "core:orwell.unsupported-evaluative",
        "core:prose-inflation.slop-lexicon",
    ),
    (
        "orwell.unsupported-evaluative",
        "core:prose-inflation.slop-lexicon",
    ),
];

/// The `slopvac-allow` reasons that a merged rule accepted and the rule that holds its check now
/// does not list, per old id. A directive that names the old id may still give one of them.
const RENAMED_RULE_ALLOW_REASONS: &[(&str, &[&str])] = &[
    (
        "core:ste-verbs.nominalized-action",
        &["api-name", "code-span"],
    ),
    (
        "core:orwell.unsupported-evaluative",
        &["quantified", "defined-term-of-art", "identifier"],
    ),
];

/// The allow reasons that only the old id `old` accepts, none for another id.
#[must_use]
pub fn renamed_rule_allow_reasons(old: &str) -> &'static [&'static str] {
    RENAMED_RULE_ALLOW_REASONS
        .iter()
        .find_map(|(id, reasons)| (*id == old).then_some(*reasons))
        .unwrap_or_default()
}

/// The id that replaced `key`, or `None` when `key` is not an old id.
#[must_use]
pub fn renamed_rule(key: &str) -> Option<&'static str> {
    RENAMED_RULES
        .iter()
        .find_map(|(old, new)| (*old == key).then_some(*new))
}

/// Finding severity. Excludes off: 2.x config accepts off to disable a rule, so off belongs
/// to config, not to findings.
#[derive(
    Debug, Clone, Copy, PartialEq, Eq, Hash, PartialOrd, Ord, Serialize, Deserialize, JsonSchema,
)]
#[serde(rename_all = "lowercase")]
pub enum Severity {
    /// Lowest severity.
    Suggestion,
    /// Gating warning.
    Warning,
    /// Gating error.
    Error,
}

/// Text-context label such as prose or code.
#[derive(
    Debug, Clone, PartialEq, Eq, Hash, PartialOrd, Ord, Serialize, Deserialize, JsonSchema,
)]
#[serde(try_from = "String", into = "String")]
#[schemars(with = "String", extend("pattern" = schema::SLUG))]
pub struct ContextTag(String);

impl ContextTag {
    /// Validate and wrap a context tag.
    pub fn new(value: impl Into<String>) -> Result<Self, IdError> {
        let value = value.into();
        if is_slug(&value) {
            Ok(Self(value))
        } else {
            Err(IdError {
                kind: crate::messages::ModelPhrase::ContextTag.as_static(),
                value,
            })
        }
    }

    /// The tag as text.
    #[must_use]
    pub fn as_str(&self) -> &str {
        &self.0
    }
}

impl TryFrom<String> for ContextTag {
    type Error = IdError;
    fn try_from(value: String) -> Result<Self, IdError> {
        Self::new(value)
    }
}

impl From<ContextTag> for String {
    fn from(tag: ContextTag) -> Self {
        tag.0
    }
}

/// The root artifact `schema_version`. It is always 3.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub struct SchemaVersion;

impl SchemaVersion {
    /// The one `schema_version` this build reads and writes.
    pub const VALUE: u8 = 3;
}

impl Serialize for SchemaVersion {
    fn serialize<S: serde::Serializer>(&self, serializer: S) -> Result<S::Ok, S::Error> {
        serializer.serialize_u8(Self::VALUE)
    }
}

impl<'de> Deserialize<'de> for SchemaVersion {
    fn deserialize<D: serde::Deserializer<'de>>(deserializer: D) -> Result<Self, D::Error> {
        let n: u64 = crate::whole::whole(deserializer)?;
        if n == u64::from(Self::VALUE) {
            Ok(Self)
        } else {
            Err(serde::de::Error::custom(
                crate::messages::ModelText::SchemaVersion {
                    expected: Self::VALUE.to_string(),
                    actual: n.to_string(),
                },
            ))
        }
    }
}

impl JsonSchema for SchemaVersion {
    fn schema_name() -> std::borrow::Cow<'static, str> {
        "SchemaVersion".into()
    }

    fn json_schema(_: &mut schemars::SchemaGenerator) -> schemars::Schema {
        schemars::json_schema!({
            "description": crate::messages::ModelPhrase::SchemaVersionDescription.as_static(),
            "const": SchemaVersion::VALUE,
        })
    }
}

/// Plugin API version, separate from `schema_version`.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, PartialOrd, Ord, Serialize, JsonSchema)]
#[serde(into = "u32")]
#[schemars(with = "u32", extend("minimum" = 1, "maximum" = ApiVersion::MAX))]
pub struct ApiVersion(u32);

impl<'de> Deserialize<'de> for ApiVersion {
    fn deserialize<D: serde::Deserializer<'de>>(deserializer: D) -> Result<Self, D::Error> {
        Self::new(crate::whole::whole(deserializer)?).map_err(serde::de::Error::custom)
    }
}

impl ApiVersion {
    /// The `slopvac_api` values this build supports.
    pub const SUPPORTED: [u32; 2] = [1, 2];

    /// The extension API that added the `pos` list of a pattern rule. A plugin whose rules set
    /// `pos` declares this `slopvac_api` or a later one.
    pub const POS: u32 = 2;

    /// The largest `slopvac_api` any reader accepts: the manifest, the lock and the index.
    pub const MAX: u32 = u32::MAX;

    /// Wrap a version, rejecting zero.
    pub fn new(value: u32) -> Result<Self, IdError> {
        if value >= 1 {
            Ok(Self(value))
        } else {
            Err(IdError {
                kind: crate::messages::ModelPhrase::ApiVersion.as_static(),
                value: value.to_string(),
            })
        }
    }

    /// The number.
    #[must_use]
    pub const fn get(self) -> u32 {
        self.0
    }

    /// The highest of the [`SUPPORTED`](Self::SUPPORTED) versions: the extension API this build
    /// implements. A plugin or lock entry that targets a higher one is refused.
    #[must_use]
    pub fn highest_supported() -> Self {
        Self(Self::SUPPORTED.into_iter().fold(1, u32::max))
    }
}

impl TryFrom<u32> for ApiVersion {
    type Error = IdError;
    fn try_from(value: u32) -> Result<Self, IdError> {
        Self::new(value)
    }
}

impl From<ApiVersion> for u32 {
    fn from(v: ApiVersion) -> Self {
        v.0
    }
}
/// Text contexts a match or document sits in. Each tag appears once.
#[derive(Debug, Clone, PartialEq, Eq, Default, Serialize, Deserialize)]
#[serde(try_from = "Vec<ContextTag>", into = "Vec<ContextTag>")]
pub struct Contexts(Vec<ContextTag>);

/// A context tag listed twice.
#[derive(Debug, Clone, PartialEq, Eq, Error)]
#[error("{}", crate::messages::duplicate_context(.0))]
pub struct DuplicateContext(String);

impl Contexts {
    /// Wrap a tag list, rejecting duplicates. Order is kept.
    pub fn new(tags: Vec<ContextTag>) -> Result<Self, DuplicateContext> {
        for (i, tag) in tags.iter().enumerate() {
            if tags[..i].contains(tag) {
                return Err(DuplicateContext(tag.as_str().to_owned()));
            }
        }
        Ok(Self(tags))
    }

    /// The tags in order.
    #[must_use]
    pub fn as_slice(&self) -> &[ContextTag] {
        &self.0
    }
}

impl std::ops::Deref for Contexts {
    type Target = [ContextTag];
    fn deref(&self) -> &[ContextTag] {
        &self.0
    }
}

impl TryFrom<Vec<ContextTag>> for Contexts {
    type Error = DuplicateContext;
    fn try_from(tags: Vec<ContextTag>) -> Result<Self, DuplicateContext> {
        Self::new(tags)
    }
}

impl From<Contexts> for Vec<ContextTag> {
    fn from(contexts: Contexts) -> Self {
        contexts.0
    }
}

impl JsonSchema for Contexts {
    fn schema_name() -> std::borrow::Cow<'static, str> {
        "Contexts".into()
    }

    fn inline_schema() -> bool {
        true
    }

    fn json_schema(generator: &mut schemars::SchemaGenerator) -> schemars::Schema {
        let item = generator.subschema_for::<ContextTag>();
        schemars::json_schema!({ "type": "array", "items": item, "uniqueItems": true })
    }
}

#[cfg(test)]
mod tests {
    use super::{ApiVersion, RENAMED_RULES, RuleId, renamed_rule};

    #[test]
    fn every_renamed_rule_points_at_a_qualified_rule_id() {
        for (old, new) in RENAMED_RULES {
            assert!(RuleId::new(*new).is_ok(), "{new}");
            assert_ne!(old, new);
            assert_eq!(renamed_rule(old), Some(*new));
        }
    }

    #[test]
    fn the_removed_spelling_ids_are_not_renamed() {
        for key in [
            "core:ste-words.spelling",
            "ste-words.spelling",
            "core:spelling.locale-variant",
        ] {
            assert_eq!(renamed_rule(key), None, "{key}");
        }
    }

    #[test]
    fn the_highest_supported_api_is_supported_and_no_supported_api_is_higher() {
        let host = ApiVersion::highest_supported().get();

        assert!(ApiVersion::SUPPORTED.contains(&host), "{host}");
        assert!(ApiVersion::SUPPORTED.iter().all(|v| *v <= host), "{host}");
    }
}
