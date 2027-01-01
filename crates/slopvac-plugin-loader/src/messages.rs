//! The messages `slopvac-plugin-loader` reports for synced plugins, as one catalog that the binary
//! registers through [`message_entries`].
//!
//! [`PackMessage`] has one entry per published error code of the loader. Ids in the
//! parameters are validated plugin ids and versions are semver, so no parameter holds text
//! from a plugin file. The ambiguity error is the exception that carries a file name, which
//! the helper escapes before it enters the catalog.

use slopvac_messages::{Catalog, Entry};

use crate::{Provenance, QualifiedName, Reference};

/// The part of a plugin whose size cap a load refused, as the `plugin-too-large` message names it.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
#[non_exhaustive]
pub enum TooLargePart {
    /// The installed tree of a data plugin, which a load hashes and keeps in memory.
    Tree,
    /// The manifest `slopvac-plugin.toml` of a code plugin, the one file a load keeps.
    Manifest,
}

impl TooLargePart {
    /// The phrase that fills `{part}` in the message.
    pub(crate) fn phrase(self) -> &'static str {
        match self {
            Self::Tree => "installed tree",
            Self::Manifest => "manifest `slopvac-plugin.toml`",
        }
    }
}

/// Every sentence the loader reports for a synced plugin.
#[derive(Debug, Clone, PartialEq, Eq, Catalog)]
pub(crate) enum PackMessage {
    /// A bare name is claimed by more than one plugin.
    #[code("plugin-name-ambiguous")]
    #[message("plugin-name-ambiguous{at}: `{name}` is ambiguous: {claims}; use a qualified name")]
    NameAmbiguous {
        at: String,
        name: String,
        claims: String,
    },
    /// The config lists a plugin that the lock does not pin.
    #[code("plugin-not-locked")]
    #[message(
        "plugin `{id}` is in the config but not in the lock; restore the reviewed config and lock together, or save its entry, remove it, run `slopvac plugins add {id}` with its `--source` and `--version`, and restore any root `env` list"
    )]
    NotLocked { id: String },
    /// The lock pins a plugin that the store does not hold.
    #[code("plugin-not-installed")]
    #[message("plugin `{id}` is locked but not installed; run `slopvac plugins sync`")]
    NotInstalled { id: String },
    /// The stored tree of a plugin differs from its lock digest.
    #[code("plugin-tampered")]
    #[message(
        "the installed tree of plugin `{id}` differs from its lock digest; run `slopvac plugins sync` to restore it"
    )]
    Tampered { id: String },
    /// A plugin file that must be text is not valid UTF-8.
    #[code("plugin-file-not-text")]
    #[message("plugin file `{path}` is not valid UTF-8 text")]
    FileNotText { path: String },
    /// The part of a plugin that a load keeps in memory is over its cap.
    #[code("plugin-too-large")]
    #[message("the {part} of plugin `{id}` is over the {cap} byte limit for a load")]
    TooLarge {
        id: String,
        part: String,
        #[count]
        cap: u64,
    },
    /// A cached file of a plugin could not be read, by a load, `plugins trust` or `plugins sync`.
    #[code("plugin-store-unreadable")]
    #[message("cannot read the cached files of plugin `{id}`")]
    StoreUnreadable { id: String },
    /// A plugin targets an extension API that this build does not implement.
    #[code("plugin-api-unsupported")]
    #[message(
        "plugin `{id}` targets extension API {api}, which this slopvac does not implement; it implements extension API {supported}"
    )]
    ApiUnsupported {
        id: String,
        #[count]
        api: u64,
        supported: String,
    },
    /// A plugin's rule uses a key that an extension API later than the manifest's added: the
    /// `pos` list of a pattern rule.
    #[code("plugin-api-too-low")]
    #[message(
        "the rule sets `pos`, which extension API {needed} added, but the manifest declares `slopvac_api = {declared}`; declare `slopvac_api = {needed}`"
    )]
    PosNeedsApi { declared: u32, needed: u32 },
    /// The installed manifest disagrees with the lock entry.
    #[code("plugin-manifest-mismatch")]
    #[message("plugin `{id}`: the installed manifest has another {field} than the lock")]
    ManifestMismatch { id: String, field: String },
    /// Plugins require each other in a loop.
    #[code("plugin-requires-cycle")]
    #[message("plugins require each other in a cycle: {cycle}")]
    RequiresCycle { cycle: String },
    /// A required plugin is missing or at a version that does not satisfy the requirement.
    #[code("plugin-requirement-unmet")]
    #[message("plugin `{id}` requires `{needs}` {requirement}, which the lock does not provide")]
    RequirementUnmet {
        id: String,
        needs: String,
        requirement: String,
    },
    /// A `provides` glob nests, branches or runs past the limits.
    #[code("plugin-glob-too-complex")]
    #[message(
        "a `provides` glob is too complex: it may nest {depth} levels, hold {alternatives} alternatives and run {bytes} bytes"
    )]
    GlobTooComplex {
        #[count]
        depth: usize,
        #[count]
        alternatives: usize,
        #[count]
        bytes: usize,
    },
    /// A plugin supplies a rule with the id of one that an earlier plugin supplies.
    #[code("plugin-rule-id-collision")]
    #[message(
        "plugin `{plugin}` is refused: its rule `{rule}` has the id of a rule that another plugin supplies, and nothing from the plugin loads"
    )]
    RuleIdCollision { plugin: String, rule: String },
    /// A plugin genre or style extends a genre or style that another plugin or the core supplies,
    /// or a plugin genre activates such a style.
    #[code("config-preset-parent-foreign")]
    #[message(
        "plugin `{plugin}` is refused: `{path}` extends or activates a genre or style that another plugin or the core supplies, and nothing from the plugin loads"
    )]
    PresetParentForeign { plugin: String, path: String },
    /// A plugin style does not load as a plugin style. The error reports the config code of the
    /// first problem, so this entry's own code is the catalog id only.
    #[code("plugin-style-refused")]
    #[text(
        "plugin `{plugin}` is refused: its style file `{path}` does not load as a plugin style, and nothing from the plugin loads"
    )]
    StyleRefused { plugin: String, path: String },
    /// A plugin tagger takes the id of a core, built-in or other plugin tagger, or sets a context
    /// tag that a core or built-in tagger sets or that a built-in genre or the config declares.
    #[code("plugin-tagger-collision")]
    #[message(
        "plugin `{plugin}` is refused: its tagger `{tagger}` takes the id of another tagger or a context tag that the core, a built-in genre or the config sets, and nothing from the plugin loads"
    )]
    TaggerCollision { plugin: String, tagger: String },
    /// A plugin file does not load. The reason is a fixed sentence, never file text.
    #[code("plugin-file-not-loaded")]
    #[text("`{path}` does not load: {reason}")]
    FileNotLoaded { path: String, reason: String },
    /// A genre or tagger file does not fit its schema, and the reader gave no position.
    #[code("plugin-artifact-schema")]
    #[text("the file does not match its schema")]
    ArtifactSchema,
    /// A genre or tagger file does not fit its schema, at a position.
    #[code("plugin-artifact-schema-at")]
    #[text("the file does not match its schema at line {line}, column {column}")]
    ArtifactSchemaAt {
        #[count]
        line: u64,
        #[count]
        column: u64,
    },
    /// A rule or category file has a key that its schema does not define. The key as written
    /// is file text, so the sentence leaves it out.
    #[code("plugin-rule-key-unknown")]
    #[text("a key is not one the schema defines")]
    RuleKeyUnknown,
    /// A rule or category file has a key that its schema does not define, and a valid key of
    /// that table is close to it. `nearest` is a schema name, never file text.
    #[code("plugin-rule-key-unknown-nearest")]
    #[text("a key is not one the schema defines; the nearest valid key is `{nearest}`")]
    RuleKeyUnknownNearest { nearest: String },
    /// A rule's `pos` entry names a group that its pattern does not define exactly once. The
    /// group name is file text, so the sentence leaves it out.
    #[code("plugin-rule-pos-group-unknown")]
    #[text("a `pos` entry names a group that the pattern does not define exactly once")]
    RulePosGroupUnknown,
    /// A rule's `pos` entry names a tag that the English tagger never gives. The tag is file
    /// text, so the sentence leaves it out.
    #[code("plugin-rule-pos-tag-unknown")]
    #[text(
        "a `pos` entry names a tag that the English tagger never gives; use a Penn Treebank tag such as `NN`, `VBZ` or `JJ`"
    )]
    RulePosTagUnknown,
    /// A rule's `pos` entry names both of `tags` and `not_tags`, or neither.
    #[code("plugin-rule-pos-test-count")]
    #[text("a `pos` entry names both or neither of `tags` and `not_tags`; name exactly one")]
    RulePosTestCount,
    /// A rule's `pos` entry sets `skip` without `token`.
    #[code("plugin-rule-pos-skip-without-token")]
    #[text("a `pos` entry sets `skip` without `token`")]
    RulePosSkipWithoutToken,
    /// A plugin directory holds a link, which a plugin may not contain.
    #[code("plugin-file-link")]
    #[message("the plugin holds a link at `{path}`, which is not allowed")]
    FileLink { path: String },
    /// A plugin directory holds more entries than a plugin may.
    #[code("plugin-too-many-entries")]
    #[message("the plugin directory holds more than {limit} entries")]
    TooManyEntries {
        #[count]
        limit: usize,
    },
    /// The lock entry of a plugin to load as code is a data plugin.
    #[code("plugin-loader-not-code")]
    #[text("plugin `{id}` is a data plugin and has no program to load")]
    LoaderNotCode { id: String },
    /// The manifest of a code plugin could not be read.
    #[code("plugin-loader-manifest-unreadable")]
    #[text("cannot read the manifest of plugin `{id}`")]
    LoaderManifestUnreadable { id: String },
    /// The manifest of a code plugin breaks the contract.
    #[code("plugin-loader-manifest-invalid")]
    #[text("the manifest of plugin `{id}` does not meet the plugin contract")]
    LoaderManifestInvalid { id: String },
    /// Recipe hooks claim the same harness, so a bare `slopvac setup <harness>` cannot pick one.
    /// When the hooks belong to more than one plugin, naming a hook with its plugin picks it;
    /// when they belong to one plugin, no name picks one, and the plugin's manifest has to keep
    /// one recipe hook per harness.
    #[code("setup-harness-collision")]
    #[message(
        "more than one recipe hook claims the harness `{harness}`: {claimants}; `slopvac setup {harness}` cannot pick one, so name it as `slopvac setup <plugin>:{harness}`"
    )]
    HarnessCollision { harness: String, claimants: String },
    /// Two recipe hooks of one code plugin claim the same harness. The plugin's name does not
    /// tell them apart, so the text sends the user to the manifest. The refusal reports the
    /// code of [`PackMessage::HarnessCollision`].
    #[code("setup-harness-collision-in-plugin")]
    #[text(
        "more than one recipe hook claims the harness `{harness}`: {claimants}; they belong to one plugin, so no name for `slopvac setup` picks one: keep one recipe hook per harness in the plugin's manifest"
    )]
    HarnessCollisionInPlugin { harness: String, claimants: String },
    /// The command of a code plugin leaves its tree or starts with a dash.
    #[code("plugin-loader-command-unsafe")]
    #[text(
        "the command of plugin `{id}` must be a relative path inside the plugin, with no leading dash"
    )]
    LoaderCommandUnsafe { id: String },
    /// The trust store could not answer for a code plugin. The error reports the code of a
    /// trust store failure.
    #[code("plugin-trust-unchecked")]
    #[text("plugin `{id}` cannot be checked against the trust store, so nothing from it loads")]
    TrustUnchecked { id: String },
    /// The trust store could not be read.
    #[code("plugin-trust-store-unreadable")]
    #[text("the trust store cannot be read")]
    TrustStoreUnreadable,
    /// The `schema_version` of a plugin manifest is not the one this build reads. The sentence
    /// fills the `message` of a manifest error at `/schema_version`.
    #[code("plugin-manifest-schema-version")]
    #[text("must be {expected}")]
    ManifestSchemaVersion {
        #[count]
        expected: u64,
    },
    /// A plugin manifest `package_description` holds a control character or a line or paragraph
    /// separator. The sentence fills the `message` of a manifest error at its pointer.
    #[code("plugin-manifest-not-one-line")]
    #[text("must be one line, with no control character or line separator")]
    ManifestNotOneLine,
    /// A plugin manifest `package_description` or `package_source` is over its length cap. The
    /// sentence fills the `message` of a manifest error at its pointer.
    #[code("plugin-manifest-too-long")]
    #[text("longer than {max} characters")]
    ManifestTooLong {
        #[count]
        max: usize,
    },
    /// A plugin manifest `package_source` is not an `https` URL whose authority is a host name
    /// alone. The sentence fills the `message` of a manifest error at `/package_source`.
    #[code("plugin-manifest-source-not-https")]
    #[text(
        "must be an https URL whose authority is a host name, with no user-info, port or white space"
    )]
    ManifestSourceNotHttps,
}

fn claims_text(claims: &[(QualifiedName, Provenance)]) -> String {
    claims
        .iter()
        .map(|(name, p)| format!("`{name}` ({p})"))
        .collect::<Vec<_>>()
        .join(" and ")
}

/// The text of an ambiguous bare name, with `at` pointing at the reference when known.
pub(crate) fn name_ambiguous(
    name: &str,
    claims: &[(QualifiedName, Provenance)],
    at: Option<&Reference>,
) -> String {
    PackMessage::NameAmbiguous {
        at: at.map_or_else(String::new, |r| {
            format!(
                " at {}:{}:{}",
                slopvac_sanitize::line(&r.file),
                r.line,
                r.column
            )
        }),
        name: name.to_owned(),
        claims: claims_text(claims),
    }
    .to_string()
}

/// The sentence for a key that a rule file's schema does not define, with the valid key
/// nearest to it when there is one.
pub(crate) fn rule_key_unknown(nearest: Option<&str>) -> PackMessage {
    match nearest {
        Some(nearest) => PackMessage::RuleKeyUnknownNearest {
            nearest: nearest.to_owned(),
        },
        None => PackMessage::RuleKeyUnknown,
    }
}

/// The sentence for a `pos` entry that breaks the schema of an entry, or `None` for a refusal
/// this loader does not know, which keeps the reason of a file that does not parse.
pub(crate) fn rule_pos_entry(refusal: slopvac_rules::PosEntryRefusal) -> Option<PackMessage> {
    use slopvac_rules::PosEntryRefusal as R;
    match refusal {
        R::TagUnknown => Some(PackMessage::RulePosTagUnknown),
        R::TestCount => Some(PackMessage::RulePosTestCount),
        R::SkipWithoutToken => Some(PackMessage::RulePosSkipWithoutToken),
        _ => None,
    }
}

/// The entries of the plugins catalog.
#[must_use]
pub fn message_entries() -> &'static [Entry] {
    PackMessage::entries()
}

/// The text of the refusal of a bare harness name that each of `claimants`, written
/// `<plugin>:<hook>`, claims.
#[must_use]
pub fn harness_collision(harness: &str, claimants: &[String]) -> String {
    PackMessage::HarnessCollision {
        harness: slopvac_sanitize::line(harness),
        claimants: quoted(claimants),
    }
    .to_string()
}

/// The refusal of two recipe hooks of one plugin, `claimants`, that claim `harness`. It starts
/// as [`harness_collision`] does, so [`harness_collision_concerns`] reads both.
pub(crate) fn harness_collision_in_plugin(harness: &str, claimants: &[String]) -> String {
    PackMessage::HarnessCollisionInPlugin {
        harness: slopvac_sanitize::line(harness),
        claimants: quoted(claimants),
    }
    .to_string()
}

/// `claimants`, each sanitized and in backticks, joined with commas.
fn quoted(claimants: &[String]) -> String {
    claimants
        .iter()
        .map(|c| format!("`{}`", slopvac_sanitize::line(c)))
        .collect::<Vec<_>>()
        .join(", ")
}

/// Whether `message`, the text of a [`harness_collision`] refusal, is about `harness` and no
/// other, so a collision for one harness never reads as one for another.
#[must_use]
pub fn harness_collision_concerns(message: &str, harness: &str) -> bool {
    let probe = harness_collision(harness, &[]);
    probe
        .find("`: ")
        .is_some_and(|end| message.contains(&probe[..=end]))
}

/// The code of [`harness_collision`], `setup-harness-collision`.
#[must_use]
pub fn harness_collision_code() -> &'static str {
    code_of!(HarnessCollision { harness, claimants })
}

/// The code of `PackMessage::$variant`, read from the catalog, so no code is written twice.
macro_rules! code_of {
    ($variant:ident { $($field:ident),* $(,)? }) => {{
        use slopvac_messages::Catalog as _;
        $crate::messages::PackMessage::$variant { $($field: Default::default()),* }.code()
    }};
}
pub(crate) use code_of;

/// The extension API versions this build implements, as the message shows them.
pub(crate) fn supported_apis() -> String {
    slopvac_model::ApiVersion::SUPPORTED
        .iter()
        .map(u32::to_string)
        .collect::<Vec<_>>()
        .join(", ")
}

/// A `provides` glob over the limits of [`crate::expand`].
pub(crate) fn glob_too_complex(depth: usize, alternatives: usize, bytes: usize) -> String {
    PackMessage::GlobTooComplex {
        depth,
        alternatives,
        bytes,
    }
    .to_string()
}

/// The plugin ids of a cycle, joined as the message shows them.
pub(crate) fn join_cycle(cycle: &[String]) -> String {
    cycle.join(" -> ")
}
