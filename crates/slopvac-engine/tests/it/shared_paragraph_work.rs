//! One long paragraph beside many adjacent fences is analysed once and reported once.
//!
//! The tests count paragraph analyses and word splits (`test-counters`) and retained bytes rather than timing
//! the lint, so a loaded runner cannot make them fail. The counters are per thread, so each
//! test reads a difference that holds only the work of its own lint.
#![allow(
    clippy::expect_used,
    clippy::panic,
    clippy::unwrap_used,
    reason = "test code: a panic is a failed test"
)]

use crate::common;

use common::{category, ruleset, settings};
use serde_json::json;
use slopvac_diagrams::{label_word_reads, paragraph_splits, prose_analyses};
use slopvac_engine::{CORE_PACK, Engine, Input, diagram_rule_set, prose_finding_bytes};
use slopvac_model::{Finding, PackId};
use slopvac_parse::scan_work;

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

fn run() -> Run {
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
    Run {
        analyses,
        splits,
        built_bytes,
        findings,
    }
}

fn of_rule<'a>(run: &'a Run, rule: &str) -> Vec<&'a Finding> {
    run.findings
        .iter()
        .filter(|f| f.rule_id().as_str() == rule)
        .collect()
}

#[test]
fn a_paragraph_beside_many_fences_is_analysed_once() {
    let run = run();
    assert_eq!(run.analyses, 1, "{FENCES} fences share one paragraph");
}

/// The restatement quote reads the words of the paragraph. They are found once, with the
/// analysis, not again for each fence beside the paragraph.
#[test]
fn a_paragraph_beside_many_fences_is_split_into_words_once() {
    let run = run();
    assert_eq!(run.splits, 1, "{FENCES} fences share one paragraph");
}

/// A sentence that holds no word of [`LABELS`].
const FILLER: &str = "The team reviews each request and records the outcome for the operators. ";

/// The distinct words of the labels of [`LABELS`]: load, balancer, api, gateway, auth, service,
/// user and database.
const LABEL_WORDS: usize = 8;

/// Each fence beside one long paragraph finds the span its restatement quotes from its own
/// label words: the words it reads do not grow with the paragraph, even when the label words
/// sit in the middle of it.
#[test]
fn a_restatement_beside_many_fences_reads_only_its_label_words() {
    let paragraph = format!("{}{PARAGRAPH} {}", FILLER.repeat(20), FILLER.repeat(20));
    let source = format!(
        "{paragraph}\n\n{}",
        format!("```mermaid\n{LABELS}```\n\n").repeat(FENCES)
    );
    let before = label_word_reads();
    let findings = engine()
        .lint(&Input::markdown("a.md", &source))
        .unwrap()
        .findings;
    let reads = label_word_reads() - before;
    let quoted: Vec<&str> = findings
        .iter()
        .filter(|f| f.rule_id().as_str() == "core:diagram.prose-restates-labels")
        .map(Finding::matched_text)
        .collect();
    assert_eq!(quoted, [RESTATED]);
    assert_eq!(
        reads,
        FENCES * LABEL_WORDS,
        "{FENCES} fences share one paragraph"
    );
}

#[test]
fn a_restatement_of_a_shared_paragraph_is_reported_once() {
    let run = run();
    let found = of_rule(&run, "core:diagram.prose-restates-labels");
    assert_eq!(found.len(), 1);
    assert_eq!(found[0].matched_text(), RESTATED);
}

#[test]
fn a_meta_reference_in_a_shared_paragraph_is_reported_once() {
    let run = run();
    let found = of_rule(&run, "core:diagram.meta-reference");
    assert_eq!(found.len(), 1);
    assert_eq!(found[0].matched_text(), META);
}

#[test]
fn findings_retain_exactly_one_copy_of_the_paragraph() {
    let run = run();
    let retained: usize = run.findings.iter().map(|f| f.matched_text().len()).sum();
    assert_eq!(retained, RESTATED.len() + META.len());
}

#[test]
fn a_repeated_paragraph_finding_is_not_built_for_every_fence() {
    let run = run();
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

/// The labels of the first of two diagrams beside [`SHARED`].
const FIRST: &str =
    "flowchart TD\n  A[Load Balancer] --> B[API Gateway]\n  B --> C[Auth Service]\n";
/// The labels of the second diagram: they name a different part of [`SHARED`].
const SECOND: &str =
    "flowchart TD\n  A[User Database] --> B[Session Cache]\n  B --> C[Audit Log]\n";
/// One paragraph between the two diagrams.
const SHARED: &str = "Requests reach the load balancer first, which forwards each one to the API gateway, and the gateway asks the auth service to check the token. After that check passes, the user database returns the account record, the session cache keeps it warm, and the audit log records every access for later review by the operators.";
/// From the first word of a label of [`FIRST`] to its last one.
const FIRST_QUOTE: &str = "load balancer first, which forwards each one to the API gateway, and the gateway asks the auth service";
/// From the first word of a label of [`SECOND`] to its last one.
const SECOND_QUOTE: &str =
    "user database returns the account record, the session cache keeps it warm, and the audit log";

/// The matched texts of the restatement findings of `engine` for [`SHARED`] between a fence
/// of [`FIRST`] and a fence of [`SECOND`].
fn restatements_between_two_fences(engine: &Engine, rule: &str) -> Vec<String> {
    let source = format!("```mermaid\n{FIRST}```\n\n{SHARED}\n\n```mermaid\n{SECOND}```\n");
    engine
        .lint(&Input::markdown("a.md", &source))
        .unwrap()
        .findings
        .iter()
        .filter(|f| f.rule_id().as_str() == rule)
        .map(|f| f.matched_text().to_owned())
        .collect()
}

/// Two diagrams whose labels name disjoint parts of one paragraph quote different words of it,
/// but the restatement belongs to the paragraph: it is reported once, with the quote of the
/// first diagram in the document.
#[test]
fn a_paragraph_between_two_fences_with_different_labels_is_reported_once() {
    assert_eq!(
        restatements_between_two_fences(&engine(), "core:diagram.prose-restates-labels"),
        [FIRST_QUOTE]
    );
}

/// An engine whose one diagram rule, `core:diagram.r`, is the restatement check with
/// `allowlisted` on its allowlist.
fn restatement_only(allowlisted: &str) -> Engine {
    let rule = common::rule(
        "r",
        &json!({"kind": "structure", "check": "diagram-prose-restates-labels"}),
        &json!({"scope": "prose", "allowlist": [allowlisted]}),
    );
    Engine::new(
        vec![ruleset(vec![category("diagram", &[rule])])],
        settings(),
    )
    .unwrap()
}

/// The paragraph is reported once only by a finding that is reported: when the allowlist
/// drops the first diagram's quote, the second diagram's different quote is still reported.
#[test]
fn an_allowlisted_first_quote_does_not_hide_the_second_diagrams_quote() {
    assert_eq!(
        restatements_between_two_fences(&restatement_only(FIRST_QUOTE), "core:diagram.r"),
        [SECOND_QUOTE]
    );
}

/// A hit the allowlist drops builds no matched text: an allowlisted paragraph beside
/// [`FENCES`] fences is not copied once for each fence it is checked against.
#[test]
fn an_allowlisted_paragraph_beside_many_fences_builds_no_finding_text() {
    let source = document();
    let built_before = prose_finding_bytes();
    let findings = restatement_only(PARAGRAPH)
        .lint(&Input::markdown("a.md", &source))
        .unwrap()
        .findings;
    assert_eq!(
        (findings.len(), prose_finding_bytes() - built_before),
        (0, 0)
    );
}

/// The projection work that [`FENCES`] fences add to a lint of one paragraph that opens with
/// `prefix` sentences of [`FILLER`], in a document that starts with `head`, and the findings
/// of the lint with the fences.
fn fence_scan_work(engine: &Engine, head: &str, prefix: usize) -> (usize, usize) {
    let paragraph = format!("{head}{}{PARAGRAPH}\n\n", FILLER.repeat(prefix));
    let fenced = format!(
        "{paragraph}{}",
        format!("```mermaid\n{LABELS}```\n\n").repeat(FENCES)
    );
    let lint = |source: &str| {
        let before = scan_work();
        let findings = engine
            .lint(&Input::markdown("a.md", source))
            .unwrap()
            .findings
            .len();
        (scan_work() - before, findings)
    };
    let (alone, _) = lint(&paragraph);
    let (with_fences, findings) = lint(&fenced);
    (with_fences - alone, findings)
}

/// Doubling the text before the hit must not cost a scan of it for each fence: the work it
/// adds stays within a few reads of the added bytes, however many fences there are.
fn assert_fences_do_not_rescan_the_prefix(engine: &Engine, head: &str) {
    const PREFIX: usize = 100;
    let (short, short_findings) = fence_scan_work(engine, head, PREFIX);
    let (long, long_findings) = fence_scan_work(engine, head, 2 * PREFIX);
    assert_eq!((short_findings, long_findings), (0, 0));
    let added = long.saturating_sub(short);
    assert!(
        added <= 4 * PREFIX * FILLER.len(),
        "{FENCES} fences read {added} more for {} more bytes",
        PREFIX * FILLER.len()
    );
}

/// An allowlisted hit is dropped before it is mapped to the source.
#[test]
fn an_allowlisted_hit_beside_many_fences_does_not_rescan_its_paragraph() {
    assert_fences_do_not_rescan_the_prefix(&restatement_only(PARAGRAPH), "");
}

/// A hit that a filter drops after it is mapped, here a directive, is mapped through the
/// index of its paragraph, not by a scan from the start of the paragraph.
#[test]
fn a_suppressed_hit_beside_many_fences_does_not_rescan_its_paragraph() {
    assert_fences_do_not_rescan_the_prefix(
        &restatement_only("unrelated phrase"),
        "<!-- slopvac-disable -->\n\n",
    );
}

/// The work one lint did, as the counters of the thread that ran it report it.
#[derive(Debug, PartialEq, Eq)]
struct Work {
    analyses: usize,
    splits: usize,
    label_word_reads: usize,
    built_bytes: usize,
}

fn counted() -> Work {
    Work {
        analyses: prose_analyses(),
        splits: paragraph_splits(),
        label_word_reads: label_word_reads(),
        built_bytes: prose_finding_bytes(),
    }
}

/// The counted work of one lint of `source` on this thread.
fn work_of(engine: &Engine, source: &str) -> Work {
    let before = counted();
    engine.lint(&Input::markdown("a.md", source)).unwrap();
    let after = counted();
    Work {
        analyses: after.analyses - before.analyses,
        splits: after.splits - before.splits,
        label_word_reads: after.label_word_reads - before.label_word_reads,
        built_bytes: after.built_bytes - before.built_bytes,
    }
}

/// A test reads the work of its own lint: diagram work that another test runs on another
/// thread meanwhile, as libtest does by default, does not add to the counts it reads. The
/// other thread finishes its lint between the two reads, so a shared count would show it.
#[test]
fn the_counts_hold_only_the_work_of_this_thread() {
    let engine = engine();
    let source = document();
    let alone = work_of(&engine, &source);
    let before = counted();
    std::thread::scope(|scope| {
        scope
            .spawn(|| engine.lint(&Input::markdown("b.md", &source)).unwrap())
            .join()
            .unwrap();
    });
    engine.lint(&Input::markdown("a.md", &source)).unwrap();
    let after = counted();
    let beside_other_thread = Work {
        analyses: after.analyses - before.analyses,
        splits: after.splits - before.splits,
        label_word_reads: after.label_word_reads - before.label_word_reads,
        built_bytes: after.built_bytes - before.built_bytes,
    };
    assert_eq!(beside_other_thread, alone);
    assert_eq!((alone.analyses, alone.splits), (1, 1));
}
