//! The lifecycle names of the protocol that both sides use: the versions, the registered
//! feature, the method names and the hook kinds (plugin-protocol.md sections 3 to 5), and the
//! shape rules of a manifest declaration (section 4.3).

use serde::Deserialize;
use serde_json::Value;
use thiserror::Error;

/// Highest protocol version this core speaks.
pub const PROTOCOL_VERSION: u32 = 1;
/// Lowest protocol version this core speaks.
pub const MIN_PROTOCOL_VERSION: u32 = 1;
/// The one registered v1 feature.
pub const FEATURE_DOCUMENT_PATH: &str = "document-path";

/// The method names. Hook methods also come from [`HookKind::method`].
pub mod method {
    /// The first request.
    pub const INITIALIZE: &str = "initialize";
    /// The notification that ends the handshake.
    pub const INITIALIZED: &str = "initialized";
    /// The request that starts the shutdown.
    pub const SHUTDOWN: &str = "shutdown";
    /// The notification that tells the plugin to leave.
    pub const EXIT: &str = "exit";
    /// The notification that withdraws a request.
    pub const CANCEL_REQUEST: &str = "$/cancelRequest";
    /// The tagger hook.
    pub const TAGGER_TAG: &str = "tagger/tag";
    /// The extractor hook.
    pub const EXTRACTOR_EXTRACT: &str = "extractor/extract";
    /// The reporter hook.
    pub const REPORTER_RENDER: &str = "reporter/render";
    /// The fixer hook.
    pub const FIXER_FIX: &str = "fixer/fix";
    /// The scorer hook.
    pub const SCORER_SCORE: &str = "scorer/score";
    /// The provider hook.
    pub const PROVIDER_COMPLETE: &str = "provider/complete";
    /// The recipe hook.
    pub const RECIPE_PLAN: &str = "recipe/plan";
    /// The binary extractor hook.
    pub const BINARY_EXTRACTOR_EXTRACT: &str = "binary-extractor/extract";
}

/// A hook kind of protocol v1.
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

    /// The params key that names the hook id in a request of this kind. A binary extractor
    /// uses `extractor`.
    #[must_use]
    pub fn params_key(self) -> &'static str {
        match self {
            Self::BinaryExtractor => "extractor",
            other => other.as_str(),
        }
    }

    /// Parse a wire name. Unknown kinds give `None` and are ignored by callers.
    #[must_use]
    pub fn parse(s: &str) -> Option<Self> {
        Self::ALL.into_iter().find(|k| k.as_str() == s)
    }

    /// The kind whose hook method is `method`.
    #[must_use]
    pub fn of_method(method: &str) -> Option<Self> {
        Self::ALL.into_iter().find(|k| k.method() == method)
    }
}

// ---- the manifest declaration (section 4.3)

/// Why a declaration, or a hook or feature list of an `initialize` reply, breaks its shape.
#[derive(Debug, Clone, PartialEq, Eq, Error)]
#[non_exhaustive]
pub enum DeclError {
    /// The value does not have the declaration's shape.
    #[error("declaration does not parse: {0}")]
    Shape(String),
    /// A hook id is not kebab-case.
    #[error("hook id is not kebab-case")]
    HookIdShape,
    /// A claim list on its own kind is not a nonempty list of distinct strings.
    #[error("claim list is not a nonempty list of distinct strings")]
    HookClaimsShape,
    /// A `binary-extractor` hook does not list a nonempty set of distinct formats.
    #[error("binary formats are not a nonempty list of distinct ids")]
    BinaryFormatsShape,
    /// A manifest hook lists a format the protocol does not define (section 5.5.1).
    #[error("binary format outside the protocol list")]
    BinaryFormatsUnlisted,
    /// A feature name is not kebab-case, or a list holds it twice.
    #[error("feature names are not distinct kebab-case names")]
    FeatureNamesShape,
    /// A name or version is empty.
    #[error("empty name or version")]
    NameVersionEmpty,
}

/// A claim list as found: a list of strings, or any other value, which only the kind that
/// defines the list refuses.
#[derive(Debug, Clone, Deserialize)]
#[serde(untagged)]
pub enum Claims {
    /// A list of strings.
    List(Vec<String>),
    /// Any other value.
    Other(serde::de::IgnoredAny),
}

/// A key that is present, `null` included, is `Some`: only an absent key is `None`, so an
/// explicit `null` claim list is refused as the schema refuses it.
fn present<'de, D: serde::Deserializer<'de>>(d: D) -> Result<Option<Claims>, D::Error> {
    Claims::deserialize(d).map(Some)
}

/// One `HookDecl` as the wire carries it, before [`HookFields::check`].
///
/// Decoded through a private `Wire` visitor: a hook that is not an object renders
/// `expected struct Wire`; the host relabels that to its own `HookWire`.
///
/// The struct is `#[non_exhaustive]`: a caller outside the crate cannot build it with a
/// literal, so a field can be added without breaking one.
///
/// ```compile_fail,E0639
/// let _ = slopvac_plugin::protocol::HookFields {
///     kind: String::new(),
///     id: String::new(),
///     formats: None,
///     tags: None,
///     suffixes: None,
///     harnesses: None,
/// };
/// ```
#[derive(Debug, Clone)]
#[non_exhaustive]
pub struct HookFields {
    /// Hook kind name.
    pub kind: String,
    /// Plugin-local hook id.
    pub id: String,
    /// The formats of a `binary-extractor` hook.
    pub formats: Option<Claims>,
    /// The context kinds of a `tagger` hook.
    pub tags: Option<Claims>,
    /// The suffixes of an `extractor` hook.
    pub suffixes: Option<Claims>,
    /// The harnesses of a `recipe` hook.
    pub harnesses: Option<Claims>,
}

impl<'de> Deserialize<'de> for HookFields {
    fn deserialize<D: serde::Deserializer<'de>>(deserializer: D) -> Result<Self, D::Error> {
        #[derive(Deserialize)]
        struct Wire {
            kind: String,
            id: String,
            #[serde(default, deserialize_with = "present")]
            formats: Option<Claims>,
            #[serde(default, deserialize_with = "present")]
            tags: Option<Claims>,
            #[serde(default, deserialize_with = "present")]
            suffixes: Option<Claims>,
            #[serde(default, deserialize_with = "present")]
            harnesses: Option<Claims>,
        }

        let Wire {
            kind,
            id,
            formats,
            tags,
            suffixes,
            harnesses,
        } = Wire::deserialize(deserializer)?;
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

/// A hook that passed [`HookFields::check`]: each claim list kept only on the kind that
/// defines it, and empty elsewhere.
///
/// The struct is `#[non_exhaustive]`: a caller outside the crate cannot build it with a
/// literal.
///
/// ```compile_fail,E0639
/// let _ = slopvac_plugin::protocol::CheckedHook {
///     kind: String::new(),
///     id: String::new(),
///     formats: vec![],
///     tags: vec![],
///     suffixes: vec![],
///     harnesses: vec![],
/// };
/// ```
#[derive(Debug, Clone, PartialEq, Eq)]
#[non_exhaustive]
pub struct CheckedHook {
    /// Hook kind name.
    pub kind: String,
    /// Plugin-local hook id.
    pub id: String,
    /// The formats of a `binary-extractor` hook.
    pub formats: Vec<String>,
    /// The context kinds of a `tagger` hook.
    pub tags: Vec<String>,
    /// The suffixes of an `extractor` hook.
    pub suffixes: Vec<String>,
    /// The harnesses of a `recipe` hook.
    pub harnesses: Vec<String>,
}

/// Whether `list` is nonempty with each value once, as a claim list and the formats of a
/// `binary-extractor` hook must be.
#[must_use]
pub fn is_claim_list(list: &[String]) -> bool {
    let mut seen = std::collections::BTreeSet::new();
    !list.is_empty() && list.iter().all(|f| seen.insert(f.as_str()))
}

impl HookFields {
    /// Check the hook: a kebab-case id, each claim list on its own kind a nonempty list of
    /// distinct values, and a `binary-extractor` hook's formats likewise. A claim list on
    /// another kind is an unknown field and is ignored (section 9).
    ///
    /// # Errors
    /// The first [`DeclError`] the hook breaks.
    pub fn check(self) -> Result<CheckedHook, DeclError> {
        fn claim(found: Option<Claims>) -> Result<Vec<String>, DeclError> {
            match found {
                None => Ok(Vec::new()),
                Some(Claims::List(list)) if is_claim_list(&list) => Ok(list),
                Some(_) => Err(DeclError::HookClaimsShape),
            }
        }
        if !crate::is_kebab(&self.id) {
            return Err(DeclError::HookIdShape);
        }
        let parsed = HookKind::parse(&self.kind);
        let on = |kind: HookKind, found: Option<Claims>| {
            if parsed == Some(kind) {
                claim(found)
            } else {
                Ok(Vec::new())
            }
        };
        let tags = on(HookKind::Tagger, self.tags)?;
        let suffixes = on(HookKind::Extractor, self.suffixes)?;
        let harnesses = on(HookKind::Recipe, self.harnesses)?;
        let formats = if self.kind == HookKind::BinaryExtractor.as_str() {
            match self.formats {
                Some(Claims::List(list)) if is_claim_list(&list) => list,
                _ => return Err(DeclError::BinaryFormatsShape),
            }
        } else {
            Vec::new()
        };
        Ok(CheckedHook {
            kind: self.kind,
            id: self.id,
            formats,
            tags,
            suffixes,
            harnesses,
        })
    }
}

/// Check a feature list: every name kebab-case and listed once.
///
/// # Errors
/// [`DeclError::FeatureNamesShape`].
pub fn check_feature_names(names: &[String]) -> Result<(), DeclError> {
    let mut seen = std::collections::BTreeSet::new();
    if names
        .iter()
        .all(|n| crate::is_kebab(n) && seen.insert(n.as_str()))
    {
        Ok(())
    } else {
        Err(DeclError::FeatureNamesShape)
    }
}

/// Check that a manifest lists only the formats the protocol defines (section 5.5.1). Only
/// the manifest is held to the closed list: an `initialize` reply that offers another format
/// fails the match against the manifest instead.
///
/// # Errors
/// [`DeclError::BinaryFormatsUnlisted`].
pub fn check_listed_formats<'a>(
    formats: impl IntoIterator<Item = &'a str>,
) -> Result<(), DeclError> {
    if formats
        .into_iter()
        .any(|f| crate::binary::BinaryFormat::from_id(f).is_none())
    {
        return Err(DeclError::BinaryFormatsUnlisted);
    }
    Ok(())
}

/// Check a `Name`: a name and a version, neither empty.
///
/// # Errors
/// [`DeclError::NameVersionEmpty`].
pub fn check_name_version(name: &str, version: &str) -> Result<(), DeclError> {
    if name.is_empty() || version.is_empty() {
        return Err(DeclError::NameVersionEmpty);
    }
    Ok(())
}

/// Check a manifest `PluginDeclaration`, decoded from parsed JSON with each struct an object:
/// its shape, every hook ([`HookFields::check`]), both feature lists and the listed formats.
///
/// # Errors
/// The first [`DeclError`] the declaration breaks.
pub fn check_declaration(v: &Value) -> Result<(), DeclError> {
    #[derive(Deserialize)]
    struct Features {
        required: Vec<String>,
        optional: Vec<String>,
    }
    #[derive(Deserialize)]
    struct Wire {
        #[expect(dead_code, reason = "decoded for its shape only")]
        network: bool,
        hooks: Vec<HookFields>,
        features: Features,
    }
    let wire: Wire = crate::from_value(v).map_err(|e| DeclError::Shape(e.to_string()))?;
    let hooks = wire
        .hooks
        .into_iter()
        .map(HookFields::check)
        .collect::<Result<Vec<_>, _>>()?;
    check_feature_names(&wire.features.required)?;
    check_feature_names(&wire.features.optional)?;
    check_listed_formats(
        hooks
            .iter()
            .flat_map(|h| h.formats.iter().map(String::as_str)),
    )
}
