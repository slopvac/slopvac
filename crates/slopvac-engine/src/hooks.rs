//! Code hooks that the engine calls for a document: taggers and scorers of a plugin.
//!
//! The engine knows no plugin. A host gives it one object per routed hook, and the engine
//! calls it once per document. A host failure leaves that hook's part of the document out and
//! puts the failure's code in the document's `unchecked`, so the run is incomplete.

use std::sync::Arc;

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

    /// The validated tags of the document `text`.
    ///
    /// # Errors
    /// [`HookFailure`] with the code of the failure, such as `plugin-timeout` or
    /// `plugin-output-invalid`.
    fn tags(&self, text: &str) -> Result<Vec<Tag>, HookFailure>;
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

/// The tags of one reply, replayed into the sink of the document so they count against its
/// ceiling like any other emission.
pub(crate) struct Replay(Vec<Tag>);

impl Tagger for Replay {
    fn id(&self) -> &'static str {
        "code-plugin"
    }

    fn tag(&self, _doc: &dyn DocumentView) -> Result<Vec<Tag>, ContextError> {
        Ok(self.0.clone())
    }

    fn tag_into(&self, _doc: &dyn DocumentView, sink: &mut TagSink) -> Result<(), ContextError> {
        for tag in &self.0 {
            sink.push_with(|| tag.clone())?;
        }
        Ok(())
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

/// Run `taggers` over `text`: the replays of the replies that passed, and the entries for
/// those that failed.
pub(crate) fn run_taggers(
    taggers: &[Arc<dyn CodeTagger>],
    text: &str,
) -> (Vec<Replay>, Vec<Notice>) {
    let mut replays = Vec::new();
    let mut notices = Vec::new();
    for tagger in taggers {
        match tagger.tags(text) {
            Ok(tags) => replays.push(Replay(tags)),
            Err(failure) => notices.push(failure_notice(tagger.label(), failure)),
        }
    }
    (replays, notices)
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
