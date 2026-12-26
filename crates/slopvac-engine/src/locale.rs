//! The spelling locale: one generated rule, `spelling.locale-variant`.
//!
//! Which spelling is correct depends on the project, so no shipped rule file holds this
//! rule. [`spelling_rules`] builds it for one locale, as 2.x does (`slopvac.locale`): a table
//! of variant words, each with its en-US and en-GB spelling, and the target locale decides
//! the direction. Every other locale's spelling of a word becomes a finding whose replacement
//! is the target's spelling, so one table serves both directions.
//!
//! 2.x has no spell checker. It has a hand-written variant table, regular inflections
//! generated from each base word, and an identifier allowlist. This module keeps those
//! semantics, so the data comes from `data/locale-variants.json`, which
//! was generated from the 2.x table at the `slopvac-2x-oracle-final` tag. It carries no SCOWL or
//! `VarCon` data and no Hunspell dictionary.
//!
//! The locales are `en-US`, `en-GB` and `und`. `und` turns the check off without turning off
//! the rest of the category. Words the project spells its own way (`terms.allow`, and the
//! spellings of its terms) neither flag nor trigger a replacement.

use std::collections::{BTreeSet, HashMap, HashSet};
use std::path::PathBuf;
use std::sync::LazyLock;

use serde::Deserialize;
use slopvac_model::{AiSignal, ContextTag, NonEmptyString, PackId, Severity};
use slopvac_rules::{
    AiSignalSource, Category, Citation, CompileOptions, ContextGate, Example as RuleExample,
    Exception, LoadError, LoadErrorKind, LoadErrors, LoadedCategory, LocalRuleId, Match,
    Pcre2Pattern, Rule, RuleSet, Scope, Slug, SteRef, SubstitutionMatch, Substitutions, UniqueVec,
};
use slopvac_terms::TermSet;
use slopvac_text::TextType;

/// The category the generated rule joins. It keeps that category's weight and budget.
pub const CATEGORY: &str = "spelling";
/// The rule's id inside its category.
pub const RULE: &str = "locale-variant";

const DATA: &str = include_str!("../data/locale-variants.json");

#[derive(Deserialize)]
struct Example {
    bad: String,
    good: String,
}

#[derive(Deserialize)]
struct Data {
    locales: Vec<String>,
    #[cfg_attr(
        not(test),
        expect(
            dead_code,
            reason = "only the drift test reads it: the default comes from slopvac-config"
        )
    )]
    default: String,
    variants: Vec<[String; 2]>,
    allowlist: Vec<String>,
    examples: HashMap<String, Vec<Example>>,
}

static TABLE: LazyLock<Data> =
    LazyLock::new(|| serde_json::from_str(DATA).expect("the bundled locale data is valid"));

/// A spelling locale.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Locale {
    /// American English. The default.
    EnUs,
    /// British English.
    EnGb,
    /// Undetermined: the spelling check is off.
    Und,
}

impl Locale {
    /// The locale used when none is set.
    #[must_use]
    pub fn default_locale() -> Self {
        Self::parse(slopvac_config::DEFAULT_LOCALE).unwrap_or(Self::EnUs)
    }

    /// The locale with this tag, or `None` for a tag the table does not know.
    #[must_use]
    pub fn parse(tag: &str) -> Option<Self> {
        match tag {
            "en-US" => Some(Self::EnUs),
            "en-GB" => Some(Self::EnGb),
            "und" => Some(Self::Und),
            _ => None,
        }
    }

    /// The tags this build knows, in the order 2.x lists them.
    #[must_use]
    pub fn known() -> &'static [String] {
        &TABLE.locales
    }

    /// The tag, such as `en-GB`.
    #[must_use]
    pub const fn tag(self) -> &'static str {
        match self {
            Self::EnUs => "en-US",
            Self::EnGb => "en-GB",
            Self::Und => "und",
        }
    }

    /// Which side of a variant pair is this locale's spelling.
    const fn side(self) -> Option<usize> {
        match self {
            Self::EnUs => Some(0),
            Self::EnGb => Some(1),
            Self::Und => None,
        }
    }
}

/// Why the spelling rule could not be built.
#[derive(Debug, thiserror::Error)]
pub enum LocaleError {
    /// The tag is not a known locale. 2.x reported this as a note and skipped the check, so a
    /// typo did not stop the other rules.
    #[error("{}", crate::messages::locale_unknown(.0))]
    Unknown(String),
    /// The rules have no `spelling` category to hold the rule.
    #[error("{}", crate::messages::locale_category(CATEGORY))]
    MissingCategory,
    /// The generated rule failed to load: a pattern did not compile, or an example
    /// disagreed with it.
    #[error("{}", crate::messages::locale_load(.0))]
    Load(LoadErrors),
}

/// The inflected forms of a base word. Only regular patterns, and only where the result is
/// unambiguous: a form this misses is a miss, and a form it invents is a false finding.
fn inflect(word: &str) -> Vec<String> {
    let mut forms = vec![word.to_owned()];
    let stem = &word[..word.len() - 1];
    if word.ends_with("ize")
        || word.ends_with("ise")
        || word.ends_with("yze")
        || word.ends_with("yse")
    {
        for suffix in ["es", "ed", "ing", "er", "ers"] {
            forms.push(format!("{stem}{suffix}"));
        }
    } else if [
        "or", "our", "er", "re", "og", "ogue", "ion", "ment", "ance", "ence",
    ]
    .iter()
    .any(|s| word.ends_with(s))
    {
        forms.push(format!("{word}s"));
    }
    forms
}

/// The substitutions and the allowlist of one locale.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Spelling {
    /// The locale the replacements spell in.
    pub locale: Locale,
    /// Other spelling to this locale's spelling, in the order 2.x lists them.
    pub substitutions: Vec<(String, String)>,
    /// Literal strings that never fire.
    pub allowlist: Vec<String>,
}

/// The spelling data for `locale` with `allow` words exempt, or `None` for `und`.
///
/// An allowed word is dropped from the substitutions, ignoring case, and joins the allowlist.
/// The built-in identifier allowlist keeps its place first. Words that repeat are listed once.
#[must_use]
pub fn spelling(locale: Locale, allow: &[String]) -> Option<Spelling> {
    let side = locale.side()?;
    let identifiers: BTreeSet<String> = TABLE.allowlist.iter().map(|w| w.to_lowercase()).collect();
    // A key set again keeps the position of its first insertion.
    let mut substitutions: Vec<(String, String)> = Vec::new();
    let mut index: HashMap<String, usize> = HashMap::new();
    for row in &TABLE.variants {
        let (target, other) = (&row[side], &row[1 - side]);
        if other == target {
            continue;
        }
        for (from, to) in inflect(other).into_iter().zip(inflect(target)) {
            if identifiers.contains(&from.to_lowercase())
                || from.to_lowercase() == to.to_lowercase()
            {
                continue;
            }
            if let Some(&at) = index.get(&from) {
                substitutions[at].1 = to;
            } else {
                index.insert(from.clone(), substitutions.len());
                substitutions.push((from, to));
            }
        }
    }
    let allowed: BTreeSet<String> = allow.iter().map(|w| w.to_lowercase()).collect();
    substitutions.retain(|(from, _)| !allowed.contains(&from.to_lowercase()));

    let mut allowlist: Vec<String> = Vec::new();
    let mut seen: HashSet<&str> = HashSet::new();
    for word in TABLE.allowlist.iter().chain(allow) {
        if !word.is_empty() && seen.insert(word) {
            allowlist.push(word.clone());
        }
    }
    Some(Spelling {
        locale,
        substitutions,
        allowlist,
    })
}

/// The spellings of the terms in `terms`: each canonical spelling and variant. Terms the
/// project declares are product and language names, not prose, so they are exempt like
/// `terms.allow`. The allowlist ignores case, so a `case_sensitive` term is left out: it
/// would hide the other cases of its spelling too.
#[must_use]
pub fn term_words(terms: &TermSet) -> Vec<String> {
    terms.case_blind_spellings().map(str::to_owned).collect()
}

/// Unwrap a value built from the bundled table, a constant or a checked message. Each call
/// site passes input that is valid by construction, so a failure is a bug in this crate. A
/// part that the project's config shapes (`terms.allow`, the base category) uses [`built`].
#[expect(
    clippy::expect_used,
    reason = "the input is a constant or bundled data that is valid by construction"
)]
fn bundled<T, E: std::fmt::Debug>(built: Result<T, E>) -> T {
    built.expect("the generated spelling rule is built from valid parts")
}

/// A part that config can make invalid, with the reason it is refused.
fn built<T, E: std::fmt::Display>(part: Result<T, E>) -> Result<T, String> {
    part.map_err(|e| e.to_string())
}

fn slug(name: &str) -> Slug {
    bundled(Slug::new(name))
}

fn text(value: impl Into<String>) -> NonEmptyString {
    bundled(NonEmptyString::new(value))
}

/// The generated rule as typed values. It equals what the rule file path produced: a
/// `warning` over `prose`, any text type, and a match that skips words in capitals.
///
/// Fails with the reason when the config leaves the rule invalid.
fn rule(spelling: &Spelling) -> Result<Rule, String> {
    let tag = spelling.locale.tag();
    // The loader needs each bad example to match, so an example that shows a substitution an
    // exemption removed cannot stay. The bundled examples are for the rule without
    // exemptions, and a project's words only ever take matches away. An exempt word that is no
    // substitution takes no example with it.
    let kept: HashSet<String> = spelling
        .substitutions
        .iter()
        .map(|(from, _)| from.to_lowercase())
        .collect();
    let removed: HashSet<String> = self::spelling(spelling.locale, &[])
        .into_iter()
        .flat_map(|full| full.substitutions)
        .map(|(from, _)| from.to_lowercase())
        .filter(|from| !kept.contains(from))
        .collect();
    let examples: Vec<RuleExample> = TABLE
        .examples
        .get(tag)
        .into_iter()
        .flatten()
        .filter(|e| {
            !e.bad
                .split(|c: char| !c.is_alphanumeric())
                .any(|word| removed.contains(&word.to_lowercase()))
        })
        .map(|e| RuleExample::new(e.bad.clone(), Some(e.good.clone())))
        .collect();
    // The rule file listed the substitutions as a JSON object, which orders its keys, so the
    // rule keeps them sorted by key.
    let mut entries: Vec<&(String, String)> = spelling.substitutions.iter().collect();
    entries.sort_by(|a, b| a.0.cmp(&b.0));
    let substitutions = built(Substitutions::new(
        entries
            .into_iter()
            .map(|(from, to)| (bundled(Pcre2Pattern::new(from.clone())), to.clone()))
            .collect(),
    ))?;
    let allowlist = spelling
        .allowlist
        .iter()
        .map(|word| built(NonEmptyString::new(word.clone())))
        .collect::<Result<Vec<_>, _>>()?;
    let exceptions = [
        ("identifier-fidelity", None),
        ("quotation", Some("quotation")),
        ("code-span", None),
        ("proper-noun", None),
        ("api-name", None),
    ]
    .map(|(name, detector)| Exception::new(slug(name), detector.map(slug)));
    Ok(Rule {
        schema_version: None,
        id: bundled(LocalRuleId::new(RULE)),
        name: text(crate::messages::EngineDetails::LocaleRuleName { tag: tag.into() }.to_string()),
        message: text(
            crate::messages::EngineDetails::LocaleRuleMessage { tag: tag.into() }.to_string(),
        ),
        what: None,
        why: None,
        severity: Severity::Warning,
        scope: Scope::Prose,
        text_type: TextType::Any,
        match_: Match::Substitution(SubstitutionMatch::new(substitutions, true)),
        exclude_blocks: None,
        // The identifier of a public standard, such as `ISO-8601`, is not a word to respell.
        contexts: Some(ContextGate {
            only: None,
            skip: Some(bundled(UniqueVec::new(vec![bundled(ContextTag::new(
                slopvac_context::PUBLIC_IDENTIFIER,
            ))]))),
        }),
        applies_to: None,
        exceptions: Some(bundled(UniqueVec::new(exceptions.into()))),
        allowlist: Some(built(UniqueVec::new(allowlist))?),
        examples: Some(examples),
        cases: None,
        fix: Some(crate::messages::EngineDetails::LocaleRuleFix { tag: tag.into() }.to_string()),
        ai_signal: AiSignal::None,
        ai_signal_source: AiSignalSource::Unmeasured,
        citation: Citation::new(
            text("ASD-STE100"),
            Some(bundled(SteRef::new("9:1.14"))),
            Some(
                crate::messages::EnginePhrase::LocaleCitation
                    .as_static()
                    .to_owned(),
            ),
        ),
    })
}

/// The `spelling` category of `base`, holding only the generated rule.
///
/// Fails with the reason when the config leaves the rule invalid.
fn category(base: &LoadedCategory, spelling: &Spelling) -> Result<Category, String> {
    let mut category = Category::new(
        base.id().clone(),
        base.title().clone(),
        base.description().clone(),
        vec![rule(spelling)?],
    );
    category.weight = base.weight();
    category.max_per_100_words = base.max_per_100_words().cloned();
    if !base.recommended_for().is_empty() {
        category.recommended_for = Some(built(UniqueVec::new(base.recommended_for().to_vec()))?);
    }
    Ok(category)
}

/// The generated spelling rule for `locale`, as a rule set holding one `spelling` category.
///
/// The category copies the metadata of `base`'s `spelling` category, so the rule scores with
/// that category's weight and budget. Pass the set to the engine beside `base`; its rule id is
/// `<plugin>:spelling.locale-variant`. A `locale-variant` rule that `base` already defines is replaced:
/// the engine gives a rule id to the last set that defines it, so pass this set after `base`.
///
/// Returns `Ok(None)` for `und`, which turns the check off on purpose, and when `allow`
/// exempts every spelling, which leaves the rule nothing to replace.
///
/// # Errors
/// [`LocaleError::Unknown`] for a tag the table does not know, [`LocaleError::MissingCategory`]
/// when `base` has no `spelling` category, and [`LocaleError::Load`] when the generated rule
/// does not load.
pub fn spelling_rules(
    pack: &PackId,
    base: &RuleSet,
    tag: &str,
    allow: &[String],
    options: &CompileOptions,
) -> Result<Option<RuleSet>, LocaleError> {
    let locale = Locale::parse(tag).ok_or_else(|| LocaleError::Unknown(tag.to_owned()))?;
    let Some(spelling) = spelling(locale, allow) else {
        return Ok(None);
    };
    // An allow list that exempts every spelling leaves nothing to replace: build no rule,
    // as `und` does, rather than refuse the run.
    if spelling.substitutions.is_empty() {
        return Ok(None);
    }
    let category_of_base = base
        .categories()
        .iter()
        .find(|c| c.id().as_str() == CATEGORY)
        .ok_or(LocaleError::MissingCategory)?;
    let file = PathBuf::from(
        crate::messages::EngineDetails::LocaleSourceLabel { tag: tag.into() }.to_string(),
    );
    let category = category(category_of_base, &spelling).map_err(|reason| {
        LocaleError::Load(LoadErrors::from(LoadError {
            file: file.clone(),
            line: None,
            column: None,
            rule: None,
            kind: LoadErrorKind::Parse(reason),
        }))
    })?;
    RuleSet::from_categories(pack, [(file, category)], options)
        .map(Some)
        .map_err(LocaleError::Load)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_bundled_default_is_the_config_default() {
        assert_eq!(TABLE.default, slopvac_config::DEFAULT_LOCALE);
    }

    fn pairs(locale: Locale) -> Vec<(String, String)> {
        spelling(locale, &[]).unwrap().substitutions
    }

    #[test]
    fn und_has_no_spelling_check() {
        assert!(spelling(Locale::Und, &[]).is_none());
    }

    #[test]
    fn the_target_locale_is_the_replacement() {
        assert!(!pairs(Locale::EnGb).contains(&("colour".into(), "color".into())));
        assert!(pairs(Locale::EnUs).contains(&("colour".into(), "color".into())));
        assert!(pairs(Locale::EnGb).contains(&("normalize".into(), "normalise".into())));
    }

    #[test]
    fn inflections_follow_the_base_word() {
        let us = pairs(Locale::EnUs);
        assert!(us.contains(&("initialises".into(), "initializes".into())));
        assert!(us.contains(&("organisers".into(), "organizers".into())));
        assert!(us.contains(&("analysing".into(), "analyzing".into())));
    }

    #[test]
    fn identifier_words_are_never_substitutions() {
        // `color` is a CSS property name: American in every locale.
        assert!(!pairs(Locale::EnGb).iter().any(|(from, _)| from == "color"));
    }

    #[test]
    fn allowed_words_drop_out_ignoring_case() {
        let s = spelling(Locale::EnGb, &["Behavior".to_owned()]).unwrap();
        assert!(!s.substitutions.iter().any(|(from, _)| from == "behavior"));
        assert!(s.allowlist.contains(&"Behavior".to_owned()));
    }

    #[test]
    fn repeated_allowed_words_are_listed_once() {
        let s = spelling(Locale::EnGb, &["color".to_owned()]).unwrap();
        assert_eq!(s.allowlist.iter().filter(|w| *w == "color").count(), 1);
    }

    /// The rule-file JSON the typed values replaced, kept to prove the two agree.
    fn legacy(spelling: &Spelling, base: &LoadedCategory, file: &str) -> RuleSet {
        use serde_json::{Map, Value, json};
        let tag = spelling.locale.tag();
        let examples: Vec<Value> = TABLE
            .examples
            .get(tag)
            .into_iter()
            .flatten()
            .map(|e| json!({"bad": e.bad, "good": e.good}))
            .collect();
        let substitutions: Map<String, Value> = spelling
            .substitutions
            .iter()
            .map(|(from, to)| (from.clone(), Value::String(to.clone())))
            .collect();
        let mut doc = json!({
            "schema_version": 3,
            "id": CATEGORY,
            "title": base.title().as_str(),
            "description": base.description().as_str(),
            "weight": base.weight().get(),
            "rules": [{
                "id": RULE,
                "name": crate::messages::EngineDetails::LocaleRuleName { tag: tag.into() }.to_string(),
                "message": crate::messages::EngineDetails::LocaleRuleMessage { tag: tag.into() }.to_string(),
                "severity": "warning",
                "scope": "prose",
                "match": {"kind": "substitution", "substitutions": substitutions, "ignore_case": true},
                "contexts": {"skip": ["public-identifier"]},
                "exceptions": [
                    {"name": "identifier-fidelity"},
                    {"name": "quotation", "detector": "quotation"},
                    {"name": "code-span"},
                    {"name": "proper-noun"},
                    {"name": "api-name"},
                ],
                "allowlist": spelling.allowlist,
                "examples": examples,
                "fix": crate::messages::EngineDetails::LocaleRuleFix { tag: tag.into() }.to_string(),
                "ai_signal": "none",
                "ai_signal_source": "unmeasured",
                "citation": {
                    "source": "ASD-STE100",
                    "ste_ref": "9:1.14",
                    "note": crate::messages::EnginePhrase::LocaleCitation.as_static(),
                },
            }],
        });
        if let Some(budget) = base.max_per_100_words() {
            doc["max_per_100_words"] = serde_json::to_value(budget).unwrap();
        }
        if !base.recommended_for().is_empty() {
            doc["recommended_for"] = serde_json::to_value(base.recommended_for()).unwrap();
        }
        RuleSet::from_sources(
            &PackId::new("core").unwrap(),
            [(PathBuf::from(file), doc.to_string())],
            &CompileOptions::default(),
        )
        .unwrap()
    }

    fn custom_base() -> RuleSet {
        let doc = serde_json::json!({
            "schema_version": 3,
            "id": CATEGORY,
            "title": "Custom title",
            "description": "Custom description.",
            "weight": 2.5,
            "max_per_100_words": {"normal": 0.7},
            "recommended_for": ["reference"],
            "rules": [{
                "id": "other",
                "name": "Other",
                "message": "Other rule {match}.",
                "match": {"kind": "substitution", "substitutions": {"flavor": "flavour"}},
                "citation": {"source": "test"}
            }]
        });
        RuleSet::from_sources(
            &PackId::new("core").unwrap(),
            [(PathBuf::from("custom.json"), doc.to_string())],
            &CompileOptions::default(),
        )
        .unwrap()
    }

    #[test]
    fn typed_rule_equals_the_rule_file_it_replaced() {
        let base = custom_base();
        for tag in ["en-US", "en-GB"] {
            // The words stay clear of the bundled examples, which the typed rule trims.
            let allow = vec!["Behavior".to_owned(), "behaviour".to_owned()];
            let typed = spelling_rules(
                &PackId::new("core").unwrap(),
                &base,
                tag,
                &allow,
                &CompileOptions::default(),
            )
            .unwrap()
            .unwrap();
            let label =
                crate::messages::EngineDetails::LocaleSourceLabel { tag: tag.into() }.to_string();
            let old = legacy(
                &spelling(Locale::parse(tag).unwrap(), &allow).unwrap(),
                &base.categories()[0],
                &label,
            );
            let (t, o) = (&typed.categories()[0], &old.categories()[0]);
            assert_eq!(typed.len(), old.len());
            assert_eq!(t.id(), o.id());
            assert_eq!(t.title(), o.title());
            assert_eq!(t.description(), o.description());
            assert_eq!(t.weight(), o.weight());
            assert_eq!(t.max_per_100_words(), o.max_per_100_words());
            assert_eq!(t.recommended_for(), o.recommended_for());
            assert_eq!(t.file(), o.file());
            assert_eq!(t.rules()[0].id(), o.rules()[0].id());
            assert_eq!(t.rules()[0].rule(), o.rules()[0].rule());
            let sample = "The colour of the behavior, behaviour and organisers who initialise it.";
            assert_eq!(
                t.rules()[0].find_all(sample).unwrap(),
                o.rules()[0].find_all(sample).unwrap()
            );
        }
    }

    fn example_count(allow: &[&str]) -> usize {
        let allow: Vec<String> = allow.iter().map(|w| (*w).to_owned()).collect();
        let set = spelling_rules(
            &PackId::new("core").unwrap(),
            &custom_base(),
            "en-GB",
            &allow,
            &CompileOptions::default(),
        )
        .unwrap()
        .unwrap();
        set.categories()[0].rules()[0].rule().examples().len()
    }

    #[test]
    fn an_exempt_word_that_is_no_substitution_keeps_the_examples() {
        assert_eq!(example_count(&[]), 2);
        assert_eq!(example_count(&["parser", "build"]), 2);
    }

    #[test]
    fn an_exempt_substitution_drops_only_the_examples_that_show_it() {
        // `normalizes` and `color` are in the first example; `canceled` in the second.
        assert_eq!(example_count(&["normalizes"]), 1);
        assert_eq!(example_count(&["canceled"]), 1);
    }
}
