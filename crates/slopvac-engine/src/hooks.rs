//! Code hooks that the engine calls for a document: taggers and scorers of a plugin.
//!
//! The engine knows no plugin. A host gives it one object per routed hook, and the engine
//! calls it once per document. A host failure leaves that hook's part of the document out and
//! puts the failure's code in the document's `unchecked`, so the run is incomplete.

use std::sync::{Arc, Mutex};

use slopvac_context::{DocumentView, Error as ContextError, Tag, TagSink, Tagger};
use slopvac_model::{
    Document, Finding, Gate, Notice, NoticeLevel, NoticeMessage, PluginScore, PluginScoreStatus,
};

use crate::binary::HookFailure;
use crate::messages::{EngineNotice, EngineText};

/// A tagger hook of a code plugin.
pub trait CodeTagger: Send + Sync {
    /// The hook as `<plugin>:<hook>`.
    fn label(&self) -> &str;

    /// The validated tags of the document `text` at `path`, as the report shows it, at most
    /// `room` of them: the room left in the document's tag budget. `None` when the reply holds
    /// more tags than `room`, and then no tag of it is built. The host sends `path` only to a
    /// plugin granted `document-path`.
    ///
    /// # Errors
    /// [`HookFailure`] with the code of the failure, such as `plugin-timeout` or
    /// `plugin-output-invalid`.
    fn tags(&self, path: &str, text: &str, room: usize) -> Result<Option<Vec<Tag>>, HookFailure>;
}

/// A scorer hook of a code plugin, with the minimum the config sets for it.
pub trait CodeScorer: Send + Sync {
    /// The hook as `<plugin>:<hook>`.
    fn label(&self) -> &str;

    /// The configured minimum.
    fn min(&self) -> Option<f64>;

    /// The score of the document `text` with its final `findings`. `None` when the scorer
    /// answered for the document with no score.
    ///
    /// # Errors
    /// [`HookFailure`] with the code of the failure.
    fn score(
        &self,
        path: &str,
        text: &str,
        findings: &[Finding],
    ) -> Result<Option<f64>, HookFailure>;
}

/// A tagger hook run inside the document's tagging, after the built-in taggers and the
/// declared contexts, so each request asks for only the room left in the shared sink. A reply
/// that holds more is the sink's breach, before any of its tags is built. Only one reply is
/// held at a time.
pub(crate) struct Live<'a> {
    tagger: &'a dyn CodeTagger,
    path: &'a str,
    text: &'a str,
    failures: &'a Mutex<Vec<Notice>>,
}

impl Tagger for Live<'_> {
    fn id(&self) -> &'static str {
        "code-plugin"
    }

    fn tag(&self, doc: &dyn DocumentView) -> Result<Vec<Tag>, ContextError> {
        let mut sink = TagSink::unbounded();
        self.tag_into(doc, &mut sink)?;
        Ok(sink.into_tags())
    }

    fn tag_into(&self, _doc: &dyn DocumentView, sink: &mut TagSink) -> Result<(), ContextError> {
        match self.tagger.tags(self.path, self.text, sink.room()) {
            Ok(Some(tags)) => {
                for tag in tags {
                    sink.push_with(|| tag)?;
                }
                Ok(())
            }
            Ok(None) => Err(ContextError::TagLimit {
                limit: sink.limit(),
            }),
            Err(failure) => {
                self.failures
                    .lock()
                    .unwrap_or_else(std::sync::PoisonError::into_inner)
                    .push(failure_notice(self.tagger.label(), failure));
                Ok(())
            }
        }
    }
}

/// The unchecked entry for a host failure of `hook`.
pub(crate) fn failure_notice(hook: &str, failure: HookFailure) -> Notice {
    let text = EngineText::HookFailed {
        hook: slopvac_sanitize::line(hook),
    }
    .to_string();
    coded(failure.code(), &text)
}

/// The text of the notice for a host failure of the hook `hook`.
#[must_use]
pub fn hook_failed_text(hook: &str) -> String {
    EngineText::HookFailed {
        hook: slopvac_sanitize::line(hook),
    }
    .to_string()
}

fn coded(code: &'static str, text: &str) -> Notice {
    #[expect(
        clippy::expect_used,
        reason = "the codes are stable kebab-case names from the catalogs, and the text is not empty"
    )]
    let message = NoticeMessage::new(
        slopvac_model::KebabName::new(code).expect("a stable code is kebab-case"),
        slopvac_model::NonEmptyString::new(text).expect("the engine text is not empty"),
    );
    Notice::from_catalog(NoticeLevel::Warning, message)
}

/// The context of an extracted or binary segment, charged against the document's tag budget
/// as one emission. The context gates rules from the segment itself and is not in the tag
/// index, so the charge keeps no tag.
pub(crate) struct SegmentContextCharge;

impl Tagger for SegmentContextCharge {
    fn id(&self) -> &'static str {
        "segment-context"
    }

    fn tag(&self, _doc: &dyn DocumentView) -> Result<Vec<Tag>, ContextError> {
        Ok(Vec::new())
    }

    fn tag_into(&self, _doc: &dyn DocumentView, sink: &mut TagSink) -> Result<(), ContextError> {
        sink.charge()
    }
}

/// The code taggers over `text` at `path`, to run inside the document's tagging. A failed
/// request adds its entry to `failures`.
pub(crate) fn live_taggers<'a>(
    taggers: &'a [Arc<dyn CodeTagger>],
    path: &'a str,
    text: &'a str,
    failures: &'a Mutex<Vec<Notice>>,
) -> Vec<Live<'a>> {
    taggers
        .iter()
        .map(|t| Live {
            tagger: t.as_ref(),
            path,
            text,
            failures,
        })
        .collect()
}

/// What the scorers of a run made of one document.
pub(crate) struct Scored {
    pub(crate) scores: Vec<PluginScore>,
    pub(crate) notices: Vec<Notice>,
    pub(crate) reasons: Vec<String>,
}

/// Ask each scorer, in config order, to score a document.
pub(crate) fn run_scorers(
    scorers: &[Arc<dyn CodeScorer>],
    path: &str,
    text: &str,
    findings: &[Finding],
) -> Scored {
    let mut out = Scored {
        scores: Vec::new(),
        notices: Vec::new(),
        reasons: Vec::new(),
    };
    for scorer in scorers {
        let hook = scorer.label();
        let min = scorer.min();
        let (score, status) = match scorer.score(path, text, findings) {
            Err(failure) => {
                out.notices.push(failure_notice(hook, failure));
                (None, PluginScoreStatus::Failed)
            }
            Ok(None) => {
                if min.is_some() {
                    out.notices.push(crate::lint::notice(
                        NoticeLevel::Warning,
                        &EngineNotice::ScorerScoreMissing {
                            hook: slopvac_sanitize::line(hook),
                        },
                    ));
                }
                (None, PluginScoreStatus::Missing)
            }
            Ok(Some(score)) => match min.filter(|m| score < *m) {
                Some(m) => {
                    out.reasons.push(
                        EngineText::GatePluginScore {
                            hook: slopvac_sanitize::line(hook),
                            score: score.to_string(),
                            minimum: m.to_string(),
                        }
                        .to_string(),
                    );
                    (Some(score), PluginScoreStatus::BelowMin)
                }
                None => (Some(score), PluginScoreStatus::Scored),
            },
        };
        #[expect(
            clippy::expect_used,
            reason = "a hook label is `<plugin>:<hook>`, which is never empty"
        )]
        out.scores.push(PluginScore {
            hook: slopvac_model::NonEmptyString::new(hook).expect("a hook label is not empty"),
            score,
            min,
            status,
        });
    }
    out
}

/// What separates two segments in the text that a scorer reads for a file read in
/// segments, the join that genre detection reads too.
pub(crate) const SEGMENT_JOIN: &str = "\n\n";

/// Collects what the scorers read for a file read in segments: the segment texts joined in
/// order by [`SEGMENT_JOIN`], and each finding moved from its segment to its place there.
#[derive(Default)]
pub(crate) struct SegmentScoring {
    text: String,
    offset: usize,
    segments: usize,
}

impl SegmentScoring {
    /// Start the next segment, whose text is `text`.
    pub(crate) fn push(&mut self, text: &str) {
        if self.segments > 0 {
            self.text.push_str(SEGMENT_JOIN);
        }
        self.segments += 1;
        self.offset = self.text.len();
        self.text.push_str(text);
    }

    /// `finding`, found in the last pushed segment, at its place in the joined text.
    pub(crate) fn place(&self, finding: &Finding) -> Result<Finding, slopvac_model::SpanError> {
        let Some(mut extent) = finding.extent() else {
            return Ok(finding.clone());
        };
        extent.span = slopvac_model::Span::new(
            extent.span.start() + self.offset,
            extent.span.end() + self.offset,
        )?;
        Ok(finding.clone().with_extent(Some(extent)))
    }

    /// The joined text.
    pub(crate) fn text(&self) -> &str {
        &self.text
    }
}

impl crate::lint::Engine {
    /// The scorers' results for a file read in segments, scored once on `text`, the segment
    /// texts joined in order, with `findings` placed in it. `None` with no scorer route.
    pub(crate) fn score_segments(
        &self,
        path: &str,
        text: &str,
        findings: &[Finding],
    ) -> Option<Scored> {
        (!self.code_scorers.is_empty())
            .then(|| run_scorers(&self.code_scorers, path, text, findings))
    }
}

/// Add the scorers' entries and gate reasons to `document`.
pub(crate) fn apply_scores(document: &mut Document, scored: Option<Scored>) {
    let Some(scored) = scored else {
        return;
    };
    document.plugin_scores = Some(scored.scores);
    if !scored.reasons.is_empty() {
        let mut reasons = document.gate.reasons().to_vec();
        reasons.extend(scored.reasons);
        if let Ok(gate) = Gate::failed(reasons) {
            document.gate = gate;
        }
    }
}
