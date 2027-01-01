//! A loaded plugin, and the plugins a run knows.

use std::collections::HashSet;
use std::fmt;
use std::path::PathBuf;
use std::sync::{Arc, Mutex, PoisonError};

use semver::Version;
use slopvac_config::{
    Code as ConfigCode, ConfigLayer, PluginFile, PresetFailure, Presets, Setting,
};
use slopvac_context::{
    BudgetStop, CompiledGenre, DeclarativeTagger, DocumentView, GenreRegistry, GenreSpec,
    PatternBudget, Tag, TagRegistry, TagSink, Tagger, TaggerSpec,
};
use slopvac_model::PluginId;
use slopvac_plugins::sign::RESERVED_ID;
use slopvac_rules::{BudgetHit, CompileBudget, CompileOptions, PluginBudget, RuleSet};
use slopvac_styles::{Style, StyleError, StyleFile, StylePresets, StyleSource};

use crate::budget::{Budget, Limits, refusal};
use crate::expand::expand;
use crate::genre_layer::{GenreFile, display_path, settings};
use crate::name::is_local;
use crate::{
    ArtifactFault, Manifest, PluginLoadError, PluginPath, PluginSource, Provenance, Provides,
    QualifiedName, Reference, Registry, RegistryError, RuleFault, RuleProblem, Source, SourceError,
};

/// One plugin with its files read and checked.
#[derive(Debug)]
pub struct LoadedPlugin {
    manifest: Manifest,
    origin: Source,
    rules: Arc<RuleSet>,
    genres: Vec<(PluginPath, GenreFile)>,
    /// Each genre of a synced plugin as the load compiled its signals under the run budget, so
    /// the run's genre registry compiles nothing again. Empty for the core plugin, whose genres
    /// the binary compiles.
    compiled_genres: Vec<CompiledGenre>,
    taggers: Vec<TaggerSpec>,
    /// Each tagger of [`Self::taggers`] as the load compiled it under the run budget, so the
    /// run's tag registry compiles nothing again.
    compiled: Vec<Compiled>,
    styles: Vec<(PluginPath, String)>,
    configs: Vec<(PluginPath, String)>,
    prime: Vec<(PluginPath, String)>,
    /// The terms and blocklist files, read by the authoring load only.
    terms: Vec<(PluginPath, String)>,
    blocklists: Vec<(PluginPath, String)>,
    pub(crate) bytes: u64,
    pub(crate) pattern_bytes: u64,
}

/// A tagger that a plugin load compiled, shared between the plugin and the run's tag registry.
#[derive(Clone)]
struct Compiled(Arc<DeclarativeTagger>);

impl fmt::Debug for Compiled {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_tuple("Compiled").field(&self.0.id()).finish()
    }
}

impl Tagger for Compiled {
    fn id(&self) -> &str {
        self.0.id()
    }

    fn emitted_tags(&self) -> Vec<&str> {
        self.0.emitted_tags()
    }

    fn tag(&self, doc: &dyn DocumentView) -> Result<Vec<Tag>, slopvac_context::Error> {
        self.0.tag(doc)
    }

    fn tag_into(
        &self,
        doc: &dyn DocumentView,
        sink: &mut TagSink,
    ) -> Result<(), slopvac_context::Error> {
        self.0.tag_into(doc, sink)
    }
}

/// Compile a plugin genre's signals under the run budget. A heading or text signal pattern is
/// charged as a rule or tagger pattern is, so the first that crosses the budget stops the load.
/// The compiled genre carries only the rule levels of `spec` that `plugin` may set.
fn compile_genre(
    spec: &GenreSpec,
    plugin: &PluginId,
    budget: &mut Budget,
    (path, text): (&PluginPath, &str),
) -> Result<CompiledGenre, PluginLoadError> {
    let mut charging = Charging { budget, hit: None };
    let built =
        crate::genre_layer::owned_spec(plugin, spec).compile_within(plugin.as_str(), &mut charging);
    if let Some(hit) = charging.hit {
        return Err(hit.into());
    }
    built.map_err(|e| artifact(path, text, &e))
}

/// Charges the patterns of a tagger to the run budget as they compile, and keeps the budget that
/// stopped the compile.
struct Charging<'a> {
    budget: &'a mut Budget,
    hit: Option<BudgetHit>,
}

impl Charging<'_> {
    fn stop(&mut self, hit: BudgetHit) -> BudgetStop {
        self.hit = Some(hit);
        BudgetStop
    }
}

impl PatternBudget for Charging<'_> {
    fn reserve(&mut self, source_bytes: usize) -> Result<(), BudgetStop> {
        self.budget
            .reserve(source_bytes)
            .map_err(|hit| self.stop(hit))
    }

    fn settle(&mut self, source_bytes: usize, compiled_bytes: usize) -> Result<(), BudgetStop> {
        self.budget
            .settle(source_bytes, compiled_bytes)
            .map_err(|hit| self.stop(hit))
    }
}

/// No budget, for the built-in genres, which the binary compiles in.
struct Uncharged;

impl PatternBudget for Uncharged {
    fn reserve(&mut self, _source_bytes: usize) -> Result<(), BudgetStop> {
        Ok(())
    }

    fn settle(&mut self, _source_bytes: usize, _compiled_bytes: usize) -> Result<(), BudgetStop> {
        Ok(())
    }
}

/// Reads a plugin's files and counts the bytes against the per-plugin and the run budget.
struct Reader<'a> {
    source: &'a dyn PluginSource,
    budget: &'a mut Budget,
    bytes: u64,
}

/// The per-file cap that a kind of plugin file has when it is read.
#[derive(Clone, Copy)]
enum FileCap {
    /// No cap of its own: the source and the byte budgets bound the file.
    None,
    /// A rule or category file: 2 MiB, refused with `rules-file-too-large`.
    Rules,
    /// A style file: 1 MiB, refused with `style-too-large`.
    Style,
    /// A config file: 1 MiB, refused with `config-too-large`.
    Config,
}

impl Reader<'_> {
    fn read_all(
        &mut self,
        paths: &[PluginPath],
    ) -> Result<Vec<(PluginPath, String)>, PluginLoadError> {
        self.read_files(paths, FileCap::None)
    }

    /// [`Reader::read_all`] when `read` holds, and no file otherwise.
    fn read_when(
        &mut self,
        read: bool,
        paths: &[PluginPath],
    ) -> Result<Vec<(PluginPath, String)>, PluginLoadError> {
        if read {
            self.read_all(paths)
        } else {
            Ok(Vec::new())
        }
    }

    /// Read `paths` and refuse a file over the cap of its kind, before it is decoded.
    fn read_files(
        &mut self,
        paths: &[PluginPath],
        cap: FileCap,
    ) -> Result<Vec<(PluginPath, String)>, PluginLoadError> {
        paths
            .iter()
            .map(|p| {
                // A source that holds the bytes already says their length, so both byte budgets
                // are charged before the file is decoded: a file past what is left of a budget is
                // refused by that budget, whatever its bytes are. A file over the cap of its kind
                // is left to the read, which refuses it under the cap's own code.
                let kind_cap = match cap {
                    FileCap::None | FileCap::Rules => slopvac_rules::MAX_RULE_FILE_BYTES,
                    FileCap::Style => slopvac_styles::MAX_STYLE_BYTES,
                    FileCap::Config => slopvac_config::MAX_CONFIG_BYTES,
                };
                let known = self.source.byte_len(p).filter(|&len| len <= kind_cap);
                if let Some(len) = known {
                    self.charge(len)?;
                }
                let text = match cap {
                    FileCap::None => self.source.read(p)?,
                    FileCap::Rules => self
                        .source
                        .read_capped(p, slopvac_rules::MAX_RULE_FILE_BYTES)?,
                    FileCap::Style => self
                        .source
                        .read_capped(p, slopvac_styles::MAX_STYLE_BYTES)
                        .map_err(|e| match e {
                            SourceError::TooLarge { cap } => SourceError::StyleTooLarge {
                                style: stem(p).to_owned(),
                                cap,
                            },
                            other => other,
                        })?,
                    FileCap::Config => self
                        .source
                        .read_capped(p, slopvac_config::MAX_CONFIG_BYTES)
                        .map_err(|e| match e {
                            SourceError::TooLarge { cap } => SourceError::ConfigTooLarge {
                                path: p.as_str().to_owned(),
                                cap,
                            },
                            other => other,
                        })?,
                };
                if known.is_none() {
                    self.charge(text.len() as u64)?;
                }
                Ok((p.clone(), text))
            })
            .collect()
    }

    /// Count `len` bytes against the per-plugin and the run byte budget.
    fn charge(&mut self, len: u64) -> Result<(), PluginLoadError> {
        self.bytes = self.bytes.saturating_add(len);
        if self.bytes > self.budget.limits().plugin_bytes {
            return Err(refusal(
                PluginBudget::Bytes,
                self.budget.limits().plugin_bytes,
            ));
        }
        self.budget.charge_bytes(len)
    }
}

/// Reduce a parse failure of `text` to a location and a fixed reason.
fn artifact(path: &PluginPath, text: &str, source: &slopvac_context::Error) -> PluginLoadError {
    use slopvac_context::Error as E;
    if let E::PatternTooLong { len, max } = source {
        return PluginLoadError::TaggerPatternTooLong {
            path: path.as_str().to_owned(),
            len: *len,
            max: *max,
        };
    }
    let fault = match source {
        E::Yaml(_) => match slopvac_config::tree::parse_yaml(text) {
            Err(e) => return syntax(path, text, &e),
            Ok(_) => ArtifactFault::Schema {
                at: source.yaml_position(),
            },
        },
        E::Pattern { .. } | E::PatternTooLong { .. } => ArtifactFault::Pattern,
        E::Glob { .. } | E::GlobSet(_) | E::SignalGlob { .. } => ArtifactFault::Glob,
        _ => ArtifactFault::Invalid,
    };
    artifact_fault(path, fault)
}

fn artifact_fault(path: &PluginPath, fault: ArtifactFault) -> PluginLoadError {
    PluginLoadError::Artifact {
        path: path.as_str().to_owned(),
        fault,
    }
}

/// A YAML syntax error in `text`, as a line and column.
fn syntax(
    path: &PluginPath,
    text: &str,
    error: &slopvac_config::tree::ParseError,
) -> PluginLoadError {
    let at = error.span.as_ref().map_or(0, |s| s.start);
    let (line, column) = slopvac_config::tree::LineIndex::new(text).line_col(at);
    artifact_fault(path, ArtifactFault::Syntax { line, column })
}

fn rule_problems(errors: &slopvac_rules::LoadErrors, origin: Source) -> PluginLoadError {
    use slopvac_rules::LoadErrorKind as K;
    // A budget the loader refused, per plugin or per run, outranks the problems found before it
    // and keeps its code and data (`rules-budget-exceeded`, `data.budget`, `data.limit`). A
    // `rule-entries` refusal also keeps its rule file, which is its `data.path`.
    let crossed = errors.errors().iter().find_map(|e| match &e.kind {
        K::BudgetExceeded { budget, limit, .. } => {
            let refused = refusal(*budget, *limit);
            Some(if *budget == PluginBudget::RuleEntries {
                refused.at_file(&e.file)
            } else {
                refused
            })
        }
        _ => None,
    });
    if let Some(refusal) = crossed {
        return refusal;
    }
    PluginLoadError::Rules {
        problems: errors
            .errors()
            .iter()
            .map(|e| {
                // The embedded core keeps the loader's cause, so a core that does not load (a
                // build defect, such as an old linked PCRE2) names its rule and the remedy.
                // Every other source keeps a fixed reason (policies section 1.7).
                let fault = if origin == Source::Core {
                    RuleFault::Core {
                        detail: e.rule.as_ref().map_or_else(
                            || e.kind.to_string(),
                            |rule| format!("{rule}: {}", e.kind),
                        ),
                        code: e.kind.code(),
                    }
                } else {
                    RuleFault::from(&e.kind)
                };
                RuleProblem::new(e.file.display().to_string(), e.line, fault).with_column(e.column)
            })
            .collect(),
    }
}

/// Refuse each rule that sets `pos` when the manifest declares an extension API before the one
/// that added it ([`slopvac_model::ApiVersion::POS`]), so a plugin that needs `pos` cannot claim an API that a
/// host without it implements. The problems name the file and line of each rule, and no file
/// text.
fn refuse_pos_below_its_api(manifest: &Manifest, rules: &RuleSet) -> Result<(), PluginLoadError> {
    let declared = manifest.slopvac_api.get();
    if declared >= slopvac_model::ApiVersion::POS {
        return Ok(());
    }
    let problems: Vec<RuleProblem> = rules
        .rules()
        .filter(|rule| !rule.pos_conditions().is_empty())
        .map(|rule| {
            RuleProblem::new(
                rule.file().display().to_string(),
                rule.line(),
                RuleFault::PosNeedsApi {
                    declared,
                    needed: slopvac_model::ApiVersion::POS,
                },
            )
        })
        .collect();
    if problems.is_empty() {
        Ok(())
    } else {
        Err(PluginLoadError::Rules { problems })
    }
}

/// The embedded core compiled for the interpreter, shared by the presets, the catalogue and the
/// synced-plugin loads ([`LoadedPlugin::embedded_core`]).
static INTERPRETED_CORE: SharedCore = SharedCore::new();
/// The embedded core compiled for the JIT, shared by the callers that match documents.
static JIT_CORE: SharedCore = SharedCore::new();

/// One compiled embedded core, shared by every load for its purpose once a load has compiled it.
struct SharedCore {
    core: Mutex<Option<LoadedPlugin>>,
}

/// Whether [`SharedCore::get_or_load`] took the shared core or loaded it.
enum Taken {
    /// A copy of the core that an earlier load compiled.
    Shared(LoadedPlugin),
    /// The core that this call loaded, which the cell now shares.
    Loaded(LoadedPlugin),
}

impl SharedCore {
    const fn new() -> Self {
        Self {
            core: Mutex::new(None),
        }
    }

    /// A copy of the shared core, or else the core that `load` returns, which the cell then
    /// shares. `load` runs under the cell's lock, so a caller that arrives while another loads
    /// waits for that load instead of compiling the core again. A `load` that fails or panics
    /// shares nothing, and the next caller loads afresh.
    fn get_or_load(
        &self,
        load: impl FnOnce() -> Result<LoadedPlugin, PluginLoadError>,
    ) -> Result<Taken, PluginLoadError> {
        let mut shared = self.lock();
        if let Some(core) = shared.as_ref() {
            return Ok(Taken::Shared(core.share()));
        }
        let core = load()?;
        *shared = Some(core.share());
        Ok(Taken::Loaded(core))
    }

    /// The cell's lock. A load that panicked poisons it with nothing shared, so the next caller
    /// takes the lock and loads afresh.
    fn lock(&self) -> std::sync::MutexGuard<'_, Option<LoadedPlugin>> {
        self.core.lock().unwrap_or_else(PoisonError::into_inner)
    }
}

impl LoadedPlugin {
    /// Read the plugin in `source` and check its rules, genres and styles.
    ///
    /// `origin` says who supplies the plugin. The core plugin takes the binary's version, whatever
    /// its manifest says. Every plugin's declarative taggers load, each pattern charged to the
    /// run's compiled-pattern budget and capped at 8,192 bytes as written.
    ///
    /// # Errors
    /// [`PluginLoadError`] for a manifest that breaks the contract, a missing file, a rule that does
    /// not compile, a genre that does not parse, a glob entry, the id `core` in another plugin,
    /// or a core plugin with another id.
    pub fn load(source: &dyn PluginSource, origin: Source) -> Result<Self, PluginLoadError> {
        Self::load_within(source, origin, &mut Budget::default())
    }

    /// Like [`LoadedPlugin::load`], and charges what the plugin uses to `budget` as it goes: file
    /// bytes as each file is read, rules before any is compiled, and pattern bytes after. A
    /// plugin that crosses a budget stops the load at once.
    ///
    /// # Errors
    /// As [`LoadedPlugin::load`], and [`PluginLoadError::Budget`] when the
    /// plugin crosses a budget.
    pub fn load_within(
        source: &dyn PluginSource,
        origin: Source,
        budget: &mut Budget,
    ) -> Result<Self, PluginLoadError> {
        Self::load_compiled(source, origin, budget, &CompileOptions::default())
    }

    /// Like [`LoadedPlugin::load_within`], with the rules compiled under `options`.
    fn load_compiled(
        source: &dyn PluginSource,
        origin: Source,
        budget: &mut Budget,
        options: &CompileOptions,
    ) -> Result<Self, PluginLoadError> {
        // The manifest counts toward both byte budgets like any plugin file, before it is parsed.
        let (text, bytes) = Self::manifest_text(source, budget)?;
        budget.charge_bytes(bytes)?;
        let manifest = Self::parse_manifest(&text, origin)?;
        Self::load_rest(
            source,
            origin,
            budget,
            manifest,
            bytes,
            LoadFor::Run,
            options,
        )
    }

    /// The core plugin built into the binary, its rules compiled under `options`. It loads without
    /// the example check (`CompileOptions::skip_example_check`), whatever `options` says: a load
    /// cannot change the embedded plugin, and `slopvac-rules`' `core_rules.rs` runs that check on
    /// the same files. The check costs about a fifth of the core load. A rule shaped by the
    /// caller's options, such as an `allowed-words` placeholder filled from `allowed_words`,
    /// is still checked, because the caller's words can break its examples.
    pub(crate) fn load_embedded_core(
        budget: &mut Budget,
        options: &CompileOptions,
    ) -> Result<Self, PluginLoadError> {
        let options = CompileOptions {
            skip_example_check: true,
            ..options.clone()
        };
        Self::load_compiled(&crate::core_source(), Source::Core, budget, &options)
    }

    /// The embedded core under `options`, compiled once per process for each purpose: the
    /// interpreter (`CompileOptions::default`) and the JIT (only `jit` set). Every later call for
    /// that purpose gets a copy that shares the compiled rule set, so the presets, the catalogue
    /// and the synced-plugin loads of a run share one compiled core per purpose. Two cases
    /// compile the core afresh: options other than those two, and a budgeted synced-plugin load
    /// that cannot take the shared core ([`Self::embedded_core_within`]).
    pub(crate) fn embedded_core(options: &CompileOptions) -> Result<Self, PluginLoadError> {
        let jit = CompileOptions {
            jit: true,
            ..CompileOptions::default()
        };
        let cell = if *options == CompileOptions::default() {
            &INTERPRETED_CORE
        } else if *options == jit {
            &JIT_CORE
        } else {
            return Self::load_embedded_core(&mut Budget::default(), options);
        };
        match cell.get_or_load(|| Self::load_embedded_core(&mut Budget::default(), options))? {
            Taken::Shared(core) | Taken::Loaded(core) => Ok(core),
        }
    }

    /// A copy of this plugin that shares its compiled rule set and taggers. Only the embedded core
    /// cache shares a plugin, so no caller outside the crate holds two plugins over one rule set.
    fn share(&self) -> Self {
        Self {
            manifest: self.manifest.clone(),
            origin: self.origin,
            rules: Arc::clone(&self.rules),
            genres: self.genres.clone(),
            compiled_genres: self.compiled_genres.clone(),
            taggers: self.taggers.clone(),
            compiled: self.compiled.clone(),
            styles: self.styles.clone(),
            configs: self.configs.clone(),
            prime: self.prime.clone(),
            terms: self.terms.clone(),
            blocklists: self.blocklists.clone(),
            bytes: self.bytes,
            pattern_bytes: self.pattern_bytes,
        }
    }

    /// The interpreted embedded core, charged to `budget` with the bytes, rules and pattern bytes
    /// that a fresh load of it charges. When no load has compiled the core yet, it loads under
    /// `budget`, and the cell shares it only once that load succeeds: a refusal compiles what a
    /// fresh load compiles and leaves nothing shared. A compiled core is shared
    /// ([`Self::embedded_core`]) when `budget`'s per-plugin caps are no tighter than the defaults
    /// and the charge fits the run's limits. Otherwise the core loads afresh under `budget`, so a
    /// refusal names the same budget, limit and plugin as a fresh load.
    pub(crate) fn embedded_core_within(budget: &mut Budget) -> Result<Self, PluginLoadError> {
        Self::embedded_core_in(&INTERPRETED_CORE, budget)
    }

    /// [`Self::embedded_core_within`], with the compiled core shared through `cell`.
    fn embedded_core_in(cell: &SharedCore, budget: &mut Budget) -> Result<Self, PluginLoadError> {
        let interpreted = CompileOptions::default();
        // An interpreter load that succeeds under any budget compiles the same core as one under
        // the defaults, so the cell can share it.
        let core = match cell.get_or_load(|| Self::load_embedded_core(budget, &interpreted))? {
            Taken::Loaded(core) => return Ok(core),
            Taken::Shared(core) => core,
        };
        let defaults = Limits::default();
        let limits = budget.limits();
        if limits.plugin_files >= defaults.plugin_files
            && limits.plugin_bytes >= defaults.plugin_bytes
        {
            let mut charged = budget.clone();
            if charged.charge_plugin(&core).is_ok() {
                *budget = charged;
                return Ok(core);
            }
        }
        Self::load_embedded_core(budget, &interpreted)
    }

    /// Like [`LoadedPlugin::load_within`], and `check` sees the parsed manifest first. `check` runs
    /// before the load charges `budget` and before it reads any other file. A manifest that
    /// `check` refuses leaves the budget as it was. With [`LoadFor::Prime`] the load also expands,
    /// counts and reads the `prime` snippets.
    pub(crate) fn load_checked<E: From<PluginLoadError>>(
        source: &dyn PluginSource,
        origin: Source,
        budget: &mut Budget,
        load_for: LoadFor,
        check: impl FnOnce(&Manifest) -> Result<(), E>,
    ) -> Result<Self, E> {
        // The per-plugin cap bounds the parse. The charge waits until `check` accepts the
        // manifest.
        let (text, bytes) = Self::manifest_text(source, budget)?;
        let manifest = Self::parse_manifest(&text, origin)?;
        check(&manifest)?;
        budget.charge_bytes(bytes)?;
        // A plugin's patterns take the JIT while the run's JIT budget has room
        // (`Limits::run_jit_bytes`); a budget of zero keeps them on the interpreter.
        let options = CompileOptions {
            jit: budget.limits().run_jit_bytes > 0,
            ..CompileOptions::default()
        };
        Self::load_rest(source, origin, budget, manifest, bytes, load_for, &options)
            .map_err(E::from)
    }

    /// The manifest text and its length, refused over the per-plugin byte cap.
    fn manifest_text(
        source: &dyn PluginSource,
        budget: &Budget,
    ) -> Result<(String, u64), PluginLoadError> {
        let text = source.manifest_text()?;
        let bytes = text.len() as u64;
        if bytes > budget.limits().plugin_bytes {
            return Err(refusal(PluginBudget::Bytes, budget.limits().plugin_bytes));
        }
        Ok((text, bytes))
    }

    /// Parse the manifest and check its id against `origin`. The core takes the binary's
    /// version.
    fn parse_manifest(text: &str, origin: Source) -> Result<Manifest, PluginLoadError> {
        let mut manifest = Manifest::parse_allowing_core(text)?;
        let is_core = manifest.id.as_str() == RESERVED_ID;
        match (origin, is_core) {
            (Source::Core, false) => return Err(PluginLoadError::NotCore),
            (Source::Data | Source::Plugin, true) => return Err(PluginLoadError::ReservedId),
            _ => {}
        }
        if origin == Source::Core {
            manifest.version = Version::parse(env!("CARGO_PKG_VERSION"))
                .map_err(|_| PluginLoadError::BinaryVersion)?;
        }
        Ok(manifest)
    }

    /// Load the files of a charged manifest, with the rules compiled under `options`, and name
    /// the plugin in any refusal.
    fn load_rest(
        source: &dyn PluginSource,
        origin: Source,
        budget: &mut Budget,
        manifest: Manifest,
        bytes: u64,
        load_for: LoadFor,
        options: &CompileOptions,
    ) -> Result<Self, PluginLoadError> {
        let id = manifest.id.clone();
        // Only the core plugin compiled into the binary is trusted, so only its load skips the
        // refusal of one-step scans (`CompileOptions::trusted_patterns`, threat-model.md X1).
        // Files from disk loaded as `Source::Core` are checked like any plugin's, and no
        // source outside this crate can claim to be the embedded core.
        let options = CompileOptions {
            trusted_patterns: origin == Source::Core
                && source.is_builtin_core(crate::source::sealed::Seal),
            ..options.clone()
        };
        Self::load_files(source, origin, budget, manifest, bytes, load_for, &options)
            .map_err(|e| e.in_plugin(&id))
    }

    /// Read and check the files the manifest lists, once the manifest is in and charged, and
    /// compile the rules under `options`.
    fn load_files(
        source: &dyn PluginSource,
        origin: Source,
        budget: &mut Budget,
        mut manifest: Manifest,
        manifest_bytes: u64,
        load_for: LoadFor,
        options: &CompileOptions,
    ) -> Result<Self, PluginLoadError> {
        let with_prime = matches!(load_for, LoadFor::Prime | LoadFor::Author);
        manifest.provides = expand(source, &manifest.provides, with_prime)?;
        let provides = &manifest.provides;
        if file_count(provides, with_prime) > budget.limits().plugin_files {
            return Err(refusal(
                PluginBudget::Files,
                budget.limits().plugin_files as u64,
            ));
        }
        let patterns_before = budget.pattern_used();
        let mut reader = Reader {
            source,
            budget,
            bytes: manifest_bytes,
        };
        let categories = reader.read_files(&provides.categories, FileCap::Rules)?;
        // Count the rules before compiling any: a file that does not parse counts as none here
        // and fails in `from_sources` with its own location.
        for (path, text) in &categories {
            let file = PathBuf::from(path.as_str());
            if let Ok(n) = slopvac_rules::count_rules(&file, text) {
                reader.budget.charge_rules(n)?;
            }
        }
        // Each pattern reserves its source bytes before it compiles and is charged its compiled
        // size after, so the load stops at the first pattern that crosses the run budget.
        let rules = RuleSet::from_sources_budgeted(
            &manifest.id,
            categories
                .into_iter()
                .map(|(p, text)| (PathBuf::from(p.as_str()), text)),
            options,
            &mut *reader.budget,
        )
        .map_err(|e| rule_problems(&e, origin))?;
        refuse_pos_below_its_api(&manifest, &rules)?;
        let mut genres = Vec::new();
        let mut compiled_genres = Vec::new();
        for (path, text) in reader.read_all(&provides.genres)? {
            let spec = GenreSpec::from_yaml(&text)
                .and_then(|spec| spec.validate().map(|()| spec))
                .map_err(|e| artifact(&path, &text, &e))?;
            if !is_local(&spec.id) {
                return Err(artifact_fault(&path, ArtifactFault::Invalid));
            }
            if origin != Source::Core {
                let built =
                    compile_genre(&spec, &manifest.id, &mut *reader.budget, (&path, &text))?;
                compiled_genres.push(built);
            }
            let root =
                slopvac_config::tree::parse_yaml(&text).map_err(|e| syntax(&path, &text, &e))?;
            genres.push((path, GenreFile::new(spec, text, root)));
        }
        let mut taggers = Vec::new();
        let mut compiled = Vec::new();
        for (path, text) in reader.read_all(&provides.taggers)? {
            // Each pattern reserves its source bytes before it compiles and settles its compiled
            // size after, as a rule pattern does, so the first pattern that crosses the run
            // budget stops the compile and no later pattern of the tagger compiles.
            let mut charging = Charging {
                budget: &mut *reader.budget,
                hit: None,
            };
            let built = TaggerSpec::from_yaml(&text).and_then(|spec| {
                let tagger = spec.clone().compile_within(&mut charging)?;
                Ok((spec, tagger))
            });
            if let Some(hit) = charging.hit {
                return Err(hit.into());
            }
            let (spec, tagger) = built.map_err(|e| artifact(&path, &text, &e))?;
            taggers.push(spec);
            compiled.push(Compiled(Arc::new(tagger)));
        }
        let pattern_bytes = reader.budget.pattern_used().saturating_sub(patterns_before);
        let styles = reader.read_files(&provides.styles, FileCap::Style)?;
        let configs = reader.read_files(&provides.configs, FileCap::Config)?;
        // Only the prime command's and the authoring load read snippets. They count toward the
        // file and byte caps and budgets like every other file the load reads.
        let prime = reader.read_when(with_prime, &provides.prime)?;
        // A run reads the terms files of the plugins its config lists here, so they count toward
        // the byte budgets like every other file, and it never reads a blocklist. A plugin that
        // the run loads only because a listed plugin requires it adds no term, so the run does
        // not read its terms files. The prime command reads neither. The authoring load reads
        // both, so every file that `provides` lists is checked.
        let terms = reader.read_when(
            matches!(load_for, LoadFor::Run | LoadFor::Author),
            &provides.terms,
        )?;
        let blocklists = reader.read_when(load_for == LoadFor::Author, &provides.blocklists)?;
        let bytes = reader.bytes;
        Ok(Self {
            manifest,
            origin,
            rules: Arc::new(rules),
            genres,
            compiled_genres,
            taggers,
            compiled,
            styles,
            configs,
            prime,
            terms,
            blocklists,
            bytes,
            pattern_bytes,
        })
    }

    /// Count the JIT code of the plugin's patterns against `budget`, and compile each pattern it
    /// does not admit again for the interpreter. The plugins may come from a load under another
    /// budget ([`crate::load_synced_within`]), so registration counts their JIT code again
    /// under the run's own limits (slopvac-8l4.14.95).
    fn fit_jit(&mut self, budget: &mut Budget) -> Result<(), PluginLoadError> {
        let Some(rules) = Arc::get_mut(&mut self.rules) else {
            // The shared embedded core ([`Self::embedded_core`]) keeps its JIT code when
            // `budget` admits every pattern's, in the order `RuleSet::fit_jit` offers them, and
            // then nothing compiles again. Otherwise a plugin's rules are shared only once its run
            // has registered it, so this does not happen; a shared set would keep JIT code that
            // this budget did not count.
            let mut admitted = budget.clone();
            let fits = self
                .rules
                .rules()
                .filter_map(slopvac_rules::LoadedRule::matcher)
                .filter(|m| m.is_jit())
                .all(|m| admitted.admit_jit(m.jit_size()));
            if fits {
                *budget = admitted;
                return Ok(());
            }
            return Err(PluginLoadError::Rules {
                problems: Vec::new(),
            });
        };
        rules
            .fit_jit(budget)
            .map_err(|errors| rule_problems(&errors, self.origin))
    }

    /// The number of rules the plugin supplies.
    pub(crate) fn rule_count(&self) -> usize {
        self.rules
            .categories()
            .iter()
            .map(|c| c.rules().len())
            .sum()
    }

    /// The plugin's manifest.
    #[must_use]
    pub fn manifest(&self) -> &Manifest {
        &self.manifest
    }

    /// The plugin's rules.
    #[must_use]
    pub fn rules(&self) -> &RuleSet {
        &self.rules
    }

    /// The plugin's declarative taggers, in registration order.
    #[must_use]
    pub fn taggers(&self) -> &[TaggerSpec] {
        &self.taggers
    }

    /// The plugin's terms files and their text, in `provides` order. A run's load of a plugin
    /// that the config lists and the authoring load of [`Plugins::with_dir_within`] read them. For
    /// a plugin that a run loads only as a dependency, and for the prime command's load, this is
    /// empty.
    #[must_use]
    pub fn terms(&self) -> &[(PluginPath, String)] {
        &self.terms
    }

    /// The plugin's blocklist files and their text, in `provides` order. Only the authoring load
    /// of [`Plugins::with_dir_within`] reads them. For any other load this is empty.
    #[must_use]
    pub fn blocklists(&self) -> &[(PluginPath, String)] {
        &self.blocklists
    }

    fn provenance(&self, file: &PluginPath) -> Provenance {
        Provenance::new(
            self.manifest.id.clone(),
            self.manifest.version.clone(),
            self.origin,
            file.as_str(),
        )
    }
}

/// What a load reads: the files a run uses, or those and the `prime` snippets.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum LoadFor {
    /// Every kind but `prime` and blocklists, which a lint or other run does not read.
    Run,
    /// As [`LoadFor::Run`], without the terms files, for a plugin that a run loads only because
    /// a plugin the config lists requires it. Only the listed plugins' terms apply.
    RunDependency,
    /// Every kind but terms and blocklists, `prime` included, for the prime command.
    Prime,
    /// Every kind, `prime` included, for the authoring commands, which check every file that
    /// `provides` lists. The load also reads the blocklist files, which no run reads, so they
    /// count toward the byte budgets.
    Author,
}

/// One `prime` snippet of a loaded plugin, read by [`Plugins::with_synced_for_prime`].
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
#[non_exhaustive]
pub struct PrimeSnippet<'a> {
    /// The plugin that ships the snippet.
    pub plugin: &'a PluginId,
    /// The snippet file, relative to the plugin root.
    pub path: &'a str,
    /// The snippet text, as UTF-8.
    pub text: &'a str,
}

/// The number of files a `provides` table lists for a load: every kind but `prime`, which only
/// the prime command's and the authoring load (`with_prime`) read and count.
fn file_count(p: &Provides, with_prime: bool) -> usize {
    let prime = if with_prime { p.prime.len() } else { 0 };
    prime
        + [
            &p.categories,
            &p.styles,
            &p.genres,
            &p.terms,
            &p.taggers,
            &p.configs,
            &p.blocklists,
        ]
        .into_iter()
        .map(Vec::len)
        .sum::<usize>()
}

/// The files that the `provides` table of the plugin in `source` names once the loader has expanded
/// its globs, the `prime` list included, as [`LoadedPlugin`] reads them. It reads the manifest and
/// lists the plugin, and reads no other file, so it checks nothing else about the plugin and runs
/// none of its code. `origin` decides which ids the manifest may use, as for a load.
///
/// # Errors
/// [`PluginLoadError`] for a manifest that does not parse, an id that `origin` refuses, a glob over
/// the limits or that does not parse, and a plugin that cannot be listed.
pub fn expanded_provides(
    source: &dyn PluginSource,
    origin: Source,
) -> Result<Provides, PluginLoadError> {
    let text = source.manifest_text()?;
    let manifest = LoadedPlugin::parse_manifest(&text, origin)?;
    expand(source, &manifest.provides, true)
}

/// The name that lint gives a file a plugin provides: its file name without the last dotted
/// suffix. A dotfile such as `.first` gives the empty name.
#[must_use]
pub fn stem(path: &PluginPath) -> &str {
    let file = path.as_str().rsplit('/').next().unwrap_or_default();
    file.rsplit_once('.').map_or(file, |(stem, _)| stem)
}

/// The ids and the emitted tags of the engine's built-in taggers, read from the registry that
/// runs them. The two are separate names: a tagger may emit a tag that is not its id.
struct BuiltIn {
    ids: Vec<String>,
    tags: Vec<String>,
}

fn built_in_taggers() -> &'static BuiltIn {
    static BUILT_IN: std::sync::OnceLock<BuiltIn> = std::sync::OnceLock::new();
    BUILT_IN.get_or_init(|| {
        #[expect(
            clippy::expect_used,
            reason = "the built-in registry is bundled data that the context crate's tests load"
        )]
        let registry = slopvac_context::builtin_registry().expect("the built-in taggers load");
        #[expect(
            clippy::expect_used,
            reason = "the built-in genres are bundled data that the context crate's tests load"
        )]
        let declared = slopvac_context::DeclaredContextTagger::builtin_tags()
            .expect("the built-in genres load");
        // The declared-context tagger runs outside the registry, so add its id and tags.
        let mut ids: Vec<String> = registry.ids().into_iter().map(str::to_owned).collect();
        ids.push(slopvac_context::DeclaredContextTagger::ID.to_owned());
        let mut tags: Vec<String> = registry
            .emitted_tags()
            .into_iter()
            .map(str::to_owned)
            .collect();
        tags.extend(declared);
        BuiltIn { ids, tags }
    })
}

/// Refuse a tagger that takes the id of an earlier plugin's tagger, or emits a context tag that a
/// core tagger emits. A synced plugin may add tags and taggers, never stand in for the core's:
/// the core rules read those tags, so a plugin that set `procedure` could turn them on or off.
/// The tags in `reserved`, which a config declares for its genres, are held back the same way.
/// Each refusal is [`PluginLoadError::TaggerCollision`], which names the plugin and the tagger id.
fn check_taggers(plugins: &[LoadedPlugin], reserved: &[String]) -> Result<(), PluginLoadError> {
    // The core's taggers first, wherever the core sits in the list.
    let core_taggers = || {
        plugins
            .iter()
            .filter(|p| p.origin == Source::Core)
            .flat_map(|p| p.taggers.iter())
    };
    let built_in = built_in_taggers();
    let mut core_tags: HashSet<&str> = core_taggers().map(|t| t.tag.as_str()).collect();
    core_tags.extend(built_in.tags.iter().map(String::as_str));
    core_tags.extend(reserved.iter().map(String::as_str));
    let mut ids: HashSet<&str> = core_taggers().map(|t| t.id.as_str()).collect();
    ids.extend(built_in.ids.iter().map(String::as_str));
    for plugin in plugins.iter().filter(|p| p.origin != Source::Core) {
        for spec in &plugin.taggers {
            if core_tags.contains(spec.tag.as_str()) || !ids.insert(spec.id.as_str()) {
                return Err(PluginLoadError::TaggerCollision {
                    plugin: plugin.manifest.id.to_string(),
                    tagger: spec.id.clone(),
                });
            }
        }
        // A code tagger is held to the same reserved kinds, and its id may not repeat a
        // declarative tagger of its plugin. Two plugins may emit one plugin tag, and code
        // taggers are qualified by plugin, so their ids never meet.
        let declared: HashSet<&str> = plugin.taggers.iter().map(|t| t.id.as_str()).collect();
        let hooks = plugin.manifest.plugin.iter().flat_map(|p| &p.hooks);
        for hook in hooks.filter(|h| h.kind == crate::TAGGER_KIND) {
            if hook.tags.iter().any(|t| core_tags.contains(t.as_str()))
                || declared.contains(hook.id.as_str())
            {
                return Err(PluginLoadError::TaggerCollision {
                    plugin: plugin.manifest.id.to_string(),
                    tagger: hook.id.clone(),
                });
            }
        }
    }
    Ok(())
}

/// Refuse a plugin that supplies a rule with the local id of one the core plugin supplies, and any
/// rule whose qualified id another plugin supplies. Rule ids are qualified by plugin
/// (`<plugin>:<category>.<rule>`, docs/contract/plugins.md, section 2), so two plugins may share
/// a bare id. The core is different: a bare key reads as the first plugin with that rule, so a
/// plugin with a core rule id would overwrite or switch off the core's. A category is keyed by
/// plugin and id, so a plugin category that shares an id with a core category is legal.
///
/// A core clash outranks a duplicate qualified id. Within each class, the error names the
/// lowest qualified id, compared as the whole `<plugin>:<category>.<rule>` text byte by byte, so
/// the plugin and the rule it names are the same for any reordering of the same loaded entries,
/// whether the entries are plugins or the categories inside them. A plugin loaded twice counts
/// as two entries. Nothing from the plugin loads.
///
/// `built_in` holds rule sets that the caller ships beside the core plugin, such as the
/// term-casing rules. Their ids count as the core's.
fn check_rule_ids(plugins: &[LoadedPlugin], built_in: &[&RuleSet]) -> Result<(), PluginLoadError> {
    // Each rule of each plugin or core, with the id of the plugin that supplies it.
    let rules_of = |plugin: &LoadedPlugin| -> Vec<(String, slopvac_model::RuleId)> {
        plugin
            .rules
            .categories()
            .iter()
            .flat_map(slopvac_rules::LoadedCategory::rules)
            .map(|r| (plugin.manifest.id.to_string(), r.id().clone()))
            .collect()
    };
    let built_in_rules = built_in
        .iter()
        .flat_map(|set| set.categories().iter())
        .flat_map(slopvac_rules::LoadedCategory::rules)
        .map(|r| r.id().local().to_owned());
    let refusal =
        |(plugin, id): &(String, slopvac_model::RuleId)| PluginLoadError::RuleIdCollision {
            plugin: plugin.clone(),
            rule: id.local().to_owned(),
        };
    // The core's ids first, wherever the core sits in the list, so no plugin escapes the check
    // by coming before it.
    let core_rules: HashSet<String> = plugins
        .iter()
        .filter(|p| p.origin == Source::Core)
        .flat_map(rules_of)
        .map(|(_, id)| id.local().to_owned())
        .chain(built_in_rules)
        .collect();
    let core_clash = plugins
        .iter()
        .filter(|p| p.origin != Source::Core)
        .flat_map(rules_of)
        .filter(|(_, id)| core_rules.contains(id.local()))
        .min_by(|(_, a), (_, b)| a.as_str().cmp(b.as_str()));
    if let Some(found) = &core_clash {
        return Err(refusal(found));
    }
    let all: Vec<(String, slopvac_model::RuleId)> = plugins.iter().flat_map(rules_of).collect();
    let mut seen: HashSet<&str> = HashSet::new();
    let duplicate = all
        .iter()
        .filter(|(_, id)| !seen.insert(id.as_str()))
        .min_by(|(_, a), (_, b)| a.as_str().cmp(b.as_str()));
    if let Some(found) = duplicate {
        return Err(refusal(found));
    }
    Ok(())
}

/// The plugins a run knows, with their genres and styles by qualified name.
#[derive(Debug)]
pub struct Plugins {
    loaded: Vec<LoadedPlugin>,
    genres: Registry<GenreFile>,
    styles: Registry<String>,
}

impl Plugins {
    /// Register the genres and styles of `plugins`, in order. A plugin tagger may not emit any tag
    /// in `reserved`, the context tags that the project's config declares for its genres (see
    /// `GenreRegistry::declared_context_tags`). A caller with no such contexts passes `&[]`.
    ///
    /// # Errors
    /// [`PluginLoadError::Budget`] when the plugins together pass a cap (X3),
    /// [`PluginLoadError::Registry`] when two plugins supply the same qualified name,
    /// [`PluginLoadError::MissingParent`] for a genre that extends one no plugin supplies,
    /// [`PluginLoadError::GenreCycle`] for a genre that extends itself through its parents,
    /// [`PluginLoadError::PresetParentForeign`] for a plugin genre or style that extends one another
    /// plugin supplies, the core included, or a plugin genre whose `styles` names such a style,
    /// [`PluginLoadError::UnresolvedStyle`] for a plugin genre whose `styles` do not resolve: a
    /// style or parent that no plugin or two plugins supply, or a cycle of parents,
    /// [`PluginLoadError::Style`] for a plugin style that does not load as a plugin style, and
    /// [`PluginLoadError::TaggerCollision`] (`plugin-tagger-collision`) for a plugin tagger that takes
    /// the id of another tagger or emits a tag that a built-in tagger, a built-in genre or
    /// `reserved` supplies.
    pub fn new(plugins: Vec<LoadedPlugin>, reserved: &[String]) -> Result<Self, PluginLoadError> {
        Self::new_within(plugins, Limits::default(), reserved)
    }

    /// Like [`Plugins::new`], under `limits` for the run.
    ///
    /// # Errors
    /// As [`Plugins::new`].
    pub fn new_within(
        plugins: Vec<LoadedPlugin>,
        limits: Limits,
        reserved: &[String],
    ) -> Result<Self, PluginLoadError> {
        Self::new_checked(plugins, limits, reserved, &[])
    }

    /// Like [`Plugins::new_within`], with the rules of `built_in`, the sets the caller ships beside
    /// the core plugin, counted as the core's in the one rule id check.
    pub(crate) fn new_checked(
        plugins: Vec<LoadedPlugin>,
        limits: Limits,
        reserved: &[String],
        built_in: &[&RuleSet],
    ) -> Result<Self, PluginLoadError> {
        let mut plugins = plugins;
        let mut budget = Budget::new(limits);
        for plugin in &mut plugins {
            budget
                .charge_plugin(plugin)
                .map_err(|e| e.in_plugin(&plugin.manifest.id))?;
            plugin
                .fit_jit(&mut budget)
                .map_err(|e| e.in_plugin(&plugin.manifest.id))?;
        }
        check_taggers(&plugins, reserved)?;
        check_rule_ids(&plugins, built_in)?;
        let mut genres = Registry::new();
        let mut styles = Registry::new();
        for plugin in &plugins {
            for (path, file) in &plugin.genres {
                // The load already checked the id, so a refusal here is a defect upstream; it
                // still reports the file and never the id.
                let name = QualifiedName::new(plugin.manifest.id.clone(), file.spec.id.clone())
                    .map_err(|_| artifact_fault(path, ArtifactFault::Invalid))?;
                genres.insert(name, file.clone(), plugin.provenance(path))?;
            }
            for (path, text) in &plugin.styles {
                let name = QualifiedName::new(plugin.manifest.id.clone(), stem(path))?;
                if plugin.origin != Source::Core {
                    check_plugin_style(plugin, path, text)?;
                }
                styles.insert(name, text.clone(), plugin.provenance(path))?;
            }
        }
        check_genre_graph(&genres)?;
        check_style_parents(&styles)?;
        check_genre_styles(&genres, &styles)?;
        Ok(Self {
            loaded: plugins,
            genres,
            styles,
        })
    }

    /// The core plugin followed by the plugin whose files are in the directory `dir`, checked as
    /// a lint run checks a synced plugin: the same `slopvac_api` check before anything past the
    /// manifest is read, the same budgets under `limits`, the same tagger rule for `reserved`,
    /// the same rule id check, with the rules of `built_in` counted as the core's, and the same
    /// check of what the plugin requires of `core`. Unlike a lint run, the load also reads the
    /// plugin's `prime` snippets, so it checks every file that `provides` lists. The plugin is
    /// read in place, with no lock,
    /// store, signature or trust check, so its author can check it before it is published. Its
    /// requirements on other plugins are not checked, because no lock names them.
    ///
    /// # Errors
    /// [`crate::SyncedError::ApiUnsupported`] and [`crate::SyncedError::RequirementUnmet`], and
    /// [`crate::SyncedError::Plugin`] as [`LoadedPlugin::load_within`] for either plugin and as
    /// [`Plugins::new_within`].
    pub fn with_dir_within(
        dir: &std::path::Path,
        limits: Limits,
        reserved: &[String],
        built_in: &[&RuleSet],
    ) -> Result<Self, crate::SyncedError> {
        Self::with_source_within(&crate::DirSource::new(dir), limits, reserved, built_in)
    }

    /// Like [`Plugins::with_dir_within`], with the plugin's files read from `source`, such as a
    /// [`crate::MemorySource`] over the files that `plugins build` captured, so the files that
    /// the load checks are the ones that the build plugins.
    ///
    /// # Errors
    /// As [`Plugins::with_dir_within`].
    pub fn with_source_within(
        source: &dyn PluginSource,
        limits: Limits,
        reserved: &[String],
        built_in: &[&RuleSet],
    ) -> Result<Self, crate::SyncedError> {
        let mut budget = Budget::new(limits);
        let core = LoadedPlugin::embedded_core_within(&mut budget)?;
        let plugin = LoadedPlugin::load_checked(
            source,
            Source::Data,
            &mut budget,
            LoadFor::Author,
            crate::synced::check_api,
        )?;
        crate::synced::check_core_requirements(&plugin)?;
        Ok(Self::new_checked(
            vec![core, plugin],
            limits,
            reserved,
            built_in,
        )?)
    }

    /// The core plugin from the copy inside the binary, its patterns compiled for the
    /// interpreter.
    ///
    /// # Errors
    /// [`PluginLoadError`] when the embedded plugin does not load.
    pub fn core() -> Result<Self, PluginLoadError> {
        Self::core_with(&CompileOptions::default())
    }

    /// The core plugin from the copy inside the binary, its patterns compiled under `options`.
    /// A caller that matches documents asks for the JIT (`CompileOptions::jit`), which runs the
    /// core patterns several times faster. A caller that only lists or describes rules keeps
    /// the default, because JIT code adds to peak memory. A plugin load takes the JIT from its
    /// [`crate::Limits::run_jit_bytes`] instead. The interpreter and the JIT core each compile
    /// once per process, and every later load with the same options shares that compiled rule
    /// set, as do synced-plugin loads. Two cases compile the core afresh: options other than the
    /// default and the default with `jit` set, and a budgeted synced-plugin load whose per-plugin
    /// caps are tighter than the defaults or whose run limits the core's charge does not fit.
    ///
    /// # Errors
    /// [`PluginLoadError`] when the embedded plugin does not load.
    pub fn core_with(options: &CompileOptions) -> Result<Self, PluginLoadError> {
        let core = LoadedPlugin::embedded_core(options)?;
        // The core cannot collide with itself, so it reserves nothing.
        Self::new(vec![core], &[])
    }

    /// The loaded plugins, in load order.
    #[must_use]
    pub fn plugins(&self) -> &[LoadedPlugin] {
        &self.loaded
    }

    /// Every plugin's rule set, in load order.
    pub fn rule_sets(&self) -> impl Iterator<Item = &RuleSet> {
        self.loaded.iter().map(LoadedPlugin::rules)
    }

    /// The `prime` snippets of every plugin, in load order and then in the order of the
    /// expanded `prime` list. Only [`Plugins::with_synced_for_prime`] reads snippets: any other
    /// load yields none.
    pub fn prime_snippets(&self) -> impl Iterator<Item = PrimeSnippet<'_>> {
        self.loaded.iter().flat_map(|p| {
            p.prime.iter().map(|(path, text)| PrimeSnippet {
                plugin: &p.manifest.id,
                path: path.as_str(),
                text,
            })
        })
    }

    /// Every plugin's rule set, in load order, shared. A rule set does not clone, so a caller
    /// that builds several engines shares each one, and the plugins keep their genres, styles and
    /// configs for the run's presets.
    #[must_use]
    pub fn shared_rule_sets(&self) -> Vec<Arc<RuleSet>> {
        self.loaded.iter().map(|p| Arc::clone(&p.rules)).collect()
    }

    /// Every genre in load order, then file order. Order breaks detection ties.
    pub fn genres(&self) -> impl Iterator<Item = &GenreSpec> {
        self.loaded
            .iter()
            .flat_map(|p| p.genres.iter().map(|(_, g)| &g.spec))
    }

    /// Every declarative tagger, in load order.
    pub fn taggers(&self) -> impl Iterator<Item = &TaggerSpec> {
        self.loaded.iter().flat_map(|p| p.taggers.iter())
    }

    /// The taggers of a run over these plugins: the engine's built-in taggers, then each
    /// synced plugin's declarative taggers in load order, under their bare ids. The load has
    /// already refused a plugin tagger id that another tagger has, so no id is qualified.
    /// The core's declarative taggers are among the built-in ones, and the plugins' are those
    /// that the load compiled.
    ///
    /// # Errors
    /// The registry's refusal of a built-in tagger, or of an id it holds twice, which the
    /// load rules out.
    pub fn tag_registry(&self) -> Result<TagRegistry, slopvac_context::Error> {
        let mut registry = slopvac_context::builtin_registry()?;
        for plugin in self.loaded.iter().filter(|p| p.origin != Source::Core) {
            for tagger in &plugin.compiled {
                registry.register(Box::new(tagger.clone()))?;
            }
        }
        Ok(registry)
    }

    /// The genres of a run over these plugins: the built-in genres under their bare ids, in the
    /// order the binary ships them, then each synced plugin's under `<plugin>:<genre>`, as the
    /// load compiled them. A run with plugins therefore reports a built-in genre as a run
    /// without them does. The default genre is the built-in `consumer`.
    ///
    /// The plugins follow `listed`, the order the root config lists them in, so a detection tie
    /// goes to the plugin listed last (plugins.md, section 4). A plugin that only a listed one
    /// requires comes before every listed plugin. Loading keeps dependency order.
    ///
    /// # Errors
    /// The registry's refusal of a genre, which the load has already checked.
    pub fn genre_registry(
        &self,
        listed: &[PluginId],
    ) -> Result<GenreRegistry, slopvac_context::Error> {
        let mut genres = Vec::new();
        for (_, text) in slopvac_context::GENRE_FILES {
            genres.push(GenreSpec::from_yaml(text)?.compile_within(RESERVED_ID, &mut Uncharged)?);
        }
        let mut plugins: Vec<&LoadedPlugin> = self
            .loaded
            .iter()
            .filter(|p| p.origin != Source::Core)
            .collect();
        plugins.sort_by_key(|p| {
            listed
                .iter()
                .position(|id| *id == p.manifest.id)
                .map_or(0, |at| at + 1)
        });
        for plugin in plugins {
            genres.extend(plugin.compiled_genres.iter().cloned());
        }
        GenreRegistry::from_compiled_with_bare(genres, "consumer", RESERVED_ID)
    }

    /// The genre names of these plugins with who supplies each, for resolving a name that a
    /// config or a document writes as [`Plugins::resolve_genre`] does, after the plugins are gone.
    #[must_use]
    pub fn genre_names(&self) -> Registry<()> {
        self.genres.names()
    }

    /// Each `(plugin, key)` that a synced plugin's genre or style file sets but may not: a key of
    /// another plugin, core included, a style's `terms` key such as `terms.allow`, or a genre's
    /// `profile`, in load
    /// order and then file order. The genre chain and the style layers leave those keys out
    /// (threat-model.md, X6). A style file that does not parse sets none.
    #[must_use]
    pub fn ignored_settings(&self) -> Vec<(PluginId, String)> {
        let mut out = Vec::new();
        for plugin in self.loaded.iter().filter(|p| p.origin != Source::Core) {
            let id = &plugin.manifest.id;
            let genres = plugin
                .genres
                .iter()
                .flat_map(|(_, genre)| crate::genre_layer::foreign_keys(id, genre));
            let styles = plugin.styles.iter().flat_map(|(path, text)| {
                Style::parse_plugin(stem(path), StyleFile::new(id.as_str(), path.as_str()), text)
                    .map_or_default(|style| style.ignored_keys(id.as_str()))
            });
            out.extend(genres.chain(styles).map(|key| (id.clone(), key)));
        }
        out
    }

    /// Resolve a genre name written at `at`: `<plugin>:<genre>` names one genre, and a bare name
    /// needs exactly one plugin to define it.
    ///
    /// # Errors
    /// [`RegistryError::Ambiguous`] with the code `plugin-name-ambiguous` when two plugins (the core
    /// included) define the bare name. The error names both qualified ids and points at `at`.
    /// [`RegistryError::Unknown`] when no plugin defines it.
    pub fn resolve_genre(
        &self,
        name: &str,
        at: &Reference,
    ) -> Result<(&GenreSpec, &Provenance), RegistryError> {
        let entry = self.genres.resolve_at(name, at)?;
        Ok((&entry.value.spec, &entry.provenance))
    }

    /// Like [`Plugins::resolve_genre`], for a style name.
    ///
    /// # Errors
    /// As for [`Plugins::resolve_genre`].
    pub fn resolve_style(&self, name: &str, at: &Reference) -> Result<&Provenance, RegistryError> {
        Ok(&self.styles.resolve_at(name, at)?.provenance)
    }

    /// Check that resolving each name of the `styles` list `listed` meets no bare style name that
    /// two plugins, the core included, define: neither a listed name nor the `extends` parent of a
    /// style that it reaches. Each listed name resolves on its own, so an unknown name earlier in
    /// the list does not hide an ambiguity after it.
    ///
    /// # Errors
    /// [`RegistryError::Ambiguous`] for the first such name, pointing at `at` when given.
    pub fn check_style_names(
        &self,
        listed: &[String],
        at: Option<&Reference>,
    ) -> Result<(), RegistryError> {
        let source = PluginStyles(&self.styles);
        let Some(name) = listed.iter().find_map(|one| {
            match slopvac_styles::resolve(std::slice::from_ref(one), &source) {
                Err(StyleError::Ambiguous { name, .. }) => Some(name),
                _ => None,
            }
        }) else {
            return Ok(());
        };
        match at {
            Some(at) => self.styles.resolve_at(&name, at),
            None => self.styles.resolve(&name),
        }
        .map(|_| ())
    }

    /// The styles of the loaded plugins, as a source for the style resolver.
    #[must_use]
    pub const fn style_source(&self) -> PluginStyles<'_> {
        PluginStyles(&self.styles)
    }

    fn style_presets(&self) -> StylePresets<PluginStyles<'_>> {
        StylePresets(PluginStyles(&self.styles))
    }

    /// The genre and its ancestors, lowest first, each once. Each genre's `styles` come after
    /// its parents and before its own settings, in order, in the genre layer (config.md,
    /// sections 1.1 and 1.3.1). A bare style name names a style of the genre's plugin.
    fn chain(&self, name: &str, seen: &mut HashSet<String>, out: &mut Vec<Vec<Setting>>) {
        let Ok(entry) = self.genres.resolve(name) else {
            return;
        };
        let p = &entry.provenance;
        if !seen.insert(format!("{}:{}", p.plugin, entry.value.spec.id)) {
            return;
        }
        for parent in &entry.value.spec.extends {
            self.chain(&parent_name(&p.plugin, parent), seen, out);
        }
        let styles: Vec<String> = entry
            .value
            .spec
            .styles
            .iter()
            .map(|s| parent_name(&p.plugin, s))
            .collect();
        for mut layer in self.style_presets().style_layers(&styles) {
            for setting in &mut layer {
                setting.source.layer = ConfigLayer::Genre;
            }
            out.push(layer);
        }
        out.push(settings(&p.plugin, &p.file, &entry.value));
    }
}

/// A parent written `<plugin>:<name>` names a plugin; a bare one means the child's plugin.
fn parent_name(plugin: &PluginId, parent: &str) -> String {
    if parent.contains(':') {
        parent.to_owned()
    } else {
        format!("{plugin}:{parent}")
    }
}

/// Refuse a genre whose parents are missing or lead back to it.
fn check_genre_graph(genres: &Registry<GenreFile>) -> Result<(), PluginLoadError> {
    /// Qualified names of the genres on the path from the root of this walk, and the done ones.
    fn visit(
        genres: &Registry<GenreFile>,
        name: &str,
        walking: &mut Vec<String>,
        done: &mut HashSet<String>,
    ) -> Result<(), PluginLoadError> {
        if done.contains(name) {
            return Ok(());
        }
        let Ok(entry) = genres.resolve(name) else {
            // The caller reports the parent as missing; a root is always registered.
            return Ok(());
        };
        let (line, column) = entry.value.locate(&["extends"]);
        if walking.iter().any(|w| w == name) {
            return Err(PluginLoadError::GenreCycle {
                path: entry.provenance.file.clone(),
                line,
                column,
            });
        }
        walking.push(name.to_owned());
        for parent in &entry.value.spec.extends {
            let qualified = parent_name(&entry.provenance.plugin, parent);
            check_parent_owner(&entry.provenance, namespace(&qualified))?;
            if genres.resolve(&qualified).is_err() {
                return Err(PluginLoadError::MissingParent {
                    path: entry.provenance.file.clone(),
                    line,
                    column,
                });
            }
            visit(genres, &qualified, walking, done)?;
        }
        walking.pop();
        done.insert(name.to_owned());
        Ok(())
    }
    let mut done = HashSet::new();
    for (name, _) in genres.iter() {
        visit(genres, &name.to_string(), &mut Vec::new(), &mut done)?;
    }
    Ok(())
}

/// Refuse a plugin style whose `extends` names a style of another plugin, the core included. A
/// qualified parent is judged by its namespace, whether or not a loaded plugin registers it, and a
/// bare one by the plugin it resolves to. A bare parent that no plugin supplies, or that two plugins
/// supply, is left to the style resolution, which skips it as before.
fn check_style_parents(styles: &Registry<String>) -> Result<(), PluginLoadError> {
    for (name, entry) in styles.iter() {
        if entry.provenance.source == Source::Core {
            continue;
        }
        // The load already parsed the style as a plugin style, so a failure here sets nothing.
        let file = StyleFile::new(entry.provenance.plugin.as_str(), &entry.provenance.file);
        let Ok(style) = Style::parse_plugin(name.name(), file, &entry.value) else {
            continue;
        };
        for parent in &style.extends {
            if parent.contains(':') {
                check_parent_owner(&entry.provenance, namespace(parent))?;
            } else if let Ok(found) = styles.resolve(parent) {
                check_parent_owner(&entry.provenance, found.provenance.plugin.as_str())?;
            }
        }
    }
    Ok(())
}

/// The namespace of a qualified name `<namespace>:<name>`.
fn namespace(qualified: &str) -> &str {
    qualified.split_once(':').map_or(qualified, |(ns, _)| ns)
}

/// Refuse a plugin genre whose `styles` names a style of another plugin, the core included, or
/// lists styles that do not resolve: a style or one of its parents that no loaded plugin supplies
/// or that two supply, or parents that form a cycle. A bare name names a style of the genre's own
/// plugin, as a bare `extends` parent does. The styles a plugin genre activates then set only its
/// own plugin's keys, and their parents too ([`check_style_parents`]; threat-model.md, X6), and
/// the genre chain never drops its style layers for a list that fails to resolve.
fn check_genre_styles(
    genres: &Registry<GenreFile>,
    styles: &Registry<String>,
) -> Result<(), PluginLoadError> {
    for (_, entry) in genres.iter() {
        if entry.provenance.source == Source::Core {
            continue;
        }
        let mut listed = Vec::with_capacity(entry.value.spec.styles.len());
        for style in &entry.value.spec.styles {
            let qualified = parent_name(&entry.provenance.plugin, style);
            check_parent_owner(&entry.provenance, namespace(&qualified))?;
            listed.push(qualified);
        }
        if slopvac_styles::apply_order(&listed, &PluginStyles(styles)).is_err() {
            let (line, column) = entry.value.locate(&["styles"]);
            return Err(PluginLoadError::UnresolvedStyle {
                path: entry.provenance.file.clone(),
                line,
                column,
            });
        }
    }
    Ok(())
}

/// Refuse a plugin genre or style, supplied as `child`, whose parent is in the namespace
/// `parent` of another plugin, the core included. A plugin's preset may extend only its own
/// plugin's presets, since a parent's settings would otherwise apply past the rule that a
/// plugin's preset sets only its own plugin's keys (threat-model.md, X6). A core preset may
/// extend any core preset.
fn check_parent_owner(child: &Provenance, parent: &str) -> Result<(), PluginLoadError> {
    if child.source == Source::Core || child.plugin.as_str() == parent {
        return Ok(());
    }
    Err(PluginLoadError::PresetParentForeign {
        plugin: child.plugin.to_string(),
        path: child.file.clone(),
    })
}

/// Refuse a plugin style that [`Style::parse_plugin`] does not load: bad TOML, a file that breaks
/// the style schema, or a core-only key such as `genre_settings`. A style is read only when a
/// config names it, so without this check the refusal would vanish and the style would add
/// nothing. The error keeps the code of the first problem, such as `config-unknown-key`, and
/// names the plugin and the file, never file text.
fn check_plugin_style(
    plugin: &LoadedPlugin,
    path: &PluginPath,
    text: &str,
) -> Result<(), PluginLoadError> {
    let file = StyleFile::new(plugin.manifest.id.as_str(), path.as_str());
    let Err(error) = Style::parse_plugin(stem(path), file, text) else {
        return Ok(());
    };
    let code = match &error {
        StyleError::Invalid { problems, .. } => problems
            .first()
            .and_then(|(code, _)| STYLE_CODES.iter().find(|c| c.as_str() == code))
            .copied()
            .unwrap_or(ConfigCode::InvalidValue),
        StyleError::TooLarge { .. } => ConfigCode::StyleTooLarge,
        StyleError::Io { .. } => ConfigCode::Io,
        _ => ConfigCode::Parse,
    };
    Err(PluginLoadError::Style {
        plugin: plugin.manifest.id.to_string(),
        path: path.as_str().to_owned(),
        code: code.as_str(),
    })
}

/// The config codes that a style problem can carry.
const STYLE_CODES: &[ConfigCode] = &[
    ConfigCode::Parse,
    ConfigCode::UnknownKey,
    ConfigCode::InvalidType,
    ConfigCode::InvalidValue,
    ConfigCode::MissingKey,
    ConfigCode::LegacyVersion,
    ConfigCode::UnsupportedVersion,
];

/// The styles of loaded plugins, as a [`StyleSource`].
pub struct PluginStyles<'a>(&'a Registry<String>);

impl StyleSource for PluginStyles<'_> {
    fn canonical(&self, name: &str) -> String {
        self.0.resolve(name).map_or_else(
            |_| name.to_owned(),
            |entry| {
                let bare = name.rsplit_once(':').map_or(name, |(_, n)| n);
                format!("{}:{bare}", entry.provenance.plugin)
            },
        )
    }

    fn load(&self, name: &str) -> Result<Style, StyleError> {
        let entry = self.0.resolve(name).map_err(|e| match e {
            RegistryError::Ambiguous { .. } => StyleError::Ambiguous {
                name: name.to_owned(),
                message: e.to_string(),
            },
            _ => StyleError::NotFound(name.to_owned()),
        })?;
        let bare = name.rsplit_once(':').map_or(name, |(_, n)| n);
        let file = StyleFile::new(entry.provenance.plugin.as_str(), &entry.provenance.file);
        // Only a core style may set a core-only key such as `genre_settings`. A bare category or
        // rule key names the one of the plugin that supplies the style, and a plugin style sets no
        // key of another plugin and no `terms` setting.
        let plugin = entry.provenance.plugin.as_str();
        Ok(match entry.provenance.source {
            Source::Core => Style::parse_at(bare, file, &entry.value)?.scoped_to(plugin),
            Source::Data | Source::Plugin => {
                Style::parse_plugin(bare, file, &entry.value)?.scoped_to_plugin(plugin)
            }
        })
    }
}

impl Presets for Plugins {
    fn style(&self, name: &str) -> Option<Vec<Setting>> {
        self.style_presets().style(name)
    }

    fn style_layers(&self, listed: &[String]) -> Vec<Vec<Setting>> {
        self.style_presets().style_layers(listed)
    }

    fn check_styles(&self, listed: &[String]) -> Result<(), PresetFailure> {
        self.style_presets().check_styles(listed)
    }

    fn genre_settings(&self, listed: &[String]) -> bool {
        self.style_presets().genre_settings(listed)
    }

    fn genre_chain(&self, name: &str) -> Vec<Vec<Setting>> {
        let mut out = Vec::new();
        self.chain(name, &mut HashSet::new(), &mut out);
        out
    }

    fn plugin_config(&self, name: &str) -> Option<PluginFile> {
        let (id, local) = name.split_once(':')?;
        let id = PluginId::new(id).ok()?;
        let plugin = self.loaded.iter().find(|p| p.manifest.id == id)?;
        let (path, text) = plugin.configs.iter().find(|(p, _)| stem(p) == local)?;
        Some(PluginFile {
            display: display_path(&id, path.as_str()),
            text: text.clone(),
        })
    }
}

#[cfg(test)]
#[allow(
    clippy::unwrap_used,
    clippy::panic,
    reason = "test code: a panic is a failed test"
)]
mod tests {
    use super::*;
    use crate::source::MemorySource;
    use std::sync::TryLockError;

    const MANIFEST: &str = "schema_version = 3\nid = \"acme\"\nversion = \"1.0.0\"\n\
        slopvac_api = 1\nkind = \"data\"\n\n[provides]\nprime = [\"prime/a.md\"]\n";

    /// A plugin with one 64-byte snippet that is not UTF-8, well under the per-file cap.
    fn source() -> MemorySource {
        MemorySource::new(
            [
                (
                    crate::MANIFEST_FILE.to_owned(),
                    MANIFEST.as_bytes().to_vec(),
                ),
                ("prime/a.md".to_owned(), vec![0xff; 64]),
            ]
            .into_iter()
            .collect(),
        )
    }

    fn prime_load(limits: Limits) -> PluginLoadError {
        let mut budget = Budget::new(limits);
        match LoadedPlugin::load_checked(
            &source(),
            Source::Data,
            &mut budget,
            LoadFor::Prime,
            |_| Ok::<(), PluginLoadError>(()),
        ) {
            Err(e) => e,
            Ok(_) => panic!("the snippet loaded"),
        }
    }

    // A snippet past what is left of a byte budget is refused by that budget before it is
    // decoded, so bytes that are not UTF-8 there report the budget, not `plugin-file-not-text`.
    #[test]
    fn a_snippet_over_a_remaining_byte_budget_is_refused_before_it_is_decoded() {
        let room = MANIFEST.len() as u64 + 10;
        let plugin = prime_load(Limits {
            plugin_bytes: room,
            ..Limits::default()
        });
        assert_eq!(
            plugin.budget().map(|(b, _)| b),
            Some(PluginBudget::Bytes),
            "{plugin:?}"
        );
        assert_eq!(plugin.code(), Some("rules-budget-exceeded"));

        let run = prime_load(Limits {
            run_bytes: room,
            ..Limits::default()
        });
        assert_eq!(
            run.budget().map(|(b, _)| b),
            Some(PluginBudget::RunBytes),
            "{run:?}"
        );
        assert_eq!(run.code(), Some("rules-budget-exceeded"));
    }

    // Within both budgets the same snippet reaches the decode and is refused as not text.
    #[test]
    fn a_snippet_within_the_byte_budgets_that_is_not_utf8_is_not_text() {
        let err = prime_load(Limits::default());
        assert_eq!(err.code(), Some("plugin-file-not-text"), "{err:?}");
    }

    fn counted_load(
        loads: &std::sync::atomic::AtomicUsize,
    ) -> Result<LoadedPlugin, PluginLoadError> {
        loads.fetch_add(1, std::sync::atomic::Ordering::SeqCst);
        LoadedPlugin::load(&source(), Source::Data)
    }

    fn taken(taken: Taken) -> LoadedPlugin {
        match taken {
            Taken::Shared(core) | Taken::Loaded(core) => core,
        }
    }

    // The first caller holds the cell's lock while it loads, so a second caller that arrives
    // then waits and takes the first's core rather than compile one of its own.
    #[test]
    fn a_caller_that_arrives_while_the_core_loads_shares_that_load() {
        let cell = SharedCore::new();
        let loads = std::sync::atomic::AtomicUsize::new(0);
        let (entered, first_entered) = std::sync::mpsc::channel();
        let (release, first_released) = std::sync::mpsc::channel::<()>();
        let (arriving, second_arriving) = std::sync::mpsc::channel();

        let (cell, loads) = (&cell, &loads);
        let (first, second) = std::thread::scope(|s| {
            let first = s.spawn(move || {
                cell.get_or_load(|| {
                    entered.send(()).unwrap();
                    first_released.recv().unwrap();
                    counted_load(loads)
                })
            });
            first_entered.recv().unwrap();
            let held = matches!(cell.core.try_lock(), Err(TryLockError::WouldBlock));
            let second = s.spawn(move || {
                arriving.send(()).unwrap();
                cell.get_or_load(|| counted_load(loads))
            });
            second_arriving.recv().unwrap();
            release.send(()).unwrap();
            let loaded = (first.join().unwrap(), second.join().unwrap());
            assert!(held, "the first load runs outside the cell's lock");
            loaded
        });

        assert_eq!(loads.load(std::sync::atomic::Ordering::SeqCst), 1);
        let (first, second) = (taken(first.unwrap()), taken(second.unwrap()));
        assert!(Arc::ptr_eq(&first.rules, &second.rules));
    }

    // A load that fails or panics shares nothing, so the next caller loads again.
    #[test]
    fn a_failed_or_panicked_load_leaves_the_cell_for_the_next_caller() {
        let cell = SharedCore::new();
        let loads = std::sync::atomic::AtomicUsize::new(0);

        let failed = cell.get_or_load(|| Err(PluginLoadError::NotCore));
        let panicked = std::thread::scope(|s| {
            s.spawn(|| cell.get_or_load(|| panic!("the load panicked")))
                .join()
        });
        let loaded = cell.get_or_load(|| counted_load(&loads)).unwrap();

        assert!(matches!(failed, Err(PluginLoadError::NotCore)));
        assert!(panicked.is_err());
        assert!(matches!(loaded, Taken::Loaded(_)));
        assert_eq!(loads.load(std::sync::atomic::Ordering::SeqCst), 1);
    }

    // A cold load under a run budget with no room for a rule refuses as a fresh load does,
    // before any pattern compiles, and leaves nothing shared.
    #[test]
    fn a_cold_core_load_over_the_run_budget_refuses_before_compiling_and_shares_nothing() {
        let tight = Limits {
            run_rules: 0,
            ..Limits::default()
        };
        let fresh =
            LoadedPlugin::load_embedded_core(&mut Budget::new(tight), &CompileOptions::default())
                .unwrap_err();
        let cell = SharedCore::new();
        let mut budget = Budget::new(tight);

        let refused = LoadedPlugin::embedded_core_in(&cell, &mut budget).unwrap_err();

        assert_eq!(refused.budget(), Some((PluginBudget::RunRules, 0)));
        assert_eq!(refused.budget(), fresh.budget());
        assert_eq!(refused.budget_plugin(), fresh.budget_plugin());
        assert_eq!(refused.tree(), fresh.tree());
        assert_eq!(budget.pattern_used(), 0);
        assert!(cell.lock().is_none());
    }
}
