//! `--preserve-behavior` for a category entry that applies above a profile switch
//! (docs/contract/profiles.md, section 4, E3, category levels).
//!
//! E1 to E6 write the entries from the 2.x layers, but a 2.x category level and a 3.0 one
//! can then still differ above a switch: a `rules` entry at `off` in a lower layer holds
//! against the category, a `minimum_severity` floor applies in 3.0 that 2.x skipped for an
//! uncredited advisory rule, and a later plain block does not revive a rule that a switch
//! turned off. This step resolves each region twice, once with the 2.x level model and
//! once with the section 3 precedence over the expanded layers, and adds `rules` entries
//! where the two differ. A category that 2.x scored there and that the expanded layers turn
//! `off` first takes its 2.x `severity` in the block with the region's files, because an
//! `off` category weighs 0 and gates nothing. The caller refuses the config when a level
//! still differs, or when such a category is `off` or has another budget or weight.

use std::collections::{BTreeMap, BTreeSet};

use crate::legacy::{
    Dials, Layer, Legacy, SPELLING_CATEGORY, SPELLING_RULE_2X, SPELLING_RULE_EXPANDED, Scalar,
    Tier, category_of,
};
use crate::overlap::{Region, parse_glob};
use crate::preserve::{Block3, Config2, Expanded, Out};
use crate::preserve_doc::VOCABULARY_RULES;

/// The 2.x and 3.0 rank of a level. `off` is lowest; an unknown level ranks with it.
fn rank(level: &str) -> u8 {
    match level {
        "suggestion" => 1,
        "warning" => 2,
        "error" => 3,
        _ => 0,
    }
}

fn dial_str<'a>(d: &'a Dials, key: &str) -> Option<&'a str> {
    d.get(key).and_then(Scalar::as_str)
}

fn number(s: &Scalar) -> Option<f64> {
    match s {
        Scalar::Int(i) => i32::try_from(*i).ok().map(f64::from),
        Scalar::Float(f) => Some(*f),
        Scalar::Str(_) => None,
    }
}

/// A category's budget and weight, for a category that is not `off`.
#[derive(Debug, Clone, Copy, PartialEq)]
struct Scoring {
    budget: Option<f64>,
    weight: f64,
}

/// One checked rule under both names: the 2.x id and category, and the keys the expanded
/// layers may spell it with in 3.0.
struct Rule<'a> {
    id: &'a str,
    category: &'a str,
    keys: Vec<&'a str>,
    category_3x: &'a str,
}

/// Why the levels could not be made to agree.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) struct Disagree;

struct Models<'a> {
    legacy: &'a Legacy,
    config: &'a Config2,
}

impl Models<'_> {
    /// The final 2.x profile of a file that the blocks of `scope` match.
    fn profile(&self, scope: &BTreeSet<usize>) -> &str {
        scope
            .iter()
            .filter_map(|&i| self.config.overrides[i].profile.as_deref())
            .next_back()
            .unwrap_or(&self.config.profile)
    }

    /// The authored 2.x layers of `scope`, in file order: the top level, then each block.
    fn layers<'s>(&'s self, scope: &'s BTreeSet<usize>) -> impl Iterator<Item = &'s Layer> {
        std::iter::once(&self.config.layer)
            .chain(scope.iter().map(|&i| &self.config.overrides[i].layer))
    }

    /// The merged 2.x dials of `category`: the profile defaults, then each authored layer.
    fn dials_2x(&self, category: &str, scope: &BTreeSet<usize>) -> (Dials, bool) {
        let profile = self.profile(scope);
        let mut dials = self
            .legacy
            .style(profile)
            .categories
            .get(category)
            .cloned()
            .unwrap_or_default();
        let mut authored = false;
        for layer in self.layers(scope) {
            if let Some(d) = layer.categories.get(category) {
                authored = true;
                dials.extend(d.iter().map(|(k, v)| (k.clone(), v.clone())));
            }
        }
        (dials, authored)
    }

    /// The level 2.x gave `rule` in a file that the blocks of `scope` match: `is_active`
    /// and `severity_for` of the 2.x engine, over the profile defaults and authored layers.
    fn level_2x(&self, rule: &Rule<'_>, scope: &BTreeSet<usize>) -> String {
        let profile = self.profile(scope);
        let tier = self.legacy.info(rule.id).tier_for(profile);
        let (dials, authored) = self.dials_2x(rule.category, scope);
        let mut rules = self.legacy.defaults(profile).get(rule.id);
        for layer in self.layers(scope) {
            if let Some(level) = layer.rules.get(rule.id) {
                rules = Some(level);
            }
        }
        let off = "off".to_owned();
        // Vocabulary checking ran only with a word blocklist, and a blocklist refuses every
        // profile switch before this step.
        if tier == Tier::Excluded
            || dial_str(&dials, "severity") == Some("off")
            || rules.is_some_and(|l| l == "off")
            || VOCABULARY_RULES.contains(&rule.id)
        {
            return off;
        }
        if tier == Tier::Advisory && !authored {
            return rules
                .cloned()
                .or_else(|| self.legacy.state(profile, rule.id))
                .unwrap_or(off);
        }
        let mut level = dial_str(&dials, "severity")
            .map(str::to_owned)
            .or_else(|| self.legacy.state(profile, rule.id))
            .unwrap_or(off);
        if let Some(floor) = dial_str(&dials, "minimum_severity")
            && level != "off"
            && rank(&level) < rank(floor)
        {
            floor.clone_into(&mut level);
        }
        rules.cloned().unwrap_or(level)
    }

    /// The 2.x budget and weight of `category`, or `None` where it is `off`.
    fn scoring_2x(&self, category: &str, scope: &BTreeSet<usize>) -> Option<Scoring> {
        let (dials, _) = self.dials_2x(category, scope);
        if dial_str(&dials, "severity") == Some("off") {
            return None;
        }
        Some(Scoring {
            budget: dials.get("max_per_100_words").and_then(number),
            weight: dials
                .get("weight")
                .and_then(number)
                .unwrap_or_else(|| self.own_weight(category)),
        })
    }

    fn own_weight(&self, category: &str) -> f64 {
        self.legacy.weights.get(category).copied().unwrap_or(1.0)
    }
}

/// The level of `rule` under the section 3 precedence over `layers`, lowest first: the
/// highest layer that names the rule or the category's `severity` wins, a `rules` entry
/// beats a category entry of its own layer and holds at `off`, and a winning category
/// level rises to the highest `minimum_severity`, where `off` sets no floor.
fn level_3x(rule: &Rule<'_>, layers: &[&Layer]) -> Option<String> {
    let newest = |get: &dyn Fn(&Layer) -> Option<String>| {
        layers
            .iter()
            .enumerate()
            .filter_map(|(i, l)| get(l).map(|v| (i, v)))
            .next_back()
    };
    let by_rule = newest(&|l| rule.keys.iter().find_map(|k| l.rules.get(*k)).cloned());
    let dial = |key: &'static str| {
        move |l: &Layer| {
            l.categories
                .get(rule.category_3x)
                .and_then(|d| dial_str(d, key))
                .map(str::to_owned)
        }
    };
    let by_category = newest(&dial("severity"));
    let floor = newest(&dial("minimum_severity")).map(|(_, v)| v);
    let floored = |level: String| match floor.as_deref() {
        Some(min) if level != "off" && rank(&level) < rank(min) => min.to_owned(),
        _ => level,
    };
    match (by_rule, by_category) {
        (Some((r, level)), Some((c, cat))) if level != "off" && c > r => Some(floored(cat)),
        (Some((_, level)), _) => Some(level),
        (None, Some((_, cat))) => Some(floored(cat)),
        (None, None) => None,
    }
}

/// The budget and weight of `category` over `layers`, in 3.0, where `none` clears a budget.
fn scoring_3x(category: &str, layers: &[&Layer], own: f64) -> Scoring {
    let newest = |key: &str| {
        layers
            .iter()
            .filter_map(|l| l.categories.get(category).and_then(|d| d.get(key)))
            .next_back()
    };
    Scoring {
        budget: newest("max_per_100_words").and_then(number),
        weight: newest("weight").and_then(number).unwrap_or(own),
    }
}

/// The expanded layers that apply to the files of `region`, lowest first: the style of the
/// top-level profile, the top level, then each block that matches them in the new order.
fn layers_3x<'a>(
    legacy: &'a Legacy,
    config: &Config2,
    expanded: &'a Expanded,
    region: &Region,
) -> Vec<&'a Layer> {
    let mut out = vec![legacy.style(&config.profile), &expanded.top];
    for o in &expanded.overrides {
        match o {
            Out::Original(b) if region.scope.contains(&b.index) => out.push(&b.layer),
            Out::Guard(g) | Out::Level(g) if g.files == region.files => out.push(&g.layer),
            _ => {}
        }
    }
    out
}

/// The checked rules that both versions know, with their 3.0 keys.
fn rules<'a>(legacy: &'a Legacy, removed: &dyn Fn(&str) -> bool) -> Vec<Rule<'a>> {
    const SPELLING_KEYS: [&str; 2] = [SPELLING_RULE_EXPANDED, SPELLING_RULE_2X];
    legacy
        .rules
        .iter()
        .filter(|(id, info)| !info.judgement && !removed(id))
        .map(|(id, _)| {
            let spelling = id == SPELLING_RULE_2X;
            Rule {
                id,
                category: category_of(id),
                keys: if spelling {
                    SPELLING_KEYS.to_vec()
                } else {
                    vec![id.as_str()]
                },
                category_3x: if spelling {
                    SPELLING_CATEGORY
                } else {
                    category_of(id)
                },
            }
        })
        .collect()
}

/// The rule entries that `region` needs so that 3.0 gives each rule its 2.x level.
fn wrong(
    models: &Models<'_>,
    rules: &[Rule<'_>],
    layers: &[&Layer],
    scope: &BTreeSet<usize>,
) -> BTreeMap<String, String> {
    rules
        .iter()
        .filter_map(|rule| {
            let want = models.level_2x(rule, scope);
            (level_3x(rule, layers).as_deref() != Some(want.as_str()))
                .then(|| (rule.id.to_owned(), want))
        })
        .collect()
}

/// Whether the newest layer of `layers` that sets the `severity` of `category` sets it `off`.
/// Such a category weighs 0 and gates nothing in 3.0, whatever weight a layer gives it
/// (`category_weight` in `crates/slopvac/src/lint_settings.rs`).
fn off_3x(category: &str, layers: &[&Layer]) -> bool {
    layers
        .iter()
        .filter_map(|l| {
            l.categories
                .get(category)
                .and_then(|d| dial_str(d, "severity"))
        })
        .next_back()
        == Some("off")
}

/// The categories that 2.x knew in a file of `scope`, other than the generated spelling
/// category, each with its 2.x budget and weight, or `None` where 2.x turned it off.
fn categories_2x<'m>(
    models: &'m Models<'_>,
    scope: &'m BTreeSet<usize>,
) -> impl Iterator<Item = (&'m str, Option<Scoring>)> + 'm {
    models
        .legacy
        .style(models.profile(scope))
        .categories
        .keys()
        .filter(|name| name.as_str() != SPELLING_CATEGORY)
        .map(move |name| (name.as_str(), models.scoring_2x(name, scope)))
}

/// Whether every category of `region` scores in 3.0 as it did in 2.x: off where 2.x turned it
/// off, and on with its 2.x budget and weight where 2.x scored it.
fn scoring_agrees(models: &Models<'_>, layers: &[&Layer], scope: &BTreeSet<usize>) -> bool {
    categories_2x(models, scope).all(|(name, want)| match want {
        None => off_3x(name, layers),
        Some(want) => {
            !off_3x(name, layers) && want == scoring_3x(name, layers, models.own_weight(name))
        }
    })
}

/// Make each category of `region` on or off in 3.0 as it was in 2.x, with one `severity` in
/// the last block with the region's `files`. A category that 2.x scored and that the expanded
/// layers turn `off` takes its 2.x `severity`: E5 credits a category that a block authors
/// with the level of the top-level profile, which can be `off` where 2.x scored the category
/// under a switch. A category that 2.x turned off and that the expanded layers score takes
/// `off`, for the same reason the other way round. A region without such a block keeps its
/// categories, and the check that follows refuses it.
fn align_off(models: &Models<'_>, expanded: &mut Expanded, region: &Region) {
    let Some(at) = holder(models.config, expanded, region) else {
        return;
    };
    let layers = layers_3x(models.legacy, models.config, expanded, region);
    let aligned: Vec<(String, String)> = categories_2x(models, &region.scope)
        .filter_map(|(name, want)| match want {
            Some(_) if off_3x(name, &layers) => {
                let (dials, _) = models.dials_2x(name, &region.scope);
                let level = dial_str(&dials, "severity")?;
                Some((name.to_owned(), level.to_owned()))
            }
            None if !off_3x(name, &layers) => Some((name.to_owned(), "off".to_owned())),
            _ => None,
        })
        .collect();
    if let Some(Out::Original(b)) = expanded.overrides.get_mut(at) {
        for (name, level) in aligned {
            b.layer
                .categories
                .entry(name)
                .or_default()
                .insert("severity".to_owned(), Scalar::Str(level));
        }
    }
}

/// Run `f` on the rules of the original block at `at`, if it is one.
fn set_rules<T>(
    expanded: &mut Expanded,
    at: usize,
    f: impl FnOnce(&mut BTreeMap<String, String>) -> T,
) -> Option<T> {
    match expanded.overrides.get_mut(at) {
        Some(Out::Original(b)) => Some(f(&mut b.layer.rules)),
        _ => None,
    }
}

fn add_leveled(expanded: &mut Expanded, at: usize, count: usize) {
    if let Some(Out::Original(b)) = expanded.overrides.get_mut(at) {
        b.leveled += count;
    }
}

/// The last original block whose `files` are those of `region`, if any.
fn holder(config: &Config2, expanded: &Expanded, region: &Region) -> Option<usize> {
    let glob = parse_glob(&region.files).ok()?;
    expanded.overrides.iter().rposition(|o| {
        matches!(o, Out::Original(b)
            if parse_glob(&config.overrides[b.index].files).ok().as_ref() == Some(&glob))
    })
}

/// Move a guard that E4 held back, because a later block sets the `severity` of a guarded
/// rule's category, into the block with the same `files`. A guard block would repeat those
/// `files`, and an `off` rule entry holds against a later category entry (section 3, rule 3).
/// The check that follows refuses the result where a later rule entry revives the rule.
fn fold_held_guard(config: &Config2, expanded: &mut Expanded, region: &Region) {
    let Some(at) = holder(config, expanded, region) else {
        return;
    };
    let Some(guard) = expanded
        .overrides
        .iter()
        .position(|o| matches!(o, Out::Guard(g) if g.files == region.files))
    else {
        return;
    };
    if let Out::Guard(g) = expanded.overrides.remove(guard)
        && let Some(Out::Original(b)) = expanded.overrides.get_mut(at)
    {
        b.guarded += g.layer.rules.len();
        b.layer.rules.extend(g.layer.rules);
    }
}

/// Give `region` the rule entries in `fix`: in the last block whose `files` are the
/// region's, where that keeps the levels, or else in a level block at the end. An existing
/// guard block of the region becomes that level block, because 3.0 refuses two blocks with
/// the same `files`.
fn place(
    models: &Models<'_>,
    rules: &[Rule<'_>],
    expanded: &mut Expanded,
    region: &Region,
    fix: BTreeMap<String, String>,
) -> Result<(), Disagree> {
    let holder = holder(models.config, expanded, region);
    if let Some(at) = holder {
        let before = set_rules(expanded, at, |rules| {
            let before = rules.clone();
            rules.extend(fix.clone());
            before
        });
        let layers = layers_3x(models.legacy, models.config, expanded, region);
        if wrong(models, rules, &layers, &region.scope).is_empty() {
            add_leveled(expanded, at, fix.len());
            return Ok(());
        }
        // A later block that holds these files names a fixed rule or its category, and a
        // level block would repeat the `files` of the holder.
        if let Some(before) = before {
            set_rules(expanded, at, |rules| *rules = before);
        }
        return Err(Disagree);
    }
    let guard = expanded
        .overrides
        .iter()
        .position(|o| matches!(o, Out::Guard(g) if g.files == region.files));
    match guard {
        Some(at) => {
            if let Out::Guard(mut g) = expanded.overrides.remove(at) {
                g.layer.rules.extend(fix);
                expanded.overrides.insert(at, Out::Level(g));
            }
        }
        None => expanded.overrides.push(Out::Level(Block3 {
            files: region.files.clone(),
            layer: Layer {
                categories: BTreeMap::new(),
                rules: fix,
            },
        })),
    }
    Ok(())
}

/// Add the rule entries that make every region of `regions` resolve to its 2.x levels.
/// `removed` names the 2.x rules that 3.0 removed. Fails when a level or a category budget
/// or weight still differs.
pub(crate) fn agree(
    config: &Config2,
    legacy: &Legacy,
    regions: &[Region],
    removed: &dyn Fn(&str) -> bool,
    expanded: &mut Expanded,
) -> Result<(), Disagree> {
    let models = Models { legacy, config };
    let rules = rules(legacy, removed);
    for region in regions {
        fold_held_guard(models.config, expanded, region);
        align_off(&models, expanded, region);
        let layers = layers_3x(legacy, config, expanded, region);
        if !scoring_agrees(&models, &layers, &region.scope) {
            return Err(Disagree);
        }
        let fix = wrong(&models, &rules, &layers, &region.scope);
        if !fix.is_empty() {
            place(&models, &rules, expanded, region, fix)?;
        }
    }
    // A fix in one region's holder can reach no other region, but check every region once
    // more against the final layers.
    for region in regions {
        let layers = layers_3x(legacy, config, expanded, region);
        if !scoring_agrees(&models, &layers, &region.scope)
            || !wrong(&models, &rules, &layers, &region.scope).is_empty()
        {
            return Err(Disagree);
        }
    }
    Ok(())
}
