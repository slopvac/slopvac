//! The engine's view of the tagger and scorer hooks of code plugins (hook wiring, sections 1
//! and 5). Each adapter sends one document per request through the plugin's [`PluginHost`],
//! checks the reply as the contract says, and gives the engine either the result or the code of
//! the failure.

use std::collections::BTreeSet;
use std::sync::Arc;
use std::sync::atomic::{AtomicU64, Ordering};

use slopvac_context::Tag;
use slopvac_engine::{CodeScorer, CodeTagger, HookFailure};
use slopvac_model::{Finding, Severity};
use slopvac_plugins::hooks::{Document, Finding as PluginFinding, FindingsDocument, Span};

use crate::plugin_host::PluginHost;

/// The code of a reply that breaks the contract's rules for its hook.
const OUTPUT_INVALID: &str = "plugin-output-invalid";

/// The id of the next document of a run. Each request holds one document, and no id repeats in
/// a run, so a plugin cannot tell two files apart by the id. Only a plugin granted
/// `document-path` gets the path (plugin-protocol.md, section 8.1).
static NEXT_ID: AtomicU64 = AtomicU64::new(1);

pub(crate) fn document(path: Option<&str>, text: &str) -> Document {
    Document {
        id: format!("d{}", NEXT_ID.fetch_add(1, Ordering::Relaxed)),
        media_type: None,
        path: path.filter(|p| !p.is_empty()).map(str::to_owned),
        text: text.to_owned(),
    }
}

/// A tagger hook of a code plugin.
pub(crate) struct PluginTagger {
    pub(crate) host: Arc<PluginHost>,
    /// The plugin-local hook id.
    pub(crate) hook: String,
    /// `<plugin>:<hook>`.
    pub(crate) label: String,
    /// The context kinds the manifest lets the hook emit.
    pub(crate) declared: BTreeSet<String>,
}

impl CodeTagger for PluginTagger {
    fn label(&self) -> &str {
        &self.label
    }

    /// The reply's tag count is checked against `room` before any tag is parsed. Every tag of
    /// the reply is then checked before any is built: its kind is one the hook declares, and
    /// its span and confidence were checked by the protocol parser. One bad tag rejects the
    /// whole reply.
    fn tags(&self, path: &str, text: &str, room: usize) -> Result<Option<Vec<Tag>>, HookFailure> {
        let Some(reply) = self
            .host
            .tag(&self.hook, document(Some(path), text), room)?
        else {
            return Ok(None);
        };
        if reply.iter().any(|t| !self.declared.contains(&t.kind)) {
            return Err(HookFailure::new(OUTPUT_INVALID));
        }
        reply
            .into_iter()
            .map(|t| {
                let (start, end) = (usize::try_from(t.span.start), usize::try_from(t.span.end));
                match (start, end) {
                    (Ok(start), Ok(end)) => Ok(Tag {
                        kind: t.kind,
                        span: start..end,
                        #[expect(
                            clippy::cast_possible_truncation,
                            reason = "the confidence is in 0 to 1, where f32 loses only precision"
                        )]
                        confidence: t.confidence as f32,
                        evidence: Arc::from(t.evidence),
                    }),
                    _ => Err(HookFailure::new(OUTPUT_INVALID)),
                }
            })
            .collect::<Result<_, _>>()
            .map(Some)
    }
}

/// A scorer hook of a code plugin.
pub(crate) struct PluginScorer {
    pub(crate) host: Arc<PluginHost>,
    /// The plugin-local hook id.
    pub(crate) hook: String,
    /// `<plugin>:<hook>`.
    pub(crate) label: String,
    pub(crate) min: Option<f64>,
}

impl CodeScorer for PluginScorer {
    fn label(&self) -> &str {
        &self.label
    }

    fn min(&self) -> Option<f64> {
        self.min
    }

    fn score(
        &self,
        path: &str,
        text: &str,
        findings: &[Finding],
    ) -> Result<Option<f64>, HookFailure> {
        let findings = findings
            .iter()
            .map(|f| {
                let (start, end) = f
                    .extent()
                    .map_or((0, 0), |e| (e.span.start(), e.span.end()));
                PluginFinding {
                    message: f.message().to_string(),
                    rule: f.rule_id().to_string(),
                    severity: match f.severity() {
                        Severity::Suggestion => "suggestion",
                        Severity::Warning => "warning",
                        Severity::Error => "error",
                    }
                    .to_owned(),
                    span: Span {
                        end: end as u64,
                        start: start as u64,
                    },
                }
            })
            .collect();
        let doc = FindingsDocument {
            findings,
            document: document(Some(path), text),
        };
        self.host.score(&self.hook, doc)
    }
}
