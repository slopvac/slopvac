//! One long paragraph beside many adjacent fences is analysed once and reported once.
//!
//! The tests count paragraph analyses and word splits (`test-counters`) and retained bytes rather than timing
//! the lint, so a loaded runner cannot make them fail. The counter is process-wide, so the
//! tests take a lock and read a difference.
#![allow(
    clippy::expect_used,
    clippy::panic,
    clippy::unwrap_used,
    reason = "test code: a panic is a failed test"
)]

use crate::common;

use std::sync::{Mutex, MutexGuard};

use common::{category, ruleset, settings};
use slopvac_diagrams::{paragraph_splits, prose_analyses};
use slopvac_engine::{CORE_PACK, Engine, Input, diagram_rule_set, prose_finding_bytes};
use slopvac_model::{Finding, PackId};

static SERIAL: Mutex<()> = Mutex::new(());

const FENCES: usize = 200;

const LABELS: &str = "flowchart TD\n  A[Load Balancer] --> B[API Gateway]\n  B --> C[Auth Service]\n  C --> D[User Database]\n";

/// A paragraph of more than 40 words that names every label and points at the diagram.
const PARAGRAPH: &str = "As shown in the diagram below, requests reach the load balancer first. The balancer forwards each request to the API gateway. The gateway asks the auth service to check the token, and then the user database returns the account record for that user. Responses travel back through the same path to the client over the network connection.";

fn engine() -> Engine {
    let pack = diagram_rule_set(&PackId::new(CORE_PACK).unwrap()).unwrap();
    Engine::new(vec![ruleset(vec![category("cat", &[])]), pack], settings()).unwrap()
}

/// One paragraph, then `FENCES` adjacent fences: the paragraph is the prose before each.
fn document() -> String {
    format!(
        "{PARAGRAPH}\n\n{}",
        format!("```mermaid\n{LABELS}```\n\n").repeat(FENCES)
    )
}

/// The span of the restatement in the paragraph: from its first label word to its last.
const RESTATED: &str = "load balancer first. The balancer forwards each request to the API gateway. The gateway asks the auth service to check the token, and then the user database returns the account record for that user";

/// The text of the one meta reference in the paragraph.
const META: &str = "As shown in the diagram";

struct Run {
    analyses: usize,
    splits: usize,
    built_bytes: usize,
    findings: Vec<Finding>,
}

fn run() -> (MutexGuard<'static, ()>, Run) {
    let guard = SERIAL
        .lock()
        .unwrap_or_else(std::sync::PoisonError::into_inner);
    let source = document();
    let (before, built_before) = (prose_analyses(), prose_finding_bytes());
    let splits_before = paragraph_splits();
    let findings = engine()
        .lint(&Input::markdown("a.md", &source))
        .unwrap()
        .findings;
    let analyses = prose_analyses() - before;
    let splits = paragraph_splits() - splits_before;
    let built_bytes = prose_finding_bytes() - built_before;
    (
        guard,
        Run {
            analyses,
            splits,
            built_bytes,
            findings,
        },
    )
}

fn of_rule<'a>(run: &'a Run, rule: &str) -> Vec<&'a Finding> {
    run.findings
        .iter()
        .filter(|f| f.rule_id().as_str() == rule)
        .collect()
}

#[test]
fn a_paragraph_beside_many_fences_is_analysed_once() {
    let (_guard, run) = run();
    assert_eq!(run.analyses, 1, "{FENCES} fences share one paragraph");
}

/// The restatement quote reads the words of the paragraph. They are found once, with the
/// analysis, not again for each fence beside the paragraph.
#[test]
fn a_paragraph_beside_many_fences_is_split_into_words_once() {
    let (_guard, run) = run();
    assert_eq!(run.splits, 1, "{FENCES} fences share one paragraph");
}

#[test]
fn a_restatement_of_a_shared_paragraph_is_reported_once() {
    let (_guard, run) = run();
    let found = of_rule(&run, "core:diagram.prose-restates-labels");
    assert_eq!(found.len(), 1);
    assert_eq!(found[0].matched_text(), RESTATED);
}

#[test]
fn a_meta_reference_in_a_shared_paragraph_is_reported_once() {
    let (_guard, run) = run();
    let found = of_rule(&run, "core:diagram.meta-reference");
    assert_eq!(found.len(), 1);
    assert_eq!(found[0].matched_text(), META);
}

#[test]
fn findings_retain_exactly_one_copy_of_the_paragraph() {
    let (_guard, run) = run();
    let retained: usize = run.findings.iter().map(|f| f.matched_text().len()).sum();
    assert_eq!(retained, RESTATED.len() + META.len());
}

#[test]
fn a_repeated_paragraph_finding_is_not_built_for_every_fence() {
    let (_guard, run) = run();
    assert_eq!(
        run.built_bytes,
        RESTATED.len() + META.len(),
        "{FENCES} fences share one paragraph"
    );
}

/// One paragraph between two fences is the prose after the first and the prose before the
/// second. Each finding in it is reported once.
#[test]
fn a_paragraph_between_two_fences_is_reported_once() {
    let _guard = SERIAL
        .lock()
        .unwrap_or_else(std::sync::PoisonError::into_inner);
    let source = format!("```mermaid\n{LABELS}```\n\n{PARAGRAPH}\n\n```mermaid\n{LABELS}```\n");
    let findings = engine()
        .lint(&Input::markdown("a.md", &source))
        .unwrap()
        .findings;
    let matched = |rule: &str| -> Vec<&str> {
        findings
            .iter()
            .filter(|f| f.rule_id().as_str() == rule)
            .map(Finding::matched_text)
            .collect()
    };
    assert_eq!(matched("core:diagram.prose-restates-labels"), [RESTATED]);
    assert_eq!(matched("core:diagram.meta-reference"), [META]);
}

/// Two diagrams whose labels name disjoint parts of one paragraph quote different words of it,
/// but the restatement belongs to the paragraph: it is reported once, with the quote of the
/// first diagram in the document.
#[test]
fn a_paragraph_between_two_fences_with_different_labels_is_reported_once() {
    const FIRST: &str =
        "flowchart TD\n  A[Load Balancer] --> B[API Gateway]\n  B --> C[Auth Service]\n";
    const SECOND: &str =
        "flowchart TD\n  A[User Database] --> B[Session Cache]\n  B --> C[Audit Log]\n";
    const SHARED: &str = "Requests reach the load balancer first, which forwards each one to the API gateway, and the gateway asks the auth service to check the token. After that check passes, the user database returns the account record, the session cache keeps it warm, and the audit log records every access for later review by the operators.";
    // From the first word of a label of FIRST to its last one; SECOND would quote from "user"
    // to "log".
    const FIRST_QUOTE: &str = "load balancer first, which forwards each one to the API gateway, and the gateway asks the auth service";
    let _guard = SERIAL
        .lock()
        .unwrap_or_else(std::sync::PoisonError::into_inner);
    let source = format!("```mermaid\n{FIRST}```\n\n{SHARED}\n\n```mermaid\n{SECOND}```\n");
    let findings = engine()
        .lint(&Input::markdown("a.md", &source))
        .unwrap()
        .findings;
    let matched: Vec<&str> = findings
        .iter()
        .filter(|f| f.rule_id().as_str() == "core:diagram.prose-restates-labels")
        .map(Finding::matched_text)
        .collect();
    assert_eq!(matched, [FIRST_QUOTE]);
}
