//! A heading that opens with a topic gerund (`Testing`, `Caching`, `Debugging`) names a topic
//! unless it is a step of a task. The `gerund-heading` rule skips the topic headings and
//! reports the steps.

use std::collections::HashSet;

use crate::{BlockKind, DocumentView, Error, Pattern, Tag, TagSink, Tagger};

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

/// A heading's level and the text of its enclosing headings: what siblings share.
type Parent<'a> = (u8, &'a [&'a str]);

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
        let headings = || {
            blocks.iter().filter_map(|b| {
                let level = b.heading_level?;
                let (_, parents) = b.heading_path.split_last()?;
                (b.kind == BlockKind::Heading).then_some((b, level, parents))
            })
        };
        let mut imperative_parents: HashSet<Parent<'_>> = HashSet::new();
        for (b, level, parents) in headings() {
            if self.imperative.is_match(b.text.trim())? {
                imperative_parents.insert((level, parents));
            }
        }
        for (b, level, parents) in headings() {
            if !self.topic.is_match(b.text.trim())? {
                continue;
            }
            let step = level >= 2
                && (imperative_parents.contains(&(level, parents))
                    || any_match(&self.procedure, parents)?);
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

/// Whether the pattern matches any of `texts`.
fn any_match(pattern: &Pattern, texts: &[&str]) -> Result<bool, Error> {
    for text in texts {
        if pattern.is_match(text)? {
            return Ok(true);
        }
    }
    Ok(false)
}
