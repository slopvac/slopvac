//! Merge the layers for one file and keep the history of every value.

use std::collections::{BTreeMap, HashSet};
use std::fmt::Write as _;
use std::path::Path;

use serde::Serialize;
use serde_json::{Map, Value as Json};
use slopvac_model::{ConfigLayer, ConfigSource, Severity};

use crate::level::Level;
use crate::load::{Block, BlockKind, LoadedConfig};
use crate::messages::ConfigText;
use crate::presets::Presets;
use crate::schema::{
    BUDGET_NONE, DEFAULT_ALLOW, DEFAULT_EXCLUDE, DEFAULT_FRONTMATTER_ENABLED,
    DEFAULT_GUIDANCE_DEPTH, DEFAULT_GUIDANCE_LEVEL, DEFAULT_GUIDANCE_REPORT,
    DEFAULT_GUIDANCE_REVIEW, DEFAULT_GUIDANCE_WRITE, DEFAULT_MODE, DEFAULT_OFFLINE,
    DEFAULT_PROFILE, DEFAULT_UPDATE_CHECK,
};
use crate::source::{Setting, display_path, layer_name};

/// The core STE categories. They are off unless a layer turns them on, such as the `ste`
/// style: STE stays out of the default behavior. The spelling rule has its own `spelling`
/// category, so none of this touches it.
const STE_CATEGORIES: [&str; 9] = [
    "core:ste-descriptive",
    "core:ste-nouns",
    "core:ste-practices",
    "core:ste-procedural",
    "core:ste-punctuation",
    "core:ste-safety",
    "core:ste-sentences",
    "core:ste-verbs",
    "core:ste-words",
];

/// The core rules that ship off: a project opts in with a `rules` entry. Both are style rules
/// with little to do with AI slop. A `rules` entry at `off` holds against every `categories`
/// entry, and only a `rules` entry in a higher layer revives the rule.
const OFF_RULES: [&str; 2] = [
    "core:prose-inclusive.exclusive",
    "core:prose-craft.latinisms",
];

/// Built-in defaults: the lowest layer.
#[must_use]
pub fn core_defaults() -> Vec<Setting> {
    let core = |path: &[&str], value: Json| Setting::bare(ConfigLayer::Core, path, value);
    let ste_off = STE_CATEGORIES.iter().map(|c| {
        core(
            &["categories", c, "severity"],
            Json::String("off".to_owned()),
        )
    });
    let rules_off = OFF_RULES
        .iter()
        .map(|r| core(&["rules", r], Json::String("off".to_owned())));
    vec![
        core(&["mode"], Json::from(DEFAULT_MODE)),
        core(&["exclude"], Json::from(DEFAULT_EXCLUDE)),
        core(&["profile", "name"], Json::from(DEFAULT_PROFILE)),
        core(
            &["frontmatter", "enabled"],
            Json::from(DEFAULT_FRONTMATTER_ENABLED),
        ),
        core(&["frontmatter", "allow"], Json::from(DEFAULT_ALLOW)),
        core(&["guidance", "level"], Json::from(DEFAULT_GUIDANCE_LEVEL)),
        core(&["guidance", "write"], Json::from(DEFAULT_GUIDANCE_WRITE)),
        core(&["guidance", "review"], Json::from(DEFAULT_GUIDANCE_REVIEW)),
        core(
            &["guidance", "review_depth"],
            Json::from(DEFAULT_GUIDANCE_DEPTH),
        ),
        core(&["guidance", "report"], Json::from(DEFAULT_GUIDANCE_REPORT)),
        core(&["network", "offline"], Json::from(DEFAULT_OFFLINE)),
        core(
            &["network", "update_check"],
            Json::from(DEFAULT_UPDATE_CHECK),
        ),
    ]
    .into_iter()
    .chain(ste_off)
    .chain(rules_off)
    .collect()
}

/// Settings that come from outside the config files, for one document.
#[derive(Clone, Copy)]
pub struct Inputs<'a> {
    /// Where styles, genres and plugin configs come from.
    pub presets: &'a dyn Presets,
    /// Settings from the document's `slopvac:` block, already limited by the allow policy.
    pub front_matter: &'a [Setting],
    /// Settings from inline directives in the document.
    pub directives: &'a [Setting],
    /// Settings from command-line flags.
    pub cli: &'a [Setting],
    /// Settings from environment switches.
    pub env: &'a [Setting],
}

/// A value one layer set.
#[derive(Debug, Clone, PartialEq, Serialize)]
pub struct Contribution {
    /// Where it came from.
    pub source: ConfigSource,
    /// The value. A category budget of `"none"` is stored as `null`.
    pub value: Json,
    /// Which layer instance set it: a style, a genre layer, a config file, a block, and so on,
    /// numbered in the order they apply. Level resolution compares these.
    #[serde(skip)]
    scope: usize,
}

/// One group's entry, before its path is final.
struct Placed {
    group: Vec<String>,
    shown: Vec<String>,
    fallback: Option<Vec<String>>,
    explained: Explained,
}

/// One contribution in a group, with the filing a caller gave it.
struct Member {
    shown: Vec<String>,
    fallback: Option<Vec<String>>,
    rank: usize,
    contribution: Contribution,
}

/// Where [`Resolved::explain_grouped`] files one contribution.
#[derive(Debug, Clone, PartialEq, Eq)]
#[non_exhaustive]
pub struct GroupedKey {
    /// The identity that contributions are merged under.
    pub group: Vec<String>,
    /// The spelling the entry shows when this contribution wins.
    pub shown: Vec<String>,
    /// Which spelling wins a tie between contributions of one layer instance: the lower rank.
    /// The layer order decides first. A caller that reads the same key by [`Resolved::level_by_any`]
    /// ranks its spellings by their order in that slice.
    pub rank: usize,
    /// A spelling to try when `shown` is also the displayed path of another entry. It is a
    /// candidate, tried before the entry's `group` path and the numbered spellings of it, and
    /// it is skipped when another entry already prints it. A caller sets it for a contribution
    /// whose `shown` drops a qualifier, so that no two entries print under one path.
    pub fallback: Option<Vec<String>>,
}

impl GroupedKey {
    /// A filing under `group` that shows as `shown`, with tie rank `rank` and no fallback.
    #[must_use]
    pub fn new(group: Vec<String>, shown: Vec<String>, rank: usize) -> Self {
        Self {
            group,
            shown,
            rank,
            fallback: None,
        }
    }

    /// The same filing, with a fallback spelling for when `shown` is another entry's path. The
    /// fallback is a candidate, not a promise: the entry takes the first free path among the
    /// fallback, its own `group` path, and the `group` path with `#2`, `#3`, and so on.
    #[must_use]
    pub fn with_fallback(mut self, fallback: Vec<String>) -> Self {
        self.fallback = Some(fallback);
        self
    }
}

/// The merged settings of one file, with the history of each key.
#[derive(Debug, Clone, Default)]
pub struct Resolved {
    entries: BTreeMap<Vec<String>, Vec<Contribution>>,
    scopes: usize,
    /// Whether a listed style turned the genre layer off.
    genre_layer_off: bool,
}

/// The effective `exclude` of a layer that sets it: the built-in entries, then its list.
fn extend_built_in(listed: Json) -> Json {
    let mut list: Vec<Json> = DEFAULT_EXCLUDE
        .iter()
        .map(|p| Json::String((*p).to_owned()))
        .collect();
    if let Json::Array(own) = listed {
        list.extend(own);
    }
    Json::Array(list)
}

fn is_sticky(path: &[String]) -> bool {
    path == ["network", "offline"]
}

impl Resolved {
    /// Whether the genre chain adds its settings. `false` when a listed style sets
    /// `genre_settings = false` (config.md, section 1.1), whichever genre the document has.
    #[must_use]
    pub const fn genre_settings(&self) -> bool {
        !self.genre_layer_off
    }

    fn apply(&mut self, setting: Setting, scope: usize) {
        // An old rule id that lost to another spelling of its rule sets nothing.
        if setting
            .renamed
            .as_ref()
            .is_some_and(|r| r.lost_to.is_some())
        {
            return;
        }
        let clears_budget = matches!(
            setting.path.as_slice(),
            [c, _, f] if c == "categories" && f == "max_per_100_words"
        ) && setting.value == BUDGET_NONE;
        let value = if clears_budget {
            Json::Null
        } else if setting.path == ["exclude"] && setting.source.layer != ConfigLayer::Core {
            extend_built_in(setting.value)
        } else {
            setting.value
        };
        self.entries
            .entry(setting.path)
            .or_default()
            .push(Contribution {
                source: setting.source,
                value,
                scope,
            });
    }

    /// Apply the settings of one layer instance. A later instance outranks an earlier one.
    fn apply_all(&mut self, settings: impl IntoIterator<Item = Setting>) {
        let scope = self.scopes;
        self.scopes += 1;
        for s in settings {
            self.apply(s, scope);
        }
    }

    /// Merge `layers`, lowest first, with no core defaults. Each layer is one scope, so a
    /// later layer outranks an earlier one. Use it to resolve a part of the stack, such as the
    /// style layers alone.
    #[must_use]
    pub fn from_layers(layers: impl IntoIterator<Item = Vec<Setting>>) -> Self {
        let mut out = Self::default();
        for layer in layers {
            out.apply_all(layer);
        }
        out
    }

    fn winner<'a>(path: &[String], history: &'a [Contribution]) -> Option<&'a Contribution> {
        if is_sticky(path)
            && let Some(on) = history.iter().find(|c| c.value == true)
        {
            return Some(on);
        }
        history.last()
    }

    fn lookup(&self, path: &[&str]) -> Option<(&Vec<String>, &Vec<Contribution>)> {
        self.entries
            .iter()
            .find(|(k, _)| k.iter().map(String::as_str).eq(path.iter().copied()))
    }

    /// The final value at `path`.
    #[must_use]
    pub fn get(&self, path: &[&str]) -> Option<&Json> {
        let (k, h) = self.lookup(path)?;
        Self::winner(k, h).map(|c| &c.value)
    }

    /// The layer and location that set the final value at `path`.
    #[must_use]
    pub fn source(&self, path: &[&str]) -> Option<&ConfigSource> {
        let (k, h) = self.lookup(path)?;
        Self::winner(k, h).map(|c| &c.source)
    }

    /// Every value set at `path`, lowest layer first.
    #[must_use]
    pub fn history(&self, path: &[&str]) -> &[Contribution] {
        self.lookup(path).map_or(&[], |(_, h)| h.as_slice())
    }

    /// The density budget of a category, or `None` when no layer sets one or a higher layer
    /// cleared it with `"none"`.
    #[must_use]
    pub fn budget(&self, category: &str) -> Option<f64> {
        self.get(&["categories", category, "max_per_100_words"])
            .and_then(Json::as_f64)
    }

    /// The level a rule reports at, by the precedence in `docs/contract/profiles.md`, section 3.
    ///
    /// The highest layer that names the rule or its category wins, and within one layer a
    /// `rules` entry beats a `categories` entry. A `rules` entry at `off` holds against every
    /// category entry, and only a higher `rules` entry revives the rule. A category level rises
    /// to the category's merged `minimum_severity`, where `off` sets no floor. `None` means no
    /// layer names the rule, so it reports at the level of its definition.
    #[must_use]
    pub fn level(&self, rule: &str, category: Option<&str>) -> Option<ResolvedLevel> {
        self.level_by_any(&[rule], category.as_slice())
    }

    /// [`Resolved::level`] for a rule and a category that a file may spell more than one way,
    /// such as `core:r` and `r`. Every spelling in `rules` and `categories` is read, and the
    /// layer that wrote an entry decides which one wins, not the spelling of its key. On a tie
    /// the earlier spelling in the slice wins.
    #[must_use]
    pub fn level_by_any(&self, rules: &[&str], categories: &[&str]) -> Option<ResolvedLevel> {
        self.pick_level(rules, categories, true)
    }

    /// [`Resolved::level_by_any`] without the `minimum_severity` floor. A caller that moves
    /// the level itself, such as by a profile's `severity_shift`, applies the floor once after.
    #[must_use]
    pub fn level_by_any_unfloored(
        &self,
        rules: &[&str],
        categories: &[&str],
    ) -> Option<ResolvedLevel> {
        self.pick_level(rules, categories, false)
    }

    fn pick_level(
        &self,
        rules: &[&str],
        categories: &[&str],
        floor: bool,
    ) -> Option<ResolvedLevel> {
        let floor = |level: ResolvedLevel| {
            if floor {
                self.floored(level, categories)
            } else {
                level
            }
        };
        let by_rule = self.newest(rules.iter().map(|r| vec!["rules", *r]));
        let by_category = self.newest(
            categories
                .iter()
                .map(|c| vec!["categories", *c, "severity"]),
        );
        let as_level = |c: &Contribution, from| {
            Some(ResolvedLevel {
                level: ConfigLevel::from_value(&c.value)?,
                source: c.source.clone(),
                from,
            })
        };
        match (by_rule, by_category) {
            (Some(r), Some(c)) if r.value != Level::Off.as_str() && c.scope > r.scope => {
                Some(floor(as_level(c, LevelFrom::Category)?))
            }
            (Some(r), _) => as_level(r, LevelFrom::Rule),
            (None, Some(c)) => Some(floor(as_level(c, LevelFrom::Category)?)),
            (None, None) => None,
        }
    }

    /// The contribution from the highest layer among the entries at `paths`.
    fn newest<'a>(
        &'a self,
        paths: impl IntoIterator<Item = Vec<&'a str>>,
    ) -> Option<&'a Contribution> {
        let mut best: Option<&Contribution> = None;
        for path in paths {
            let Some(found) = self.lookup(&path).and_then(|(_, h)| h.last()) else {
                continue;
            };
            if best.is_none_or(|b| found.scope > b.scope) {
                best = Some(found);
            }
        }
        best
    }

    /// The final value among the entries at `paths`, taken from the highest layer that wrote
    /// one, for a key that a file may spell more than one way. A cleared budget is `null`.
    #[must_use]
    pub fn get_by_any<'a>(&'a self, paths: &[Vec<&'a str>]) -> Option<&'a Json> {
        self.newest(paths.iter().cloned()).map(|c| &c.value)
    }

    /// The layer and location of the value that [`Resolved::get_by_any`] returns for `paths`.
    #[must_use]
    pub fn source_by_any<'a>(&'a self, paths: &[Vec<&'a str>]) -> Option<&'a ConfigSource> {
        self.newest(paths.iter().cloned()).map(|c| &c.source)
    }

    fn floored(&self, mut level: ResolvedLevel, categories: &[&str]) -> ResolvedLevel {
        let floor = self
            .newest(
                categories
                    .iter()
                    .map(|c| vec!["categories", *c, "minimum_severity"]),
            )
            .and_then(|c| ConfigLevel::from_value(&c.value));
        // `off` as a floor sets none, and an `off` level is never raised.
        if let (Some(ConfigLevel::On(min)), ConfigLevel::On(have)) = (floor, level.level)
            && have < min
        {
            level.level = ConfigLevel::On(min);
        }
        level
    }

    /// Whether the run is offline. Once any layer sets it, no layer can unset it.
    #[must_use]
    pub fn is_offline(&self) -> bool {
        self.get(&["network", "offline"]) == Some(&Json::from(true))
    }

    /// The merged settings as a nested JSON object.
    #[must_use]
    pub fn to_json(&self) -> Json {
        let mut root = Map::new();
        for (path, history) in &self.entries {
            if let Some(win) = Self::winner(path, history) {
                insert_at(&mut root, path, win.value.clone());
            }
        }
        Json::Object(root)
    }

    /// As [`Resolved::explain`], with contributions that a caller knows to be spellings of
    /// one key merged into one entry. `identify` gives each contribution the identity it
    /// is grouped under and the spelling it is shown under. The merged history runs in the
    /// order the layers apply, and the entry shows the spelling of the contribution that won.
    #[must_use]
    pub fn explain_grouped(
        &self,
        identify: impl Fn(&[String], &Contribution) -> GroupedKey,
    ) -> Vec<Explained> {
        let mut grouped: BTreeMap<Vec<String>, Vec<Member>> = BTreeMap::new();
        for (path, history) in &self.entries {
            for contribution in history {
                let key = identify(path, contribution);
                grouped.entry(key.group).or_default().push(Member {
                    shown: key.shown,
                    fallback: key.fallback,
                    rank: key.rank,
                    contribution: contribution.clone(),
                });
            }
        }
        let mut entries: Vec<Placed> = grouped
            .into_iter()
            .filter_map(|(group, mut members)| {
                members.sort_by_key(|m| (m.contribution.scope, std::cmp::Reverse(m.rank)));
                let history: Vec<Contribution> =
                    members.iter().map(|m| m.contribution.clone()).collect();
                let win = Self::winner(&group, &history)?;
                let winner = members
                    .iter()
                    .zip(&history)
                    .find(|(_, c)| std::ptr::eq(*c, win))
                    .map(|(m, _)| m)?;
                let explained = Explained {
                    path: String::new(),
                    value: win.value.clone(),
                    source: win.source.clone(),
                    overridden: history
                        .iter()
                        .filter(|c| !std::ptr::eq(*c, win))
                        .cloned()
                        .collect(),
                };
                Some(Placed {
                    group,
                    shown: winner.shown.clone(),
                    fallback: winner.fallback.clone(),
                    explained,
                })
            })
            .collect();
        // Each path prints once. An entry with no fallback claims its own spelling first. Then
        // an entry with a fallback claims its own spelling if it is still free, in group order.
        // The rest take their fallback, then their group's path, then the group's path with a
        // number, so no two entries print alike and the result depends only on the entries.
        let mut taken: HashSet<String> = HashSet::new();
        let mut placed = vec![false; entries.len()];
        for pass in 0..2 {
            for (i, entry) in entries.iter_mut().enumerate() {
                if entry.fallback.is_some() != (pass == 1) {
                    continue;
                }
                let own = display_path(&entry.shown);
                if taken.insert(own.clone()) {
                    entry.explained.path = own;
                    placed[i] = true;
                }
            }
        }
        for (i, entry) in entries.iter_mut().enumerate() {
            if placed[i] {
                continue;
            }
            let candidates = entry
                .fallback
                .iter()
                .chain(std::iter::once(&entry.group))
                .map(|p| display_path(p));
            let chosen =
                candidates.chain((2..).map(|n| format!("{}#{n}", display_path(&entry.group))));
            for path in chosen {
                if taken.insert(path.clone()) {
                    entry.explained.path = path;
                    break;
                }
            }
        }
        entries.into_iter().map(|e| e.explained).collect()
    }

    /// Each key with its final value, where it came from, and the values it replaced.
    #[must_use]
    pub fn explain(&self) -> Vec<Explained> {
        self.entries
            .iter()
            .filter_map(|(path, history)| {
                let win = Self::winner(path, history)?;
                Some(Explained {
                    path: display_path(path),
                    value: win.value.clone(),
                    source: win.source.clone(),
                    overridden: history
                        .iter()
                        .filter(|c| !std::ptr::eq(*c, win))
                        .cloned()
                        .collect(),
                })
            })
            .collect()
    }
}

fn insert_at(map: &mut Map<String, Json>, path: &[String], value: Json) {
    match path {
        [] => {}
        [last] => {
            map.insert(last.clone(), value);
        }
        [head, rest @ ..] => {
            let slot = map
                .entry(head.clone())
                .or_insert_with(|| Json::Object(Map::new()));
            if !slot.is_object() {
                *slot = Json::Object(Map::new());
            }
            if let Json::Object(inner) = slot {
                insert_at(inner, rest, value);
            }
        }
    }
}

/// A level as config spells it: a severity, or `off`, which `Severity` has no value for.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
#[non_exhaustive]
pub enum ConfigLevel {
    /// The rule does not run.
    Off,
    /// The rule reports at this severity.
    On(Severity),
}

impl ConfigLevel {
    /// The level a config value names, or `None` when it names neither `off` nor a severity.
    #[must_use]
    pub fn from_value(value: &Json) -> Option<Self> {
        serde_json::from_value::<Level>(value.clone())
            .ok()
            .map(Self::from)
    }

    /// The config spelling: `off`, `suggestion`, `warning` or `error`. It is the spelling of
    /// [`Level`], which holds no copy of it here.
    #[must_use]
    pub const fn as_str(self) -> &'static str {
        self.level().as_str()
    }

    /// The [`Level`] that declares this level's name.
    #[must_use]
    pub const fn level(self) -> Level {
        match self {
            Self::Off => Level::Off,
            Self::On(Severity::Suggestion) => Level::Suggestion,
            Self::On(Severity::Warning) => Level::Warning,
            Self::On(Severity::Error) => Level::Error,
        }
    }
}

impl From<Level> for ConfigLevel {
    fn from(level: Level) -> Self {
        match level {
            Level::Off => Self::Off,
            Level::Suggestion => Self::On(Severity::Suggestion),
            Level::Warning => Self::On(Severity::Warning),
            Level::Error => Self::On(Severity::Error),
        }
    }
}

/// Which entry set a resolved level.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum LevelFrom {
    /// A `rules` entry.
    Rule,
    /// A `categories` entry.
    Category,
}

/// The level of one rule after layer precedence.
#[derive(Debug, Clone, PartialEq)]
pub struct ResolvedLevel {
    /// The severity, or `off`.
    pub level: ConfigLevel,
    /// The layer and location of the entry that set it.
    pub source: ConfigSource,
    /// Whether a rule entry or a category entry set it.
    pub from: LevelFrom,
}

/// One key in the `--explain-config` data.
#[derive(Debug, Clone, PartialEq, Serialize)]
pub struct Explained {
    /// The key path, such as `thresholds.min_score`.
    pub path: String,
    /// The final value.
    pub value: Json,
    /// Where the final value came from.
    pub source: ConfigSource,
    /// Lower contributions the final value replaced, lowest first.
    pub overridden: Vec<Contribution>,
}

impl LoadedConfig {
    /// Merge every layer for the file at `rel`, a path relative to the project root.
    #[must_use]
    pub fn resolve(&self, rel: &Path, inputs: &Inputs<'_>) -> Resolved {
        self.resolve_detecting(rel, inputs, None)
    }

    /// As [`LoadedConfig::resolve`], with the genre that detection chose for the document.
    /// It supplies the genre layer only when no `[[genres]]` block, front matter, directive
    /// or flag names a genre: an explicit genre always wins and the layer then comes from it.
    /// When [`Presets::genre_settings`] is `false` for the `styles` list, the layer is empty
    /// whichever genre the document has.
    #[must_use]
    pub fn resolve_detecting(
        &self,
        rel: &Path,
        inputs: &Inputs<'_>,
        detected: Option<&str>,
    ) -> Resolved {
        self.resolve_scoped(&|b| b.matches(rel), inputs, detected)
    }

    /// As [`LoadedConfig::resolve`], for no file: the config's own settings, with every scoped
    /// block (`[[overrides]]`, `[[genres]]`) skipped, whatever its `files` globs match.
    #[must_use]
    pub fn resolve_base(&self, inputs: &Inputs<'_>) -> Resolved {
        self.resolve_scoped(&|_| false, inputs, None)
    }

    /// As [`LoadedConfig::resolve`], for a file that `block` alone of the scoped blocks
    /// matches: the settings of the documents whose only block is `block`. `block` is one of
    /// the blocks of [`LoadedConfig::files`]; any other block matches nothing.
    #[must_use]
    pub fn resolve_block(&self, block: &Block, inputs: &Inputs<'_>) -> Resolved {
        self.resolve_scoped(&|b| std::ptr::eq(b, block), inputs, None)
    }

    /// The merge behind all three, with the scoped blocks that `applies` selects.
    fn resolve_scoped(
        &self,
        applies: &dyn Fn(&Block) -> bool,
        inputs: &Inputs<'_>,
        detected: Option<&str>,
    ) -> Resolved {
        let mut out = Resolved::default();
        out.apply_all(core_defaults());

        let matching: Vec<_> = self
            .files
            .iter()
            .flat_map(|f| f.blocks.iter())
            .filter(|b| applies(b))
            .collect();

        let styles = self
            .project_value(&["styles"])
            .and_then(|v| v.as_array().cloned())
            .unwrap_or_default();
        let listed: Vec<String> = styles
            .iter()
            .filter_map(Json::as_str)
            .map(str::to_owned)
            .collect();
        for settings in inputs.presets.style_layers(&listed) {
            out.apply_all(settings);
        }
        out.genre_layer_off = !inputs.presets.genre_settings(&listed);

        // The genre can come from any layer above the genre layer, so pick the winner first.
        let genre_blocks = matching
            .iter()
            .filter(|b| b.kind == BlockKind::Genre)
            .flat_map(|b| b.settings.iter());
        let genre = genre_blocks
            .chain(inputs.front_matter)
            .chain(inputs.directives)
            .chain(inputs.cli)
            .rfind(|s| s.path == ["genre"])
            .and_then(|s| s.value.as_str())
            .or(detected);
        if let Some(name) = genre
            && out.genre_settings()
        {
            for layer in inputs.presets.genre_chain(name) {
                out.apply_all(layer);
            }
        }

        for file in &self.files {
            out.apply_all(file.settings.iter().cloned());
        }
        for block in matching {
            out.apply_all(block.settings.iter().cloned());
        }
        out.apply_all(inputs.front_matter.iter().cloned());
        out.apply_all(inputs.directives.iter().cloned());
        out.apply_all(inputs.cli.iter().cloned());
        out.apply_all(inputs.env.iter().cloned());
        out
    }
}

/// Where a source points, such as `project slopvac.toml:3:1` or `core`.
#[must_use]
pub fn describe(source: &ConfigSource) -> String {
    let mut out = layer_name(source.layer).to_owned();
    if let Some(file) = &source.file {
        out.push(' ');
        out.push_str(file);
        if let (Some(line), Some(col)) = (source.line, source.column) {
            let _ = write!(out, ":{line}:{col}");
        }
    }
    out
}

/// The `--explain-config` text: each key, its final value and origin, then the values it replaced.
///
/// `root` is how the config root appears in the text. The caller redacts it (policies 1.7), so
/// the root and the path metadata (the config files and the origins) carry no absolute path.
/// Values print as configured. Every field passes through
/// [`slopvac_sanitize::line`], so a file name or a value cannot inject a control sequence or a
/// line break.
#[must_use]
pub fn render_explain(config: &LoadedConfig, explained: &[Explained], root: &str) -> String {
    use slopvac_sanitize::line;
    let mut out = String::new();
    let root = ConfigText::ExplainRoot { root: line(root) };
    let _ = writeln!(out, "{root}");
    for (f, label) in config.files.iter().zip(config.file_labels()) {
        let file = ConfigText::ExplainFile {
            file: line(&label),
            layer: line(layer_name(f.layer)),
        };
        let _ = writeln!(out, "{file}");
    }
    for e in explained {
        let setting = ConfigText::ExplainSetting {
            path: line(&e.path),
            value: line(&e.value.to_string()),
            origin: line(&describe(&config.labeled_source(&e.source))),
        };
        let _ = writeln!(out, "{setting}");
        for o in e.overridden.iter().rev() {
            let replaced = ConfigText::ExplainReplaced {
                value: line(&o.value.to_string()),
                origin: line(&describe(&config.labeled_source(&o.source))),
            };
            let _ = writeln!(out, "    {replaced}");
        }
    }
    out
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::schema::PROFILES;

    fn default_of(path: &[&str]) -> Json {
        core_defaults()
            .into_iter()
            .find(|s| s.path == path)
            .expect("a core default")
            .value
    }

    #[test]
    fn the_core_profile_default_is_a_known_profile() {
        assert!(PROFILES.contains(&DEFAULT_PROFILE));
        assert_eq!(
            default_of(&["profile", "name"]),
            Json::from(DEFAULT_PROFILE)
        );
    }

    #[test]
    fn the_core_exclude_default_is_the_shared_list() {
        assert_eq!(default_of(&["exclude"]), Json::from(DEFAULT_EXCLUDE));
    }
}
