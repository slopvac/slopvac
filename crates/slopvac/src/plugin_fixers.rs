//! The fixer hooks of code plugins for `lint --fix` (hook wiring design, section 4).
//!
//! The engine calls [`Fixers::propose`] once per file, with the snapshot it linted. Every
//! selection, check and cap works on that snapshot. A plugin's edits are untrusted: the engine
//! merges them through the same checks as a built-in fix, and the commit goes through the
//! root-bound file primitives.

use std::path::{Path, PathBuf};
use std::sync::Arc;

use slopvac_agents::recipe::Policy;
use slopvac_engine::{FixPluginLimit, Input, PluginFix, PluginFixes};
use slopvac_model::{Document, Edit, Finding, Severity, Span};
use slopvac_plugins::hooks::{
    Finding as PluginFinding, FindingsDocument, FixEdit, Span as WireSpan,
};

use crate::plugin_hooks::document;
use crate::plugin_host::PluginHost;

/// Most edits that the fixers of one document may return in all.
const MAX_EDITS: usize = slopvac_plugins::hooks::MAX_EDITS_PER_DOCUMENT;
/// Most inserted bytes that the fixers of one document may return in all.
const MAX_INSERTED: usize = slopvac_plugins::hooks::MAX_INSERTED_BYTES;
/// Bytes in one MiB, the unit the inserted-text limit is named in.
const MIB_BYTES: usize = 1 << 20;

/// What the fixers of one document have returned so far, against the caps of design section 4.
#[derive(Default)]
struct Budget {
    edits: usize,
    inserted: usize,
}

impl Budget {
    /// Take a result of `edits` edits that insert `bytes` bytes, or the limit it would pass.
    /// A result over a limit is taken whole or not at all.
    fn admit(&mut self, edits: usize, bytes: usize) -> Result<(), FixPluginLimit> {
        if self.edits.saturating_add(edits) > MAX_EDITS {
            return Err(FixPluginLimit::Edits { max: MAX_EDITS });
        }
        if self.inserted.saturating_add(bytes) > MAX_INSERTED {
            return Err(FixPluginLimit::InsertedMib {
                max: MAX_INSERTED / MIB_BYTES,
            });
        }
        self.edits += edits;
        self.inserted += bytes;
        Ok(())
    }
}

/// One `[[hooks.fixers]]` entry.
pub(crate) struct PluginFixer {
    pub(crate) host: Arc<PluginHost>,
    /// The plugin-local hook id.
    pub(crate) hook: String,
    /// `<plugin>:<hook>`.
    pub(crate) label: String,
    /// Rule ids and `<plugin>:*` patterns.
    pub(crate) rules: Vec<String>,
}

impl PluginFixer {
    /// Whether the fixer lists the rule `rule`, as the report writes it (`core:<rule>`).
    fn lists(&self, rule: &str) -> bool {
        self.rules.iter().any(|pattern| {
            pattern.strip_suffix('*').map_or_else(
                || pattern == rule || rule.strip_prefix("core:") == Some(pattern.as_str()),
                |prefix| rule.starts_with(prefix),
            )
        })
    }

    /// The indexes of `findings` that this fixer takes: it lists the rule, nothing took the
    /// finding yet, it has no built-in fix, it has a span, and it is not a measurement. A
    /// metric finding's extent locates the sentence or paragraph it measured and marks no text
    /// to replace, so it is never sent; nor is a finding with no extent.
    fn select(&self, findings: &[Finding], taken: &[bool]) -> Vec<usize> {
        findings
            .iter()
            .enumerate()
            .filter(|(at, f)| {
                !taken[*at]
                    && f.fix().is_none()
                    && f.extent().is_some()
                    && !f.is_measured()
                    && self.lists(f.rule_id().as_str())
            })
            .map(|(at, _)| at)
            .collect()
    }
}

/// The fixers of a run, in config order, and the targets they may not edit.
#[derive(Default)]
pub(crate) struct Fixers {
    pub(crate) entries: Vec<PluginFixer>,
    pub(crate) policy: Policy,
    /// The directory of the config whose catalogue holds these fixers, the nearest config of
    /// each file they fix, which the deny table is matched below. `None` for no config.
    pub(crate) root: Option<PathBuf>,
}

/// The path of `file` under `root`, with `/` separators, when `file` sits below it. Both sides
/// resolve their directories first, so the answer does not depend on the working directory
/// or a symlinked ancestor.
fn under_root(root: &Path, file: &Path) -> Option<String> {
    let root = root.canonicalize().ok()?;
    let dir = file.parent().filter(|d| !d.as_os_str().is_empty())?;
    let file = dir.canonicalize().ok()?.join(file.file_name()?);
    let relative = file.strip_prefix(&root).ok()?;
    Some(
        relative
            .components()
            .map(|c| c.as_os_str().to_string_lossy())
            .collect::<Vec<_>>()
            .join("/"),
    )
}

impl Fixers {
    /// Whether the run has no fixer.
    pub(crate) fn is_empty(&self) -> bool {
        self.entries.is_empty()
    }

    /// Whether fixers may not edit `file`. The deny table is matched against the path of `file`
    /// under the project root. `relative`, the path the caller resolved, is used only when the
    /// run has no project root or `file` lies outside it.
    pub(crate) fn withholds(&self, relative: &str, file: &Path) -> bool {
        let resolved = self.root.as_deref().and_then(|root| under_root(root, file));
        self.policy
            .withholds_from_fixers(resolved.as_deref().unwrap_or(relative), file)
    }

    /// The plugin fixes for the snapshot `doc` of `input`.
    ///
    /// A finding goes to the first fixer, in config order, that lists its rule, when it has no
    /// built-in fix and no earlier fixer took it. A failed request leaves the file to the
    /// other fixers and its code goes to `failures`, with the label of the hook. A result that
    /// would push the document's total over a cap is dropped whole, with a notice.
    pub(crate) fn propose(
        &self,
        input: &Input<'_>,
        doc: &Document,
        failures: &mut Vec<(&'static str, String)>,
    ) -> PluginFixes {
        let mut out = PluginFixes::default();
        let mut taken = vec![false; doc.findings.len()];
        let mut budget = Budget::default();
        for fixer in &self.entries {
            let selected = fixer.select(&doc.findings, &taken);
            if selected.is_empty() {
                continue;
            }
            for &at in &selected {
                taken[at] = true;
            }
            let request = FindingsDocument {
                findings: selected.iter().map(|&at| wire(&doc.findings[at])).collect(),
                document: document(Some(input.path), input.source),
            };
            let reply = match fixer.host.fix(&fixer.hook, request) {
                Ok(reply) => reply,
                Err(failure) => {
                    failures.push((failure.code(), fixer.label.clone()));
                    continue;
                }
            };
            admit_reply(
                &mut budget,
                &reply,
                &selected,
                input.path,
                &fixer.label,
                &mut out,
            );
        }
        out
    }
}

/// Take `reply` into `out` when the document's `budget` admits it whole, else drop it whole and
/// add the `fix-plugin-budget` notice.
fn admit_reply(
    budget: &mut Budget,
    reply: &[FixEdit],
    selected: &[usize],
    path: &str,
    label: &str,
    out: &mut PluginFixes,
) {
    let bytes: usize = reply.iter().map(|e| e.text.len()).sum();
    match budget.admit(reply.len(), bytes) {
        Ok(()) => out.fixes.extend(group(reply, selected)),
        Err(limit) => out
            .notices
            .push(slopvac_engine::fix_plugin_budget(path, label, limit)),
    }
}

/// The edits of `reply` as one fix per finding, in the order each finding first appears.
/// `selected` maps the finding indexes of the request to those of the document.
fn group(reply: &[FixEdit], selected: &[usize]) -> Vec<PluginFix> {
    let mut fixes: Vec<PluginFix> = Vec::new();
    for edit in reply {
        let Some(&finding) = usize::try_from(edit.finding)
            .ok()
            .and_then(|i| selected.get(i))
        else {
            continue;
        };
        let (Ok(start), Ok(end)) = (
            usize::try_from(edit.span.start),
            usize::try_from(edit.span.end),
        ) else {
            continue;
        };
        let Ok(span) = Span::new(start, end) else {
            continue;
        };
        let edit = Edit {
            span,
            text: edit.text.clone(),
        };
        match fixes.iter_mut().find(|f| f.finding == finding) {
            Some(fix) => fix.edits.push(edit),
            None => fixes.push(PluginFix {
                finding,
                edits: vec![edit],
            }),
        }
    }
    fixes
}

/// A finding as a fixer receives it.
fn wire(f: &Finding) -> PluginFinding {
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
        span: WireSpan {
            end: end as u64,
            start: start as u64,
        },
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    const MIB: usize = 1 << 20;

    #[test]
    fn a_total_at_each_limit_is_taken() {
        let mut budget = Budget::default();
        assert_eq!(budget.admit(500, MIB / 2), Ok(()));
        assert_eq!(budget.admit(500, MIB / 2), Ok(()));
    }

    #[test]
    fn a_result_past_the_edit_limit_is_dropped_whole_and_the_next_is_still_tried() {
        let mut budget = Budget::default();
        assert_eq!(budget.admit(500, 0), Ok(()));
        assert_eq!(
            budget.admit(501, 0),
            Err(FixPluginLimit::Edits { max: MAX_EDITS })
        );
        assert_eq!(budget.admit(500, 0), Ok(()));
    }

    #[test]
    fn a_result_one_byte_past_the_inserted_limit_is_dropped_whole() {
        let mut budget = Budget::default();
        assert_eq!(budget.admit(1, MIB / 2 + 1), Ok(()));
        assert_eq!(
            budget.admit(1, MIB / 2),
            Err(FixPluginLimit::InsertedMib { max: 1 })
        );
        assert_eq!(budget.admit(1, MIB / 2 - 1), Ok(()));
    }

    fn finding(rule: &str, extent: Option<(usize, usize)>) -> Finding {
        use slopvac_model::{
            AiSignal, CategoryName, Extent, LineCol, NonEmptyString, PluginId, RuleId,
        };
        let at = LineCol::new(1, 1).unwrap();
        Finding::new(
            RuleId::new(rule).unwrap(),
            PluginId::new("core").unwrap(),
            CategoryName::new("cat").unwrap(),
            Severity::Warning,
            NonEmptyString::new("m").unwrap(),
            at,
            AiSignal::None,
        )
        .with_extent(extent.map(|(s, e)| Extent {
            span: Span::new(s, e).unwrap(),
            end: at,
        }))
    }

    fn acme_fixer(rules: &[&str]) -> PluginFixer {
        PluginFixer {
            host: Arc::new(PluginHost::new(Vec::new(), Box::new(|| Err("none")))),
            hook: "fix".to_owned(),
            label: "acme:fix".to_owned(),
            rules: rules.iter().map(|r| (*r).to_owned()).collect(),
        }
    }

    fn reply(finding: u64, bytes: usize) -> Vec<FixEdit> {
        vec![FixEdit {
            finding,
            span: WireSpan { start: 0, end: 0 },
            text: "y".repeat(bytes),
        }]
    }

    /// A metric finding has no extent. The wire form would give it the span `0..0`, which the
    /// parser reads as an insertion point, so such a finding is never sent to a fixer.
    #[test]
    fn a_finding_without_an_extent_authorizes_no_edit() {
        let findings = [finding("core:a.b", None), finding("core:a.b", Some((2, 6)))];
        let fixer = acme_fixer(&["core:a.b"]);
        assert_eq!(fixer.select(&findings, &[false, false]), vec![1]);
    }

    /// The reply cap is the 1 MiB ceiling once the findings span enough text, and the same
    /// parser refuses one byte more. A short span has the smaller cap (4 x span + 4,096).
    #[test]
    fn the_parser_accepts_exactly_1_mib_with_a_wide_span_and_refuses_one_byte_more() {
        let text = "a".repeat(300_000);
        let wide = [PluginFinding {
            rule: "core:x".into(),
            severity: "warning".into(),
            span: WireSpan {
                start: 0,
                end: 300_000,
            },
            message: "m".into(),
        }];
        let one = |bytes: usize| {
            serde_json::json!({"edits": [{
                "finding": 0, "span": {"start": 0, "end": 0}, "text": "y".repeat(bytes)
            }]})
        };
        let parse = |bytes: usize| slopvac_plugins::hooks::parse_edits(&one(bytes), &text, &wide);
        assert_eq!(parse(MIB).unwrap().len(), 1);
        assert_eq!(
            parse(MIB + 1).unwrap_err().slopvac_code(),
            "plugin-output-invalid"
        );
        let short = [PluginFinding {
            span: WireSpan { start: 0, end: 6 },
            ..wide[0].clone()
        }];
        let cap = 4 * 6 + 4096;
        let narrow = |bytes: usize| slopvac_plugins::hooks::parse_edits(&one(bytes), &text, &short);
        assert!(narrow(cap).is_ok());
        assert!(narrow(cap + 1).is_err());
    }

    /// Typed replies through the wiring: the reply that passes the document total is dropped
    /// whole with the `fix-plugin-budget` notice, and the next one is still taken.
    #[test]
    fn a_reply_past_the_document_total_is_dropped_whole_and_the_next_is_taken() {
        let mut budget = Budget::default();
        let mut out = PluginFixes::default();
        let selected = [0];
        let mut take = |reply: &[FixEdit]| {
            admit_reply(&mut budget, reply, &selected, "a.md", "acme:fix", &mut out);
        };
        take(&reply(0, MIB / 2 + 1));
        take(&reply(0, MIB / 2));
        take(&reply(0, MIB / 2 - 1));
        assert_eq!(out.fixes.len(), 2, "the second reply is gone, whole");
        let taken: Vec<usize> = out
            .fixes
            .iter()
            .map(|fix| fix.edits.iter().map(|e| e.text.len()).sum())
            .collect();
        assert_eq!(
            taken,
            [MIB / 2 + 1, MIB / 2 - 1],
            "the first and third replies"
        );
        let codes: Vec<&str> = out.notices.iter().map(|n| n.code.as_str()).collect();
        assert_eq!(codes, ["fix-plugin-budget"]);
    }

    /// Every row of the deny list withholds a Markdown path from fixers. One process case in
    /// `hooks_s4_protected.rs` shows the wiring; the table is checked here, with no fixture.
    #[test]
    fn the_deny_list_withholds_each_protected_path_from_fixers() {
        let fixers = Fixers::default();
        for path in [
            ".env.md",
            ".ENV.md",
            ".slopvac/notes.md",
            ".husky/notes.md",
            ".Husky/notes.md",
            ".githooks/notes.md",
            "docs/.git/notes.md",
            ".github/workflows/notes.md",
            ".github/notes.md",
            ".codex/notes.md",
            ".kiro/hooks/notes.md",
            ".vscode/notes.md",
            ".devcontainer/notes.md",
            ".idea/notes.md",
        ] {
            assert!(fixers.withholds(path, Path::new(path)), "{path}");
        }
        assert!(!fixers.withholds("docs/notes.md", Path::new("docs/notes.md")));
    }

    #[test]
    fn a_rule_pattern_matches_a_rule_a_plugin_star_and_a_bare_core_key() {
        let fixer = |rules: &[&str]| PluginFixer {
            host: Arc::new(PluginHost::new(Vec::new(), Box::new(|| Err("none")))),
            hook: "fix".to_owned(),
            label: "acme:fix".to_owned(),
            rules: rules.iter().map(|r| (*r).to_owned()).collect(),
        };
        assert!(fixer(&["core:a.b"]).lists("core:a.b"));
        assert!(fixer(&["a.b"]).lists("core:a.b"));
        assert!(fixer(&["acme:*"]).lists("acme:x.y"));
        assert!(!fixer(&["acme:*"]).lists("core:x.y"));
        assert!(!fixer(&["core:a.b"]).lists("core:a.bc"));
    }
}
