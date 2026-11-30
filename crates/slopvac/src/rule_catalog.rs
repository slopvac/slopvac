//! STUB(slopvac-8l4.12.27): the core rules the inspection commands read.
//!
//! Main has no shipped core pack loader yet, so the binary embeds the 2.x rules
//! converted to v3 category files (the `slopvac-rules` test fixtures). The swap
//! bead replaces this module with the real pack loader.

use std::path::PathBuf;
use std::sync::Arc;

use slopvac_engine::CORE_PACK;
use slopvac_model::PackId;
use slopvac_model::PluginContentNotAppliedNoticeData;
use slopvac_model::RuleId;
use slopvac_rules::{CompileOptions, LoadedCategory, LoadedRule, RuleSet};

use crate::errors::CliError;

mod messages;
mod not_applied;
mod synced;

use messages::RuleCatalogError;
pub use messages::{message_entries, notice_entries};
pub(crate) use not_applied::{
    MAKES_RUN_INCOMPLETE, error as content_error, message as content_message,
    notice as content_notice,
};
pub(crate) use synced::RunPlugins;

const FILES: [(&str, &str); 26] = [
    (
        "ai-residue.json",
        include_str!("../../slopvac-rules/tests/fixtures/core-v3/ai-residue.json"),
    ),
    (
        "ai-tells-agentic.json",
        include_str!("../../slopvac-rules/tests/fixtures/core-v3/ai-tells-agentic.json"),
    ),
    (
        "ai-tells-content-shape.json",
        include_str!("../../slopvac-rules/tests/fixtures/core-v3/ai-tells-content-shape.json"),
    ),
    (
        "ai-tells-figurative.json",
        include_str!("../../slopvac-rules/tests/fixtures/core-v3/ai-tells-figurative.json"),
    ),
    (
        "ai-tells-formatting.json",
        include_str!("../../slopvac-rules/tests/fixtures/core-v3/ai-tells-formatting.json"),
    ),
    (
        "ai-tells-register.json",
        include_str!("../../slopvac-rules/tests/fixtures/core-v3/ai-tells-register.json"),
    ),
    (
        "ai-tells-structure.json",
        include_str!("../../slopvac-rules/tests/fixtures/core-v3/ai-tells-structure.json"),
    ),
    (
        "docs-discipline.json",
        include_str!("../../slopvac-rules/tests/fixtures/core-v3/docs-discipline.json"),
    ),
    (
        "orwell.json",
        include_str!("../../slopvac-rules/tests/fixtures/core-v3/orwell.json"),
    ),
    (
        "prose-agency.json",
        include_str!("../../slopvac-rules/tests/fixtures/core-v3/prose-agency.json"),
    ),
    (
        "prose-craft.json",
        include_str!("../../slopvac-rules/tests/fixtures/core-v3/prose-craft.json"),
    ),
    (
        "prose-discipline.json",
        include_str!("../../slopvac-rules/tests/fixtures/core-v3/prose-discipline.json"),
    ),
    (
        "prose-format.json",
        include_str!("../../slopvac-rules/tests/fixtures/core-v3/prose-format.json"),
    ),
    (
        "prose-inclusive.json",
        include_str!("../../slopvac-rules/tests/fixtures/core-v3/prose-inclusive.json"),
    ),
    (
        "prose-inflation.json",
        include_str!("../../slopvac-rules/tests/fixtures/core-v3/prose-inflation.json"),
    ),
    (
        "prose-promotion.json",
        include_str!("../../slopvac-rules/tests/fixtures/core-v3/prose-promotion.json"),
    ),
    (
        "prose-scope.json",
        include_str!("../../slopvac-rules/tests/fixtures/core-v3/prose-scope.json"),
    ),
    (
        "ste-descriptive.json",
        include_str!("../../slopvac-rules/tests/fixtures/core-v3/ste-descriptive.json"),
    ),
    (
        "ste-nouns.json",
        include_str!("../../slopvac-rules/tests/fixtures/core-v3/ste-nouns.json"),
    ),
    (
        "ste-practices.json",
        include_str!("../../slopvac-rules/tests/fixtures/core-v3/ste-practices.json"),
    ),
    (
        "ste-procedural.json",
        include_str!("../../slopvac-rules/tests/fixtures/core-v3/ste-procedural.json"),
    ),
    (
        "ste-punctuation.json",
        include_str!("../../slopvac-rules/tests/fixtures/core-v3/ste-punctuation.json"),
    ),
    (
        "ste-safety.json",
        include_str!("../../slopvac-rules/tests/fixtures/core-v3/ste-safety.json"),
    ),
    (
        "ste-sentences.json",
        include_str!("../../slopvac-rules/tests/fixtures/core-v3/ste-sentences.json"),
    ),
    (
        "ste-verbs.json",
        include_str!("../../slopvac-rules/tests/fixtures/core-v3/ste-verbs.json"),
    ),
    (
        "ste-words.json",
        include_str!("../../slopvac-rules/tests/fixtures/core-v3/ste-words.json"),
    ),
];

/// Load the core rules.
///
/// # Errors
/// `rules-unavailable` when an embedded file fails to load.
pub fn core() -> Result<RuleSet, CliError> {
    let pack = PackId::new(CORE_PACK).expect("core is a valid plugin id");
    let sources = FILES
        .iter()
        .map(|(name, text)| (PathBuf::from(name), (*text).to_owned()));
    RuleSet::from_sources(&pack, sources, &CompileOptions::default()).map_err(|err| {
        RuleCatalogError::RulesUnavailable {
            detail: err.to_string(),
        }
        .into()
    })
}

/// Every rule set a run knows: the core rules, the term-casing rules and the rules of the
/// synced plugins the run's config lists. Config validation,
/// the effective-severity commands and the engine all read the same catalogue, and every
/// engine of a run shares its sets.
#[derive(Debug)]
pub struct Catalog {
    sets: Vec<Arc<RuleSet>>,
    /// The listed synced plugins whose files of some kinds the run does not apply, in the
    /// order the root config lists them.
    content_not_applied: Vec<PluginContentNotAppliedNoticeData>,
}

impl Catalog {
    /// Load the core and term-casing rules.
    ///
    /// # Errors
    /// `rules-unavailable` when an embedded file fails to load, and `engine-unavailable` when
    /// the term-casing pack does not.
    pub fn load() -> Result<Self, CliError> {
        #[cfg(test)]
        loads::count();
        Ok(Self {
            sets: vec![
                Arc::new(core()?),
                Arc::new(crate::lint_terms::casing_rule_set()?),
            ],
            content_not_applied: Vec::new(),
        })
    }

    /// Load the core and term-casing rules, then the rules of the synced plugins in `plugins`.
    /// A plugin tagger may not emit a tag in `reserved`, the context tags that the run's
    /// genres declare, and a plugin rule may not take the local id of a built-in rule, the
    /// term-casing rules included.
    ///
    /// # Errors
    /// As [`Catalog::load`], and the refusal of a plugin that does not load, under its own
    /// code.
    pub(crate) fn load_with(plugins: &RunPlugins, reserved: &[String]) -> Result<Self, CliError> {
        let mut catalog = Self::load()?;
        let built_in: Vec<&RuleSet> = catalog.sets.iter().map(AsRef::as_ref).collect();
        let (synced, not_applied) = plugins.load(reserved, &built_in)?;
        catalog.sets.extend(synced.into_iter().map(Arc::new));
        catalog.content_not_applied = not_applied;
        Ok(catalog)
    }

    /// A catalogue over `sets`, the first being the core rules.
    #[must_use]
    pub fn from_sets<S: Into<Arc<RuleSet>>>(sets: Vec<S>) -> Self {
        Self {
            sets: sets.into_iter().map(Into::into).collect(),
            content_not_applied: Vec::new(),
        }
    }

    /// The listed synced plugins whose files of some kinds the run does not apply, in the
    /// order the root config lists them.
    #[must_use]
    pub(crate) fn content_not_applied(&self) -> &[PluginContentNotAppliedNoticeData] {
        &self.content_not_applied
    }

    /// The rule sets, core first.
    #[must_use]
    pub fn sets(&self) -> &[Arc<RuleSet>] {
        &self.sets
    }

    /// The rule sets, shared, to hand to one engine of the run.
    #[must_use]
    pub(crate) fn shared_sets(&self) -> Vec<Arc<RuleSet>> {
        self.sets.clone()
    }

    /// The rule sets, to hand to the engine.
    #[must_use]
    pub fn into_sets(self) -> Vec<Arc<RuleSet>> {
        self.sets
    }

    /// Every category, core first.
    pub fn categories(&self) -> impl Iterator<Item = &LoadedCategory> {
        self.sets.iter().flat_map(|s| s.categories().iter())
    }

    /// Every rule, core first.
    pub fn rules(&self) -> impl Iterator<Item = &LoadedRule> {
        self.sets.iter().flat_map(|s| s.rules())
    }

    /// The rule with this id.
    #[must_use]
    pub fn get(&self, id: &RuleId) -> Option<&LoadedRule> {
        self.sets.iter().find_map(|s| s.get(id))
    }

    /// The categories a config or command-line key names, with the plugin of each. A
    /// qualified key names a category of that plugin only: `terms:orwell` is not core's
    /// `orwell`. A bare key names every category with that id, so two plugins that ship the
    /// same id make it ambiguous.
    #[must_use]
    pub fn categories_named(&self, key: &str) -> Vec<(&PackId, &LoadedCategory)> {
        let (plugin, name) = match key.split_once(':') {
            Some((plugin, name)) => (Some(plugin), name),
            None => (None, key),
        };
        self.sets
            .iter()
            .filter(|s| plugin.is_none_or(|p| s.pack().as_str() == p))
            .flat_map(|s| s.categories().iter().map(move |c| (s.pack(), c)))
            .filter(|(_, c)| c.id().as_str() == name)
            .collect()
    }

    /// The rules a config or command-line key names. A qualified key names one rule. A bare
    /// key names every rule with that local id, so two plugins that ship the same id make it
    /// ambiguous.
    #[must_use]
    pub fn rules_named(&self, key: &str) -> Vec<&LoadedRule> {
        if key.contains(':') {
            return self.rules().filter(|r| r.id().as_str() == key).collect();
        }
        self.rules().filter(|r| r.id().local() == key).collect()
    }
}

/// A catalogue with one category file for each `(plugin, category)` pair. Each category
/// has one rule, `hit`.
#[cfg(test)]
pub(crate) fn catalog_of(pairs: &[(&str, &str)]) -> Catalog {
    let triples: Vec<(&str, &str, &str)> = pairs.iter().map(|(p, c)| (*p, *c, "hit")).collect();
    catalog_with_rules(&triples)
}

/// A catalogue with one category file for each `(plugin, category, rule)` triple. The
/// category has that one rule.
#[cfg(test)]
pub(crate) fn catalog_with_rules(triples: &[(&str, &str, &str)]) -> Catalog {
    let set = |plugin: &str, category: &str, rule: &str| {
        let file = serde_json::json!({
            "schema_version": 3, "id": category, "title": "t", "description": "d",
            "rules": [{
                "id": rule, "name": "n", "message": "Found {match}.",
                "severity": "warning",
                "match": {"kind": "tokens", "tokens": ["leverage"]},
                "citation": {"source": "s"}
            }],
        });
        slopvac_rules::RuleSet::from_sources(
            &slopvac_model::PackId::new(plugin).expect("a plugin id"),
            vec![(std::path::PathBuf::from("c.json"), file.to_string())],
            &slopvac_rules::CompileOptions::default(),
        )
        .expect("the rule set loads")
    };
    Catalog::from_sets(triples.iter().map(|(p, c, r)| set(p, c, r)).collect())
}

/// How many catalogues this thread loaded, for the tests that pin one load per run.
#[cfg(test)]
pub(crate) mod loads {
    use std::cell::Cell;

    thread_local! {
        static LOADS: Cell<usize> = const { Cell::new(0) };
    }

    pub(super) fn count() {
        LOADS.with(|n| n.set(n.get() + 1));
    }

    /// The loads since the last call.
    pub(crate) fn take() -> usize {
        LOADS.with(|n| n.replace(0))
    }
}
