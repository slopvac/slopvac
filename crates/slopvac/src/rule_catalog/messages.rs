//! The messages of the rule catalogue: the error code for core rules that fail to load.

use slopvac_messages::{Catalog, Entry};

use crate::errors::CliError;

/// Why the rule catalogue cannot be built.
#[derive(Debug, Clone, PartialEq, Eq, Catalog)]
pub(crate) enum RuleCatalogError {
    /// An embedded core rule file fails to load.
    #[code("rules-unavailable")]
    #[message("{detail}")]
    RulesUnavailable {
        /// The loader's own text. It names only the embedded file, never a path.
        detail: String,
    },
    /// A `[formats]` mapping names a hook that does not list the format.
    #[code("config-format-unclaimed")]
    #[message(
        "{place}: `formats.{format}` names `{hook}`, which does not read {format}; the hooks that read it are {claimants}"
    )]
    FormatUnclaimed {
        /// Where the config sets the key, as `<file>:<line>:<column>`, escaped for one line.
        place: String,
        /// The format id.
        format: String,
        /// The hook as the config writes it, escaped for one line.
        hook: String,
        /// The label of each hook that lists the format, quoted and comma separated.
        claimants: String,
    },
    /// A `[hooks]` entry names a hook that no plugin the config lists declares with the kind,
    /// or the claim, that its key needs.
    #[code("config-hook-unclaimed")]
    #[message(
        "{place}: `{key}` names `{hook}`, but no plugin that the config lists declares {wanted}"
    )]
    HookUnclaimed {
        /// Where the config sets the key, as `<file>:<line>:<column>`, escaped for one line.
        place: String,
        /// The config key, such as `hooks.taggers`, escaped for one line.
        key: String,
        /// The hook as the config writes it, escaped for one line.
        hook: String,
        /// The hook the key needs, from [`HookClaimPhrase`].
        wanted: String,
    },
    /// A `[hooks]` entry routes a hook of a kind that slopvac does not call yet.
    #[code("config-hook-unsupported")]
    #[message(
        "{place}: `{key}` names the {kind} hook `{hook}`, but slopvac does not call {kind} hooks yet; remove the entry"
    )]
    HookUnsupported {
        /// Where the config sets the key, as `<file>:<line>:<column>`, escaped for one line.
        place: String,
        /// The config key, such as `hooks.taggers`, escaped for one line.
        key: String,
        /// The hook as the config writes it, escaped for one line.
        hook: String,
        /// The manifest kind, such as `tagger`.
        kind: String,
    },
    /// A `[hooks.options]` table names a hook that neither `reporters` nor `recipes` lists.
    #[code("config-hook-options-invalid")]
    #[message(
        "{place}: `hooks.options.\"{hook}\"` sets options for a hook that `hooks.reporters` and `hooks.recipes` do not list; an options table enables no hook"
    )]
    HookOptionsInvalid {
        /// Where the config sets the table, as `<file>:<line>:<column>`, escaped for one line.
        place: String,
        /// The hook as the config writes it, escaped for one line.
        hook: String,
    },
    /// The run routes a hook to a plugin whose `initialize` reply does not offer it.
    #[code("plugin-hook-missing")]
    #[message("the plugin did not offer the hook `{hook}` that the run routes to it")]
    HookMissing {
        /// The hook as `<plugin>:<hook>`, escaped for one line.
        hook: String,
    },
    /// A command-line selector names a hook that the `[hooks]` allowlist does not list.
    #[code("hook-not-allowed")]
    #[message(
        "`{hook}` is not listed under `{key}` in the project config, so slopvac does not start it"
    )]
    HookNotAllowed {
        /// The selector as the command line writes it, escaped for one line.
        hook: String,
        /// The allowlist key, such as `hooks.recipes`.
        key: String,
    },
    /// A setup option that only a plugin recipe takes was given for a built-in harness.
    #[code("setup-recipe-only")]
    #[message("{flag} applies only to a plugin recipe, `slopvac setup <plugin>:<harness>`")]
    RecipeOnly {
        /// The option, such as `--apply`.
        flag: String,
    },
}

/// The part of [`RuleCatalogError::HookUnclaimed`] that names the hook a key needs.
#[derive(Debug, Clone, PartialEq, Eq, Catalog)]
pub(crate) enum HookClaimPhrase {
    /// A hook of a kind, by its id.
    #[code("config-hook-wanted")]
    #[text("a {kind} hook `{hook}`")]
    Hook {
        /// The manifest kind, such as `tagger`.
        kind: String,
        /// The hook as the config writes it, escaped for one line.
        hook: String,
    },
    /// A hook of a kind, by its id, that lists a claim.
    #[code("config-hook-wanted-claim")]
    #[text("a {kind} hook `{hook}` that claims `{claim}`")]
    Claiming {
        /// The manifest kind, such as `extractor`.
        kind: String,
        /// The hook as the config writes it, escaped for one line.
        hook: String,
        /// The claimed value, escaped for one line.
        claim: String,
    },
}

/// The text of a failed hook call that reaches the user as the plugin's own code.
#[derive(Debug, Clone, PartialEq, Eq, Catalog)]
pub(crate) enum HookFailurePhrase {
    /// A reporter did not render the report.
    #[code("hook-reporter-failed")]
    #[text("the reporter `{hook}` did not render the report, so no report was written")]
    Reporter {
        /// The hook as `<plugin>:<hook>`.
        hook: String,
    },
}

/// The entries of `HookFailurePhrase`, for the registry.
#[must_use]
pub fn hook_failure_entries() -> &'static [Entry] {
    <HookFailurePhrase as Catalog>::entries()
}

/// Why a `[hooks.extractors]` key is refused with `config-invalid-value`.
#[derive(Debug, Clone, PartialEq, Eq, Catalog)]
pub(crate) enum HookSuffixRefusal {
    /// The key's last segment is a suffix that a built-in kind or binary format reads.
    #[code("config-hook-suffix-built-in")]
    #[text(
        "{place}: `hooks.extractors.\"{suffix}\"` ends in `.{segment}`, which a built-in reader takes; a mapped suffix cannot replace a built-in reader"
    )]
    BuiltIn {
        /// Where the config sets the key, as `<file>:<line>:<column>`, escaped for one line.
        place: String,
        /// The key, escaped for one line.
        suffix: String,
        /// Its last segment, escaped for one line.
        segment: String,
    },
    /// `[[hooks.scorers]]` lists the hook twice.
    #[code("config-hook-scorer-twice")]
    #[text("{place}: `hooks.scorers` lists `{hook}` twice; list each scorer once")]
    ScorerTwice {
        /// Where the config sets the key, as `<file>:<line>:<column>`, escaped for one line.
        place: String,
        /// The hook, as `<plugin>:<hook>`, escaped for one line.
        hook: String,
    },
}

/// The entries of `HookSuffixRefusal`, for the registry.
#[must_use]
pub fn hook_suffix_entries() -> &'static [Entry] {
    <HookSuffixRefusal as Catalog>::entries()
}

/// The entries of `HookClaimPhrase`, for the registry.
#[must_use]
pub fn hook_claim_entries() -> &'static [Entry] {
    <HookClaimPhrase as Catalog>::entries()
}

impl From<RuleCatalogError> for CliError {
    /// The code and the text both come from the catalog entry.
    fn from(error: RuleCatalogError) -> Self {
        Self::from_catalog(&error)
    }
}

/// The entries of `RuleCatalogError`, for the registry.
#[must_use]
pub fn message_entries() -> &'static [Entry] {
    <RuleCatalogError as Catalog>::entries()
}

/// What the rule catalogue reports about the synced plugins of a run.
#[derive(Debug, Clone, PartialEq, Eq, Catalog)]
pub(crate) enum RuleCatalogNotice {
    /// A synced plugin provides files that the run does not apply.
    #[code("plugin-content-not-applied")]
    #[notice(
        "plugin `{plugin}` provides {kinds} that this run does not apply, so their checks did not run"
    )]
    PluginContentNotApplied {
        /// The plugin id, escaped for one line.
        plugin: String,
        /// The kinds, as the fixed kind names joined by `, `.
        kinds: String,
    },
    /// A synced plugin's genre or style sets a key that it may not set, which the run drops.
    #[code("plugin-setting-ignored")]
    #[notice(
        "plugin `{plugin}` sets `{key}`, which a plugin's genre or style may not set, so the run ignored the setting"
    )]
    PluginSettingIgnored {
        /// The plugin id, escaped for one line.
        plugin: String,
        /// The qualified key, escaped for one line.
        key: String,
    },
    /// A nested config lists environment variables for its plugins, which only the run's root
    /// config grants.
    #[code("plugin-env-nested-ignored")]
    #[notice(
        "`{config}` lists environment variables for plugin {plugins}, but only the run's root config grants them, so these entries were ignored and any launch of the plugin uses the baseline environment; run slopvac from that directory or pass `--config` to grant them"
    )]
    PluginEnvNestedIgnored {
        /// The nested config file as the report shows it, escaped for one line.
        config: String,
        /// The plugin ids, each escaped for one line and in backticks, joined by `, `.
        plugins: String,
    },
    /// `terms.blocklists` is set and none of the rules that read it is on in the base config.
    #[code("config-blocklists-unused")]
    #[notice(
        "{place}: `terms.blocklists` is set, but no rule in the base config reads it; turn one on in `rules`, or list the `ste` style. A rule turned on only in `[[overrides]]` or front matter is not counted. Rules: {rules}"
    )]
    BlocklistsUnused {
        /// Where the setting is: `<file>:<line>:<column>`, or `terms.blocklists` when no file
        /// holds it.
        place: String,
        /// The rules that read the blocklist, comma separated.
        rules: String,
    },
    /// The config names a `[hooks]` route, which the language server does not run in 3.0.
    #[code("hooks-not-in-lsp")]
    #[notice(
        "the config names code hooks in `[hooks]`, which only the command line runs; the editor's findings can differ from `slopvac lint` for files that a tagger, extractor, scorer or fixer would change"
    )]
    HooksNotInLsp,
}

/// The entries of `RuleCatalogNotice`, for the registry.
#[must_use]
pub fn notice_entries() -> &'static [Entry] {
    <RuleCatalogNotice as Catalog>::entries()
}

/// How the notice names a claimant of a binary format.
#[derive(Debug, Clone, PartialEq, Eq, Catalog)]
pub(crate) enum ClaimantLabel {
    /// The built-in extractor, by its hook id.
    #[code("binary-claimant-built-in")]
    #[text("core:{hook}")]
    BuiltIn {
        /// The hook id of the built-in extractor.
        hook: String,
    },
    /// A `binary-extractor` hook of a plugin.
    #[code("binary-claimant-plugin")]
    #[text("plugin {name}:{hook}")]
    Plugin {
        /// The plugin name.
        name: String,
        /// The hook id.
        hook: String,
    },
}

/// The entries of `ClaimantLabel`, for the registry.
#[must_use]
pub fn claimant_entries() -> &'static [Entry] {
    <ClaimantLabel as Catalog>::entries()
}
