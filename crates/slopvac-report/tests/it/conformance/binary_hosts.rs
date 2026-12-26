//! Binary-host conformance: a container with two segments in every format
//! (positions.md, Binary hosts; lint-report.md, Finding origin and Root notices).

use std::collections::HashSet;

use crate::common::{CONTAINER, CONTAINER_FORM, S1, S2, S2_FORM, binary_host_report};
use jsonschema::Registry;
use rstest::rstest;
use scraper::{Html, Selector};
use serde_json::{Value, json};
use slopvac_model::{AiRegisterSummary, Report};
use slopvac_report::{Format, NoSources, render};

const ROOT: &str = concat!(env!("CARGO_MANIFEST_DIR"), "/../../schemas/v3");
const NOTICE: &str =
    "the part word/embeddings/chart1.xml holds content that no extractor reads, so it was skipped";

/// The text forms of the three findings, in report order.
fn forms() -> [String; 3] {
    [
        format!("{CONTAINER_FORM}!{S1}:1:7"),
        format!("{CONTAINER_FORM}!{S2_FORM}:1:7"),
        format!("{CONTAINER_FORM}!{S2_FORM}:2:3"),
    ]
}

/// The binary-host document alone, with its root notice. No source text exists for it.
fn report() -> Report {
    let mut r = binary_host_report();
    r.documents.retain(|d| d.path.as_str() == CONTAINER);
    r.notices.retain(|n| n.path.as_deref() == Some(CONTAINER));
    r
}

fn out(format: Format) -> String {
    render(format, &report(), &NoSources).unwrap_or_else(|e| panic!("{}: {e}", format.name()))
}

fn read(path: &str) -> Value {
    serde_json::from_str(&std::fs::read_to_string(path).unwrap()).unwrap()
}

fn fixture(name: &str) -> Value {
    read(&format!(
        "{}/tests/fixtures/{name}",
        env!("CARGO_MANIFEST_DIR")
    ))
}

fn assert_valid(validator: &jsonschema::Validator, instance: &Value, what: &str) {
    let errors: Vec<String> = validator
        .iter_errors(instance)
        .map(|e| format!("{e} at {}", e.instance_path()))
        .collect();
    assert!(errors.is_empty(), "{what}: {errors:?}");
}

fn decode(s: &str) -> String {
    let b = s.as_bytes();
    let mut out = Vec::new();
    let mut i = 0;
    while i < b.len() {
        if b[i] == b'%' {
            out.push(u8::from_str_radix(&s[i + 1..i + 3], 16).unwrap());
            i += 3;
        } else {
            out.push(b[i]);
            i += 1;
        }
    }
    String::from_utf8(out).unwrap()
}

/// Read a text form the way positions.md says: line and column from the right, then the
/// first `!` splits path from locator, then both decode.
fn parse_form(form: &str) -> (String, String, usize, usize) {
    let (rest, col) = form.rsplit_once(':').unwrap();
    let (rest, line) = rest.rsplit_once(':').unwrap();
    let (path, locator) = rest.split_once('!').unwrap();
    (
        decode(path),
        decode(locator),
        line.parse().unwrap(),
        col.parse().unwrap(),
    )
}

#[test]
fn the_text_form_reads_back_to_the_container_and_the_locator() {
    let [a, b, c] = forms();
    assert_eq!(parse_form(&a), (CONTAINER.into(), S1.into(), 1, 7));
    assert_eq!(parse_form(&b), (CONTAINER.into(), S2.into(), 1, 7));
    assert_eq!(parse_form(&c), (CONTAINER.into(), S2.into(), 2, 3));
}

#[test]
fn text_prints_the_text_form_and_the_notice() {
    let text = out(Format::Text);
    let [a, b, c] = forms();
    let want = [
        format!("{a} warning core:orwell.not-un Replace it."),
        format!("{b} warning core:orwell.not-un Replace it."),
        format!("{c} suggestion core:prose-inflation.slop-lexicon Consider it."),
    ];
    let lines: Vec<&str> = text.lines().collect();
    // The lead of the run and of the document come first, two lines each.
    assert_eq!(lines[4..7], want.each_ref().map(String::as_str), "{text}");
    assert!(
        lines.contains(&format!("notice[extract-unsupported]: {NOTICE}").as_str()),
        "{text}"
    );
}

#[test]
fn json_keeps_the_origin_and_the_notice_and_validates() {
    let common = read(&format!("{ROOT}/common.schema.json"));
    let id = common["$id"].as_str().unwrap().to_owned();
    let registry = Registry::new().add(id, common).unwrap().prepare().unwrap();
    let validator = jsonschema::options()
        .with_registry(&registry)
        .build(&read(&format!("{ROOT}/lint-report.schema.json")))
        .unwrap();
    let rendered: Value = serde_json::from_str(&out(Format::Json)).unwrap();
    assert_valid(&validator, &rendered, "json");
    let findings = rendered["documents"][0]["findings"].as_array().unwrap();
    let origins: Vec<(&Value, &Value)> = findings
        .iter()
        .map(|f| (&f["origin"]["locator"], &f["origin"]["segment"]))
        .collect();
    assert_eq!(
        origins,
        [
            (&json!(S1), &json!("s1")),
            (&json!(S2), &json!("s2")),
            (&json!(S2), &json!("s2"))
        ]
    );
    assert!(findings.iter().all(|f| f.get("fix").is_none()));
    assert_eq!(rendered["notices"][0]["code"], "extract-unsupported");
    assert_eq!(rendered["notices"][0]["path"], CONTAINER);
}

#[test]
fn sarif_puts_the_locator_in_a_logical_location_with_no_region() {
    let validator = jsonschema::draft4::new(&fixture("sarif-schema-2.1.0.json")).unwrap();
    let sarif: Value = serde_json::from_str(&out(Format::Sarif)).unwrap();
    assert_valid(&validator, &sarif, "sarif");
    let results = sarif["runs"][0]["results"].as_array().unwrap();
    assert_eq!(results.len(), 3);
    let local = |sl: u64, sc: u64, el: u64, ec: u64| {
        json!({
            "base": 1,
            "end": {"column": ec, "line": el},
            "start": {"column": sc, "line": sl},
            "unit": "code-point"
        })
    };
    // The third finding's column counts code points: the emoji before it is two UTF-16
    // code units but one column.
    let want = [
        (S1, "Replace it.", local(1, 7, 1, 11)),
        (S2, "Replace it.", local(1, 7, 1, 11)),
        (S2, "Consider it.", local(2, 3, 2, 8)),
    ];
    for ((result, (locator, message, local)), form) in results.iter().zip(want).zip(forms()) {
        let location = &result["locations"][0];
        assert_eq!(
            location["physicalLocation"],
            json!({"artifactLocation": {"uri": "decks/q%211%20%25.docx"}}),
            "{result}"
        );
        assert_eq!(
            location["logicalLocations"],
            json!([{"fullyQualifiedName": locator, "kind": "resource", "name": decode(locator)}]),
            "{result}"
        );
        assert_eq!(location["properties"]["slopvac/local"], local, "{result}");
        assert_eq!(
            result["message"]["text"],
            format!("{message} {form}"),
            "{result}"
        );
        assert!(result.get("fixes").is_none(), "{result}");
    }
    let notices = &sarif["runs"][0]["invocations"][0]["toolExecutionNotifications"];
    assert_eq!(
        notices,
        &json!([{"descriptor": {"id": "extract-unsupported"}, "level": "note", "message": {"text": NOTICE}}])
    );
    assert_eq!(
        sarif["runs"][0]["invocations"][0]["executionSuccessful"],
        true
    );
}

#[test]
fn rdjsonl_anchors_at_line_1_column_1_of_the_container() {
    let validator = jsonschema::draft7::new(&fixture("reviewdog-diagnostic.schema.json")).unwrap();
    let rendered = out(Format::Rdjsonl);
    let lines: Vec<Value> = rendered
        .lines()
        .map(|l| serde_json::from_str(l).unwrap())
        .collect();
    assert_eq!(lines.len(), 4, "{rendered}");
    for (i, line) in lines.iter().enumerate() {
        assert_valid(&validator, line, &format!("rdjsonl line {i}"));
    }
    let anchor = json!({"path": CONTAINER, "range": {"start": {"column": 1, "line": 1}}});
    let messages = ["Replace it.", "Replace it.", "Consider it."];
    for ((line, form), message) in lines.iter().zip(forms()).zip(messages) {
        assert_eq!(line["location"], anchor, "{line}");
        assert_eq!(line["message"], format!("{message} {form}"), "{line}");
        assert_eq!(line["original_output"], form, "{line}");
        assert!(line.get("suggestions").is_none(), "{line}");
    }
    assert_eq!(lines[3]["code"]["value"], "extract-unsupported");
    assert_eq!(lines[3]["severity"], "INFO");
    assert_eq!(lines[3]["location"], anchor);
}

/// The check is structural: the XML parses, and the elements and attributes that the
/// renderer writes hold the expected values. It does not validate against a schema. Checkstyle
/// has no canonical schema (its DTD is not an authoritative, versioned specification that
/// consumers share), and this repository pins no XML validator. A hand-made XSD would only
/// restate the renderer, so a pass would prove nothing, and a new validator dependency is out
/// of scope.
#[test]
fn checkstyle_anchors_at_line_1_with_no_column() {
    let xml = out(Format::Checkstyle);
    let doc = roxmltree::Document::parse(&xml).unwrap();
    let files: Vec<_> = doc
        .descendants()
        .filter(|n| n.has_tag_name("file"))
        .collect();
    assert_eq!(files.len(), 2, "{xml}");
    assert_eq!(files[0].attribute("name"), Some(CONTAINER));
    let errors: Vec<_> = files[0]
        .children()
        .filter(roxmltree::Node::is_element)
        .collect();
    let messages = ["Replace it.", "Replace it.", "Consider it."];
    assert_eq!(errors.len(), 3, "{xml}");
    for ((e, form), message) in errors.iter().zip(forms()).zip(messages) {
        assert_eq!(e.attribute("line"), Some("1"), "{xml}");
        assert_eq!(e.attribute("column"), None, "{xml}");
        assert_eq!(
            e.attribute("message"),
            Some(format!("{message} {form}").as_str())
        );
    }
    let notice = files[1].first_element_child().unwrap();
    assert_eq!(files[1].attribute("name"), Some(CONTAINER));
    assert_eq!(notice.attribute("source"), Some("extract-unsupported"));
    assert_eq!(notice.attribute("severity"), Some("info"));
}

#[test]
fn codeclimate_anchors_at_line_1_and_tells_segments_apart() {
    let validator = jsonschema::draft7::new(&fixture("codeclimate-issue.schema.json")).unwrap();
    let issues: Vec<Value> = serde_json::from_str(&out(Format::CodeClimate)).unwrap();
    assert_eq!(issues.len(), 4);
    for (i, issue) in issues.iter().enumerate() {
        assert_valid(&validator, issue, &format!("codeclimate issue {i}"));
    }
    let messages = ["Replace it.", "Replace it.", "Consider it."];
    for ((issue, form), message) in issues.iter().zip(forms()).zip(messages) {
        assert_eq!(
            issue["location"],
            json!({"lines": {"begin": 1, "end": 1}, "path": CONTAINER}),
            "{issue}"
        );
        assert_eq!(issue["description"], format!("{message} {form}"));
    }
    // The first two findings are equal but for their segment.
    assert_ne!(issues[0]["fingerprint"], issues[1]["fingerprint"]);
    let unique: HashSet<&str> = issues
        .iter()
        .map(|i| i["fingerprint"].as_str().unwrap())
        .collect();
    assert_eq!(unique.len(), issues.len());
    assert_eq!(issues[3]["check_name"], "extract-unsupported");
    assert_eq!(issues[3]["severity"], "info");
}

/// A fingerprint for a finding with an origin leaves out the container span (lint-report.md,
/// Fingerprints): moving a segment inside the container keeps it.
#[test]
fn codeclimate_fingerprint_ignores_the_physical_span() {
    let before: Vec<Value> = serde_json::from_str(&out(Format::CodeClimate)).unwrap();
    let mut moved = serde_json::to_value(report()).unwrap();
    for f in moved["documents"][0]["findings"].as_array_mut().unwrap() {
        f["span"] = json!({"start": 1000, "end": 1200});
    }
    let moved: Report = serde_json::from_value(moved).unwrap();
    let after: Vec<Value> =
        serde_json::from_str(&render(Format::CodeClimate, &moved, &NoSources).unwrap()).unwrap();
    let prints =
        |v: &[Value]| -> Vec<Value> { v.iter().map(|i| i["fingerprint"].clone()).collect() };
    assert_eq!(prints(&before), prints(&after));
}

/// The check is structural, for the reason given on the Checkstyle test: `JUnit` XML has no
/// canonical schema, because the Ant, Jenkins and Maven dialects differ, and this repository
/// pins no XML validator.
#[test]
fn junit_names_cases_by_the_text_form_and_passes_the_notice() {
    let xml = out(Format::Junit);
    let doc = roxmltree::Document::parse(&xml).unwrap();
    let suites: Vec<_> = doc
        .root_element()
        .children()
        .filter(roxmltree::Node::is_element)
        .collect();
    assert_eq!(suites[0].attribute("name"), Some(CONTAINER));
    let names: Vec<&str> = suites[0]
        .children()
        .filter(|n| n.has_tag_name("testcase"))
        .filter_map(|c| c.attribute("name"))
        .collect();
    let [a, b, c] = forms();
    assert_eq!(
        names,
        [
            format!("core:orwell.not-un {a}").as_str(),
            format!("core:orwell.not-un {b}").as_str(),
            format!("core:prose-inflation.slop-lexicon {c}").as_str(),
            "gate",
        ],
        "{xml}"
    );
    let text: String = suites[0]
        .descendants()
        .filter(roxmltree::Node::is_text)
        .filter_map(|n| n.text())
        .collect();
    for form in forms() {
        assert!(text.contains(&form), "{xml}");
    }
    let notice = suites[1]
        .children()
        .find(|n| n.has_tag_name("testcase"))
        .unwrap();
    assert_eq!(notice.attribute("classname"), Some(CONTAINER));
    assert_eq!(notice.attribute("name"), Some("extract-unsupported 1"));
    assert!(!notice.children().any(|n| n.has_tag_name("failure")));
}

#[test]
fn markdown_rows_show_the_text_form_and_the_notice() {
    // A Markdown cell escapes these characters with a backslash.
    let cell = |s: &str| -> String {
        s.chars()
            .flat_map(|c| {
                let escaped = matches!(
                    c,
                    '|' | '\\' | '`' | '<' | '>' | '&' | '*' | '_' | '[' | ']'
                );
                escaped.then_some('\\').into_iter().chain([c])
            })
            .collect()
    };
    let md = out(Format::Markdown);
    for form in forms() {
        assert!(md.contains(&format!("| {} |", cell(&form))), "{md}");
    }
    assert!(md.contains("extract-unsupported"), "{md}");
    assert!(md.contains(NOTICE), "{md}");
}

#[test]
fn html_rows_show_the_text_form_and_the_notice() {
    let page = Html::parse_document(&out(Format::Html));
    let cells: Vec<String> = page
        .select(&Selector::parse("td").unwrap())
        .map(|c| c.text().collect())
        .collect();
    for form in forms() {
        assert!(cells.contains(&form), "{cells:?}");
    }
    let text: String = page.root_element().text().collect();
    assert!(text.contains("extract-unsupported"), "{text}");
    assert!(text.contains(NOTICE), "{text}");
}

#[test]
fn github_anchors_at_line_1_and_ends_with_the_text_form() {
    let gh = out(Format::Github);
    let lines: Vec<&str> = gh.lines().collect();
    assert_eq!(lines.len(), 4, "{gh}");
    let [a, b, c] = forms().map(|f| f.replace('%', "%25"));
    let container = "decks/q!1 %25.docx";
    assert_eq!(
        lines,
        [
            format!(
                "::warning file={container},line=1,title=core%3Aorwell.not-un::Replace it. {a}"
            ),
            format!(
                "::warning file={container},line=1,title=core%3Aorwell.not-un::Replace it. {b}"
            ),
            format!(
                "::notice file={container},line=1,title=core%3Aprose-inflation.slop-lexicon::Consider it. {c}"
            ),
            format!("::notice file={container},line=1,title=extract-unsupported::{NOTICE}"),
        ]
    );
}

/// A message that ends in whitespace gets one space before the text form, in every format
/// that appends the form to the message, and the form does not start a line.
#[rstest]
#[case::newline("Replace it.\n")]
#[case::space_newline("Replace it. \n")]
#[case::tab_space_crlf("Replace it.\t \r\n")]
fn trailing_whitespace_does_not_double_the_separator(#[case] raw: &str) {
    let mut value = serde_json::to_value(report()).unwrap();
    value["documents"][0]["findings"][0]["message"] = json!(raw);
    let r: Report = serde_json::from_value(value).unwrap();
    let form = &forms()[0];
    let want = format!("Replace it. {form}");
    let render = |format| render(format, &r, &NoSources).unwrap();

    let issues: Vec<Value> = serde_json::from_str(&render(Format::CodeClimate)).unwrap();
    assert_eq!(issues[0]["description"], want);
    let line = render(Format::Rdjsonl).lines().next().unwrap().to_owned();
    let rdjsonl: Value = serde_json::from_str(&line).unwrap();
    assert_eq!(rdjsonl["message"], want);
    let sarif: Value = serde_json::from_str(&render(Format::Sarif)).unwrap();
    assert_eq!(sarif["runs"][0]["results"][0]["message"]["text"], want);
    let xml = render(Format::Checkstyle);
    let doc = roxmltree::Document::parse(&xml).unwrap();
    let first = doc.descendants().find(|n| n.has_tag_name("error")).unwrap();
    assert_eq!(first.attribute("message"), Some(want.as_str()));
    let gh = render(Format::Github);
    let first = gh.lines().next().unwrap();
    assert!(
        first.ends_with(&format!("::{}", want.replace('%', "%25"))),
        "{gh}"
    );
}

/// A file-scoped `extract-unsupported` notice is a `notice` annotation at every level.
#[rstest]
#[case::info("info")]
#[case::warning("warning")]
fn github_writes_a_notice_for_a_notice_at_every_level(#[case] level: &str) {
    let mut value = serde_json::to_value(report()).unwrap();
    for n in value["notices"].as_array_mut().unwrap() {
        if n["code"] == "extract-unsupported" {
            n["level"] = json!(level);
        }
    }
    let r: Report = serde_json::from_value(value).unwrap();
    let gh = render(Format::Github, &r, &NoSources).unwrap();
    assert_eq!(
        gh.lines().last().unwrap(),
        format!("::notice file=decks/q!1 %25.docx,line=1,title=extract-unsupported::{NOTICE}"),
        "{level}: {gh}"
    );
}

/// The run's category rollups count the findings of the documents, the binary host included.
#[test]
fn the_category_rollups_count_the_findings() {
    let r = binary_host_report();
    let count = |findings: &[slopvac_model::Finding]| {
        let mut m = std::collections::BTreeMap::new();
        for f in findings {
            *m.entry(f.category().to_string()).or_insert(0_usize) += 1;
        }
        m
    };
    let mut all = Vec::new();
    for d in &r.documents {
        let got = d
            .categories
            .iter()
            .map(|c| (c.category.to_string(), c.findings))
            .collect();
        assert_eq!(count(&d.findings), got, "{}", d.path);
        all.extend(d.findings.iter().cloned());
    }
    let got = r
        .summary
        .categories
        .iter()
        .map(|c| (c.category.to_string(), c.findings))
        .collect();
    assert_eq!(count(&all), got);
}

/// Each axis rollup, at document and run level, counts the findings of its own signal: the
/// binary document holds three weak findings (two warnings, one suggestion) in 250 words, and
/// the run holds 992 words.
#[rstest]
#[case::document_strong(|r: &Report| r.documents[3].ai_register.strong.clone(), (0, 0, 0, 0.0))]
#[case::document_weak(|r: &Report| r.documents[3].ai_register.weak.clone(), (3, 0, 2, 1.2))]
#[case::document_prose(|r: &Report| r.documents[3].prose.clone(), (0, 0, 0, 0.0))]
#[case::run_strong(|r: &Report| r.summary.ai_register.strong.clone(), (1, 0, 1, 0.101))]
#[case::run_weak(|r: &Report| r.summary.ai_register.weak.clone(), (4, 0, 2, 0.403))]
#[case::run_prose(|r: &Report| r.summary.prose.clone(), (2, 1, 1, 0.202))]
fn the_axis_rollups_count_the_findings_of_their_signal(
    #[case] axis: fn(&Report) -> AiRegisterSummary,
    #[case] want: (usize, usize, usize, f64),
) {
    let got = axis(&binary_host_report());
    assert_eq!(
        (
            got.findings,
            got.errors,
            got.warnings,
            got.per_100_words.get()
        ),
        want
    );
}

/// The binary document's own density is its findings over its words: three findings in 250
/// words read 1.2, not the 0.0 of the plain document that the fixture copies.
#[test]
fn the_binary_document_density_is_its_findings_over_its_words() {
    let r = binary_host_report();
    let d = &r.documents[3];
    assert_eq!((d.total_findings, d.words), (3, 250));
    assert!((d.per_100_words.get() - 1.2).abs() < f64::EPSILON);
}

/// A binary-host finding with no source range, such as a metric over a segment, has a local
/// start and no local end, and needs no source text in any format.
#[test]
fn a_binary_host_finding_without_a_range_has_a_start_only() {
    let mut value = serde_json::to_value(report()).unwrap();
    let f = &mut value["documents"][0]["findings"][0];
    for key in ["span", "end_line", "end_column"] {
        f.as_object_mut().unwrap().remove(key);
    }
    f["column"] = json!(1);
    f["origin"]["range"] = json!({"start": 0, "end": 0});
    let r: Report = serde_json::from_value(value).unwrap();
    for format in Format::ALL {
        render(format, &r, &NoSources).unwrap_or_else(|e| panic!("{}: {e}", format.name()));
    }
    let validator = jsonschema::draft4::new(&fixture("sarif-schema-2.1.0.json")).unwrap();
    let sarif: Value =
        serde_json::from_str(&render(Format::Sarif, &r, &NoSources).unwrap()).unwrap();
    assert_valid(&validator, &sarif, "sarif");
    assert_eq!(
        sarif["runs"][0]["results"][0]["locations"][0]["properties"]["slopvac/local"],
        json!({"base": 1, "start": {"column": 1, "line": 1}, "unit": "code-point"})
    );
}

/// SARIF writes the origin's `kind` as the logical location's kind, and `resource` when the
/// origin carries none (positions.md, Binary hosts).
#[rstest]
#[case::element(Some("element"), "element")]
#[case::resource(Some("resource"), "resource")]
#[case::absent_defaults_to_resource(None, "resource")]
fn sarif_writes_the_origin_kind_as_the_logical_location_kind(
    #[case] kind: Option<&str>,
    #[case] expected: &str,
) {
    let mut value = serde_json::to_value(report()).unwrap();
    let origin = &mut value["documents"][0]["findings"][0]["origin"];
    origin.as_object_mut().unwrap().remove("kind");
    if let Some(kind) = kind {
        origin["kind"] = json!(kind);
    }
    let r: Report = serde_json::from_value(value).unwrap();
    let sarif: Value =
        serde_json::from_str(&render(Format::Sarif, &r, &NoSources).unwrap()).unwrap();
    assert_eq!(
        sarif["runs"][0]["results"][0]["locations"][0]["logicalLocations"][0]["kind"],
        expected
    );
}
