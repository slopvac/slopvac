//! A heading that opens with a topic gerund (`Testing`, `Caching`, `Debugging`) names a topic
//! unless it is a step of a task. The `gerund-heading` rule skips the topic headings and
//! reports the steps.

use std::collections::HashSet;

use crate::{BlockKind, BlockView, DocumentView, Error, Pattern, Tag, TagSink, Tagger};

/// The tag the tagger emits.
const KIND: &str = "topic-heading";

/// A heading whose first word is a topic gerund.
const TOPIC: &str = r"^(?:Logging|Caching|Testing|Linting|Versioning|Licensing|Tracing|Profiling|Debugging|Formatting|Packaging|Onboarding|Troubleshooting)\b";

/// A section heading that sets up a procedure: the words of the `procedure` tagger.
const PROCEDURE: &str = r"\b(?:procedures?|steps?|install(?:ation)?|set ?up|getting started|instructions|how to|walkthrough)\b";

/// A heading that starts with an imperative task verb.
const IMPERATIVE: &str = r"^(?:Install|Configure|Create|Add|Run|Set up|Enable|Disable|Build|Deploy|Write|Open|Select|Check|Update|Upgrade|Remove|Start|Stop|Connect|Define|Choose|Download|Clone|Copy|Verify|Restart|Generate|Register|Import|Export|Publish|Save|Replace|Move|Rename|Delete|Initialize|Initialise|Migrate|Test|Cache|Debug|Log)\b";

/// Tags a topic-gerund heading that is not a task step. A step sits at level 2 or deeper, and
/// either an enclosing heading names a procedure or a sibling heading is an imperative.
pub struct TopicHeadingTagger {
    topic: Pattern,
    procedure: Pattern,
    imperative: Pattern,
}

impl TopicHeadingTagger {
    /// Compile the patterns.
    pub fn new() -> Result<Self, Error> {
        Ok(Self {
            topic: Pattern::new(TOPIC)?,
            procedure: Pattern::new_caseless(PROCEDURE)?,
            imperative: Pattern::new(IMPERATIVE)?,
        })
    }
}

/// A heading's level and the index of its enclosing heading among the headings, `None` at
/// the top: what siblings share. Two sections of one name are two parents.
type Parent = (u8, Option<usize>);

impl Tagger for TopicHeadingTagger {
    fn id(&self) -> &'static str {
        "topic-heading"
    }

    fn emitted_tags(&self) -> Vec<&str> {
        vec![KIND]
    }

    fn tag(&self, doc: &dyn DocumentView) -> Result<Vec<Tag>, Error> {
        let mut sink = TagSink::unbounded();
        self.tag_into(doc, &mut sink)?;
        Ok(sink.into_tags())
    }

    fn tag_into(&self, doc: &dyn DocumentView, sink: &mut TagSink) -> Result<(), Error> {
        let blocks = doc.blocks();
        let headings = headings(&blocks);
        let mut imperative_parents: HashSet<Parent> = HashSet::new();
        for (b, parent, _) in &headings {
            if self.imperative.is_match(b.text.trim())? {
                imperative_parents.insert(*parent);
            }
        }
        for (b, parent, parents) in &headings {
            if !self.topic.is_match(b.text.trim())? {
                continue;
            }
            let (level, _) = *parent;
            let step = level >= 2
                && (imperative_parents.contains(parent) || any_match(&self.procedure, parents)?);
            if !step {
                sink.push_with(|| Tag {
                    kind: KIND.to_string(),
                    span: b.span.clone(),
                    confidence: 1.0,
                    evidence: "topic-heading: topic gerund outside a task step".into(),
                })?;
            }
        }
        Ok(())
    }
}

/// The headings of `blocks`, in order, each with what its siblings share and the texts of its
/// enclosing headings.
fn headings<'b, 'a>(
    blocks: &'b [BlockView<'a>],
) -> Vec<(&'b BlockView<'a>, Parent, &'b [&'a str])> {
    let mut headings = Vec::new();
    // The open headings above the current one, as (level, index in `headings`).
    let mut open: Vec<(u8, usize)> = Vec::new();
    for b in blocks {
        let (Some(level), Some((_, parents))) = (b.heading_level, b.heading_path.split_last())
        else {
            continue;
        };
        if b.kind != BlockKind::Heading {
            continue;
        }
        while open.last().is_some_and(|&(l, _)| l >= level) {
            open.pop();
        }
        let parent: Parent = (level, open.last().map(|&(_, at)| at));
        open.push((level, headings.len()));
        headings.push((b, parent, parents));
    }
    headings
}

/// Whether the pattern matches any of `texts`.
fn any_match(pattern: &Pattern, texts: &[&str]) -> Result<bool, Error> {
    for text in texts {
        if pattern.is_match(text)? {
            return Ok(true);
        }
    }
    Ok(false)
}
