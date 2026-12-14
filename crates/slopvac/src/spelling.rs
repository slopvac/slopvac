//! The spelling locale of a document: which `spelling.locale-variant` rule its engine runs.
//!
//! `locale` is a scalar setting, so the highest layer that sets it wins, and `--locale` sits
//! above every file layer (config.md, sections 1.1 and 1.2). When no layer sets it, the locale
//! is the engine's default, `en-US`. `und` turns the check off. The words in `terms.allow`
//! skip the check, and so do the single-word spellings that the terms files declare, except
//! those of a `case_sensitive` term: the allowlist ignores case.

use std::collections::HashSet;

use serde_json::Value as Json;
use slopvac_config::Resolved;
use slopvac_engine::CORE_PACK;
use slopvac_engine::locale::{CATEGORY, Locale, RULE, term_words};
use slopvac_model::RuleId;
use slopvac_terms::TermSet;

/// The locale a document is checked in and the words it exempts: what the generated
/// spelling rule is built from. Two documents with the same choice share one rule set.
#[derive(Debug, Clone, PartialEq, Eq, Hash)]
pub struct Spelling {
    tag: &'static str,
    allow: Vec<String>,
}

impl Default for Spelling {
    /// The default locale with no exempt word.
    fn default() -> Self {
        Self {
            tag: Locale::default_locale().tag(),
            allow: Vec::new(),
        }
    }
}

impl Spelling {
    /// The choice of a document that `resolved` describes, with `flag`, the `--locale` value,
    /// above every layer.
    #[must_use]
    pub fn of(resolved: &Resolved, flag: Option<&str>) -> Self {
        let locale = flag
            .or_else(|| resolved.get(&["locale"]).and_then(Json::as_str))
            .and_then(Locale::parse)
            .unwrap_or_else(Locale::default_locale);
        let allow = resolved
            .get(&["terms", "allow"])
            .and_then(Json::as_array)
            .map(|words| {
                words
                    .iter()
                    .filter_map(Json::as_str)
                    .map(str::to_owned)
                    .collect()
            })
            .unwrap_or_default();
        Self {
            tag: locale.tag(),
            allow,
        }
    }

    /// The locale tag, such as `en-GB`.
    #[must_use]
    pub fn tag(&self) -> &'static str {
        self.tag
    }

    /// This choice with the single-word spellings of `terms` added to the words that skip the
    /// check. A spelling with whitespace is a phrase, not a word, so it adds nothing, and a
    /// `case_sensitive` term adds nothing either. The result differs from `self` whenever the
    /// words do, so groups with different terms never share a built rule set.
    #[must_use]
    pub fn with_terms(&self, terms: &TermSet) -> Self {
        let mut allow = self.allow.clone();
        let mut seen: HashSet<String> = allow.iter().cloned().collect();
        for word in term_words(terms) {
            if !word.chars().any(char::is_whitespace) && seen.insert(word.clone()) {
                allow.push(word);
            }
        }
        Self {
            tag: self.tag,
            allow,
        }
    }

    /// The words that skip the check.
    #[must_use]
    pub fn allow(&self) -> &[String] {
        &self.allow
    }

    /// Whether the locale is `und`, which turns the check off.
    #[must_use]
    pub fn is_off(&self) -> bool {
        self.tag == Locale::Und.tag()
    }
}

/// The id of the generated spelling rule, `core:spelling.locale-variant`.
#[must_use]
#[expect(
    clippy::expect_used,
    reason = "the id is built from the core plugin id and the engine's constant category and rule ids"
)]
pub fn rule_id() -> RuleId {
    RuleId::new(format!("{CORE_PACK}:{CATEGORY}.{RULE}")).expect("the spelling rule id is valid")
}
