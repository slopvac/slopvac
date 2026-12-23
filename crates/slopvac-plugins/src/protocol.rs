//! Wire types for the lifecycle messages and the declaration.
//!
//! Shapes follow `schemas/v3/plugin-protocol.schema.json`. Unknown fields are
//! ignored in every message (plugin-protocol.md section 9).

use crate::messages::host::HostPhrase;
use schemars::JsonSchema;
use serde::{Deserialize, Serialize};

mod requests;
pub(crate) mod schema;
pub(crate) mod text;

pub use schema::ProtocolMessage;
use schema::{
    FeatureNameSchema, ProtocolVersion, UniqueItems, bare_entry, bare_fields, network_note,
};

pub(crate) use requests::{
    BinaryDocument, BinaryExtractParams, CancelParams, CompleteParams, ExtractParams, FixParams,
    HostCapabilities, HostInfo, HostLimits, InitializeParams, InitializedParams, Notification,
    RecipeParams, RenderParams, Request, RequestId, ScoreParams, TagParams, encode_capped,
    request_len, request_len_as,
};

/// Highest protocol version the host speaks.
pub const PROTOCOL_VERSION: u32 = 1;
/// Lowest protocol version the host speaks.
pub const MIN_PROTOCOL_VERSION: u32 = 1;
/// The one registered v1 feature.
pub const FEATURE_DOCUMENT_PATH: &str = "document-path";

/// The lifecycle method names the host sends. Hook methods come from [`HookKind::method`].
pub(crate) mod method {
    /// The first request.
    pub(crate) const INITIALIZE: &str = "initialize";
    /// The notification that ends the handshake.
    pub(crate) const INITIALIZED: &str = "initialized";
    /// The request that starts the shutdown.
    pub(crate) const SHUTDOWN: &str = "shutdown";
    /// The notification that tells the plugin to leave.
    pub(crate) const EXIT: &str = "exit";
    /// The notification that withdraws a request.
    pub(crate) const CANCEL_REQUEST: &str = "$/cancelRequest";
    /// The tagger hook.
    pub(crate) const TAGGER_TAG: &str = "tagger/tag";
    /// The extractor hook.
    pub(crate) const EXTRACTOR_EXTRACT: &str = "extractor/extract";
    /// The reporter hook.
    pub(crate) const REPORTER_RENDER: &str = "reporter/render";
    /// The fixer hook.
    pub(crate) const FIXER_FIX: &str = "fixer/fix";
    /// The scorer hook.
    pub(crate) const SCORER_SCORE: &str = "scorer/score";
    /// The provider hook.
    pub(crate) const PROVIDER_COMPLETE: &str = "provider/complete";
    /// The recipe hook.
    pub(crate) const RECIPE_PLAN: &str = "recipe/plan";
    /// The binary extractor hook.
    pub(crate) const BINARY_EXTRACTOR_EXTRACT: &str = "binary-extractor/extract";
}

/// A hook kind the host knows.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum HookKind {
    /// Context tags.
    Tagger,
    /// Split a format into prose segments.
    Extractor,
    /// Render a report as text.
    Reporter,
    /// Propose edits.
    Fixer,
    /// Compute scores.
    Scorer,
    /// Ask a model.
    Provider,
    /// Plan agent-harness files.
    Recipe,
    /// Read prose out of a binary file (section 5.5).
    BinaryExtractor,
}

impl HookKind {
    /// Every kind, in declaration order.
    pub const ALL: [Self; 8] = [
        Self::Tagger,
        Self::Extractor,
        Self::Reporter,
        Self::Fixer,
        Self::Scorer,
        Self::Provider,
        Self::Recipe,
        Self::BinaryExtractor,
    ];

    /// The kind name on the wire.
    #[must_use]
    pub fn as_str(self) -> &'static str {
        match self {
            Self::Tagger => "tagger",
            Self::Extractor => "extractor",
            Self::Reporter => "reporter",
            Self::Fixer => "fixer",
            Self::Scorer => "scorer",
            Self::Provider => "provider",
            Self::Recipe => "recipe",
            Self::BinaryExtractor => "binary-extractor",
        }
    }

    /// The JSON-RPC method for this kind.
    #[must_use]
    pub fn method(self) -> &'static str {
        match self {
            Self::Tagger => method::TAGGER_TAG,
            Self::Extractor => method::EXTRACTOR_EXTRACT,
            Self::Reporter => method::REPORTER_RENDER,
            Self::Fixer => method::FIXER_FIX,
            Self::Scorer => method::SCORER_SCORE,
            Self::Provider => method::PROVIDER_COMPLETE,
            Self::Recipe => method::RECIPE_PLAN,
            Self::BinaryExtractor => method::BINARY_EXTRACTOR_EXTRACT,
        }
    }

    /// Parse a wire name. Unknown kinds give `None` and are ignored by callers.
    #[must_use]
    pub fn parse(s: &str) -> Option<Self> {
        Self::ALL.into_iter().find(|k| k.as_str() == s)
    }
}

/// One hook a plugin offers or may offer.
///
/// `formats` is read only on a `binary-extractor` hook, where it must be a nonempty list of
/// distinct format ids (section 5.5.1). On every other kind it is an unknown field, so any value
/// is ignored (section 9).
#[derive(Debug, Clone, PartialEq, Eq, Hash, Serialize)]
pub struct HookDecl {
    /// Hook kind name.
    pub kind: String,
    /// Plugin-local hook id.
    pub id: String,
    /// The binary formats a `binary-extractor` hook reads (section 5.5.1). Every other kind
    /// leaves it empty, and an empty list is absent on the wire.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub formats: Vec<String>,
    /// The context kinds a `tagger` hook may emit (section 4.3). Every other kind leaves it
    /// empty, and an empty list is absent on the wire.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub tags: Vec<String>,
    /// The file suffixes an `extractor` hook reads (section 4.3). Every other kind leaves it
    /// empty, and an empty list is absent on the wire.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub suffixes: Vec<String>,
    /// The agent harnesses a `recipe` hook plans for (section 4.3). Every other kind leaves it
    /// empty, and an empty list is absent on the wire.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub harnesses: Vec<String>,
}

impl HookDecl {
    /// A hook of `kind` with the plugin-local `id` and no formats or claims.
    #[must_use]
    pub fn new(kind: impl Into<String>, id: impl Into<String>) -> Self {
        Self {
            kind: kind.into(),
            id: id.into(),
            formats: Vec::new(),
            tags: Vec::new(),
            suffixes: Vec::new(),
            harnesses: Vec::new(),
        }
    }

    /// This hook with the claims `tags`, `suffixes` and `harnesses`, each kept only on the kind
    /// that defines it.
    #[must_use]
    pub fn with_claims(
        mut self,
        tags: Vec<String>,
        suffixes: Vec<String>,
        harnesses: Vec<String>,
    ) -> Self {
        let kind = HookKind::parse(&self.kind);
        if kind == Some(HookKind::Tagger) {
            self.tags = tags;
        }
        if kind == Some(HookKind::Extractor) {
            self.suffixes = suffixes;
        }
        if kind == Some(HookKind::Recipe) {
            self.harnesses = harnesses;
        }
        self
    }

    /// Whether this hook, from an `initialize` reply, is one that `declared` allows: the same
    /// kind and id (section 4.3). A `binary-extractor` hook also lists a nonempty list of
    /// distinct formats, none of which the declared hook does not list, though it may list fewer
    /// (section 5.5.1). Only that kind defines `formats`, so on every other kind the key is an
    /// unknown field and is ignored (section 9).
    #[must_use]
    pub fn within(&self, declared: &Self) -> bool {
        let inside = |offered: &[String], listed: &[String]| {
            offered.iter().all(|value| listed.contains(value))
        };
        self.kind == declared.kind
            && self.id == declared.id
            && (self.kind != HookKind::BinaryExtractor.as_str()
                || (formats_have_shape(&self.formats)
                    && self.formats.iter().all(|f| declared.formats.contains(f))))
            && inside(&self.tags, &declared.tags)
            && inside(&self.suffixes, &declared.suffixes)
            && inside(&self.harnesses, &declared.harnesses)
    }
}

/// Whether `formats` is a nonempty list with each id once, as `HookDecl` requires of a
/// `binary-extractor` hook.
fn formats_have_shape(formats: &[String]) -> bool {
    let mut seen = std::collections::BTreeSet::new();
    !formats.is_empty() && formats.iter().all(|f| seen.insert(f.as_str()))
}

/// `formats` and the claim lists as found: a list of strings, or any other value, which only
/// the hook kind that reads the field refuses.
#[derive(Deserialize)]
#[serde(untagged)]
enum Formats {
    List(Vec<String>),
    Other(serde::de::IgnoredAny),
}

/// A key that is present, `null` included, is `Some`: only an absent key is `None`, so an
/// explicit `null` claim list is refused as the schema refuses it.
fn present<'de, D: serde::Deserializer<'de>>(d: D) -> Result<Option<Formats>, D::Error> {
    Formats::deserialize(d).map(Some)
}

/// A hook declaration as found, before the rules that depend on its kind.
#[derive(Deserialize)]
struct HookWire {
    kind: String,
    id: String,
    #[serde(default, deserialize_with = "present")]
    formats: Option<Formats>,
    #[serde(default, deserialize_with = "present")]
    tags: Option<Formats>,
    #[serde(default, deserialize_with = "present")]
    suffixes: Option<Formats>,
    #[serde(default, deserialize_with = "present")]
    harnesses: Option<Formats>,
}

/// The first rule that a decoded hook declaration breaks: the place of the refused value below
/// the hook, and the phrase that names the rule.
fn hook_fault(w: &HookWire) -> Option<(&'static str, HostPhrase)> {
    let bad_claim = |found: &Option<Formats>| match found {
        None => false,
        Some(Formats::List(list)) => !formats_have_shape(list),
        Some(Formats::Other(_)) => true,
    };
    if !crate::hooks::is_kebab(&w.id) {
        return Some(("/id", HostPhrase::HookIdShape));
    }
    let parsed = HookKind::parse(&w.kind);
    for (kind, field, found) in [
        (HookKind::Tagger, "/tags", &w.tags),
        (HookKind::Extractor, "/suffixes", &w.suffixes),
        (HookKind::Recipe, "/harnesses", &w.harnesses),
    ] {
        if parsed == Some(kind) && bad_claim(found) {
            return Some((field, HostPhrase::HookClaimsShape));
        }
    }
    if w.kind == HookKind::BinaryExtractor.as_str() {
        match &w.formats {
            Some(Formats::List(list)) if formats_have_shape(list) => {}
            Some(_) => return Some(("/formats", HostPhrase::BinaryFormatsShape)),
            None => return Some(("", HostPhrase::BinaryFormatsShape)),
        }
    }
    None
}

/// The place, below the hook declaration `hook`, of the value whose rule the decode of
/// [`HookDecl`] refused, or `""` when the hook breaks none of those rules.
pub(crate) fn hook_fault_place(hook: &serde_json::Value) -> &'static str {
    crate::typed::from_value::<HookWire>(hook)
        .ok()
        .and_then(|w| hook_fault(&w))
        .map_or("", |(place, _)| place)
}

impl<'de> Deserialize<'de> for HookDecl {
    fn deserialize<D: serde::Deserializer<'de>>(deserializer: D) -> Result<Self, D::Error> {
        /// A claim list as found on its own kind: absent is empty, and a list keeps its values.
        fn claim(found: Option<Formats>) -> Vec<String> {
            match found {
                Some(Formats::List(list)) => list,
                _ => Vec::new(),
            }
        }

        let wire = HookWire::deserialize(deserializer)?;
        if let Some((_, phrase)) = hook_fault(&wire) {
            return Err(serde::de::Error::custom(phrase.as_static()));
        }
        let HookWire {
            kind,
            id,
            formats,
            tags,
            suffixes,
            harnesses,
        } = wire;
        let parsed = HookKind::parse(&kind);
        let own = |k: HookKind, found| {
            if parsed == Some(k) {
                claim(found)
            } else {
                Vec::new()
            }
        };
        let tags = own(HookKind::Tagger, tags);
        let suffixes = own(HookKind::Extractor, suffixes);
        let harnesses = own(HookKind::Recipe, harnesses);
        let formats = if kind == HookKind::BinaryExtractor.as_str() {
            claim(formats)
        } else {
            Vec::new()
        };
        Ok(Self {
            kind,
            id,
            formats,
            tags,
            suffixes,
            harnesses,
        })
    }
}

impl JsonSchema for HookDecl {
    fn schema_name() -> std::borrow::Cow<'static, str> {
        "HookDecl".into()
    }

    fn json_schema(generator: &mut schemars::SchemaGenerator) -> schemars::Schema {
        schema::hook_decl(generator)
    }
}

/// Features a plugin requires or would like.
///
/// Decoding refuses a name that is not a kebab-case `FeatureName`, and a name that one list
/// holds twice, as the schema does (`uniqueItems`).
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, JsonSchema)]
#[schemars(inline, transform = bare_entry)]
pub struct FeatureSet {
    /// Features that must be granted.
    #[schemars(with = "UniqueItems<FeatureNameSchema>")]
    pub required: Vec<String>,
    /// Features used when granted.
    #[schemars(with = "UniqueItems<FeatureNameSchema>")]
    pub optional: Vec<String>,
}

impl<'de> Deserialize<'de> for FeatureSet {
    fn deserialize<D: serde::Deserializer<'de>>(deserializer: D) -> Result<Self, D::Error> {
        #[derive(Deserialize)]
        struct Wire {
            required: Vec<String>,
            optional: Vec<String>,
        }

        /// Every name is kebab-case and appears once.
        fn names_ok(names: &[String]) -> bool {
            let mut seen = std::collections::BTreeSet::new();
            names
                .iter()
                .all(|n| crate::hooks::is_kebab(n) && seen.insert(n.as_str()))
        }

        let Wire { required, optional } = Wire::deserialize(deserializer)?;
        if !(names_ok(&required) && names_ok(&optional)) {
            return Err(serde::de::Error::custom(
                crate::messages::host::HostPhrase::FeatureNamesShape.as_static(),
            ));
        }
        Ok(Self { required, optional })
    }
}

/// The pre-spawn declaration in the trusted manifest (section 4.3).
#[derive(Debug, Clone, PartialEq, Eq, Serialize, JsonSchema)]
#[schemars(description = text::PLUGIN_DECLARATION, transform = bare_fields)]
pub struct PluginDeclaration {
    /// Whether the plugin may open connections.
    pub network: bool,
    /// Every hook the plugin may offer.
    pub hooks: Vec<HookDecl>,
    /// Features it may require or request.
    pub features: FeatureSet,
}

impl PluginDeclaration {
    /// Decode a declaration from parsed JSON as the host does: each struct in it must be a JSON
    /// object, so a positional array is refused (plugin-protocol.md section 9).
    ///
    /// # Errors
    /// The decode error, when `v` is not a valid declaration.
    pub fn from_json(v: &serde_json::Value) -> Result<Self, serde_json::Error> {
        crate::typed::from_value(v)
    }

    /// [`PluginDeclaration::from_json`], with the place of a refusal: the JSON Pointer of the
    /// refused value in `v`.
    ///
    /// # Errors
    /// The reason and its place, when `v` is not a valid declaration.
    pub fn decode(v: &serde_json::Value) -> Result<Self, crate::Refusal> {
        slopvac_plugin::from_value_at(v).map_err(|e| {
            crate::Refusal::new(e.error.to_string()).at(Self::refused_place(v, e.pointer))
        })
    }
}

/// The first format of `hooks` that the protocol does not define, as `(hook, format)` indexes.
fn unlisted_format(hooks: &[HookDecl]) -> Option<(usize, usize)> {
    hooks.iter().enumerate().find_map(|(i, h)| {
        h.formats
            .iter()
            .position(|f| slopvac_extract::BinaryFormat::from_id(f).is_none())
            .map(|j| (i, j))
    })
}

impl PluginDeclaration {
    /// The place of the value whose rule the decode of a declaration refused, refined from
    /// `pointer`, the place the typed decode gave: a hook's own rule names its field, and an
    /// undefined format names that format.
    fn refused_place(decl: &serde_json::Value, pointer: String) -> String {
        if pointer.is_empty() {
            let hooks = decl
                .get("hooks")
                .and_then(|h| crate::typed::from_value::<Vec<HookDecl>>(h).ok());
            if let Some((i, j)) = hooks.as_deref().and_then(unlisted_format) {
                return format!("/hooks/{i}/formats/{j}");
            }
        }
        hook_place(decl, pointer)
    }
}

/// `pointer` refined for a hook's own rule: a refusal of the hook object at `.../hooks/<i>`
/// names the field of the rule it breaks.
pub(crate) fn hook_place(root: &serde_json::Value, pointer: String) -> String {
    let is_hook = pointer
        .rsplit_once('/')
        .is_some_and(|(parent, i)| parent.ends_with("/hooks") && i.parse::<usize>().is_ok());
    match root.pointer(&pointer) {
        Some(hook) if is_hook => format!("{pointer}{}", hook_fault_place(hook)),
        _ => pointer,
    }
}

impl<'de> Deserialize<'de> for PluginDeclaration {
    /// Decodes the declaration, then refuses a `binary-extractor` hook that lists a format the
    /// protocol does not define (section 5.5.1). Only the manifest is held to that closed list:
    /// an `initialize` reply that offers another format is decoded and then fails the match
    /// against this declaration (`plugin-declaration-mismatch`, section 4.3).
    fn deserialize<D: serde::Deserializer<'de>>(deserializer: D) -> Result<Self, D::Error> {
        #[derive(Deserialize)]
        struct Wire {
            network: bool,
            hooks: Vec<HookDecl>,
            features: FeatureSet,
        }

        let Wire {
            network,
            hooks,
            features,
        } = Wire::deserialize(deserializer)?;
        if unlisted_format(&hooks).is_some() {
            return Err(serde::de::Error::custom(
                crate::messages::host::HostPhrase::BinaryFormatsUnlisted.as_static(),
            ));
        }
        Ok(Self {
            network,
            hooks,
            features,
        })
    }
}

/// Name and version pair. Decoding refuses an empty name or version (`minLength` 1).
#[derive(Debug, Clone, Serialize, JsonSchema)]
#[schemars(rename = "Name", description = text::NAME, transform = bare_fields)]
pub struct NameVersion {
    /// Program name.
    #[schemars(length(min = 1))]
    pub name: String,
    /// Program version.
    #[schemars(length(min = 1))]
    pub version: String,
}

impl<'de> Deserialize<'de> for NameVersion {
    fn deserialize<D: serde::Deserializer<'de>>(deserializer: D) -> Result<Self, D::Error> {
        #[derive(Deserialize)]
        struct Wire {
            name: String,
            version: String,
        }

        let Wire { name, version } = Wire::deserialize(deserializer)?;
        if name.is_empty() || version.is_empty() {
            return Err(serde::de::Error::custom(
                crate::messages::host::HostPhrase::NameVersionEmpty.as_static(),
            ));
        }
        Ok(Self { name, version })
    }
}

/// `protocolVersion` as found: an integer of 1 or more (`minimum` 1), so 0 makes the reply
/// invalid rather than a version the host does not speak.
fn protocol_version<'de, D: serde::Deserializer<'de>>(d: D) -> Result<u32, D::Error> {
    std::num::NonZeroU32::deserialize(d).map(std::num::NonZeroU32::get)
}

/// Capabilities in the plugin's `initialize` reply.
#[derive(Debug, Clone, Deserialize, JsonSchema)]
#[schemars(inline, transform = bare_entry, transform = network_note)]
pub struct ReplyCapabilities {
    /// Hooks offered.
    pub hooks: Vec<HookDecl>,
    /// Features wanted.
    pub features: FeatureSet,
    /// Copy of the manifest network flag.
    #[serde(rename = "requiresNetwork")]
    pub requires_network: bool,
}

/// Limits in the plugin's `initialize` reply.
#[derive(Debug, Clone, Copy, Deserialize, JsonSchema)]
#[schemars(inline, transform = bare_entry)]
pub struct ReplyLimits {
    /// Body size limit, both directions.
    #[serde(rename = "maxMessageBytes")]
    #[schemars(range(min = 65536))]
    pub max_message_bytes: u64,
    /// Documents per request.
    #[serde(rename = "maxBatchDocuments")]
    #[schemars(range(min = 1))]
    pub max_batch_documents: u64,
    /// Requests the plugin handles at once.
    #[serde(rename = "maxInFlight")]
    #[schemars(range(min = 1))]
    pub max_in_flight: u64,
}

/// The plugin's `initialize` result.
#[derive(Debug, Clone, Deserialize, JsonSchema)]
#[schemars(description = text::INITIALIZE_RESULT, transform = bare_fields)]
pub struct InitializeResult {
    /// Picked version.
    #[serde(rename = "protocolVersion", deserialize_with = "protocol_version")]
    #[schemars(with = "ProtocolVersion")]
    pub protocol_version: u32,
    /// Who the plugin says it is.
    #[serde(rename = "pluginInfo")]
    pub plugin_info: NameVersion,
    /// Offered hooks and features.
    pub capabilities: ReplyCapabilities,
    /// Negotiated limits.
    pub limits: ReplyLimits,
}

#[cfg(test)]
mod tests {
    use super::*;

    fn tagger(tags: &[&str]) -> HookDecl {
        HookDecl::new("tagger", "t").with_claims(
            tags.iter().map(|t| (*t).to_owned()).collect(),
            Vec::new(),
            Vec::new(),
        )
    }

    #[test]
    fn a_reply_claim_outside_the_manifest_list_is_not_within_it() {
        let declared = tagger(&["a", "b"]);

        assert!(tagger(&["a"]).within(&declared));
        assert!(
            tagger(&[]).within(&declared),
            "a reply may leave its claims out"
        );
        assert!(!tagger(&["a", "c"]).within(&declared));
    }

    #[test]
    fn a_claim_list_is_kept_only_on_the_kind_that_defines_it() {
        let scorer = HookDecl::new("scorer", "s").with_claims(
            vec!["a".into()],
            vec![".x".into()],
            vec!["h".into()],
        );
        let reply: HookDecl =
            serde_json::from_str(r#"{"kind":"scorer","id":"s","tags":["a"]}"#).unwrap();

        assert_eq!(scorer, HookDecl::new("scorer", "s"));
        assert_eq!(reply, HookDecl::new("scorer", "s"));
    }

    #[test]
    fn a_reply_claim_list_that_is_empty_null_or_repeats_is_refused() {
        for body in [
            r#"{"kind":"tagger","id":"t","tags":[]}"#,
            r#"{"kind":"tagger","id":"t","tags":["a","a"]}"#,
            r#"{"kind":"recipe","id":"r","harnesses":"zed"}"#,
            r#"{"kind":"extractor","id":"e","suffixes":null}"#,
        ] {
            assert!(serde_json::from_str::<HookDecl>(body).is_err(), "{body}");
        }
    }

    #[test]
    fn hook_kind_round_trips_through_its_name() {
        for k in HookKind::ALL {
            assert_eq!(HookKind::parse(k.as_str()), Some(k));
        }
        assert_eq!(HookKind::parse("telepath"), None);
    }

    /// The kinds the host knew before `binary-extractor`, with their wire names and methods.
    const EXISTING: [(&str, &str); 7] = [
        ("tagger", "tagger/tag"),
        ("extractor", "extractor/extract"),
        ("reporter", "reporter/render"),
        ("fixer", "fixer/fix"),
        ("scorer", "scorer/score"),
        ("provider", "provider/complete"),
        ("recipe", "recipe/plan"),
    ];

    #[test]
    fn the_existing_hook_kinds_keep_their_names_methods_and_order() {
        for ((name, method), kind) in EXISTING.into_iter().zip(HookKind::ALL) {
            assert_eq!(kind.as_str(), name);
            assert_eq!(kind.method(), method);
            assert_eq!(HookKind::parse(name), Some(kind));
        }
        assert_eq!(HookKind::ALL[EXISTING.len()], HookKind::BinaryExtractor);
        assert_eq!(HookKind::ALL.len(), EXISTING.len() + 1);
        let binary = HookKind::parse("binary-extractor");
        assert_eq!(binary, Some(HookKind::BinaryExtractor));
        assert_eq!(
            HookKind::BinaryExtractor.method(),
            "binary-extractor/extract"
        );
    }

    #[test]
    fn an_existing_hook_declaration_parses_and_writes_as_before() {
        for (name, _) in EXISTING {
            let text = format!(r#"{{"kind":"{name}","id":"main"}}"#);
            let decl: HookDecl = serde_json::from_str(&text).unwrap();
            assert_eq!(decl, HookDecl::new(name, "main"));
            assert_eq!(decl.formats, Vec::<String>::new());
            assert_eq!(serde_json::to_string(&decl).unwrap(), text);
            let manifest: PluginDeclaration = serde_json::from_value(serde_json::json!({
                "network": false,
                "hooks": [{"kind": name, "id": "main"}],
                "features": {"required": [], "optional": []}
            }))
            .unwrap();
            assert_eq!(manifest.hooks, vec![HookDecl::new(name, "main")]);
        }
    }

    #[test]
    fn a_binary_extractor_declaration_keeps_its_formats_in_order() {
        let text = r#"{"kind":"binary-extractor","id":"office","formats":["pptx","docx"]}"#;
        let decl: HookDecl = serde_json::from_str(text).unwrap();
        assert_eq!(decl.formats, ["pptx", "docx"]);
        assert_eq!(serde_json::to_string(&decl).unwrap(), text);
    }

    #[test]
    fn a_reply_hook_is_within_its_declaration_by_kind_id_and_formats() {
        let binary = |formats: &[&str]| HookDecl {
            formats: formats.iter().map(|f| (*f).to_owned()).collect(),
            ..HookDecl::new("binary-extractor", "office")
        };
        assert!(binary(&["docx"]).within(&binary(&["docx", "pptx"])));
        // The list must be nonempty and unique before the subset decides anything.
        assert!(!binary(&[]).within(&binary(&["docx"])));
        assert!(!binary(&["docx", "docx"]).within(&binary(&["docx"])));
        assert!(!binary(&["docx", "pptx"]).within(&binary(&["docx"])));
        assert!(!binary(&["docx"]).within(&HookDecl::new("binary-extractor", "other")));
        // On another kind `formats` is an unknown key, so it decides nothing.
        let tagger = HookDecl {
            formats: vec!["docx".to_owned()],
            ..HookDecl::new("tagger", "main")
        };
        assert!(tagger.within(&HookDecl::new("tagger", "main")));
        assert!(!tagger.within(&HookDecl::new("fixer", "main")));
    }

    #[test]
    fn initialize_result_ignores_unknown_fields_and_requires_known_ones() {
        let ok = serde_json::json!({
            "protocolVersion": 1, "pluginInfo": {"name": "p", "version": "1", "x": 1},
            "capabilities": {"hooks": [], "features": {"required": [], "optional": []},
                             "requiresNetwork": false, "x-extra": true},
            "limits": {"maxMessageBytes": 65536, "maxBatchDocuments": 1, "maxInFlight": 1},
            "future": 1
        });
        assert!(serde_json::from_value::<InitializeResult>(ok.clone()).is_ok());
        let mut missing = ok;
        missing["capabilities"]
            .as_object_mut()
            .unwrap()
            .remove("requiresNetwork");
        assert!(serde_json::from_value::<InitializeResult>(missing).is_err());
    }

    /// An `initialize` result that offers `hook`.
    fn reply_with(hook: &serde_json::Value) -> serde_json::Value {
        serde_json::json!({
            "protocolVersion": 1, "pluginInfo": {"name": "p", "version": "1"},
            "capabilities": {"hooks": [hook], "features": {"required": [], "optional": []},
                             "requiresNetwork": false},
            "limits": {"maxMessageBytes": 65536, "maxBatchDocuments": 1, "maxInFlight": 1}
        })
    }

    /// A manifest declaration that declares `hook`.
    fn declaration_with(hook: &serde_json::Value) -> serde_json::Value {
        serde_json::json!({
            "network": false, "hooks": [hook], "features": {"required": [], "optional": []}
        })
    }

    #[rstest::rstest]
    #[case::number(serde_json::json!(7))]
    #[case::string(serde_json::json!("x"))]
    #[case::null(serde_json::Value::Null)]
    #[case::object(serde_json::json!({"docx": true}))]
    #[case::numbers(serde_json::json!([1, 2]))]
    #[case::empty(serde_json::json!([]))]
    #[case::formats(serde_json::json!(["docx", "docx"]))]
    fn an_existing_hook_ignores_formats_of_any_shape(#[case] formats: serde_json::Value) {
        for (name, _) in EXISTING {
            let hook = serde_json::json!({"kind": name, "id": "main", "formats": formats});
            let decl: HookDecl = serde_json::from_value(hook.clone()).unwrap();
            assert_eq!(decl, HookDecl::new(name, "main"), "{name} {formats}");
            let reply: InitializeResult = serde_json::from_value(reply_with(&hook)).unwrap();
            assert_eq!(reply.capabilities.hooks, vec![HookDecl::new(name, "main")]);
            let manifest: PluginDeclaration =
                serde_json::from_value(declaration_with(&hook)).unwrap();
            assert_eq!(manifest.hooks, vec![HookDecl::new(name, "main")]);
        }
    }

    #[rstest::rstest]
    #[case::missing(None)]
    #[case::null(Some(serde_json::Value::Null))]
    #[case::number(Some(serde_json::json!(7)))]
    #[case::string(Some(serde_json::json!("docx")))]
    #[case::not_strings(Some(serde_json::json!([1])))]
    #[case::empty(Some(serde_json::json!([])))]
    #[case::duplicate(Some(serde_json::json!(["docx", "pptx", "docx"])))]
    fn a_binary_extractor_hook_needs_a_nonempty_list_of_distinct_formats(
        #[case] formats: Option<serde_json::Value>,
    ) {
        let mut hook = serde_json::json!({"kind": "binary-extractor", "id": "office"});
        if let Some(formats) = &formats {
            hook["formats"] = formats.clone();
        }
        assert!(
            serde_json::from_value::<HookDecl>(hook.clone()).is_err(),
            "{hook}"
        );
        let reply = serde_json::from_value::<InitializeResult>(reply_with(&hook));
        assert!(reply.is_err(), "the initialize reply: {hook}");
        let manifest = serde_json::from_value::<PluginDeclaration>(declaration_with(&hook));
        assert!(manifest.is_err(), "the manifest declaration: {hook}");
    }

    #[rstest::rstest]
    #[case::unknown("pages")]
    #[case::trailing_lf("docx\n")]
    #[case::uppercase("DOCX")]
    fn a_binary_extractor_hook_lists_only_protocol_formats(#[case] id: &str) {
        let hook = serde_json::json!({"kind": "binary-extractor", "id": "office", "formats": ["docx", id]});
        let refusal = serde_json::from_value::<PluginDeclaration>(declaration_with(&hook))
            .expect_err("the manifest refuses an unlisted format id")
            .to_string();
        assert!(refusal.contains("formats"), "{refusal}");
        // The shape is fine, so the hook and the reply decode; the host's match against the
        // manifest then refuses the reply as a declaration mismatch.
        assert!(serde_json::from_value::<HookDecl>(hook.clone()).is_ok());
        assert!(serde_json::from_value::<InitializeResult>(reply_with(&hook)).is_ok());
    }
}
