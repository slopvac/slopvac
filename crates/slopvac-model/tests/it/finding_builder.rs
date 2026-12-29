//! `Finding::new` and its `with_*` methods: the origin/fix exclusion and the serde round trip.
#![allow(clippy::unwrap_used, reason = "test code: a panic is a failed test")]

use serde_json::json;
use slopvac_model::{
    AiSignal, CategoryName, ContextTag, Contexts, Edit, Extent, Finding, FindingError, Fix,
    LineCol, NonEmptyString, Origin, PluginId, RuleId, RuleProvenance, Severity, Span,
};

fn base() -> Finding {
    Finding::new(
        RuleId::new("core:x.y").unwrap(),
        PluginId::new("core").unwrap(),
        CategoryName::new("orwell").unwrap(),
        Severity::Warning,
        NonEmptyString::new("m").unwrap(),
        LineCol::new(1, 1).unwrap(),
        AiSignal::Weak,
    )
}

fn fix() -> Fix {
    Fix::new(vec![Edit {
        span: Span::new(0, 4).unwrap(),
        text: "t".into(),
    }])
    .unwrap()
}

fn origin() -> Origin {
    serde_json::from_value(json!({
        "locator": "xl/worksheets/sheet1.xml#B4",
        "label": "Sheet1!B4",
        "segment": "s0004",
        "range": {"start": 0, "end": 4}
    }))
    .unwrap()
}

#[test]
fn a_fix_on_a_finding_with_an_origin_is_rejected() {
    let with_origin = base().with_origin(Some(origin())).unwrap();
    assert_eq!(
        with_origin.with_fix(Some(fix())),
        Err(FindingError::OriginWithFix)
    );
}

#[test]
fn an_origin_on_a_finding_with_a_fix_is_rejected() {
    let with_fix = base().with_fix(Some(fix())).unwrap();
    assert_eq!(
        with_fix.with_origin(Some(origin())),
        Err(FindingError::OriginWithFix)
    );
}

#[test]
fn a_built_finding_round_trips_through_serde_unchanged() {
    let finding = base()
        .with_extent(Some(Extent {
            span: Span::new(0, 4).unwrap(),
            end: LineCol::new(1, 5).unwrap(),
        }))
        .with_contexts(Contexts::new(vec![ContextTag::new("prose").unwrap()]).unwrap())
        .with_matched_text("text")
        .with_provenance(Some(RuleProvenance {
            plugin: PluginId::new("core").unwrap(),
            version: None,
            source: None,
        }))
        .with_fix(Some(fix()))
        .unwrap();
    let value = serde_json::to_value(&finding).unwrap();
    assert_eq!(
        value,
        json!({
            "rule_id": "core:x.y",
            "plugin": "core",
            "category": "orwell",
            "severity": "warning",
            "message": "m",
            "span": {"start": 0, "end": 4},
            "line": 1,
            "column": 1,
            "end_line": 1,
            "end_column": 5,
            "contexts": ["prose"],
            "ai_signal": "weak",
            "matched_text": "text",
            "fix": {"edits": [{"span": {"start": 0, "end": 4}, "text": "t"}]},
            "provenance": {"plugin": "core"}
        })
    );
    assert_eq!(serde_json::from_value::<Finding>(value).unwrap(), finding);
}

#[test]
fn accessors_read_what_the_builder_set() {
    let finding = base().with_matched_text("text");
    assert_eq!(finding.rule_id().as_str(), "core:x.y");
    assert_eq!(finding.severity(), Severity::Warning);
    assert_eq!(finding.start(), LineCol::new(1, 1).unwrap());
    assert_eq!(finding.ai_signal(), AiSignal::Weak);
    assert_eq!(finding.matched_text(), "text");
    assert_eq!(finding.extent(), None);
    assert_eq!((finding.fix(), finding.origin()), (None, None));
}
