//! The rule catalogue: the core rules from the plugin loader, with the term-casing, diagram,
//! spelling and synced-plugin rules that a run adds beside them.

use std::collections::{BTreeSet, HashSet};
use std::sync::{Arc, Mutex, PoisonError};

use slopvac_config::Presets;
use slopvac_context::{GenreRegistry, TagRegistry};
use slopvac_engine::locale::spelling_rules;
use slopvac_engine::{Engine, EngineError, Settings, diagram_rule_set};
use slopvac_model::PluginContentNotAppliedNoticeData;
use slopvac_model::RuleId;
use slopvac_model::{CategoryName, PackId};
use slopvac_plugin_loader::{Limits, Packs, Registry};
use slopvac_rules::{CompileOptions, LoadedCategory, LoadedRule, RuleSet};

use crate::bounded::Bounded;
use crate::errors::CliError;
use crate::lint_settings::ShippedPresets;
use crate::spelling::Spelling;

mod formats;
pub(crate) use formats::ExtractorRoute;
pub(crate) mod messages;
mod not_applied;
mod synced;
#[cfg(test)]
pub(crate) use synced::rotate_pin;
#[cfg(test)]
pub(crate) use synced::{test_seam, test_trust};

pub(crate) use formats::ConfigRoutes;
use messages::RuleCatalogError;
pub use messages::{
    claimant_entries, hook_claim_entries, hook_failure_entries, hook_suffix_entries,
    message_entries, notice_entries,
};
pub(crate) use not_applied::{
    MAKES_RUN_INCOMPLETE, error as content_error, message as content_message,
    notice as content_notice,
};
pub(crate) use synced::{Refused, RunPlugins, Synced};

/// What a command does with the rules. It decides how the core patterns compile.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Purpose {
    /// The command runs the engine over documents (`lint`, `fix`, `lsp`, `migrate`): core
    /// patterns compile for the PCRE2 JIT, which matches several times faster.
    Match,
    /// The command lists or describes rules and matches no text (`rules`, `explain`, `inspect`,
    /// `reference`, `lint --explain-config`): patterns compile for the interpreter alone,
    /// because JIT code adds about 6 MB to peak memory.
    Describe,
}

impl Purpose {
    /// The compile options of this purpose.
    fn options(self) -> CompileOptions {
        CompileOptions {
            jit: self == Self::Match,
            ..CompileOptions::default()
        }
    }

    /// The plugin load limits of this purpose. Only [`Purpose::Match`] gives plugin patterns a
    /// JIT budget; a JIT budget of zero compiles them for the interpreter.
    pub(crate) fn limits(self) -> Limits {
        let mut limits = Limits::default();
        if self == Self::Describe {
            limits.run_jit_bytes = 0;
        }
        limits
    }
}

/// Load the core rules for `purpose`, from the core pack that the plugin loader embeds.
///
/// # Errors
/// `rules-unavailable` when the embedded core pack fails to load.
pub fn core(purpose: Purpose) -> Result<RuleSet, CliError> {
    let loaded = Packs::core_with(&purpose.options()).map_err(|err| {
        CliError::from(RuleCatalogError::RulesUnavailable {
            detail: err.to_string(),
        })
    })?;
    let set = loaded.shared_rule_sets().into_iter().next();
    // Dropping the load leaves `set` the only handle on the core rules, so it unwraps.
    drop(loaded);
    #[expect(
        clippy::expect_used,
        reason = "the core load holds exactly one rule set, and no other handle on it remains"
    )]
    let set = set
        .and_then(Arc::into_inner)
        .expect("the core load yields its own rule set");
    Ok(set)
}

/// The experimental diagram rules, as the core category `diagram`. They ship off
/// ([`Catalog::off_by_default`]).
///
/// # Errors
/// `rules-unavailable` when the shipped pack fails to load.
fn diagrams(core: &PackId) -> Result<RuleSet, CliError> {
    diagram_rule_set(core).map_err(|err| {
        RuleCatalogError::RulesUnavailable {
            detail: err.to_string(),
        }
        .into()
    })
}

/// The generated spelling rule of `choice`, built over `core` for `purpose`, or `None` for
/// `und` or a choice whose exemptions leave no substitution.
fn spelling_set(
    core: &RuleSet,
    choice: &Spelling,
    purpose: Purpose,
) -> Result<Option<RuleSet>, CliError> {
    spelling_rules(
        core.pack(),
        core,
        choice.tag(),
        choice.allow(),
        &purpose.options(),
    )
    .map_err(|err| {
        RuleCatalogError::RulesUnavailable {
            detail: err.to_string(),
        }
        .into()
    })
}

/// How many spelling choices the catalogue keeps a built rule set for besides its own. A
/// long-running server meets a new choice with each edit of a terms file, so the map is
/// bounded: a choice it dropped is built again on its next use.
const MAX_BUILT_SPELLINGS: usize = 16;

/// Where the catalogue holds the spelling rule, which choice it was built for, and the sets
/// built for the other choices of the run, at most [`MAX_BUILT_SPELLINGS`] of them. The
/// catalogues of one run's configs share the built sets, so the bound holds for the run.
#[derive(Debug, Clone)]
struct SpellingSlot {
    at: usize,
    choice: Spelling,
    purpose: Purpose,
    built: Arc<Mutex<Bounded<Spelling, Arc<RuleSet>>>>,
}

/// Every rule set a run knows: the core rules, the term-casing rules, the experimental
/// diagram rules, the spelling rule of the default locale and the rules of the synced plugins
/// the run's config lists. Config
/// validation, the effective-severity commands and the engine all read the same catalogue,
/// and every engine of a run shares its sets. An engine whose documents use another locale or
/// other `terms.allow` words gets that spelling rule in place of the default one
/// (`Catalog::sets_for`).
#[derive(Debug)]
pub struct Catalog {
    sets: Vec<Arc<RuleSet>>,
    /// The listed synced plugins whose files of some kinds the run does not apply, in the
    /// order the root config lists them.
    content_not_applied: Vec<PluginContentNotAppliedNoticeData>,
    /// The entries of the listed synced plugins' terms files, in config order. Every engine of
    /// the run takes them after the project's terms files.
    plugin_terms: crate::lint_terms::PluginTerms,
    /// Each `(plugin, key)` that a synced plugin's genre or style sets for another plugin, which
    /// the run drops.
    settings_ignored: Vec<(PackId, String)>,
    /// The genres and taggers of the synced plugins, after the core's. `None` when no plugin
    /// loaded, so the engines use their built-in ones.
    context: Option<RunContext>,
    spelling: Option<Box<SpellingSlot>>,
    off_by_default: BTreeSet<CategoryName>,
}

/// The genres and taggers of a run with synced plugins. Every engine of the run shares them.
#[derive(Clone)]
pub(crate) struct RunContext {
    genres: Arc<GenreRegistry>,
    tagger: Arc<TagRegistry>,
    /// The genre names of the run's packs, the core's included, with who supplies each.
    names: Arc<Registry<()>>,
    /// The styles, genre chains and configs of the run's packs, the core's included.
    presets: Arc<ShippedPresets>,
    /// The routes of the run's binary formats: the ambiguous ones and the ones mapped to a
    /// plugin hook.
    binary: Arc<formats::Routing>,
}

impl std::fmt::Debug for RunContext {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("RunContext")
            .field("genres", &self.genres.ids())
            .field("taggers", &self.tagger.ids())
            .field("names", &self.names.len())
            .finish_non_exhaustive()
    }
}

impl RunContext {
    /// The genres and taggers of a run over `packs`: the built-in genres under their bare ids
    /// and each plugin's under `<plugin>:<genre>`, then the built-in taggers and the plugins'.
    /// The plugin genres follow `listed`, the order the root config lists the plugins in, so
    /// a detection tie goes to the plugin listed last. The run's presets keep `packs`, and its
    /// routes are those of `formats` for `purpose` ([`formats::Routing::new`]), checked against
    /// `lock`, the lock that the load of `packs` read.
    ///
    /// # Errors
    /// `engine-unavailable` when a registry refuses what the load accepted, and the refusal of a
    /// route.
    pub(crate) fn of(
        packs: Arc<Packs>,
        lock: &slopvac_plugins::lock::Lockfile,
        listed: &[PackId],
        formats: &formats::FormatMap,
        purpose: Purpose,
    ) -> Result<Self, CliError> {
        let unavailable = |e: slopvac_context::Error| {
            crate::lint_terms::engine_unavailable(slopvac_sanitize::line(&e.to_string()))
        };
        Ok(Self {
            genres: Arc::new(packs.genre_registry(listed).map_err(unavailable)?),
            tagger: Arc::new(packs.tag_registry().map_err(unavailable)?),
            names: Arc::new(packs.genre_names()),
            binary: Arc::new(formats::Routing::new(
                Some(&packs),
                Some(lock),
                formats,
                purpose,
            )?),
            presets: Arc::new(ShippedPresets::new(packs)),
        })
    }

    /// The suffixes that `[hooks.extractors]` maps to a hook, which discovery selects.
    pub(crate) fn extractor_suffixes(&self) -> Vec<String> {
        self.binary.extractor_suffixes()
    }

    /// The mapped extractor route for a file named `name`, the longest suffix first.
    pub(crate) fn extractor_for(&self, name: &str) -> Option<&formats::ExtractorRoute> {
        self.binary.extractor_for(name)
    }

    /// The styles, genre chains and configs of the run's packs.
    pub(crate) fn presets(&self) -> &(dyn Presets + Send + Sync) {
        self.presets.as_ref()
    }

    /// The fixers of `[[hooks.fixers]]`.
    pub(crate) fn fixers(&self) -> Arc<crate::plugin_fixers::Fixers> {
        self.binary.fixers()
    }

    /// Whether a route of the run reaches a code plugin, whose calls the lint makes in input
    /// order.
    pub(crate) fn calls_hooks(&self) -> bool {
        self.binary.calls_hooks()
    }

    /// The declared conflicts between the active styles of `listed`.
    pub(crate) fn style_conflicts(&self, listed: &[String]) -> Vec<slopvac_styles::Conflict> {
        self.presets.style_conflicts(listed)
    }

    /// The genres of the run.
    pub(crate) fn genres(&self) -> &GenreRegistry {
        &self.genres
    }

    /// The genre names of the run's packs, for refusing a bare name that two packs claim.
    pub(crate) fn genre_names(&self) -> &Registry<()> {
        &self.names
    }

    /// As [`ShippedPresets::check_style_names`], over the run's packs.
    pub(crate) fn check_style_names(
        &self,
        listed: &[String],
        at: Option<&slopvac_plugin_loader::Reference>,
    ) -> Result<(), slopvac_plugin_loader::RegistryError> {
        self.presets.check_style_names(listed, at)
    }
}

/// An engine over `sets` and `settings` with the genres and taggers of `context`, or with the
/// engine's built-in ones when no plugin loaded. The binary formats take the run's routes
/// (`formats::Routing`).
///
/// # Errors
/// As [`Engine::new_shared`] and [`Engine::with_context`].
pub(crate) fn engine(
    context: Option<&RunContext>,
    sets: Vec<Arc<RuleSet>>,
    settings: Settings,
) -> Result<Engine, EngineError> {
    match context {
        Some(c) => {
            let engine =
                Engine::with_context(sets, settings, Arc::clone(&c.genres), Arc::clone(&c.tagger))?;
            c.binary.apply(engine)
        }
        None => Engine::new_shared(sets, settings),
    }
}

impl Catalog {
    /// Load the core and term-casing rules, the experimental diagram rules and the spelling
    /// rule of the default locale, for a command that describes rules
    /// ([`Purpose::Describe`]). The diagram rules and the spelling rule ship off.
    ///
    /// # Errors
    /// `rules-unavailable` when an embedded file, the diagram pack or the spelling rule fails
    /// to load, and `engine-unavailable` when the term-casing pack does not.
    pub fn load() -> Result<Self, CliError> {
        Self::load_for(Purpose::Describe)
    }

    /// Load the core and term-casing rules and the spelling rule of the default locale, for
    /// `purpose`.
    ///
    /// # Errors
    /// As [`Catalog::load`].
    pub fn load_for(purpose: Purpose) -> Result<Self, CliError> {
        #[cfg(test)]
        loads::count();
        let core = core(purpose)?;
        let choice = Spelling::default();
        let spelling = spelling_set(&core, &choice, purpose)?;
        let diagrams = diagrams(core.pack())?;
        // The diagram rules and the spelling rule ship off: a `rules` or `categories` entry
        // turns them on.
        let off_by_default = diagrams
            .categories()
            .iter()
            .map(|c| CategoryName::of(diagrams.pack(), c.id()))
            .chain(spelling.iter().flat_map(|set| {
                set.categories()
                    .iter()
                    .map(|c| CategoryName::of(set.pack(), c.id()))
            }))
            .collect();
        let mut sets = vec![
            Arc::new(core),
            Arc::new(crate::lint_terms::casing_rule_set()?),
            Arc::new(diagrams),
        ];
        let spelling = spelling.map(|set| {
            sets.push(Arc::new(set));
            Box::new(SpellingSlot {
                at: sets.len() - 1,
                choice,
                purpose,
                built: Arc::new(Mutex::new(Bounded::new(MAX_BUILT_SPELLINGS))),
            })
        });
        Ok(Self {
            sets,
            spelling,
            off_by_default,
            content_not_applied: Vec::new(),
            plugin_terms: crate::lint_terms::PluginTerms::default(),
            settings_ignored: Vec::new(),
            context: None,
        })
    }

    /// Load the core and term-casing rules for `purpose`, then the rules of the synced plugins
    /// in `plugins`.
    /// A plugin tagger may not emit a tag in `reserved`, the context tags that the run's
    /// genres declare, and a plugin rule may not take the local id of a built-in rule, the
    /// term-casing rules included.
    ///
    /// # Errors
    /// As [`Catalog::load`], and the refusal of a plugin that does not load, under its own
    /// code.
    pub(crate) fn load_with(
        plugins: &RunPlugins,
        reserved: &[String],
        purpose: Purpose,
    ) -> Result<Self, CliError> {
        Self::load_with_typed(plugins, reserved, purpose).map_err(|r| *r.error)
    }

    /// As [`Catalog::load_with`], with the lock the plugin load checked against: `None` when
    /// `plugins` lists none.
    ///
    /// # Errors
    /// As [`Catalog::load_with`].
    pub(crate) fn load_with_lock(
        plugins: &RunPlugins,
        reserved: &[String],
        purpose: Purpose,
    ) -> Result<(Self, Option<slopvac_plugins::lock::Lockfile>), CliError> {
        let catalog = Self::load_for(purpose)?;
        let (synced, lock) = plugins
            .load_locked(reserved, &catalog.built_in(), purpose)
            .map_err(|r| *r.error)?;
        Ok((catalog.with_synced(synced), lock))
    }

    /// As [`Catalog::load_with`], with the typed cause of a plugin refusal.
    ///
    /// # Errors
    /// As [`Catalog::load_with`].
    pub(crate) fn load_with_typed(
        plugins: &RunPlugins,
        reserved: &[String],
        purpose: Purpose,
    ) -> Result<Self, Refused> {
        let catalog = Self::load_for(purpose)?;
        let synced = plugins.load_typed(reserved, &catalog.built_in(), purpose)?;
        Ok(catalog.with_synced(synced))
    }

    /// This catalogue with the rules, terms, genres, taggers and routes of `synced` added.
    pub(crate) fn with_synced(mut self, synced: Synced) -> Self {
        self.sets.extend(synced.sets);
        self.content_not_applied = synced.not_applied;
        self.plugin_terms = synced.terms;
        self.settings_ignored = synced.ignored;
        self.context = synced.context;
        self
    }

    /// A catalogue of the built-in rules of this one, which holds no plugin: the same rule
    /// sets, behind the same `Arc`s, and the same cache of built spelling sets. The catalogues
    /// of a run's configs each start from one, so the run builds the core rules once.
    pub(crate) fn share_core(&self) -> Self {
        debug_assert!(self.context.is_none(), "the core catalogue holds no plugin");
        Self {
            sets: self.sets.clone(),
            content_not_applied: Vec::new(),
            plugin_terms: crate::lint_terms::PluginTerms::default(),
            settings_ignored: Vec::new(),
            context: None,
            spelling: self.spelling.clone(),
            off_by_default: self.off_by_default.clone(),
        }
    }

    /// The rule sets of this catalogue, the core first. In a catalogue from
    /// [`Catalog::load`] these are the built-in rules that a plugin rule may not share a local
    /// id with.
    pub(crate) fn built_in(&self) -> Vec<&RuleSet> {
        self.sets.iter().map(AsRef::as_ref).collect()
    }

    /// Load the synced plugins in `plugins` against this catalogue's rules, as
    /// [`Catalog::load_with`] does, and keep nothing.
    ///
    /// # Errors
    /// The refusal of a plugin that does not load, under its own code, with its typed cause.
    pub(crate) fn check_plugins(
        &self,
        plugins: &RunPlugins,
        reserved: &[String],
    ) -> Result<(), Refused> {
        plugins
            .load_typed(reserved, &self.built_in(), Purpose::Describe)
            .map(drop)
    }

    /// A catalogue over `sets`, the first being the core rules. It holds no spelling rule,
    /// and every rule ships at the level of its definition.
    #[must_use]
    pub fn from_sets<S: Into<Arc<RuleSet>>>(sets: Vec<S>) -> Self {
        Self {
            sets: sets.into_iter().map(Into::into).collect(),
            spelling: None,
            off_by_default: BTreeSet::new(),
            content_not_applied: Vec::new(),
            plugin_terms: crate::lint_terms::PluginTerms::default(),
            settings_ignored: Vec::new(),
            context: None,
        }
    }

    /// This catalogue with `off` as the categories whose rules ship off.
    #[cfg(test)]
    #[must_use]
    pub(crate) fn with_off_by_default(mut self, off: BTreeSet<CategoryName>) -> Self {
        self.off_by_default = off;
        self
    }

    /// The categories whose rules ship off: the experimental diagram rules. Only a config
    /// `categories` or `rules` entry turns one on.
    #[must_use]
    pub fn off_by_default(&self) -> &BTreeSet<CategoryName> {
        &self.off_by_default
    }

    /// How many built spelling sets the catalogue holds for choices other than its own.
    #[cfg(test)]
    pub(crate) fn built_spellings(&self) -> usize {
        self.spelling
            .as_ref()
            .map_or(0, |slot| slot.built.lock().map_or(0, |built| built.len()))
    }

    /// The rule sets for an engine whose documents use `choice`: the shared sets, with the
    /// spelling rule of `choice` in place of the default one. Each choice is built once and
    /// then shared. `und` keeps the default rule, and the settings turn it off.
    ///
    /// # Errors
    /// `rules-unavailable` when the spelling rule of `choice` fails to load.
    pub(crate) fn sets_for(&self, choice: &Spelling) -> Result<Vec<Arc<RuleSet>>, CliError> {
        let mut sets = self.sets.clone();
        let Some(slot) = &self.spelling else {
            return Ok(sets);
        };
        if choice.is_off() || *choice == slot.choice {
            return Ok(sets);
        }
        // A poisoned map still holds only finished sets, so it stays usable.
        let mut built = slot.built.lock().unwrap_or_else(PoisonError::into_inner);
        let set = if let Some(set) = built.get(choice) {
            Arc::clone(set)
        } else {
            // A choice whose exemptions leave no substitution builds no spelling rule: its
            // slot holds a set without one, so the default rule is not run or described.
            let set = match spelling_set(&self.sets[0], choice, slot.purpose)? {
                Some(set) => set,
                None => RuleSet::from_categories(
                    self.sets[0].pack(),
                    std::iter::empty(),
                    &slot.purpose.options(),
                )
                .map_err(|err| RuleCatalogError::RulesUnavailable {
                    detail: err.to_string(),
                })?,
            };
            let set = Arc::new(set);
            built.insert(choice.clone(), Arc::clone(&set));
            set
        };
        sets[slot.at] = set;
        Ok(sets)
    }

    /// This catalogue with the spelling rule of `choice` in place of the default one, for a
    /// command that describes the rules of one config.
    ///
    /// # Errors
    /// As [`Catalog::sets_for`].
    pub(crate) fn with_spelling(mut self, choice: &Spelling) -> Result<Self, CliError> {
        self.sets = self.sets_for(choice)?;
        if let Some(slot) = &mut self.spelling
            && !choice.is_off()
        {
            slot.choice = choice.clone();
        }
        Ok(self)
    }

    /// The listed synced plugins whose files of some kinds the run does not apply, in the
    /// order the root config lists them.
    #[must_use]
    pub(crate) fn content_not_applied(&self) -> &[PluginContentNotAppliedNoticeData] {
        &self.content_not_applied
    }

    /// The entries of the listed synced plugins' terms files, in config order.
    pub(crate) fn plugin_terms(&self) -> &crate::lint_terms::PluginTerms {
        &self.plugin_terms
    }

    /// The `plugin-setting-ignored` warning of each key that a synced plugin's genre or style
    /// sets for another plugin, which the run drops.
    pub(crate) fn settings_ignored(&self) -> Vec<slopvac_model::Notice> {
        self.settings_ignored
            .iter()
            .map(|(plugin, key)| not_applied::ignored_notice(plugin, key))
            .collect()
    }

    /// The suffixes that `[hooks.extractors]` maps to a hook, which discovery selects.
    pub(crate) fn extractor_suffixes(&self) -> Vec<String> {
        self.context
            .as_ref()
            .map_or_default(RunContext::extractor_suffixes)
    }

    /// The mapped extractor route for a file named `name`, the longest suffix first.
    pub(crate) fn extractor_for(&self, name: &str) -> Option<&ExtractorRoute> {
        self.context.as_ref()?.extractor_for(name)
    }

    /// The reporter that the run's `--format` selected, or `None` for a built-in format.
    pub(crate) fn reporter(&self) -> Option<crate::plugin_host::Reporter> {
        self.context.as_ref().and_then(|c| c.binary.reporter())
    }

    /// The run is over: shut down the code plugins of this catalogue's routes but the selected
    /// reporter's, with the failures that their shutdowns found
    /// ([`formats::Routing::finish`]).
    pub(crate) fn finish(&self) -> Vec<CliError> {
        self.context
            .as_ref()
            .map_or_else(Vec::new, |c| c.binary.finish())
    }

    /// The genres and taggers of the run's synced plugins, or `None` when the engines use
    /// their built-in ones.
    pub(crate) const fn context(&self) -> Option<&RunContext> {
        self.context.as_ref()
    }

    /// Whether a route of this catalogue reaches a code plugin.
    pub(crate) fn calls_hooks(&self) -> bool {
        self.context.as_ref().is_some_and(RunContext::calls_hooks)
    }

    /// The styles, genre chains and configs that the run's settings resolve with: its packs',
    /// or the core pack's when no plugin loaded.
    pub(crate) fn presets(&self) -> &(dyn Presets + Send + Sync) {
        match &self.context {
            Some(context) => context.presets(),
            None => crate::lint_settings::presets(),
        }
    }

    /// The declared conflicts between the active styles of `listed`, in the run's packs or the
    /// core pack's when no plugin loaded.
    pub(crate) fn style_conflicts(&self, listed: &[String]) -> Vec<slopvac_styles::Conflict> {
        match &self.context {
            Some(context) => context.style_conflicts(listed),
            None => crate::lint_settings::core_presets().style_conflicts(listed),
        }
    }

    /// The engine for a group of documents: the sets for `spelling`, `settings`, the terms
    /// and blocklists of `terms`, and this catalogue's genres and taggers.
    ///
    /// # Errors
    /// As [`Catalog::sets_for`] and [`crate::lint_terms::build_with_entries`].
    pub(crate) fn engine_for(
        &self,
        spelling: &Spelling,
        settings: Settings,
        terms: &crate::lint_terms::TermInputs,
        cwd: &std::path::Path,
    ) -> Result<Engine, CliError> {
        self.engine_reading(
            spelling,
            settings,
            terms,
            cwd,
            &slopvac_terms::TermsFile::load,
        )
    }

    /// [`Catalog::engine_for`] with the terms files read through `read_terms`, so a test can
    /// change a file between the one read and anything that would read it again.
    ///
    /// # Errors
    /// As [`Catalog::engine_for`].
    pub(crate) fn engine_reading(
        &self,
        spelling: &Spelling,
        settings: Settings,
        terms: &crate::lint_terms::TermInputs,
        cwd: &std::path::Path,
        read_terms: &crate::lint_terms::ReadTerms<'_>,
    ) -> Result<Engine, CliError> {
        // The terms are read first: the declared single-word spellings join the spelling rule.
        let (spelling, entries) =
            crate::lint_terms::spelling_with_terms(spelling, terms, cwd, read_terms)?;
        let sets = self.sets_for(&spelling)?;
        crate::lint_terms::build_with_entries(self.context(), sets, settings, terms, entries, cwd)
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

    /// Every category with its plugin, core first. A category that two sets of one plugin
    /// hold, such as `ste-words` and the generated spelling rule, is listed once.
    pub fn plugin_categories(&self) -> impl Iterator<Item = (&PackId, &LoadedCategory)> {
        let mut seen: HashSet<(&str, &str)> = HashSet::new();
        self.sets
            .iter()
            .flat_map(|s| s.categories().iter().map(move |c| (s.pack(), c)))
            .filter(move |(p, c)| seen.insert((p.as_str(), c.id().as_str())))
    }

    /// Every category, core first, each once.
    pub fn categories(&self) -> impl Iterator<Item = &LoadedCategory> {
        self.plugin_categories().map(|(_, c)| c)
    }

    /// Every rule with its category, grouped by category in the order of
    /// [`Catalog::categories`]. A category that two sets hold lists the rules of both.
    #[must_use]
    pub fn category_rules(&self) -> Vec<(&LoadedCategory, &LoadedRule)> {
        self.plugin_categories()
            .flat_map(|(pack, category)| {
                self.sets
                    .iter()
                    .filter(move |s| s.pack() == pack)
                    .flat_map(|s| s.categories().iter())
                    .filter(move |c| c.id() == category.id())
                    .flat_map(|c| c.rules().iter())
                    .map(move |r| (category, r))
            })
            .collect()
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
        self.plugin_categories()
            .filter(|(p, c)| {
                plugin.is_none_or(|want| p.as_str() == want) && c.id().as_str() == name
            })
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

#[cfg(test)]
mod tests {
    use rstest::rstest;
    use slopvac_plugin_loader::Packs;

    use super::{Catalog, MAX_BUILT_SPELLINGS, Purpose};

    /// Each rule of `set` as its category, its id and the file it was read from, in order.
    fn rule_rows(set: &slopvac_rules::RuleSet) -> Vec<(String, String, std::path::PathBuf)> {
        set.categories()
            .iter()
            .flat_map(|c| {
                c.rules()
                    .iter()
                    .map(move |r| (c.id().to_string(), r.id().to_string(), r.file().to_owned()))
            })
            .collect()
    }

    /// A spelling choice that exempts the single word `word`.
    fn allowing(word: &str) -> crate::spelling::Spelling {
        let entry = slopvac_terms::TermEntry {
            term: word.to_owned(),
            variants: Vec::new(),
            kind: None,
            ignore_case: true,
            case_sensitive: false,
        };
        crate::spelling::Spelling::default().with_terms(&slopvac_terms::TermSet::new([entry]))
    }

    /// Under cache pressure, a hot choice that is touched between cold misses is built once.
    #[test]
    fn a_hot_spelling_choice_is_not_rebuilt_after_cold_misses() {
        let catalog = Catalog::load_for(Purpose::Match).expect("the rules load");
        let hot = allowing("hotword");
        let built_of = |sets: Vec<std::sync::Arc<slopvac_rules::RuleSet>>| {
            sets.into_iter()
                .find(|set| {
                    !catalog
                        .sets()
                        .iter()
                        .any(|own| std::sync::Arc::ptr_eq(set, own))
                })
                .expect("a built set")
        };
        // Holding the first `Arc` keeps its address from being reused by a rebuild.
        let built = built_of(catalog.sets_for(&hot).expect("hot"));
        for n in 0..(MAX_BUILT_SPELLINGS * 3) {
            catalog
                .sets_for(&allowing(&format!("cold{n}")))
                .expect("cold");
            let again = built_of(catalog.sets_for(&hot).expect("hot"));
            assert!(
                std::sync::Arc::ptr_eq(&again, &built),
                "the hot set was rebuilt after miss {n}"
            );
        }
    }

    /// The catalogue's core rules are the loader's: the same categories and rules, in the same
    /// order, read from the loader's own files, for listing and for matching alike.
    #[rstest]
    #[case::describe(Purpose::Describe)]
    #[case::matching(Purpose::Match)]
    fn the_catalogue_takes_its_core_rules_from_the_loader(#[case] purpose: Purpose) {
        let loader = Packs::core().expect("the core loads");
        let expected: Vec<_> = loader.rule_sets().flat_map(rule_rows).collect();
        assert!(
            expected.len() > 100,
            "the core carries the converted 2.x rules"
        );

        let catalog = Catalog::load_for(purpose).expect("the rules load");
        assert_eq!(rule_rows(&catalog.sets()[0]), expected);
    }

    /// The ids of the lexical rules of `catalog` on the JIT, then those on the interpreter,
    /// then those whose JIT was skipped for a variable-length lookbehind.
    fn jit_split(catalog: &Catalog) -> (Vec<String>, Vec<String>, Vec<String>) {
        let mut jit = Vec::new();
        let mut interpreted = Vec::new();
        let mut skipped = Vec::new();
        for set in catalog.sets() {
            for rule in set
                .categories()
                .iter()
                .flat_map(super::LoadedCategory::rules)
            {
                if let Some(m) = rule.matcher() {
                    let id = rule.id().to_string();
                    if m.jit_skipped_for_lookbehind() {
                        skipped.push(id.clone());
                    }
                    if m.is_jit() {
                        jit.push(id);
                    } else {
                        interpreted.push(id);
                    }
                }
            }
        }
        (jit, interpreted, skipped)
    }

    /// `rules`, `explain`, `inspect` and `reference` load through `Catalog::load`: their rules
    /// carry no JIT code, so they keep the memory budget they had before the JIT.
    #[test]
    fn the_catalogue_of_a_listing_command_has_no_jit_code() {
        let (jit, interpreted, skipped) = jit_split(&Catalog::load().expect("the rules load"));
        assert!(!interpreted.is_empty(), "the core rules have lexical rules");
        assert!(jit.is_empty(), "listing rules on the JIT: {jit:?}");
        assert!(
            skipped.is_empty(),
            "no JIT asked for, none skipped: {skipped:?}"
        );
    }

    /// `lint`, `fix`, `lsp` and `migrate` load for matching: every core pattern runs on the
    /// JIT where the target has one, except those with a variable-length lookbehind, which
    /// `slopvac-pcre2` keeps on the interpreter because PCRE2's JIT disagrees with it there
    /// (slopvac-8l4.3.99). PCRE2's own probe decides the set, so it is derived, not listed.
    #[test]
    fn the_catalogue_of_a_matching_command_runs_the_core_patterns_on_the_jit() {
        let has_jit = slopvac_text::Pattern::with_jit("a", false, true)
            .expect("a trivial pattern compiles")
            .is_jit();
        let (jit, mut interpreted, mut skipped) =
            jit_split(&Catalog::load_for(Purpose::Match).expect("the rules load"));
        assert!(
            !skipped.is_empty() && skipped.len() < jit.len() + interpreted.len(),
            "some, not all, core rules have a variable-length lookbehind: {skipped:?}"
        );
        assert!(
            !jit.iter().any(|id| skipped.contains(id)),
            "a skipped rule has JIT code: {skipped:?}"
        );
        if has_jit {
            interpreted.sort();
            skipped.sort();
            assert_eq!(
                interpreted, skipped,
                "core rules off the JIT must be exactly the skipped ones"
            );
        } else {
            assert!(jit.is_empty(), "JIT code on a target without one: {jit:?}");
        }
    }
}
