//! Wire types for the lifecycle messages and the declaration.
//!
//! Shapes follow `schemas/v3/plugin-protocol.schema.json`. Unknown fields are
//! ignored in every message (plugin-protocol.md section 9).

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

use slopvac_plugin::protocol::{
    DeclError, HookFields, check_feature_names, check_listed_formats, check_name_version,
    is_claim_list,
};
pub use slopvac_plugin::protocol::{
    FEATURE_DOCUMENT_PATH, HookKind, MIN_PROTOCOL_VERSION, PROTOCOL_VERSION,
};

/// The lifecycle method names the host sends. Hook methods come from [`HookKind::method`].
pub(crate) use slopvac_plugin::protocol::method;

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
                || (is_claim_list(&self.formats)
                    && self.formats.iter().all(|f| declared.formats.contains(f))))
            && inside(&self.tags, &declared.tags)
            && inside(&self.suffixes, &declared.suffixes)
            && inside(&self.harnesses, &declared.harnesses)
    }
}

/// The host's text for a declaration rule the core names.
fn decl_text(e: &DeclError) -> String {
    use crate::messages::host::HostPhrase;
    let phrase = match e {
        DeclError::HookIdShape => HostPhrase::HookIdShape,
        DeclError::HookClaimsShape => HostPhrase::HookClaimsShape,
        DeclError::BinaryFormatsShape => HostPhrase::BinaryFormatsShape,
        DeclError::BinaryFormatsUnlisted => HostPhrase::BinaryFormatsUnlisted,
        DeclError::FeatureNamesShape => HostPhrase::FeatureNamesShape,
        DeclError::NameVersionEmpty => HostPhrase::NameVersionEmpty,
        other => return other.to_string(),
    };
    phrase.as_static().to_owned()
}

/// A declaration rule the core names, as a decode error with the host's text.
fn decl_error<E: serde::de::Error>(e: &DeclError) -> E {
    E::custom(decl_text(e))
}

/// The place, below the hook declaration `hook`, of the value whose rule the decode of
/// [`HookDecl`] refused, or `""` when the hook breaks none of those rules.
pub(crate) fn hook_fault_place(hook: &serde_json::Value) -> &'static str {
    let Ok(fields) = crate::typed::from_value::<HookFields>(hook) else {
        return "";
    };
    let kind = HookKind::parse(&fields.kind);
    let has_formats = fields.formats.is_some();
    match fields.check() {
        Err(DeclError::HookIdShape) => "/id",
        Err(DeclError::HookClaimsShape) => match kind {
            Some(HookKind::Tagger) => "/tags",
            Some(HookKind::Extractor) => "/suffixes",
            Some(HookKind::Recipe) => "/harnesses",
            _ => "",
        },
        Err(DeclError::BinaryFormatsShape) if has_formats => "/formats",
        _ => "",
    }
}

/// The host's name for the shape the core calls `Wire`: a hook that is not an object reads
/// `expected struct HookWire`, the text the host printed before the type moved into the core.
fn relabel_hook_wire<E: serde::de::Error>(e: E) -> E {
    let text = e.to_string();
    match text.strip_suffix("expected struct Wire") {
        Some(head) => E::custom(format_args!("{head}expected struct HookWire")),
        None => e,
    }
}

impl<'de> Deserialize<'de> for HookDecl {
    fn deserialize<D: serde::Deserializer<'de>>(deserializer: D) -> Result<Self, D::Error> {
        let hook = HookFields::deserialize(deserializer)
            .map_err(relabel_hook_wire)?
            .check()
            .map_err(|e| decl_error(&e))?;
        Ok(Self {
            kind: hook.kind,
            id: hook.id,
            formats: hook.formats,
            tags: hook.tags,
            suffixes: hook.suffixes,
            harnesses: hook.harnesses,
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

        let Wire { required, optional } = Wire::deserialize(deserializer)?;
        check_feature_names(&required)
            .and_then(|()| check_feature_names(&optional))
            .map_err(|e| decl_error(&e))?;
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
            .position(|f| check_listed_formats([f.as_str()]).is_err())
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
        check_listed_formats(
            hooks
                .iter()
                .flat_map(|h| h.formats.iter().map(String::as_str)),
        )
        .map_err(|e| decl_error(&e))?;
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
        check_name_version(&name, &version).map_err(|e| decl_error(&e))?;
        Ok(Self { name, version })
    }
}

/// `protocolVersion` as found: an integer of 1 or more (`minimum` 1), so 0 makes the reply
/// invalid rather than a version the host does not speak. `ProtocolVersion` has no upper
/// bound, so a value past `u32::MAX` decodes and then fails the host's range check
/// (`protocol-version-unsupported`) instead of the decode.
///
/// A refusal keeps the text of the earlier `NonZeroU32` decode, which
/// `tests/it/protocol_host_text.rs` pins.
fn protocol_version<'de, D: serde::Deserializer<'de>>(d: D) -> Result<u64, D::Error> {
    use serde::de::{Error, Unexpected, Visitor};

    struct Version;

    impl Visitor<'_> for Version {
        type Value = u64;

        fn expecting(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
            f.write_str("a nonzero u32")
        }

        fn visit_u64<E: Error>(self, v: u64) -> Result<u64, E> {
            if v == 0 {
                return Err(E::invalid_value(Unexpected::Unsigned(v), &self));
            }
            Ok(v)
        }

        fn visit_i64<E: Error>(self, v: i64) -> Result<u64, E> {
            match u64::try_from(v) {
                Ok(u) => self.visit_u64(u),
                Err(_) => Err(E::invalid_value(Unexpected::Signed(v), &self)),
            }
        }
    }

    d.deserialize_u64(Version)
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
    pub protocol_version: u64,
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
