//! Every output format against the shared position vectors and injection cases.
#![allow(
    clippy::expect_used,
    clippy::unwrap_used,
    reason = "test code: a panic is a failed test"
)]

use serde_json::{Value, json};
use slopvac_model::{
    AiSignal, CategoryName, ContextTag, Contexts, Extent, Finding, LineCol, NonEmptyString,
    PluginId, Report, RuleId, RuleProvenance, Severity, Span,
};
use slopvac_report::{Format, NoSources, RenderError, Sources, render};
use std::collections::HashMap;

const ROOT: &str = concat!(env!("CARGO_MANIFEST_DIR"), "/../../schemas/v3");

fn read(path: &str) -> Value {
    serde_json::from_str(&std::fs::read_to_string(format!("{ROOT}/{path}")).unwrap()).unwrap()
}

fn num(v: &Value) -> u64 {
    v.as_u64().unwrap()
}

/// A one-document report with one finding covering `span`.
fn report_for(span: Option<(u64, u64)>, coords: [u64; 4], message: &str) -> Report {
    let mut base = read("conformance/lint-report/valid/multi-document.json");
    let mut doc = base["documents"][0].clone();
    doc["path"] = json!("t.txt");
    let mut finding = json!({
        "rule_id": "core:test.rule", "plugin": "core", "category": "orwell",
        "severity": "warning", "message": message, "line": coords[0], "column": coords[1],
        "contexts": ["prose"], "ai_signal": "none", "matched_text": "x",
        "provenance": {"plugin": "core", "version": "3.0.0"},
    });
    if let Some((start, end)) = span {
        finding["span"] = json!({"start": start, "end": end});
        finding["end_line"] = json!(coords[2]);
        finding["end_column"] = json!(coords[3]);
    }
    doc["findings"] = json!([finding]);
    doc["unchecked"] = json!([]);
    doc["gate"] = json!({"passed": true, "reasons": []});
    base["documents"] = json!([doc]);
    serde_json::from_value(base).unwrap()
}

/// Give the report's one finding the fix that `fix` decodes to.
fn set_fix(report: &mut Report, fix: Value) {
    let finding = &mut report.documents[0].findings[0];
    *finding = finding
        .clone()
        .with_fix(Some(serde_json::from_value(fix).unwrap()))
        .unwrap();
}

fn out(format: Format, report: &Report, text: &str) -> String {
    let sources: HashMap<String, String> = HashMap::from([("t.txt".into(), text.into())]);
    render(format, report, &sources).unwrap()
}

/// The first line of rdjsonl output: the finding. The fixture's root notice follows it.
fn first_line(rdjsonl: &str) -> &str {
    rdjsonl.lines().next().unwrap()
}

#[test]
fn spans_render_as_the_vectors_say() {
    let v = read("conformance/positions/vectors.json");
    let spans = v["spans"].as_array().unwrap();
    assert!(spans.len() >= 15);
    for case in spans {
        let id = case["id"].as_str().unwrap();
        let text = v["documents"][case["document"].as_str().unwrap()]["text"]
            .as_str()
            .unwrap();
        let f = &case["formats"];
        let (s, e) = (&case["start"], &case["end"]);
        let coords = [
            num(&s["line"]),
            num(&s["utf32"]),
            num(&e["line"]),
            num(&e["utf32"]),
        ];
        let span = (num(&case["span"]["start"]), num(&case["span"]["end"]));
        let report = report_for(Some(span), coords, "msg");
        let (line, col) = (coords[0], coords[1]);

        let sarif: Value = serde_json::from_str(&out(Format::Sarif, &report, text)).unwrap();
        assert_eq!(sarif["runs"][0]["columnKind"], "utf16CodeUnits", "{id}");
        let region = &sarif["runs"][0]["results"][0]["locations"][0]["physicalLocation"]["region"];
        assert_eq!(region, &f["sarif"], "sarif {id}");

        let rd: Value =
            serde_json::from_str(first_line(&out(Format::Rdjsonl, &report, text))).unwrap();
        let range = &rd["location"]["range"];
        assert_eq!(range["start"], f["rdjsonl"]["start"], "rdjsonl start {id}");
        assert_eq!(range["end"], f["rdjsonl"]["end"], "rdjsonl end {id}");

        let cc: Value = serde_json::from_str(&out(Format::CodeClimate, &report, text)).unwrap();
        let loc = &cc[0]["location"];
        assert_eq!(
            loc["lines"], f["codeclimate"]["lines"],
            "codeclimate lines {id}"
        );
        assert!(
            loc.get("positions").is_none(),
            "codeclimate emits lines only {id}"
        );
        assert!(f["codeclimate"].get("positions").is_none(), "{id}");

        let checkstyle = out(Format::Checkstyle, &report, text);
        assert!(
            checkstyle.contains(&format!("line=\"{line}\" column=\"{col}\"")),
            "checkstyle {id}"
        );
        assert_eq!(
            f["checkstyle"],
            json!({"line": line, "column": col}),
            "{id}"
        );
        assert!(
            out(Format::Junit, &report, text)
                .contains(&format!("name=\"core:test.rule {line}:{col}\"")),
            "junit {id}"
        );
        assert!(
            out(Format::Github, &report, text)
                .contains(&format!("file=t.txt,line={line},col={col},")),
            "github {id}"
        );
        let want = format!("t.txt:{line}:{col} warning core:test.rule msg");
        assert!(
            out(Format::Text, &report, text).contains(&want),
            "text {id}"
        );
        assert!(
            out(Format::Markdown, &report, text).contains(&format!("| {line}:{col} |")),
            "markdown {id}"
        );
        assert!(
            out(Format::Html, &report, text).contains(&format!("<td>{line}:{col}</td>")),
            "html {id}"
        );
        assert_eq!(f["text"], format!("{line}:{col}"), "{id}");
    }
}

#[test]
fn formats_without_byte_columns_work_without_source_text() {
    let report = report_for(Some((0, 3)), [1, 1, 1, 4], "msg");
    for format in [
        Format::Text,
        Format::Json,
        Format::Github,
        Format::Junit,
        Format::Checkstyle,
        Format::Markdown,
        Format::Html,
    ] {
        render(format, &report, &NoSources).unwrap_or_else(|e| panic!("{}: {e}", format.name()));
    }
    for format in [Format::Sarif, Format::Rdjsonl, Format::CodeClimate] {
        let err = render(format, &report, &NoSources).unwrap_err();
        assert!(
            matches!(err, RenderError::MissingSource { .. }),
            "{}",
            format.name()
        );
    }
}

#[test]
fn findings_without_a_span_need_no_source_anywhere() {
    let report = report_for(None, [3, 7, 0, 0], "doc-wide");
    for format in Format::ALL {
        render(format, &report, &NoSources).unwrap_or_else(|e| panic!("{}: {e}", format.name()));
    }
    let sarif: Value =
        serde_json::from_str(&render(Format::Sarif, &report, &NoSources).unwrap()).unwrap();
    let region = &sarif["runs"][0]["results"][0]["locations"][0]["physicalLocation"]["region"];
    assert_eq!(region, &json!({"startLine": 3}));
}

#[test]
fn a_span_past_the_text_is_a_position_error() {
    let report = report_for(Some((0, 99)), [1, 1, 1, 2], "msg");
    let sources: HashMap<String, String> = HashMap::from([("t.txt".into(), "abc".into())]);
    let err = render(Format::Sarif, &report, &sources).unwrap_err();
    assert!(matches!(err, RenderError::Position { .. }), "{err}");
    let source = std::error::Error::source(&err).expect("the position error stays the source");
    assert_eq!(err.to_string(), format!("t.txt: {source}"));
}

#[test]
fn render_errors_have_stable_codes() {
    use slopvac_messages::Catalog as _;
    let report = report_for(Some((0, 3)), [1, 1, 1, 4], "msg");
    let err = render(Format::Sarif, &report, &NoSources).unwrap_err();
    assert_eq!(err.code(), "render-missing-source");
    assert_eq!(err.to_string(), "sarif output needs the text of t.txt");
}

#[test]
fn hostile_messages_stay_inert_in_markup_formats() {
    let nasty = "<script>alert(1)</script> & \"q\" | `x` \u{1}";
    let report = report_for(Some((0, 1)), [1, 1, 1, 2], nasty);
    for format in [Format::Html, Format::Junit, Format::Checkstyle] {
        let rendered = out(format, &report, "a");
        assert!(!rendered.contains("<script>"), "{}", format.name());
        assert!(!rendered.contains('\u{1}'), "{}", format.name());
    }
    let md = out(Format::Markdown, &report, "a");
    assert!(!md.contains("<script>") && md.contains("\\|"));
}

#[test]
fn github_annotations_escape_newlines() {
    let report = report_for(Some((0, 1)), [1, 1, 1, 2], "a\nb::c");
    let rendered = out(Format::Github, &report, "a");
    assert_eq!(rendered.lines().count(), 1);
    // `::` is escaped so message text cannot start a workflow command.
    assert!(rendered.contains("a%0Ab%3A%3Ac"));
}

#[test]
fn sarif_carries_fix_regions_in_utf16() {
    let mut report = report_for(Some((1, 5)), [1, 2, 1, 3], "msg");
    set_fix(
        &mut report,
        json!({"edits": [{"span": {"start": 1, "end": 5}, "text": "X"}]}),
    );
    let sarif: Value = serde_json::from_str(&out(Format::Sarif, &report, "a\u{1F600}b\n")).unwrap();
    let rep = &sarif["runs"][0]["results"][0]["fixes"][0]["artifactChanges"][0]["replacements"][0];
    assert_eq!(
        rep["deletedRegion"],
        json!({"startLine": 1, "startColumn": 2, "endLine": 1, "endColumn": 4})
    );
    assert_eq!(rep["insertedContent"]["text"], "X");
}

#[test]
fn rdjsonl_suggestions_use_byte_columns() {
    let mut report = report_for(Some((1, 5)), [1, 2, 1, 3], "msg");
    set_fix(
        &mut report,
        json!({"edits": [{"span": {"start": 1, "end": 5}, "text": "X"}]}),
    );
    let rd: Value =
        serde_json::from_str(first_line(&out(Format::Rdjsonl, &report, "a\u{1F600}b\n"))).unwrap();
    assert_eq!(
        rd["suggestions"][0]["range"],
        json!({"start": {"line": 1, "column": 2}, "end": {"line": 1, "column": 6}})
    );
}

#[test]
fn every_format_name_round_trips() {
    for format in Format::ALL {
        assert_eq!(Format::from_name(format.name()), Some(format));
    }
    assert_eq!(Format::from_name("xml"), None);
}

#[test]
fn outputs_end_with_one_newline() {
    let report = report_for(Some((0, 1)), [1, 1, 1, 2], "m");
    for format in Format::ALL {
        let rendered = out(format, &report, "a");
        assert!(
            rendered.ends_with('\n') && !rendered.ends_with("\n\n"),
            "{}",
            format.name()
        );
    }
    let _: &dyn Sources = &NoSources;
}

fn sarif_validator() -> jsonschema::Validator {
    let schema: Value =
        serde_json::from_str(include_str!("../fixtures/sarif-schema-2.1.0.json")).unwrap();
    jsonschema::draft4::new(&schema).expect("official SARIF schema compiles")
}

/// A one-document report whose one finding is built in code, so no fixture text carries the
/// plugin key through deserialization: the renderers alone decide which key the output names.
fn typed_report() -> Report {
    let mut base = read("conformance/lint-report/valid/multi-document.json");
    let mut doc = base["documents"][0].clone();
    doc["path"] = json!("t.txt");
    doc["findings"] = json!([]);
    doc["unchecked"] = json!([]);
    doc["gate"] = json!({"passed": true, "reasons": []});
    base["documents"] = json!([doc]);
    let mut report: Report = serde_json::from_value(base).unwrap();
    let core = PluginId::new("core").unwrap();
    report.documents[0].findings.push(
        Finding::new(
            RuleId::new("core:test.rule").unwrap(),
            core.clone(),
            CategoryName::new("orwell").unwrap(),
            Severity::Warning,
            NonEmptyString::new("msg").unwrap(),
            LineCol::new(1, 1).unwrap(),
            AiSignal::None,
        )
        .with_extent(Some(Extent {
            span: Span::new(0, 1).unwrap(),
            end: LineCol::new(1, 2).unwrap(),
        }))
        .with_contexts(Contexts::new(vec![ContextTag::new("prose").unwrap()]).unwrap())
        .with_matched_text("x")
        .with_provenance(Some(RuleProvenance {
            plugin: core,
            version: Some("3.0.0".into()),
            source: None,
        })),
    );
    report
}

/// A json finding and its provenance name their plugin under the key `plugin`, never under
/// the retired key `plugin`.
#[test]
fn json_names_the_plugin_under_the_key_plugin() {
    let json: Value = serde_json::from_str(&out(Format::Json, &typed_report(), "x")).unwrap();
    let finding = &json["documents"][0]["findings"][0];
    assert_eq!(finding["plugin"], "core", "{finding}");
    assert_eq!(finding["provenance"]["plugin"], "core", "{finding}");
    assert!(finding.get("pack").is_none(), "{finding}");
    assert!(finding["provenance"].get("pack").is_none(), "{finding}");
}

/// The SARIF rule properties name the rule's plugin under the key `plugin`, never under the
/// retired key `plugin`.
#[test]
fn sarif_rule_properties_name_the_plugin_under_the_key_plugin() {
    let sarif: Value = serde_json::from_str(&out(Format::Sarif, &typed_report(), "x")).unwrap();
    let properties = &sarif["runs"][0]["tool"]["driver"]["rules"][0]["properties"];
    assert_eq!(properties["plugin"], "core", "{properties}");
    assert!(properties.get("pack").is_none(), "{properties}");
}

#[test]
fn sarif_output_validates_against_the_official_schema() {
    let validator = sarif_validator();
    let v = read("conformance/positions/vectors.json");
    for case in v["spans"].as_array().unwrap() {
        let text = v["documents"][case["document"].as_str().unwrap()]["text"]
            .as_str()
            .unwrap();
        let (s, e) = (&case["start"], &case["end"]);
        let coords = [
            num(&s["line"]),
            num(&s["utf32"]),
            num(&e["line"]),
            num(&e["utf32"]),
        ];
        let span = (num(&case["span"]["start"]), num(&case["span"]["end"]));
        let mut report = report_for(Some(span), coords, "msg");
        set_fix(
            &mut report,
            json!({"edits": [{"span": {"start": span.0, "end": span.1}, "text": "X"}]}),
        );
        let sarif: Value = serde_json::from_str(&out(Format::Sarif, &report, text)).unwrap();
        let errors: Vec<String> = validator
            .iter_errors(&sarif)
            .map(|e| e.to_string())
            .collect();
        assert!(errors.is_empty(), "{}: {errors:?}", case["id"]);
    }
}

#[test]
fn sarif_with_notices_and_no_findings_validates() {
    let report: Report =
        serde_json::from_value(read("conformance/lint-report/valid/multi-document.json")).unwrap();
    let mut report = report;
    for doc in &mut report.documents {
        doc.findings.clear();
    }
    let sarif: Value =
        serde_json::from_str(&render(Format::Sarif, &report, &NoSources).unwrap()).unwrap();
    assert!(sarif_validator().is_valid(&sarif));
    let notes = &sarif["runs"][0]["invocations"][0]["toolExecutionNotifications"];
    assert!(notes.as_array().unwrap().len() >= 2);
}

/// Hostile text per control family: ESC+CSI, OSC ended by BEL, C1 CSI and C1 NEL.
/// The text renderer emits no colour of its own, so there is no colour-on case.
#[rstest::rstest]
#[case::csi("a\u{1b}[2Jb")]
#[case::osc_bel("a\u{1b}]0;title\u{7}b")]
#[case::c1_csi("a\u{9b}2Jb")]
#[case::c1_nel_and_cr("a\u{85}b\rc")]
fn text_output_has_no_raw_terminal_controls(#[case] hostile: &str) {
    let report = report_for(Some((0, 1)), [1, 1, 1, 2], hostile);
    let mut value = serde_json::to_value(&report).unwrap();
    value["documents"][0]["path"] = json!(format!("{hostile}.md"));
    value["documents"][0]["unchecked"] =
        json!([{"code": "x-skipped", "level": "warning", "message": hostile, "path": "t.txt"}]);
    value["documents"][0]["gate"] = json!({"passed": false, "reasons": [hostile]});
    value["notices"] = json!([{"code": "n-code", "level": "info", "message": hostile}]);
    let report: Report = serde_json::from_value(value).unwrap();
    let sources: HashMap<String, String> = HashMap::from([(format!("{hostile}.md"), "a".into())]);

    let rendered = render(Format::Text, &report, &sources).unwrap();

    let raw: Vec<char> = rendered
        .chars()
        .filter(|c| c.is_control() && *c != '\n')
        .collect();
    assert!(raw.is_empty(), "raw controls {raw:?} in {rendered:?}");
    assert!(rendered.contains("\\u{"), "escaped visibly: {rendered:?}");
}

/// Plugin-origin text reaches every JSON-document format as `\uXXXX` escapes, the same ones
/// the JSON report uses, and reads back exactly.
#[rstest::rstest]
#[case::json(Format::Json)]
#[case::sarif(Format::Sarif)]
fn json_formats_escape_bidi_and_control_text_the_same_way(#[case] format: Format) {
    let hostile = "a\u{202e}b\u{2066}c\u{200f}d\u{7}e\u{85}f\u{9b}g";
    let mut value = serde_json::to_value(report_for(Some((0, 1)), [1, 1, 1, 2], hostile)).unwrap();
    let finding = &mut value["documents"][0]["findings"][0];
    finding["rule_id"] = json!("acme:sample.rule");
    finding["plugin"] = json!("acme");
    finding["category"] = json!("acme-style");
    finding["provenance"] = json!({"plugin": "acme", "version": "1.2.3"});
    let report: Report = serde_json::from_value(value).unwrap();
    assert_eq!(report.documents[0].findings[0].rule_id().plugin(), "acme");
    let rendered = out(format, &report, "a");
    for c in hostile.chars().filter(|c| !c.is_ascii_alphabetic()) {
        assert!(
            !rendered.contains(c),
            "{:?} survived in {}",
            c,
            format.name()
        );
    }
    assert!(rendered.contains("\\u202e"), "{rendered}");
    let parsed: Value = serde_json::from_str(&rendered).unwrap();
    let pointer = match format {
        Format::Sarif => "/runs/0/results/0/message/text",
        _ => "/documents/0/findings/0/message",
    };
    assert_eq!(parsed.pointer(pointer), Some(&json!(hostile)), "{rendered}");
}

/// A finding path and a notice path reach rdjsonl as `\u202e` escapes and read back exactly.
#[test]
fn rdjsonl_escapes_bidi_controls_in_finding_and_notice_paths() {
    let name = "a\u{202e}b.md";
    let mut report = report_for(Some((0, 1)), [1, 1, 1, 2], "m");
    report.documents[0].path = name.to_owned().try_into().unwrap();
    let mut value = serde_json::to_value(&report).unwrap();
    value["notices"] = json!([{"code": "n-code", "level": "info", "message": "m", "path": name}]);
    let report: Report = serde_json::from_value(value).unwrap();
    let sources: HashMap<String, String> = HashMap::from([(name.to_owned(), "a".into())]);
    let rendered = render(Format::Rdjsonl, &report, &sources).unwrap();
    assert!(
        rendered.contains("\\u202e") && !rendered.contains('\u{202e}'),
        "{rendered}"
    );
    let paths: Vec<Value> = rendered
        .lines()
        .map(|l| serde_json::from_str::<Value>(l).unwrap()["location"]["path"].clone())
        .collect();
    assert_eq!(paths, [json!(name), json!(name)], "{rendered}");
}

#[rstest::rstest]
#[case::csi("\u{1b}[31mred")]
#[case::osc_bel("\u{1b}]0;title\u{7}x")]
#[case::c1_csi("\u{9b}31mred")]
#[case::c1_nel_cr("a\u{85}b\rc")]
#[case::bidi_override("a\u{202e}b")]
fn github_annotations_neutralise_controls_in_path_and_message(#[case] hostile: &str) {
    let mut report = report_for(Some((0, 1)), [3, 4, 3, 5], hostile);
    report.documents[0].path = format!("dir/{hostile}.txt").try_into().unwrap();
    let rendered = out(Format::Github, &report, "a");

    let raw: Vec<char> = rendered
        .chars()
        .filter(|c| (c.is_control() && *c != '\n') || ('\u{202a}'..='\u{202e}').contains(c))
        .collect();
    assert!(raw.is_empty(), "raw controls {raw:?} in {rendered:?}");
    assert_eq!(rendered.lines().count(), 1, "{rendered:?}");
    let line = rendered.trim_end_matches('\n');
    assert!(
        line.starts_with("::warning file=dir/") && line.contains(",line=3,col=4,title="),
        "{line:?}"
    );
    assert_eq!(line.matches("::").count(), 2, "{line:?}");
}

/// The column of a finding with no span, per format (positions.md, "A finding without a span").
/// `Some(1)` is the file-level column 1; `None` is a format that omits the column.
mod spanless_column {
    use super::*;
    use rstest::rstest;

    fn rendered(format: Format) -> String {
        out(format, &report_for(None, [3, 1, 0, 0], "m"), "a\nb\nc\n")
    }

    #[rstest]
    #[case::text(Format::Text, "t.txt:3:1 ")]
    #[case::github(Format::Github, "line=3,col=1")]
    #[case::junit(Format::Junit, "3:1")]
    #[case::checkstyle(Format::Checkstyle, "line=\"3\" column=\"1\"")]
    fn a_format_that_needs_a_column_gives_column_one(#[case] format: Format, #[case] want: &str) {
        let got = rendered(format);
        assert!(got.contains(want), "{format:?}: {got}");
    }

    #[test]
    fn json_gives_column_one_and_no_span() {
        let v: Value = serde_json::from_str(&rendered(Format::Json)).unwrap();
        let f = &v["documents"][0]["findings"][0];
        assert_eq!(
            (f["line"].as_u64(), f["column"].as_u64()),
            (Some(3), Some(1))
        );
        for key in ["span", "end_line", "end_column"] {
            assert!(f.get(key).is_none(), "{key} present");
        }
    }

    // The sarif and rdjsonl shapes are pinned by exact asserts in `tests/conformance.rs`.

    #[test]
    fn codeclimate_has_no_column_field() {
        let v: Value = serde_json::from_str(&rendered(Format::CodeClimate)).unwrap();
        let loc = &v[0]["location"];
        assert_eq!(loc["lines"], json!({"begin": 3, "end": 3}));
        assert!(!loc.to_string().contains("column"), "{loc}");
    }
}
