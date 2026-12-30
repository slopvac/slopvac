//! Deciding whether inline code hides a restatement does work that grows with the logarithm of
//! the code spans in the document, not with their number.
//!
//! A restatement hit covers a whole paragraph, and each one asks whether it lies inside inline
//! code. The test counts the code spans compared (`test-counters`) rather than timing the lint,
//! so a loaded runner cannot make it fail. The counter is per thread and the test reads a
//! difference, so no other test changes it.
#![allow(
    clippy::expect_used,
    clippy::panic,
    clippy::unwrap_used,
    reason = "test code: a panic is a failed test"
)]

use crate::common;

use common::{category, ruleset, settings};
use slopvac_engine::{CORE_PLUGIN, Engine, Input, diagram_rule_set, inline_code_probes};
use slopvac_model::PluginId;

const LABELS: &str = "flowchart TD\n  A[Load Balancer] --> B[API Gateway]\n  B --> C[Auth Service]\n  C --> D[User Database]\n";

/// A paragraph of more than 40 words that names every label, with `CODE_SPANS` code spans.
const PARAGRAPH: &str = "Requests reach the load balancer first, through `port`. The balancer forwards each request to the API gateway, which reads `route`. The gateway asks the auth service to check the `token`, and then the user database returns the `account` record for that user. Responses travel back through the same path to the `client` over the network connection.";

const CODE_SPANS: usize = 5;

/// `paragraphs` restating paragraphs, each before a fence of its own.
fn document(paragraphs: usize) -> String {
    format!("{PARAGRAPH}\n\n```mermaid\n{LABELS}```\n\n").repeat(paragraphs)
}

fn engine() -> Engine {
    let plugin = diagram_rule_set(&PluginId::new(CORE_PLUGIN).unwrap()).unwrap();
    Engine::new(
        vec![ruleset(vec![category("cat", &[])]), plugin],
        settings(),
    )
    .unwrap()
}

#[test]
fn nightly_each_restatement_compares_a_logarithmic_number_of_code_spans() {
    let engine = engine();
    for paragraphs in [100, 200, 400] {
        let source = document(paragraphs);
        let before = inline_code_probes();
        let findings = engine
            .lint(&Input::markdown("a.md", &source))
            .unwrap()
            .findings;
        let probes = inline_code_probes() - before;
        let restated = findings
            .iter()
            .filter(|f| f.rule_id().as_str() == "core:diagram.prose-restates-labels")
            .count();
        assert_eq!(restated, paragraphs, "every paragraph restates the labels");
        assert_eq!(findings.len(), paragraphs, "no other rule fires");
        // A binary search over the spans takes at most one more comparison than the bits of
        // their count. A scan of every span would take thousands per paragraph here.
        let spans = paragraphs * CODE_SPANS;
        let per_hit = spans.bit_width() + 1;
        let limit = paragraphs * per_hit as usize;
        // Every finding passes through `hides`, so a bypass of it would compare nothing.
        assert!(probes > 0, "{paragraphs} paragraphs: no span was compared");
        assert!(
            probes <= limit,
            "{paragraphs} paragraphs, {spans} code spans: {probes} spans compared, limit {limit}"
        );
    }
}
