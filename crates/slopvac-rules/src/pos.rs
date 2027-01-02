//! The part-of-speech condition of a `pattern` rule: the types of `match.pos`.
//!
//! PCRE2 finds a candidate, and each `pos` entry then tests the Penn Treebank tag of one
//! token: the token a named capture group spans, or the token before or after it. The engine
//! tags each document once with `slopvac-pos`; `docs/contract/rules.md`, section "The `match`
//! block", states the semantics.

use std::borrow::Cow;
use std::fmt;
use std::ops::Range;

use schemars::{JsonSchema, Schema, SchemaGenerator, json_schema};
use serde::de::{self, Visitor};
use serde::{Deserialize, Deserializer, Serialize, Serializer};
use slopvac_model::x_extensions;

use crate::ext::{Extensions, UniqueVec, present, text_newtype};
use crate::messages::RulesMessage;

macro_rules! penn_tags {
    ($($(#[$doc:meta])* $variant:ident => $tag:literal,)+) => {
        /// A Penn Treebank tag that the English model of the part-of-speech tagger gives a
        /// token. The set is closed: it lists every tag the model can give, punctuation tags
        /// included, so a misspelt tag fails the load.
        #[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, PartialOrd, Ord)]
        #[non_exhaustive]
        pub enum PennTag {
            $($(#[$doc])* $variant,)+
        }

        impl PennTag {
            /// Every tag, in the order of the tag strings.
            pub const ALL: &'static [Self] = &[$(Self::$variant,)+];

            /// The tag as the tagger and a rule file write it, such as `VBZ`.
            #[must_use]
            pub const fn as_str(self) -> &'static str {
                match self {
                    $(Self::$variant => $tag,)+
                }
            }

            /// The tag that `tag` spells, or `None` for a string that is no tag of the set.
            #[must_use]
            pub fn from_penn(tag: &str) -> Option<Self> {
                match tag {
                    $($tag => Some(Self::$variant),)+
                    _ => None,
                }
            }
        }
    };
}

penn_tags! {
    /// `$`: a currency sign.
    Dollar => "$",
    /// `''`: a closing quotation mark.
    CloseQuote => "''",
    /// `,`: a comma.
    Comma => ",",
    /// `-`: a bare hyphen.
    Dash => "-",
    /// `-LRB-`: an opening bracket.
    LeftBracket => "-LRB-",
    /// `-NONE-`: a trace of the treebank.
    Trace => "-NONE-",
    /// `-RRB-`: a closing bracket.
    RightBracket => "-RRB-",
    /// `.`: sentence-final punctuation.
    Period => ".",
    /// `:`: a colon, semicolon or dash.
    Colon => ":",
    /// `ADD`: an email address or URL.
    Add => "ADD",
    /// `AFX`: an affix.
    Afx => "AFX",
    /// `CC`: a coordinating conjunction.
    Cc => "CC",
    /// `CD`: a cardinal number.
    Cd => "CD",
    /// `DT`: a determiner.
    Dt => "DT",
    /// `EX`: existential `there`.
    Ex => "EX",
    /// `FW`: a foreign word.
    Fw => "FW",
    /// `GW`: a part of a word split by a space.
    Gw => "GW",
    /// `HYPH`: a hyphen.
    Hyph => "HYPH",
    /// `IN`: a preposition or subordinating conjunction.
    In => "IN",
    /// `JJ`: an adjective.
    Jj => "JJ",
    /// `JJR`: a comparative adjective.
    Jjr => "JJR",
    /// `JJS`: a superlative adjective.
    Jjs => "JJS",
    /// `LS`: a list item marker.
    Ls => "LS",
    /// `MD`: a modal.
    Md => "MD",
    /// `NFP`: superfluous punctuation.
    Nfp => "NFP",
    /// `NN`: a singular or mass noun.
    Nn => "NN",
    /// `NNP`: a singular proper noun.
    Nnp => "NNP",
    /// `NNPS`: a plural proper noun.
    Nnps => "NNPS",
    /// `NNS`: a plural noun.
    Nns => "NNS",
    /// `PDT`: a predeterminer.
    Pdt => "PDT",
    /// `POS`: a possessive ending.
    Pos => "POS",
    /// `PRP`: a personal pronoun.
    Prp => "PRP",
    /// `PRP$`: a possessive pronoun.
    PrpPossessive => "PRP$",
    /// `RB`: an adverb, `not` included.
    Rb => "RB",
    /// `RBR`: a comparative adverb.
    Rbr => "RBR",
    /// `RBS`: a superlative adverb.
    Rbs => "RBS",
    /// `RP`: a particle.
    Rp => "RP",
    /// `SYM`: a symbol.
    Sym => "SYM",
    /// `TO`: `to`.
    To => "TO",
    /// `UH`: an interjection.
    Uh => "UH",
    /// `VB`: a verb in the base form.
    Vb => "VB",
    /// `VBD`: a verb in the past tense.
    Vbd => "VBD",
    /// `VBG`: a gerund or present participle.
    Vbg => "VBG",
    /// `VBN`: a past participle.
    Vbn => "VBN",
    /// `VBP`: a verb in the present tense, not third person singular.
    Vbp => "VBP",
    /// `VBZ`: a verb in the present tense, third person singular.
    Vbz => "VBZ",
    /// `WDT`: a wh-determiner.
    Wdt => "WDT",
    /// `WP`: a wh-pronoun.
    Wp => "WP",
    /// `WP$`: a possessive wh-pronoun.
    WpPossessive => "WP$",
    /// `WRB`: a wh-adverb.
    Wrb => "WRB",
    /// ` `` `: an opening quotation mark.
    OpenQuote => "``",
}

impl fmt::Display for PennTag {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(self.as_str())
    }
}

impl Serialize for PennTag {
    fn serialize<S: Serializer>(&self, serializer: S) -> Result<S::Ok, S::Error> {
        serializer.serialize_str(self.as_str())
    }
}

impl<'de> Deserialize<'de> for PennTag {
    fn deserialize<D: Deserializer<'de>>(deserializer: D) -> Result<Self, D::Error> {
        struct V;
        impl Visitor<'_> for V {
            type Value = PennTag;

            fn expecting(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
                f.write_str("a Penn Treebank tag")
            }

            fn visit_str<E: de::Error>(self, tag: &str) -> Result<PennTag, E> {
                PennTag::from_penn(tag).ok_or_else(|| {
                    E::custom(RulesMessage::PosTagUnknown { tag: tag.into() }.to_string())
                })
            }
        }
        deserializer.deserialize_str(V)
    }
}

impl JsonSchema for PennTag {
    fn schema_name() -> Cow<'static, str> {
        "PennTag".into()
    }

    fn json_schema(_: &mut SchemaGenerator) -> Schema {
        let tags: Vec<&str> = Self::ALL.iter().map(|t| t.as_str()).collect();
        json_schema!({
            "description": "A Penn Treebank tag that the English part-of-speech model gives a token.",
            "type": "string",
            "enum": tags,
        })
    }
}

text_newtype!(
    /// The name of a capture group of the pattern: a letter or an underscore, then letters,
    /// digits and underscores, as PCRE2 names a group.
    GroupName,
    true,
    "",
    "group name",
    |s| {
        let mut chars = s.chars();
        s.len() <= 128
            && chars
                .next()
                .is_some_and(|c| c.is_ascii_alphabetic() || c == '_')
            && chars.all(|c| c.is_ascii_alphanumeric() || c == '_')
    },
    r"^[A-Za-z_][A-Za-z0-9_]{0,127}(?![\s\S])"
);

/// Which token a `pos` entry tests, when not the token of its group: the nearest one before
/// or after it in the same prose block. With no such token, because the block starts or ends
/// first or every token on the way is skipped, a `tags` entry fails and a `not_tags` entry
/// passes.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize, JsonSchema)]
#[serde(rename_all = "lowercase")]
#[schemars(inline)]
#[non_exhaustive]
pub enum PosNeighbour {
    /// The nearest token before the group's token.
    Previous,
    /// The nearest token after the group's token.
    Next,
}

impl PosNeighbour {
    /// Where the token lies from the group's token, as a preposition: `before` or `after`.
    #[must_use]
    pub const fn relation(self) -> &'static str {
        match self {
            Self::Previous => "before",
            Self::Next => "after",
        }
    }
}

/// A test of the part-of-speech tag of one token of a match. It names exactly one of `tags`
/// and `not_tags`.
#[derive(Debug, Clone, PartialEq, Eq, Hash, Serialize, Deserialize, JsonSchema)]
#[schemars(rename = "PosCondition")]
#[schemars(transform = x_extensions)]
#[schemars(extend(
    "oneOf" = [{"required": ["tags"]}, {"required": ["not_tags"]}],
    "dependentRequired" = {"skip": ["token"]}
))]
pub struct PosCondition {
    /// The named capture group of the pattern whose token the entry reads. The group must
    /// span exactly one token, or the entry fails. An unset optional group passes.
    pub group: GroupName,
    /// Test the nearest token before or after the group's token instead of the group's own
    /// token. With no such token in the prose block, `tags` fails and `not_tags` passes.
    #[serde(
        default,
        skip_serializing_if = "Option::is_none",
        deserialize_with = "present"
    )]
    pub token: Option<PosNeighbour>,
    /// Tags passed over on the way to the previous or next token, such as the adverbs `RB`,
    /// `RBR` and `RBS`, which include `not`. Needs `token`.
    #[serde(
        default,
        skip_serializing_if = "Option::is_none",
        deserialize_with = "present"
    )]
    pub skip: Option<UniqueVec<PennTag, 1>>,
    /// The token passes when its tag is one of these.
    #[serde(
        default,
        skip_serializing_if = "Option::is_none",
        deserialize_with = "present"
    )]
    pub tags: Option<UniqueVec<PennTag, 1>>,
    /// The token passes when its tag is none of these.
    #[serde(
        default,
        skip_serializing_if = "Option::is_none",
        deserialize_with = "present"
    )]
    pub not_tags: Option<UniqueVec<PennTag, 1>>,
    #[serde(flatten)]
    #[schemars(skip)]
    ext: Extensions<PosCondition>,
}

impl PosCondition {
    /// An entry that tests the token of `group`, or its neighbour, against `test`.
    #[must_use]
    pub fn new(group: GroupName, token: Option<PosNeighbour>, test: PosTest) -> Self {
        let (tags, not_tags) = match test {
            PosTest::Tags(tags) => (Some(tags), None),
            PosTest::NotTags(tags) => (None, Some(tags)),
        };
        Self {
            group,
            token,
            skip: None,
            tags,
            not_tags,
            ext: Extensions::new(),
        }
    }

    /// The same entry passing over the tags of `skip` on the way to its neighbour.
    #[must_use]
    pub fn skipping(mut self, skip: UniqueVec<PennTag, 1>) -> Self {
        self.skip = Some(skip);
        self
    }

    /// The check an entry passes on read: exactly one of `tags` and `not_tags`, and `skip`
    /// only with `token`.
    pub(crate) fn check(&self) -> Result<(), String> {
        if self.tags.is_some() == self.not_tags.is_some() {
            return Err(RulesMessage::PosTestCount.to_string());
        }
        if self.skip.is_some() && self.token.is_none() {
            return Err(RulesMessage::PosSkipWithoutToken.to_string());
        }
        Ok(())
    }

    /// Whether a token with `tag` passes the entry's test.
    #[must_use]
    pub fn accepts(&self, tag: PennTag) -> bool {
        match (&self.tags, &self.not_tags) {
            (Some(tags), _) => tags.contains(&tag),
            (None, Some(not_tags)) => !not_tags.contains(&tag),
            (None, None) => false,
        }
    }

    /// Whether the entry passes when its neighbour is missing: a `not_tags` entry passes and
    /// a `tags` entry fails.
    #[must_use]
    pub const fn accepts_none(&self) -> bool {
        self.tags.is_none()
    }

    /// Whether the search for the neighbour passes over a token with `tag`.
    #[must_use]
    pub fn skips(&self, tag: PennTag) -> bool {
        self.skip.as_ref().is_some_and(|skip| skip.contains(&tag))
    }
}

/// The test of a [`PosCondition`] built in code.
#[derive(Debug, Clone, PartialEq, Eq)]
#[non_exhaustive]
pub enum PosTest {
    /// The tag is one of these.
    Tags(UniqueVec<PennTag, 1>),
    /// The tag is none of these.
    NotTags(UniqueVec<PennTag, 1>),
}

/// Why the loader refused one `pos` entry as it read the file: the entry breaks the schema of
/// [`PosCondition`]. A `pos` entry whose group the pattern lacks is
/// [`crate::LoadErrorKind::PosGroupUnknown`] instead, because only the compiled pattern can
/// tell.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
#[non_exhaustive]
pub enum PosEntryRefusal {
    /// The entry names a tag the English part-of-speech model never gives
    /// (`rules-pos-tag-unknown`).
    TagUnknown,
    /// The entry names both of `tags` and `not_tags`, or neither (`rules-pos-test-count`).
    TestCount,
    /// The entry sets `skip` without `token` (`rules-pos-skip-without-token`).
    SkipWithoutToken,
}

impl PosEntryRefusal {
    /// The refusal whose message a parser's error `reason` starts with. The parsers keep the
    /// message of a value's own check as its first words.
    pub(crate) fn of(reason: &str) -> Option<Self> {
        if reason.starts_with(&RulesMessage::PosTestCount.to_string()) {
            return Some(Self::TestCount);
        }
        if reason.starts_with(&RulesMessage::PosSkipWithoutToken.to_string()) {
            return Some(Self::SkipWithoutToken);
        }
        // The tag is the entry's text, so only the words around it identify the message.
        let probe = RulesMessage::PosTagUnknown { tag: "\0".into() }.to_string();
        let (before, after) = probe.split_once('\0')?;
        let rest = reason.strip_prefix(before)?;
        rest.contains(after).then_some(Self::TagUnknown)
    }
}

/// Read a `pos` list and check each entry.
pub(crate) fn pos_conditions<'de, D: Deserializer<'de>>(
    deserializer: D,
) -> Result<Option<UniqueVec<PosCondition, 1>>, D::Error> {
    let list = UniqueVec::<PosCondition, 1>::deserialize(deserializer)?;
    list.iter()
        .try_for_each(PosCondition::check)
        .map_err(de::Error::custom)?;
    Ok(Some(list))
}

/// One match of a pattern rule with a `pos` list, before the tags are tested: the match and,
/// for each entry, the range of its group, `None` when the group is unset.
#[derive(Debug, Clone, PartialEq, Eq)]
#[non_exhaustive]
pub struct PosCandidate {
    /// The byte range of the match, what a finding reports.
    pub range: Range<usize>,
    /// The byte range of the group of each `pos` entry, in entry order.
    pub groups: Vec<Option<Range<usize>>>,
}
