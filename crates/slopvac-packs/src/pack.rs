//! A loaded pack, and the packs a run knows.

use std::collections::HashSet;
use std::fmt;
use std::path::PathBuf;
use std::sync::Arc;

use semver::Version;
use slopvac_config::{Code as ConfigCode, PackFile, PresetFailure, Presets, Setting};
use slopvac_context::{
    BudgetStop, CompiledGenre, DeclarativeTagger, DocumentView, GenreRegistry, GenreSpec,
    PatternBudget, Tag, TagRegistry, TagSink, Tagger, TaggerSpec,
};
use slopvac_model::PackId;
use slopvac_plugins::sign::RESERVED_ID;
use slopvac_rules::{BudgetHit, CompileBudget, CompileOptions, PackBudget, RuleSet};
use slopvac_styles::{Style, StyleError, StylePresets, StyleSource};

use crate::budget::{Budget, Limits, refusal};
use crate::expand::expand;
use crate::genre_layer::{GenreFile, display_path, settings};
use crate::name::is_local;
use crate::{
    ArtifactFault, Manifest, PackError, PackPath, PackSource, Provenance, Provides, QualifiedName,
    Reference, Registry, RegistryError, RuleFault, RuleProblem, Source, SourceError,
};

/// One pack with its files read and checked.
#[derive(Debug)]
pub struct LoadedPack {
    manifest: Manifest,
    origin: Source,
    rules: Arc<RuleSet>,
    genres: Vec<(PackPath, GenreFile)>,
    /// Each genre of a synced plugin as the load compiled its signals under the run budget, so
    /// the run's genre registry compiles nothing again. Empty for the core pack, whose genres
    /// the binary compiles.
    compiled_genres: Vec<CompiledGenre>,
    taggers: Vec<TaggerSpec>,
    /// Each tagger of [`Self::taggers`] as the load compiled it under the run budget, so the
    /// run's tag registry compiles nothing again.
    compiled: Vec<Compiled>,
    tagger_paths: Vec<PackPath>,
    styles: Vec<(PackPath, String)>,
    configs: Vec<(PackPath, String)>,
    pub(crate) bytes: u64,
    pub(crate) pattern_bytes: u64,
}

/// A tagger that a pack load compiled, shared between the pack and the run's tag registry.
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

/// Reads a pack's files and counts the bytes against the per-pack and the run budget.
struct Reader<'a> {
    source: &'a dyn PackSource,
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
}

impl Reader<'_> {
    fn read_all(&mut self, paths: &[PackPath]) -> Result<Vec<(PackPath, String)>, PackError> {
        self.read_files(paths, FileCap::None)
    }

    /// Read `paths` and refuse a file over the cap of its kind, before it is decoded.
    fn read_files(
        &mut self,
        paths: &[PackPath],
        cap: FileCap,
    ) -> Result<Vec<(PackPath, String)>, PackError> {
        paths
            .iter()
            .map(|p| {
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
                };
                let len = text.len() as u64;
                self.bytes = self.bytes.saturating_add(len);
                if self.bytes > self.budget.limits().pack_bytes {
                    return Err(refusal(PackBudget::Bytes, self.budget.limits().pack_bytes));
                }
                self.budget.charge_bytes(len)?;
                Ok((p.clone(), text))
            })
            .collect()
    }
}

/// Reduce a parse failure of `text` to a location and a fixed reason.
fn artifact(path: &PackPath, text: &str, source: &slopvac_context::Error) -> PackError {
    use slopvac_context::Error as E;
    if let E::PatternTooLong { len, max } = source {
        return PackError::TaggerPatternTooLong {
            path: path.as_str().to_owned(),
            len: *len,
            max: *max,
        };
    }
    let fault = match source {
        E::Yaml(_) => match slopvac_config::tree::parse_yaml(text) {
            Err(e) => return syntax(path, text, &e),
            Ok(_) => ArtifactFault::Schema,
        },
        E::Pattern { .. } | E::PatternTooLong { .. } => ArtifactFault::Pattern,
        E::Glob { .. } | E::GlobSet(_) | E::SignalGlob { .. } => ArtifactFault::Glob,
        _ => ArtifactFault::Invalid,
    };
    artifact_fault(path, fault)
}

fn artifact_fault(path: &PackPath, fault: ArtifactFault) -> PackError {
    PackError::Artifact {
        path: path.as_str().to_owned(),
        fault,
    }
}

/// A YAML syntax error in `text`, as a line and column.
fn syntax(path: &PackPath, text: &str, error: &slopvac_config::tree::ParseError) -> PackError {
    let at = error.span.as_ref().map_or(0, |s| s.start);
    let (line, column) = slopvac_config::tree::LineIndex::new(text).line_col(at);
    artifact_fault(path, ArtifactFault::Syntax { line, column })
}

fn rule_problems(errors: &slopvac_rules::LoadErrors) -> PackError {
    use slopvac_rules::LoadErrorKind as K;
    // A budget the loader refused, per plugin or per run, outranks the problems found before it
    // and keeps its code and data (`rules-budget-exceeded`, `data.budget`, `data.limit`). A
    // `rule-entries` refusal also keeps its rule file, which is its `data.path`.
    let crossed = errors.errors().iter().find_map(|e| match &e.kind {
        K::BudgetExceeded { budget, limit, .. } => {
            let refused = refusal(*budget, *limit);
            Some(if *budget == PackBudget::RuleEntries {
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
    PackError::Rules {
        problems: errors
            .errors()
            .iter()
            .map(|e| {
                RuleProblem::new(
                    e.file.display().to_string(),
                    e.line,
                    RuleFault::from(&e.kind),
                )
            })
            .collect(),
    }
}

impl LoadedPack {
    /// Read the pack in `source` and check its rules, genres and styles.
    ///
    /// `origin` says who supplies the pack. The core pack takes the binary's version, whatever
    /// its manifest says. Every plugin's declarative taggers load, each pattern charged to the
    /// run's compiled-pattern budget and capped at 8,192 bytes as written.
    ///
    /// # Errors
    /// [`PackError`] for a manifest that breaks the contract, a missing file, a rule that does
    /// not compile, a genre that does not parse, a glob entry, the id `core` in another pack,
    /// or a core pack with another id.
    pub fn load(source: &dyn PackSource, origin: Source) -> Result<Self, PackError> {
        Self::load_within(source, origin, &mut Budget::default())
    }

    /// Like [`LoadedPack::load`], and charges what the pack uses to `budget` as it goes: file
    /// bytes as each file is read, rules before any is compiled, and pattern bytes after. A
    /// pack that crosses a budget stops the load at once.
    ///
    /// # Errors
    /// As [`LoadedPack::load`], and [`PackError::Budget`] when the
    /// pack crosses a budget.
    pub fn load_within(
        source: &dyn PackSource,
        origin: Source,
        budget: &mut Budget,
    ) -> Result<Self, PackError> {
        // The manifest counts toward both byte budgets like any pack file, before it is parsed.
        let (text, bytes) = Self::manifest_text(source, budget)?;
        budget.charge_bytes(bytes)?;
        let manifest = Self::parse_manifest(&text, origin)?;
        Self::load_rest(source, origin, budget, manifest, bytes)
    }

    /// Like [`LoadedPack::load_within`], and `check` sees the parsed manifest first. `check` runs
    /// before the load charges `budget` and before it reads any other file. A manifest that
    /// `check` refuses leaves the budget as it was.
    pub(crate) fn load_checked<E: From<PackError>>(
        source: &dyn PackSource,
        origin: Source,
        budget: &mut Budget,
        check: impl FnOnce(&Manifest) -> Result<(), E>,
    ) -> Result<Self, E> {
        // The per-plugin cap bounds the parse. The charge waits until `check` accepts the
        // manifest.
        let (text, bytes) = Self::manifest_text(source, budget)?;
        let manifest = Self::parse_manifest(&text, origin)?;
        check(&manifest)?;
        budget.charge_bytes(bytes)?;
        Self::load_rest(source, origin, budget, manifest, bytes).map_err(E::from)
    }

    /// The manifest text and its length, refused over the per-plugin byte cap.
    fn manifest_text(source: &dyn PackSource, budget: &Budget) -> Result<(String, u64), PackError> {
        let text = source.manifest_text()?;
        let bytes = text.len() as u64;
        if bytes > budget.limits().pack_bytes {
            return Err(refusal(PackBudget::Bytes, budget.limits().pack_bytes));
        }
        Ok((text, bytes))
    }

    /// Parse the manifest and check its id against `origin`. The core takes the binary's
    /// version.
    fn parse_manifest(text: &str, origin: Source) -> Result<Manifest, PackError> {
        let mut manifest = Manifest::parse_allowing_core(text)?;
        let is_core = manifest.id.as_str() == RESERVED_ID;
        match (origin, is_core) {
            (Source::Core, false) => return Err(PackError::NotCore),
            (Source::Pack | Source::Plugin, true) => return Err(PackError::ReservedId),
            _ => {}
        }
        if origin == Source::Core {
            manifest.version =
                Version::parse(env!("CARGO_PKG_VERSION")).map_err(|_| PackError::BinaryVersion)?;
        }
        Ok(manifest)
    }

    /// Load the files of a charged manifest, and name the plugin in any refusal.
    fn load_rest(
        source: &dyn PackSource,
        origin: Source,
        budget: &mut Budget,
        manifest: Manifest,
        bytes: u64,
    ) -> Result<Self, PackError> {
        let id = manifest.id.clone();
        Self::load_files(source, origin, budget, manifest, bytes).map_err(|e| e.in_plugin(&id))
    }

    /// Read and check the files the manifest lists, once the manifest is in and charged.
    fn load_files(
        source: &dyn PackSource,
        origin: Source,
        budget: &mut Budget,
        mut manifest: Manifest,
        manifest_bytes: u64,
    ) -> Result<Self, PackError> {
        manifest.provides = expand(source, &manifest.provides)?;
        let provides = &manifest.provides;
        if file_count(provides) > budget.limits().pack_files {
            return Err(refusal(
                PackBudget::Files,
                budget.limits().pack_files as u64,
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
            &CompileOptions::default(),
            &mut *reader.budget,
        )
        .map_err(|e| rule_problems(&e))?;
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
                // A heading or text signal pattern is charged to the run budget as a rule or
                // tagger pattern is, so the first that crosses it stops the load.
                let mut charging = Charging {
                    budget: &mut *reader.budget,
                    hit: None,
                };
                let built = spec
                    .clone()
                    .compile_within(manifest.id.as_str(), &mut charging);
                if let Some(hit) = charging.hit {
                    return Err(hit.into());
                }
                compiled_genres.push(built.map_err(|e| artifact(&path, &text, &e))?);
            }
            let root =
                slopvac_config::tree::parse_yaml(&text).map_err(|e| syntax(&path, &text, &e))?;
            genres.push((path, GenreFile::new(spec, text, root)));
        }
        let mut taggers = Vec::new();
        let mut compiled = Vec::new();
        let mut tagger_paths = Vec::new();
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
            tagger_paths.push(path);
        }
        let pattern_bytes = reader.budget.pattern_used().saturating_sub(patterns_before);
        let styles = reader.read_files(&provides.styles, FileCap::Style)?;
        let configs = reader.read_all(&provides.configs)?;
        let bytes = reader.bytes;
        Ok(Self {
            manifest,
            origin,
            rules: Arc::new(rules),
            genres,
            compiled_genres,
            taggers,
            compiled,
            tagger_paths,
            styles,
            configs,
            bytes,
            pattern_bytes,
        })
    }

    /// The number of rules the pack supplies.
    pub(crate) fn rule_count(&self) -> usize {
        self.rules
            .categories()
            .iter()
            .map(|c| c.rules().len())
            .sum()
    }

    /// The pack's manifest.
    #[must_use]
    pub fn manifest(&self) -> &Manifest {
        &self.manifest
    }

    /// The pack's rules.
    #[must_use]
    pub fn rules(&self) -> &RuleSet {
        &self.rules
    }

    /// The plugin's declarative taggers, in registration order.
    #[must_use]
    pub fn taggers(&self) -> &[TaggerSpec] {
        &self.taggers
    }

    fn provenance(&self, file: &PackPath) -> Provenance {
        Provenance::new(
            self.manifest.id.clone(),
            self.manifest.version.clone(),
            self.origin,
            file.as_str(),
        )
    }
}

/// The number of files a `provides` table lists for a data load: every kind but `prime`, which
/// the load does not read.
fn file_count(p: &Provides) -> usize {
    [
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
    .sum()
}

fn stem(path: &PackPath) -> &str {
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
fn check_taggers(packs: &[LoadedPack], reserved: &[String]) -> Result<(), PackError> {
    // The core's taggers first, wherever the core sits in the list.
    let core_taggers = || {
        packs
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
    for pack in packs.iter().filter(|p| p.origin != Source::Core) {
        for (path, spec) in pack.tagger_paths.iter().zip(&pack.taggers) {
            if core_tags.contains(spec.tag.as_str()) || !ids.insert(spec.id.as_str()) {
                return Err(artifact_fault(path, ArtifactFault::Invalid));
            }
        }
    }
    Ok(())
}

/// Refuse a plugin that supplies a rule with the local id of one the core pack supplies, and any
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
/// `built_in` holds rule sets that the caller ships beside the core pack, such as the
/// term-casing rules. Their ids count as the core's.
fn check_rule_ids(packs: &[LoadedPack], built_in: &[&RuleSet]) -> Result<(), PackError> {
    // Each rule of each plugin or core, with the id of the plugin that supplies it.
    let rules_of = |pack: &LoadedPack| -> Vec<(String, slopvac_model::RuleId)> {
        pack.rules
            .categories()
            .iter()
            .flat_map(slopvac_rules::LoadedCategory::rules)
            .map(|r| (pack.manifest.id.to_string(), r.id().clone()))
            .collect()
    };
    let built_in_rules = built_in
        .iter()
        .flat_map(|set| set.categories().iter())
        .flat_map(slopvac_rules::LoadedCategory::rules)
        .map(|r| r.id().local().to_owned());
    let refusal = |(plugin, id): &(String, slopvac_model::RuleId)| PackError::RuleIdCollision {
        plugin: plugin.clone(),
        rule: id.local().to_owned(),
    };
    // The core's ids first, wherever the core sits in the list, so no plugin escapes the check
    // by coming before it.
    let core_rules: HashSet<String> = packs
        .iter()
        .filter(|p| p.origin == Source::Core)
        .flat_map(rules_of)
        .map(|(_, id)| id.local().to_owned())
        .chain(built_in_rules)
        .collect();
    let core_clash = packs
        .iter()
        .filter(|p| p.origin != Source::Core)
        .flat_map(rules_of)
        .filter(|(_, id)| core_rules.contains(id.local()))
        .min_by(|(_, a), (_, b)| a.as_str().cmp(b.as_str()));
    if let Some(found) = &core_clash {
        return Err(refusal(found));
    }
    let all: Vec<(String, slopvac_model::RuleId)> = packs.iter().flat_map(rules_of).collect();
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

/// The packs a run knows, with their genres and styles by qualified name.
#[derive(Debug)]
pub struct Packs {
    loaded: Vec<LoadedPack>,
    genres: Registry<GenreFile>,
    styles: Registry<String>,
}

impl Packs {
    /// Register the genres and styles of `packs`, in order. A plugin tagger may not emit any tag
    /// in `reserved`, the context tags that the project's config declares for its genres (see
    /// `GenreRegistry::declared_context_tags`). A caller with no such contexts passes `&[]`.
    ///
    /// # Errors
    /// [`PackError::Budget`] when the packs together pass a cap (X3),
    /// [`PackError::Registry`] when two packs supply the same qualified name,
    /// [`PackError::MissingParent`] for a genre that extends one no pack supplies,
    /// [`PackError::GenreCycle`] for a genre that extends itself through its parents,
    /// [`PackError::PresetParentForeign`] for a plugin genre or style that extends one another
    /// pack supplies, the core included,
    /// [`PackError::Style`] for a plugin style that does not load as a plugin style, and
    /// [`PackError::Artifact`] with [`ArtifactFault::Invalid`] for a plugin tagger that takes
    /// the id of another tagger or emits a tag that a built-in tagger, a built-in genre or
    /// `reserved` supplies. That refusal has no stable code: [`PackError::code`] returns `None`.
    pub fn new(packs: Vec<LoadedPack>, reserved: &[String]) -> Result<Self, PackError> {
        Self::new_within(packs, Limits::default(), reserved)
    }

    /// Like [`Packs::new`], under `limits` for the run.
    ///
    /// # Errors
    /// As [`Packs::new`].
    pub fn new_within(
        packs: Vec<LoadedPack>,
        limits: Limits,
        reserved: &[String],
    ) -> Result<Self, PackError> {
        Self::new_checked(packs, limits, reserved, &[])
    }

    /// Like [`Packs::new_within`], with the rules of `built_in`, the sets the caller ships beside
    /// the core pack, counted as the core's in the one rule id check.
    pub(crate) fn new_checked(
        packs: Vec<LoadedPack>,
        limits: Limits,
        reserved: &[String],
        built_in: &[&RuleSet],
    ) -> Result<Self, PackError> {
        let mut budget = Budget::new(limits);
        for pack in &packs {
            budget
                .charge_pack(pack)
                .map_err(|e| e.in_plugin(&pack.manifest.id))?;
        }
        check_taggers(&packs, reserved)?;
        check_rule_ids(&packs, built_in)?;
        let mut genres = Registry::new();
        let mut styles = Registry::new();
        for pack in &packs {
            for (path, file) in &pack.genres {
                // The load already checked the id, so a refusal here is a defect upstream; it
                // still reports the file and never the id.
                let name = QualifiedName::new(pack.manifest.id.clone(), file.spec.id.clone())
                    .map_err(|_| artifact_fault(path, ArtifactFault::Invalid))?;
                genres.insert(name, file.clone(), pack.provenance(path))?;
            }
            for (path, text) in &pack.styles {
                let name = QualifiedName::new(pack.manifest.id.clone(), stem(path))?;
                if pack.origin != Source::Core {
                    check_plugin_style(pack, path, text)?;
                }
                styles.insert(name, text.clone(), pack.provenance(path))?;
            }
        }
        check_genre_graph(&genres)?;
        check_style_parents(&styles)?;
        Ok(Self {
            loaded: packs,
            genres,
            styles,
        })
    }

    /// The core pack from the copy inside the binary.
    ///
    /// # Errors
    /// [`PackError`] when the embedded pack does not load.
    pub fn core() -> Result<Self, PackError> {
        // The core cannot collide with itself, so it reserves nothing.
        Self::new(
            vec![LoadedPack::load(&crate::core_source(), Source::Core)?],
            &[],
        )
    }

    /// The loaded packs, in load order.
    #[must_use]
    pub fn packs(&self) -> &[LoadedPack] {
        &self.loaded
    }

    /// Every plugin's rule set, in load order.
    pub fn rule_sets(&self) -> impl Iterator<Item = &RuleSet> {
        self.loaded.iter().map(LoadedPack::rules)
    }

    /// Every plugin's rule set, in load order, shared. A rule set does not clone, so a caller
    /// that builds several engines shares each one, and the packs keep their genres, styles and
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

    /// The taggers of a run over these packs: the engine's built-in taggers, then each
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
        for pack in self.loaded.iter().filter(|p| p.origin != Source::Core) {
            for tagger in &pack.compiled {
                registry.register(Box::new(tagger.clone()))?;
            }
        }
        Ok(registry)
    }

    /// The genres of a run over these packs: the engine's built-in genres under their bare ids,
    /// The genres of a run over these packs: the built-in genres under their bare ids, in the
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
        listed: &[PackId],
    ) -> Result<GenreRegistry, slopvac_context::Error> {
        let mut genres = Vec::new();
        for (_, text) in slopvac_context::GENRE_FILES {
            genres.push(GenreSpec::from_yaml(text)?.compile_within(RESERVED_ID, &mut Uncharged)?);
        }
        let mut plugins: Vec<&LoadedPack> = self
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
        for pack in plugins {
            genres.extend(pack.compiled_genres.iter().cloned());
        }
        GenreRegistry::from_compiled_with_bare(genres, "consumer", RESERVED_ID)
    }

    /// The genre names of these packs with who supplies each, for resolving a name that a
    /// config or a document writes as [`Packs::resolve_genre`] does, after the packs are gone.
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
    pub fn ignored_settings(&self) -> Vec<(PackId, String)> {
        let mut out = Vec::new();
        for pack in self.loaded.iter().filter(|p| p.origin != Source::Core) {
            let id = &pack.manifest.id;
            let genres = pack
                .genres
                .iter()
                .flat_map(|(_, genre)| crate::genre_layer::foreign_keys(id, genre));
            let styles = pack.styles.iter().flat_map(|(path, text)| {
                Style::parse_plugin(stem(path), text)
                    .map(|style| style.ignored_keys(id.as_str()))
                    .unwrap_or_default()
            });
            out.extend(genres.chain(styles).map(|key| (id.clone(), key)));
        }
        out
    }

    /// Resolve a genre name written at `at`: `<pack>:<genre>` names one genre, and a bare name
    /// needs exactly one pack to define it.
    ///
    /// # Errors
    /// [`RegistryError::Ambiguous`] with the code `pack-name-ambiguous` when two packs (the core
    /// included) define the bare name. The error names both qualified ids and points at `at`.
    /// [`RegistryError::Unknown`] when no pack defines it.
    pub fn resolve_genre(
        &self,
        name: &str,
        at: &Reference,
    ) -> Result<(&GenreSpec, &Provenance), RegistryError> {
        let entry = self.genres.resolve_at(name, at)?;
        Ok((&entry.value.spec, &entry.provenance))
    }

    /// Like [`Packs::resolve_genre`], for a style name.
    ///
    /// # Errors
    /// As for [`Packs::resolve_genre`].
    pub fn resolve_style(&self, name: &str, at: &Reference) -> Result<&Provenance, RegistryError> {
        Ok(&self.styles.resolve_at(name, at)?.provenance)
    }

    fn style_presets(&self) -> StylePresets<PackStyles<'_>> {
        StylePresets(PackStyles(&self.styles))
    }

    /// The genre and its ancestors, lowest first, each once.
    fn chain(&self, name: &str, seen: &mut HashSet<String>, out: &mut Vec<Vec<Setting>>) {
        let Ok(entry) = self.genres.resolve(name) else {
            return;
        };
        let p = &entry.provenance;
        if !seen.insert(format!("{}:{}", p.pack, entry.value.spec.id)) {
            return;
        }
        for parent in &entry.value.spec.extends {
            self.chain(&parent_name(&p.pack, parent), seen, out);
        }
        out.push(settings(&p.pack, &p.file, &entry.value));
    }
}

/// A parent written `<pack>:<name>` names a pack; a bare one means the child's pack.
fn parent_name(pack: &PackId, parent: &str) -> String {
    if parent.contains(':') {
        parent.to_owned()
    } else {
        format!("{pack}:{parent}")
    }
}

/// Refuse a genre whose parents are missing or lead back to it.
fn check_genre_graph(genres: &Registry<GenreFile>) -> Result<(), PackError> {
    /// Qualified names of the genres on the path from the root of this walk, and the done ones.
    fn visit(
        genres: &Registry<GenreFile>,
        name: &str,
        walking: &mut Vec<String>,
        done: &mut HashSet<String>,
    ) -> Result<(), PackError> {
        if done.contains(name) {
            return Ok(());
        }
        let Ok(entry) = genres.resolve(name) else {
            // The caller reports the parent as missing; a root is always registered.
            return Ok(());
        };
        let (line, column) = entry.value.locate(&["extends"]);
        if walking.iter().any(|w| w == name) {
            return Err(PackError::GenreCycle {
                path: entry.provenance.file.clone(),
                line,
                column,
            });
        }
        walking.push(name.to_owned());
        for parent in &entry.value.spec.extends {
            let qualified = parent_name(&entry.provenance.pack, parent);
            check_parent_owner(&entry.provenance, namespace(&qualified))?;
            if genres.resolve(&qualified).is_err() {
                return Err(PackError::MissingParent {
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

/// Refuse a plugin style whose `extends` names a style of another pack, the core included. A
/// qualified parent is judged by its namespace, whether or not a loaded pack registers it, and a
/// bare one by the pack it resolves to. A bare parent that no pack supplies, or that two packs
/// supply, is left to the style resolution, which skips it as before.
fn check_style_parents(styles: &Registry<String>) -> Result<(), PackError> {
    for (name, entry) in styles.iter() {
        if entry.provenance.source == Source::Core {
            continue;
        }
        // The load already parsed the style as a plugin style, so a failure here sets nothing.
        let Ok(style) = Style::parse_plugin(name.name(), &entry.value) else {
            continue;
        };
        for parent in &style.extends {
            if parent.contains(':') {
                check_parent_owner(&entry.provenance, namespace(parent))?;
            } else if let Ok(found) = styles.resolve(parent) {
                check_parent_owner(&entry.provenance, found.provenance.pack.as_str())?;
            }
        }
    }
    Ok(())
}

/// The namespace of a qualified name `<namespace>:<name>`.
fn namespace(qualified: &str) -> &str {
    qualified.split_once(':').map_or(qualified, |(ns, _)| ns)
}

/// Refuse a plugin genre or style, supplied as `child`, whose parent is in the namespace
/// `parent` of another pack, the core included. A plugin's preset may extend only its own
/// plugin's presets, since a parent's settings would otherwise apply past the rule that a
/// plugin's preset sets only its own plugin's keys (threat-model.md, X6). A core preset may
/// extend any core preset.
fn check_parent_owner(child: &Provenance, parent: &str) -> Result<(), PackError> {
    if child.source == Source::Core || child.pack.as_str() == parent {
        return Ok(());
    }
    Err(PackError::PresetParentForeign {
        plugin: child.pack.to_string(),
        path: child.file.clone(),
    })
}

/// Refuse a plugin style that [`Style::parse_plugin`] does not load: bad TOML, a file that breaks
/// the style schema, or a core-only key such as `genre_settings`. A style is read only when a
/// config names it, so without this check the refusal would vanish and the style would add
/// nothing. The error keeps the code of the first problem, such as `config-unknown-key`, and
/// names the plugin and the file, never file text.
fn check_plugin_style(pack: &LoadedPack, path: &PackPath, text: &str) -> Result<(), PackError> {
    let Err(error) = Style::parse_plugin(stem(path), text) else {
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
    Err(PackError::Style {
        plugin: pack.manifest.id.to_string(),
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

/// The styles of loaded packs, as a [`StyleSource`].
struct PackStyles<'a>(&'a Registry<String>);

impl StyleSource for PackStyles<'_> {
    fn load(&self, name: &str) -> Result<Style, StyleError> {
        let entry = self
            .0
            .resolve(name)
            .map_err(|_| StyleError::NotFound(name.to_owned()))?;
        let bare = name.rsplit_once(':').map_or(name, |(_, n)| n);
        // Only a core style may set a core-only key such as `genre_settings`. A bare category or
        // rule key names the one of the pack that supplies the style, and a plugin style sets no
        // key of another plugin and no `terms` setting.
        let pack = entry.provenance.pack.as_str();
        Ok(match entry.provenance.source {
            Source::Core => Style::parse(bare, &entry.value)?.scoped_to(pack),
            Source::Pack | Source::Plugin => {
                Style::parse_plugin(bare, &entry.value)?.scoped_to_plugin(pack)
            }
        })
    }
}

impl Presets for Packs {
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

    fn pack_config(&self, name: &str) -> Option<PackFile> {
        let (id, local) = name.split_once(':')?;
        let id = PackId::new(id).ok()?;
        let pack = self.loaded.iter().find(|p| p.manifest.id == id)?;
        let (path, text) = pack.configs.iter().find(|(p, _)| stem(p) == local)?;
        Some(PackFile {
            display: display_path(&id, path.as_str()),
            text: text.clone(),
        })
    }
}
