//! Load category files into a [`RuleSet`] with every rule compiled.

use std::collections::{HashMap, HashSet};
use std::fs;
use std::ops::Range;
use std::path::{Path, PathBuf};

use serde::de::DeserializeOwned;
use slopvac_model::{CategoryId, Density, GenreId, NonEmptyString, PluginId, RuleId};
use slopvac_text::TextError;

use crate::error::{LoadError, LoadErrorKind, LoadErrors, PluginBudget};
use crate::matcher::{
    CompileError, CompileOptions, LexicalMatcher, Planned, depends_on_options, plan,
};
use crate::model::{
    Category, LocalRuleId, Match, MatchKind, PatternMatch, Pcre2Pattern, ProfileName, Rule, Scope,
    Weight,
};
use crate::parse_error;
use crate::pos::{PosCandidate, PosCondition};
use crate::scan_cost::scan_refusal;

/// The most bytes of one rule or category file. The largest shipped file is about 130 KiB, so
/// 2 MiB leaves more than a tenfold margin for a plugin.
pub const MAX_RULE_FILE_BYTES: u64 = 2 * 1024 * 1024;

/// The longest authored pattern a rule or category file may carry, in UTF-8 bytes as written,
/// before placeholders expand. Patterns that the loader builds keep the larger
/// `slopvac-pcre2` limit.
pub const MAX_AUTHORED_PATTERN_BYTES: usize = 8192;

// Budget names in `docs/contract/policies.md` section 1.9 and their constants:
// `plugin-files` is `MAX_PLUGIN_FILES`, `plugin-bytes` is `MAX_PLUGIN_BYTES`, `plugin-entries` is
// `MAX_PLUGIN_ENTRIES`, and `rule-entries` is `MAX_RULE_ENTRIES`.

/// The most rule or category files one plugin directory may load, after files that are the same
/// file under several names count once. The shipped plugin has 23, so 256 leaves a wide margin.
pub const MAX_PLUGIN_FILES: usize = 256;

/// The most directory entries one plugin directory may hold, whatever their names. It bounds the
/// scan before any file is sorted or resolved, and leaves room for aliases and other files
/// beside the plugin: four times [`MAX_PLUGIN_FILES`].
pub const MAX_PLUGIN_ENTRIES: usize = 4 * MAX_PLUGIN_FILES;

/// The most bytes read in total from the files of one plugin directory. The shipped plugin is about
/// 450 KiB, so 32 MiB leaves a wide margin and still holds the plugin in memory at once.
pub const MAX_PLUGIN_BYTES: u64 = 32 * 1024 * 1024;

/// The most tokens, or substitutions, one rule may list. The largest shipped list has 112, so
/// 4096 leaves a wide margin. A rule over it is refused before any matcher is compiled.
pub const MAX_RULE_ENTRIES: usize = 4096;

/// A rule with its compiled matcher and where it came from.
#[derive(Debug)]
pub struct LoadedRule {
    id: RuleId,
    category: CategoryId,
    rule: Rule,
    matcher: Option<LexicalMatcher>,
    /// The capture group index of each `pos` entry of a pattern rule, in entry order.
    pos_groups: Vec<usize>,
    file: PathBuf,
    line: Option<u32>,
}

impl LoadedRule {
    /// The qualified id, `<plugin>:<category>.<rule>`.
    #[must_use]
    pub fn id(&self) -> &RuleId {
        &self.id
    }

    /// The category this rule belongs to.
    #[must_use]
    pub fn category(&self) -> &CategoryId {
        &self.category
    }

    /// The rule definition.
    #[must_use]
    pub fn rule(&self) -> &Rule {
        &self.rule
    }

    /// The kind of the rule's `match` block.
    #[must_use]
    pub fn kind(&self) -> MatchKind {
        self.rule.match_.kind()
    }

    /// The compiled matcher of a `tokens`, `pattern` or `substitution` rule, or the pattern a
    /// `pattern_per_1000_words` metric counts.
    #[must_use]
    pub fn matcher(&self) -> Option<&LexicalMatcher> {
        self.matcher.as_ref()
    }

    /// Byte ranges of every match of a lexical rule in `text`, or of the pattern a metric
    /// counts. Other kinds have none. For a pattern rule with a `pos` list these are the
    /// pattern's matches before the tags are tested; the engine reads
    /// [`LoadedRule::find_pos_candidates`] instead.
    ///
    /// # Errors
    /// A match limit was exhausted.
    pub fn find_all(&self, text: &str) -> Result<Vec<Range<usize>>, TextError> {
        self.matcher
            .as_ref()
            .map_or_else(|| Ok(Vec::new()), |m| m.find_all(text))
    }

    /// The rule's pattern compiled again with `allowed_words` behind its `allowed-words`
    /// placeholders, for the interpreter. `None` for a rule whose pattern has no such
    /// placeholder, and for an empty usable word list, where the loaded matcher's `(?!)` already
    /// holds. The load checked the pattern as written; the words only add escaped literals.
    ///
    /// # Errors
    /// The pattern with the words does not compile.
    pub fn with_allowed_words(
        &self,
        allowed_words: &[String],
    ) -> Result<Option<LexicalMatcher>, CompileError> {
        let usable = allowed_words
            .iter()
            .any(|w| !w.is_empty() && w.chars().all(|c| c.is_ascii_alphabetic()));
        if !usable || !depends_on_options(&self.rule.match_) {
            return Ok(None);
        }
        let options = CompileOptions {
            allowed_words: allowed_words.to_vec(),
            ..CompileOptions::default()
        };
        plan(&self.rule.match_, &options)?
            .map(|p| p.compile(false))
            .transpose()
    }

    /// The `pos` entries of a pattern rule, empty for any other rule.
    #[must_use]
    pub fn pos_conditions(&self) -> &[PosCondition] {
        match &self.rule.match_ {
            Match::Pattern(PatternMatch { pos: Some(pos), .. }) => pos,
            _ => &[],
        }
    }

    /// Every match of a pattern rule with a `pos` list in `text`, with the range of each
    /// entry's group, for the engine to test the tags of. A rule without a `pos` list has
    /// none.
    ///
    /// # Errors
    /// A match limit was exhausted.
    pub fn find_pos_candidates(&self, text: &str) -> Result<Vec<PosCandidate>, TextError> {
        match &self.matcher {
            Some(m) => self.find_pos_candidates_with(m, text),
            None => Ok(Vec::new()),
        }
    }

    /// [`Self::find_pos_candidates`] through `words`, the rule's pattern from
    /// [`Self::with_allowed_words`]. The words fill the placeholder with a noncapturing group, so
    /// each entry's group keeps its index.
    ///
    /// # Errors
    /// A match limit was exhausted.
    pub fn find_pos_candidates_with(
        &self,
        words: &LexicalMatcher,
        text: &str,
    ) -> Result<Vec<PosCandidate>, TextError> {
        if self.pos_groups.is_empty() {
            return Ok(Vec::new());
        }
        words.find_all_with_groups(text, &self.pos_groups)
    }

    /// The file the rule was loaded from.
    #[must_use]
    pub fn file(&self) -> &Path {
        &self.file
    }

    /// The one-based line of the rule's `id`, when it could be found.
    #[must_use]
    pub fn line(&self) -> Option<u32> {
        self.line
    }
}

/// A category and its loaded rules.
#[derive(Debug)]
pub struct LoadedCategory {
    meta: Category,
    rules: Vec<LoadedRule>,
    file: PathBuf,
}

impl LoadedCategory {
    /// The category id.
    #[must_use]
    pub fn id(&self) -> &CategoryId {
        &self.meta.id
    }

    /// Display title.
    #[must_use]
    pub fn title(&self) -> &NonEmptyString {
        &self.meta.title
    }

    /// What the category covers.
    #[must_use]
    pub fn description(&self) -> &NonEmptyString {
        &self.meta.description
    }

    /// Contribution to the overall score.
    #[must_use]
    pub fn weight(&self) -> Weight {
        self.meta.weight
    }

    /// Density budget per profile, if any.
    #[must_use]
    pub fn max_per_100_words(&self) -> Option<&std::collections::BTreeMap<ProfileName, Density>> {
        self.meta.max_per_100_words.as_ref()
    }

    /// Genres this category suits.
    #[must_use]
    pub fn recommended_for(&self) -> &[GenreId] {
        self.meta.recommended_for.as_deref().unwrap_or_default()
    }

    /// The loaded rules, in file order.
    #[must_use]
    pub fn rules(&self) -> &[LoadedRule] {
        &self.rules
    }

    /// The file the category was loaded from.
    #[must_use]
    pub fn file(&self) -> &Path {
        &self.file
    }
}

/// Every category of one plugin, loaded and compiled.
#[derive(Debug)]
pub struct RuleSet {
    plugin: PluginId,
    categories: Vec<LoadedCategory>,
    index: HashMap<RuleId, (usize, usize)>,
    /// Whether the load skipped the example check (`CompileOptions::skip_example_check`), so
    /// [`RuleSet::fit_jit`] applies the same policy to a matcher it compiles again.
    skip_example_check: bool,
}

/// A budget over the work of compiling patterns, which a host passes to
/// [`RuleSet::from_sources_budgeted`]. The loader asks it around each pattern, so a load stops at
/// the first pattern that would cross the budget and no later pattern compiles.
pub trait CompileBudget {
    /// Called before a pattern of `source_bytes` compiles. An error stops the load and no more
    /// patterns compile.
    ///
    /// # Errors
    /// The budget that the pattern would cross.
    fn reserve(&mut self, source_bytes: usize) -> Result<(), BudgetHit>;

    /// Called after a pattern of `source_bytes` compiled to `compiled_bytes` (the size PCRE2
    /// reports), which settles the reservation.
    ///
    /// # Errors
    /// The budget that the compiled size crossed.
    fn settle(&mut self, source_bytes: usize, compiled_bytes: usize) -> Result<(), BudgetHit>;

    /// Called after a pattern compiled with `jit_bytes` of JIT code, before
    /// [`CompileBudget::settle`]. `false` keeps the pattern off the JIT: the loader compiles it
    /// again for the interpreter and the load goes on. The default admits all JIT code.
    fn admit_jit(&mut self, jit_bytes: usize) -> bool {
        let _ = jit_bytes;
        true
    }
}

/// The budget a [`CompileBudget`] refused, with its limit in the unit of the budget.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct BudgetHit {
    /// The budget.
    pub budget: PluginBudget,
    /// Its limit.
    pub limit: u64,
}

/// How many rules the category file `file` declares, from its text, with no pattern compiled.
///
/// A host that loads many files checks this against its own budget before it compiles anything.
///
/// # Errors
/// The [`LoadError`] that loading the file would report for a file that does not parse.
pub fn count_rules(file: &Path, text: &str) -> Result<usize, LoadError> {
    Ok(parse::<Category>(file, text)?.rules.len())
}

impl RuleSet {
    /// Load every category file (`json`, `yaml`, `yml` or `toml`) directly inside `dir`, in
    /// file-name order.
    ///
    /// # Errors
    /// Every problem found, each with its file and line: unreadable or invalid files,
    /// duplicate ids, patterns that do not compile and examples that disagree with their rule.
    pub fn load_dir(
        plugin: &PluginId,
        dir: &Path,
        options: &CompileOptions,
    ) -> Result<Self, LoadErrors> {
        let distinct = plugin_files(dir)?;
        let mut bytes = 0_u64;
        // Read one file at a time, so the texts of a large plugin are never all in memory.
        let sources = distinct.into_iter().map(move |p| {
            let read_error = |message: String| LoadError {
                file: p.clone(),
                line: None,
                column: None,
                rule: None,
                kind: LoadErrorKind::Read(message),
            };
            // The reader refuses a symlink, and a symlinked plugin file is supported, so
            // resolve the link first. A FIFO or device then fails as not regular, without
            // blocking.
            let resolved = fs::canonicalize(&p).map_err(|e| read_error(e.to_string()))?;
            let text = slopvac_fs::read_capped_regular_to_string(
                &resolved,
                MAX_RULE_FILE_BYTES,
                slopvac_fs::ReadOptions::new(),
            )
            .map_err(|e| match e.input_kind() {
                Some(slopvac_fs::InputKind::TooLarge) => LoadError {
                    file: p.clone(),
                    line: None,
                    column: None,
                    rule: None,
                    kind: LoadErrorKind::TooLarge(MAX_RULE_FILE_BYTES),
                },
                _ => read_error(e.to_string()),
            })?;
            bytes += text.len() as u64;
            if bytes > MAX_PLUGIN_BYTES {
                return Err(over_budget(dir, PluginBudget::Bytes, MAX_PLUGIN_BYTES));
            }
            Ok(Source::Text(p, text))
        });
        Self::build(plugin, sources, options, None)
    }

    /// Load category files already read into memory. The extension of each path selects the
    /// format; the path is what errors report.
    ///
    /// # Errors
    /// As [`RuleSet::load_dir`].
    pub fn from_sources(
        plugin: &PluginId,
        sources: impl IntoIterator<Item = (PathBuf, String)>,
        options: &CompileOptions,
    ) -> Result<Self, LoadErrors> {
        Self::build(
            plugin,
            sources
                .into_iter()
                .map(|(file, text)| Ok(Source::Text(file, text))),
            options,
            None,
        )
    }

    /// Build a set from categories made in code, as a host does for a rule it generates.
    /// `label` stands where a file path would: errors name it. The categories take the same
    /// path as loaded files: duplicate ids, entry and pattern limits, pattern compilation and
    /// rule examples are checked, and report the same errors. The values are already typed, so
    /// nothing is serialized and parsed again, and the checks a file passes as it is read run
    /// on each rule: a judgement rule's constraints, a `contexts` or `applies_to` that sets
    /// neither key, an empty `placeholders` map, and a case or range that names nothing. Each
    /// failure is a [`LoadErrorKind::Parse`]. The validation is equivalent to the file loader's,
    /// but the message text can differ where the file loader reports first through serde, such
    /// as for an empty `want` range.
    ///
    /// # Errors
    /// As [`RuleSet::load_dir`], except that no file can fail to read or parse.
    pub fn from_categories(
        plugin: &PluginId,
        categories: impl IntoIterator<Item = (PathBuf, Category)>,
        options: &CompileOptions,
    ) -> Result<Self, LoadErrors> {
        Self::build(
            plugin,
            categories
                .into_iter()
                .map(|(label, category)| Ok(Source::Typed(label, category))),
            options,
            None,
        )
    }

    /// Like [`RuleSet::from_sources`], and asks `budget` around the compile of each pattern. A
    /// pattern the budget refuses ends the load: the errors found so far and one
    /// [`LoadErrorKind::BudgetExceeded`] come back, and no later pattern compiles.
    ///
    /// # Errors
    /// As [`RuleSet::load_dir`], and the budget refusal.
    pub fn from_sources_budgeted(
        plugin: &PluginId,
        sources: impl IntoIterator<Item = (PathBuf, String)>,
        options: &CompileOptions,
        budget: &mut dyn CompileBudget,
    ) -> Result<Self, LoadErrors> {
        Self::build(
            plugin,
            sources
                .into_iter()
                .map(|(file, text)| Ok(Source::Text(file, text))),
            options,
            Some(budget),
        )
    }

    /// Compile sources one at a time. A source that fails to arrive stops the load at once.
    fn build(
        plugin: &PluginId,
        sources: impl IntoIterator<Item = Result<Source, LoadError>>,
        options: &CompileOptions,
        mut budget: Option<&mut dyn CompileBudget>,
    ) -> Result<Self, LoadErrors> {
        let mut errors = Vec::new();
        let mut categories: Vec<LoadedCategory> = Vec::new();
        let mut seen: HashSet<CategoryId> = HashSet::new();
        for source in sources {
            let (file, text, mut category) = match source? {
                Source::Text(file, text) => match parse::<Category>(&file, &text) {
                    Ok(c) => (file, text, c),
                    Err(e) => {
                        errors.push(e);
                        continue;
                    }
                },
                // A typed category has no text, so its rules carry no line.
                Source::Typed(file, category) => (file, String::new(), category),
            };
            if !seen.insert(category.id.clone()) {
                errors.push(LoadError {
                    file,
                    line: None,
                    column: None,
                    rule: None,
                    kind: LoadErrorKind::DuplicateCategory(category.id.to_string()),
                });
                continue;
            }
            let rules = std::mem::take(&mut category.rules);
            let (loaded, hit) = load_rules(
                plugin,
                &category.id,
                rules,
                (&file, &text),
                options,
                budget.as_mut().map(|b| &mut **b as &mut dyn CompileBudget),
                &mut errors,
            );
            if let Some(hit) = hit {
                errors.push(over_budget(&file, hit.budget, hit.limit));
                return Err(LoadErrors(errors));
            }
            categories.push(LoadedCategory {
                meta: category,
                rules: loaded,
                file,
            });
        }
        if !errors.is_empty() {
            return Err(LoadErrors(errors));
        }
        let index = categories
            .iter()
            .enumerate()
            .flat_map(|(c, cat)| {
                cat.rules
                    .iter()
                    .enumerate()
                    .map(move |(r, rule)| (rule.id.clone(), (c, r)))
            })
            .collect();
        Ok(Self {
            plugin: plugin.clone(),
            categories,
            index,
            skip_example_check: options.skip_example_check,
        })
    }

    /// The plugin these rules belong to.
    #[must_use]
    pub fn plugin(&self) -> &PluginId {
        &self.plugin
    }

    /// Count each pattern's JIT code against `budget` again, in load order, and compile again
    /// for the interpreter each pattern whose JIT code [`CompileBudget::admit_jit`] does not
    /// admit. A host that registers sets compiled under another budget calls this, so the JIT
    /// code of a run stays within the run's own budget (slopvac-8l4.14.95). Each rebuilt matcher
    /// runs the rule's examples again under the load's skip policy, because the engines count
    /// match work differently: a rule whose examples fail on it refuses the set, as a load under
    /// the tighter budget would, and keeps its old matcher.
    ///
    /// # Errors
    /// [`LoadErrors`] with a [`LoadErrorKind::Compile`] for each pattern that does not compile
    /// again, which only an allocation failure causes, and the example errors of each rule whose
    /// examples fail on its rebuilt matcher. A host refuses the set.
    pub fn fit_jit(&mut self, budget: &mut dyn CompileBudget) -> Result<(), LoadErrors> {
        let mut errors = Vec::new();
        let skip_example_check = self.skip_example_check;
        for rule in self.categories.iter_mut().flat_map(|c| c.rules.iter_mut()) {
            let Some(matcher) = rule.matcher.as_mut() else {
                continue;
            };
            if !matcher.is_jit() || budget.admit_jit(matcher.jit_size()) {
                continue;
            }
            let error = |kind| LoadError {
                file: rule.file.clone(),
                line: rule.line,
                column: None,
                rule: Some(rule.id.local().to_owned()),
                kind,
            };
            match matcher.without_jit() {
                Ok(rebuilt) => {
                    let before = errors.len();
                    if !skip_example_check || depends_on_options(&rule.rule.match_) {
                        check_examples(&rule.rule, &rebuilt, |kind| errors.push(error(kind)));
                    }
                    // A matcher whose examples fail stays as it was, so a retry fails the same way.
                    if errors.len() == before {
                        *matcher = rebuilt;
                    }
                }
                Err(e) => errors.push(error(LoadErrorKind::Compile(e.to_string()))),
            }
        }
        if errors.is_empty() {
            Ok(())
        } else {
            Err(LoadErrors(errors))
        }
    }

    /// The categories, in file-name order.
    #[must_use]
    pub fn categories(&self) -> &[LoadedCategory] {
        &self.categories
    }

    /// Every rule, category by category in file order.
    pub fn rules(&self) -> impl Iterator<Item = &LoadedRule> {
        self.categories.iter().flat_map(|c| c.rules.iter())
    }

    /// The number of rules.
    #[must_use]
    pub fn len(&self) -> usize {
        self.index.len()
    }

    /// Whether there are no rules.
    #[must_use]
    pub fn is_empty(&self) -> bool {
        self.index.is_empty()
    }

    /// The rule with this qualified id.
    #[must_use]
    pub fn get(&self, id: &RuleId) -> Option<&LoadedRule> {
        let &(c, r) = self.index.get(id)?;
        Some(&self.categories[c].rules[r])
    }

    /// Rules whose `match` block has this kind.
    pub fn rules_of_kind(&self, kind: MatchKind) -> impl Iterator<Item = &LoadedRule> {
        self.rules().filter(move |r| r.kind() == kind)
    }

    /// Rules that look at this scope.
    pub fn rules_in_scope(&self, scope: Scope) -> impl Iterator<Item = &LoadedRule> {
        self.rules().filter(move |r| r.rule.scope == scope)
    }
}

/// The rule and category files of `dir`, each file once, in file-name order.
///
/// The work is bounded before it starts: the scan stops at [`MAX_PLUGIN_ENTRIES`] directory
/// entries, only the bounded set is sorted, and the scan stops at the first distinct file past
/// [`MAX_PLUGIN_FILES`]. A file reached by several names is read once, under the first name in
/// file-name order.
fn plugin_files(dir: &Path) -> Result<Vec<PathBuf>, LoadError> {
    let read_error = |path: &Path, e: &std::io::Error| LoadError {
        file: path.to_path_buf(),
        line: None,
        column: None,
        rule: None,
        kind: LoadErrorKind::Read(e.to_string()),
    };
    let too_many_files = || over_budget(dir, PluginBudget::Files, MAX_PLUGIN_FILES as u64);
    let mut files: Vec<PathBuf> = Vec::new();
    for (seen, entry) in fs::read_dir(dir)
        .map_err(|e| read_error(dir, &e))?
        .enumerate()
    {
        if seen >= MAX_PLUGIN_ENTRIES {
            return Err(over_budget(
                dir,
                PluginBudget::Entries,
                MAX_PLUGIN_ENTRIES as u64,
            ));
        }
        let path = entry.map_err(|e| read_error(dir, &e))?.path();
        if Format::of(&path).is_some() {
            files.push(path);
        }
    }
    files.sort();
    let mut identities: HashSet<PathBuf> = HashSet::new();
    let mut distinct = Vec::new();
    for p in files {
        let id = fs::canonicalize(&p).map_err(|e| read_error(&p, &e))?;
        if identities.insert(id) {
            if distinct.len() >= MAX_PLUGIN_FILES {
                return Err(too_many_files());
            }
            distinct.push(p);
        }
    }
    Ok(distinct)
}

/// The refusal for a plugin directory (or rule file) that passes `budget`. It names the directory relative to the
/// working directory, or `<external>/<name>` outside it, never an absolute path.
fn over_budget(dir: &Path, budget: PluginBudget, limit: u64) -> LoadError {
    let root = std::env::current_dir().unwrap_or_else(|_| PathBuf::from("."));
    let path = slopvac_fs::display_under_root(dir, &root);
    LoadError {
        file: PathBuf::from(&path),
        line: None,
        column: None,
        rule: None,
        kind: LoadErrorKind::BudgetExceeded {
            budget,
            limit,
            path,
        },
    }
}

/// A category as `RuleSet::build` receives it.
enum Source {
    /// Text in a format the path's extension names.
    Text(PathBuf, String),
    /// A category already typed, under a label.
    Typed(PathBuf, Category),
}

fn load_rules(
    plugin: &PluginId,
    category: &CategoryId,
    rules: Vec<Rule>,
    (file, text): (&Path, &str),
    options: &CompileOptions,
    mut budget: Option<&mut dyn CompileBudget>,
    errors: &mut Vec<LoadError>,
) -> (Vec<LoadedRule>, Option<BudgetHit>) {
    let mut seen: HashSet<LocalRuleId> = HashSet::new();
    let mut loaded = Vec::new();
    // Every plugin's patterns run on the JIT for a command that matches text
    // (`CompileOptions::jit`). A JIT that gives up is redone on the interpreter under its match
    // limit (threat-model.md, X1), and the budget keeps JIT code bounded (X3): a pattern whose
    // JIT code it does not admit compiles again for the interpreter (slopvac-8l4.14.89).
    let jit = options.jit;
    // Every load runs each rule's examples against its pattern, so a set that disagrees with
    // itself never loads; a metric's examples run through the case runner instead
    // (`check_examples`). Only the load of the core plugin built into the binary opts out
    // (`CompileOptions::skip_example_check`): a load cannot change that plugin, and
    // `core_rules.rs` runs the same check. A caller's files under the `core` id stay checked, and
    // so does a rule whose pattern takes caller options (`depends_on_options`), because those
    // options can change what it matches.
    for rule in rules {
        let local = rule.id.clone();
        let line = rule_line(text, local.as_str());
        let error = |kind| LoadError {
            file: file.to_path_buf(),
            line,
            column: None,
            rule: Some(format!("{category}.{local}")),
            kind,
        };
        if !seen.insert(local.clone()) {
            errors.push(error(LoadErrorKind::DuplicateRule(local.to_string())));
            continue;
        }
        // A rule whose scope its check cannot read never loads, so the engine never sees one.
        if let Err(refusal) = crate::scope::check(&rule) {
            errors.push(error(LoadErrorKind::Scope(refusal)));
            continue;
        }
        // A file's rule passed these checks as it was read; a typed rule has not.
        if let Err(reason) = rule.check() {
            errors.push(error(LoadErrorKind::Parse(reason)));
            continue;
        }
        if entry_count(&rule.match_) > MAX_RULE_ENTRIES {
            let mut e = over_budget(file, PluginBudget::RuleEntries, MAX_RULE_ENTRIES as u64);
            e.line = line;
            e.rule = Some(format!("{category}.{local}"));
            errors.push(e);
            continue;
        }
        if let Some(len) = longest_over_cap(&rule.match_) {
            // The loader keeps no position for a value inside a rule, so the error carries
            // the line where the rule starts.
            let e = error(LoadErrorKind::PatternTooLong {
                len,
                limit: MAX_AUTHORED_PATTERN_BYTES,
            });
            errors.push(e);
            continue;
        }
        // A pattern that its placeholders would make too long is refused as one that does not
        // compile, before anything is reserved.
        let planned = plan(&rule.match_, options);
        if let (Ok(Some(p)), Some(b)) = (&planned, budget.as_deref_mut())
            && let Err(hit) = b.reserve(p.source_len())
        {
            return (loaded, Some(hit));
        }
        let source_len = planned
            .as_ref()
            .ok()
            .and_then(Option::as_ref)
            .map_or(0, Planned::source_len);
        let (matcher, pos_groups) =
            match compile_with_pos_groups(&rule, &planned, jit, budget.as_deref_mut()) {
                Ok(found) => found,
                Err(kind) => {
                    errors.push(error(kind));
                    continue;
                }
            };
        // A pattern that compiles but scans a long run inside one counted step, or uses syntax
        // that check does not model, is refused, so a syntax error still reports as one.
        if !options.trusted_patterns
            && let Some(refusal) = authored_patterns(&rule.match_)
                .into_iter()
                .find_map(scan_refusal)
        {
            errors.push(error(refusal));
            continue;
        }
        if let (Some(m), Some(b)) = (&matcher, budget.as_deref_mut())
            && let Err(hit) = b.settle(source_len, m.compiled_size())
        {
            return (loaded, Some(hit));
        }
        if let Some(m) = matcher
            .as_ref()
            .filter(|_| !options.skip_example_check || depends_on_options(&rule.match_))
        {
            let before = errors.len();
            check_examples(&rule, m, |kind| errors.push(error(kind)));
            if errors.len() > before {
                continue;
            }
        }
        let id = RuleId::new(format!("{plugin}:{category}.{local}"))
            .expect("plugin, category and rule ids are valid slugs");
        loaded.push(LoadedRule {
            id,
            category: category.clone(),
            rule,
            matcher,
            pos_groups,
            file: file.to_path_buf(),
            line,
        });
    }
    (loaded, None)
}

/// Compile `planned`, for the JIT when `jit` is set, and ask `budget` to admit its JIT code.
/// A pattern whose JIT code it refuses compiles again for the interpreter.
/// Compile `planned`, the pattern text of `rule`, within the budget, and find the index of the
/// group each `pos` entry names. A `pos` entry names a group the pattern defines once, so the
/// engine finds each entry's token.
fn compile_with_pos_groups(
    rule: &Rule,
    planned: &Result<Option<Planned>, CompileError>,
    jit: bool,
    budget: Option<&mut (dyn CompileBudget + '_)>,
) -> Result<(Option<LexicalMatcher>, Vec<usize>), LoadErrorKind> {
    let compiled = match planned {
        Ok(Some(p)) => compile_within(p, jit, budget).map(Some),
        Ok(None) => Ok(None),
        Err(e) => Err(e.clone()),
    };
    compiled
        .map_err(|e| LoadErrorKind::Compile(e.to_string()))
        .and_then(|m| pos_groups(rule, m.as_ref()).map(|groups| (m, groups)))
}

fn compile_within(
    planned: &Planned,
    jit: bool,
    budget: Option<&mut (dyn CompileBudget + '_)>,
) -> Result<LexicalMatcher, CompileError> {
    let matcher = planned.compile(jit)?;
    if let Some(b) = budget
        && matcher.is_jit()
        && !b.admit_jit(matcher.jit_size())
    {
        return planned.compile(false);
    }
    Ok(matcher)
}

/// The authored patterns of a match: the `pattern` of a pattern match or of a metric, and the
/// keys of a substitution map. Tokens are literals, and the loader builds their pattern.
fn authored_patterns(m: &Match) -> Vec<&str> {
    match m {
        Match::Pattern(p) => vec![p.pattern.as_str()],
        Match::Metric(metric) => metric.pattern.iter().map(Pcre2Pattern::as_str).collect(),
        Match::Substitution(s) => s
            .substitutions
            .entries()
            .iter()
            .map(|(p, _)| p.as_str())
            .collect(),
        _ => Vec::new(),
    }
}

/// The length of the longest authored pattern, when it is over the cap.
fn longest_over_cap(m: &Match) -> Option<usize> {
    authored_patterns(m)
        .into_iter()
        .map(str::len)
        .filter(|len| *len > MAX_AUTHORED_PATTERN_BYTES)
        .max()
}

/// How many tokens or substitutions a rule lists, the part of a match that grows with the file.
fn entry_count(m: &Match) -> usize {
    match m {
        Match::Tokens(t) => t.tokens.len(),
        Match::Substitution(s) => s.substitutions.entries().len(),
        _ => 0,
    }
}

/// The capture group index of each `pos` entry of `rule`, or the refusal of the first group
/// that the compiled pattern does not define exactly once.
fn pos_groups(rule: &Rule, matcher: Option<&LexicalMatcher>) -> Result<Vec<usize>, LoadErrorKind> {
    let Match::Pattern(PatternMatch { pos: Some(pos), .. }) = &rule.match_ else {
        return Ok(Vec::new());
    };
    pos.iter()
        .map(|entry| {
            let name = entry.group.as_str();
            matcher.and_then(|m| m.group_index(name)).ok_or_else(|| {
                LoadErrorKind::PosGroupUnknown {
                    group: name.to_owned(),
                }
            })
        })
        .collect()
}

/// Every `bad` example must match and every `good` one must not. A metric's examples are left to
/// the case runner: a `good` text may hold a match and still measure under the threshold. A
/// pattern with a `pos` list reports a match only when the tags agree, which the load cannot
/// test, so its `bad` texts must match the pattern and its `good` ones are left to the case
/// runner.
fn check_examples(rule: &Rule, matcher: &LexicalMatcher, mut report: impl FnMut(LoadErrorKind)) {
    if matches!(rule.match_, Match::Metric(_)) {
        return;
    }
    let tagged = matches!(
        &rule.match_,
        Match::Pattern(PatternMatch { pos: Some(_), .. })
    );
    for (index, example) in rule.examples().iter().enumerate() {
        match matcher.is_match(&example.bad) {
            Ok(true) => {}
            Ok(false) => report(LoadErrorKind::BadExampleDoesNotMatch {
                index,
                text: example.bad.clone(),
            }),
            Err(e) => report(LoadErrorKind::Match(e.to_string())),
        }
        if let Some(good) = example.good.as_ref().filter(|_| !tagged) {
            match matcher.is_match(good) {
                Ok(false) => {}
                Ok(true) => report(LoadErrorKind::GoodExampleMatches {
                    index,
                    text: good.clone(),
                }),
                Err(e) => report(LoadErrorKind::Match(e.to_string())),
            }
        }
    }
}

#[derive(Clone, Copy)]
enum Format {
    Json,
    Yaml,
    Toml,
}

impl Format {
    fn of(path: &Path) -> Option<Self> {
        match path.extension()?.to_str()? {
            "json" => Some(Self::Json),
            "yaml" | "yml" => Some(Self::Yaml),
            "toml" => Some(Self::Toml),
            _ => None,
        }
    }
}

/// Parse a file in the format its extension names.
pub(crate) fn parse<T: DeserializeOwned + schemars::JsonSchema>(
    file: &Path,
    text: &str,
) -> Result<T, LoadError> {
    let fail = |at: parse_error::Located| LoadError {
        file: file.to_path_buf(),
        line: at.line,
        column: at.column,
        rule: None,
        kind: at.kind,
    };
    let Some(format) = Format::of(file) else {
        return Err(fail(parse_error::Located {
            line: None,
            column: None,
            kind: LoadErrorKind::UnsupportedFormat,
        }));
    };
    match format {
        Format::Json => {
            serde_json::from_str(text).map_err(|e| fail(parse_error::json::<T>(text, &e)))
        }
        Format::Toml => parse_error::toml(text).map_err(fail),
        Format::Yaml => {
            serde_saphyr::from_str(text).map_err(|e| fail(parse_error::yaml::<T>(text, &e)))
        }
    }
}

/// The one-based line of the first `id` entry whose value is `id`, after the `rules` key.
///
/// Best effort across the three formats: a minified one-line file has no useful line.
pub(crate) fn rule_line(text: &str, id: &str) -> Option<u32> {
    let mut in_rules = false;
    for (i, line) in text.lines().enumerate() {
        let t = line.trim_start().trim_start_matches("- ").trim_start();
        if !in_rules {
            in_rules = t.starts_with("\"rules\"") || t.starts_with("rules") || t == "[[rules]]";
            continue;
        }
        let Some(rest) = t
            .strip_prefix("\"id\"")
            .or_else(|| t.strip_prefix("id"))
            .map(str::trim_start)
        else {
            continue;
        };
        let Some(value) = rest.strip_prefix(':').or_else(|| rest.strip_prefix('=')) else {
            continue;
        };
        let value = value.trim().trim_end_matches(',').trim_matches(['"', '\'']);
        if value == id {
            return u32::try_from(i + 1).ok();
        }
    }
    None
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn finds_a_rule_line_in_pretty_json() {
        let text = "{\n  \"id\": \"cat\",\n  \"rules\": [\n    {\n      \"id\": \"first\",\n      \"name\": \"n\"\n    },\n    {\n      \"id\": \"second\"\n    }\n  ]\n}";
        assert_eq!(rule_line(text, "first"), Some(5));
        assert_eq!(rule_line(text, "second"), Some(9));
        assert_eq!(rule_line(text, "cat"), None);
    }

    #[test]
    fn finds_a_rule_line_in_yaml() {
        let text =
            "schema_version: 3\nid: cat\nrules:\n  - id: first\n    name: n\n  - id: \"second\"\n";
        assert_eq!(rule_line(text, "first"), Some(4));
        assert_eq!(rule_line(text, "second"), Some(6));
    }

    #[test]
    fn finds_a_rule_line_in_toml() {
        let text = "schema_version = 3\nid = \"cat\"\n\n[[rules]]\nid = \"first\"\n\n[[rules]]\nid = 'second'\n";
        assert_eq!(rule_line(text, "first"), Some(5));
        assert_eq!(rule_line(text, "second"), Some(8));
    }

    #[test]
    fn the_line_of_a_matching_prefix_is_not_confused() {
        let text = "{\n\"rules\": [\n{\n\"x\": 1,\n\"id\": \"ab\"\n},\n{\n\"id\": \"a\"\n}]}";
        assert_eq!(rule_line(text, "a"), Some(8));
    }
}
