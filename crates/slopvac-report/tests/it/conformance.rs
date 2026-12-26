//! Full-output conformance: each format against its pinned specification, parsed back.
#![allow(
    clippy::unwrap_used,
    clippy::panic,
    reason = "test code: a panic is a failed test"
)]

#[path = "conformance/binary_hosts.rs"]
mod binary_hosts;

#[allow(
    clippy::module_inception,
    reason = "the module keeps the name of the former test file"
)]
mod conformance {
    use std::collections::HashMap;

    use jsonschema::Registry;
    use scraper::{Html, Selector};
    use serde_json::{Value, json};
    use slopvac_model::{Gate, Report};
    use slopvac_report::{Format, NoSources, RenderOptions, render, render_with};

    const ROOT: &str = concat!(env!("CARGO_MANIFEST_DIR"), "/../../schemas/v3");

    const NASTY: &str = "Bad <img src=x onerror=alert(1)> & \"q\"\nsecond line\ttab | `x`";
    const DOC1_PATH: &str = "docs/a b.md";
    const DOC1_TEXT: &str = "alpha beta\ngamma <b>delta</b>\n";
    const DOC2_PATH: &str = "ok.md";
    const DOC2_TEXT: &str = "fine\n";

    fn read(path: &str) -> Value {
        serde_json::from_str(&std::fs::read_to_string(format!("{ROOT}/{path}")).unwrap()).unwrap()
    }

    fn finding(severity: &str, message: &str, span: Option<(u64, u64, [u64; 4])>) -> Value {
        let mut f = json!({
            "rule_id": "core:orwell.not-un", "plugin": "core", "category": "orwell",
            "severity": severity, "message": message, "line": 1, "column": 1,
            "contexts": ["prose"], "ai_signal": "weak", "matched_text": "x",
            "provenance": {"plugin": "core", "version": "3.0.0"},
        });
        if let Some((start, end, [l, c, el, ec])) = span {
            f["span"] = json!({"start": start, "end": end});
            f["line"] = json!(l);
            f["column"] = json!(c);
            f["end_line"] = json!(el);
            f["end_column"] = json!(ec);
        }
        f
    }

    fn report() -> Report {
        let mut base = read("conformance/lint-report/valid/multi-document.json");
        let template = base["documents"][1].clone();
        let mut doc1 = template.clone();
        doc1["path"] = json!(DOC1_PATH);
        let mut warn = finding("warning", "Replace it.", Some((6, 10, [1, 7, 1, 11])));
        warn["fix"] = json!({"edits": [{"span": {"start": 6, "end": 10}, "text": "X"}]});
        doc1["findings"] = json!([
            finding("error", NASTY, Some((0, 5, [1, 1, 1, 6]))),
            warn,
            finding("suggestion", "Consider it.", Some((11, 16, [2, 1, 2, 6]))),
            finding("warning", "Document-wide.", None),
        ]);
        doc1["gate"] = json!({"passed": false, "reasons": ["orwell: 3.0 per 100 words exceeds the budget of 1"]});
        doc1["unchecked"] = json!([{"code": "spell-check-skipped", "level": "warning", "message": "No dictionary.", "path": DOC1_PATH}]);
        let mut doc2 = template;
        doc2["path"] = json!(DOC2_PATH);
        doc2["findings"] = json!([finding("warning", "Mild.", Some((0, 4, [1, 1, 1, 5])))]);
        doc2["gate"] = json!({"passed": true, "reasons": []});
        doc2["unchecked"] = json!([]);
        base["documents"] = json!([doc1, doc2]);
        base["notices"] = json!([{"code": "directory-entries-skipped", "level": "info", "message": "Skipped 4 files."}]);
        serde_json::from_value(base).unwrap()
    }

    fn sources() -> HashMap<String, String> {
        HashMap::from([
            (DOC1_PATH.to_owned(), DOC1_TEXT.to_owned()),
            (DOC2_PATH.to_owned(), DOC2_TEXT.to_owned()),
        ])
    }

    fn out(format: Format) -> String {
        render(format, &report(), &sources()).unwrap()
    }

    fn fixture(name: &str) -> Value {
        let path = format!("{}/tests/fixtures/{name}", env!("CARGO_MANIFEST_DIR"));
        serde_json::from_str(&std::fs::read_to_string(path).unwrap()).unwrap()
    }

    fn assert_valid(validator: &jsonschema::Validator, instance: &Value, what: &str) {
        let errors: Vec<String> = validator
            .iter_errors(instance)
            .map(|e| format!("{e} at {}", e.instance_path()))
            .collect();
        assert!(errors.is_empty(), "{what}: {errors:?}");
    }

    #[test]
    fn json_validates_against_the_lint_report_schema() {
        let common = read("common.schema.json");
        let id = common["$id"].as_str().unwrap().to_owned();
        let registry = Registry::new().add(id, common).unwrap().prepare().unwrap();
        let validator = jsonschema::options()
            .with_registry(&registry)
            .build(&read("lint-report.schema.json"))
            .unwrap();
        let rendered: Value = serde_json::from_str(&out(Format::Json)).unwrap();
        assert_valid(&validator, &rendered, "json");
    }

    #[test]
    fn sarif_driver_links_to_the_slopvac_org_repository() {
        let sarif: Value = serde_json::from_str(&out(Format::Sarif)).unwrap();
        assert_eq!(
            sarif["runs"][0]["tool"]["driver"]["informationUri"],
            "https://github.com/slopvac/slopvac"
        );
    }

    #[test]
    fn sarif_validates_and_maps_severities() {
        let schema = fixture("sarif-schema-2.1.0.json");
        let validator = jsonschema::draft4::new(&schema).unwrap();
        let sarif: Value = serde_json::from_str(&out(Format::Sarif)).unwrap();
        assert_valid(&validator, &sarif, "sarif");
        let results = sarif["runs"][0]["results"].as_array().unwrap();
        let levels: Vec<&str> = results
            .iter()
            .map(|r| r["level"].as_str().unwrap())
            .collect();
        assert_eq!(levels, ["error", "warning", "note", "warning", "warning"]);
        assert_eq!(
            results[0]["locations"][0]["physicalLocation"]["artifactLocation"]["uri"],
            "docs/a%20b.md"
        );
        // The document-wide finding has a line and no column.
        assert_eq!(
            results[3]["locations"][0]["physicalLocation"]["region"],
            json!({"startLine": 1})
        );
        let invocation = &sarif["runs"][0]["invocations"][0];
        assert_eq!(invocation["executionSuccessful"], false);
        let ids: Vec<&str> = invocation["toolExecutionNotifications"]
            .as_array()
            .unwrap()
            .iter()
            .map(|n| n["descriptor"]["id"].as_str().unwrap())
            .collect();
        assert_eq!(ids, ["directory-entries-skipped", "spell-check-skipped"]);
    }

    #[test]
    fn rdjsonl_lines_validate_and_documents_wide_findings_have_no_column() {
        let validator =
            jsonschema::draft7::new(&fixture("reviewdog-diagnostic.schema.json")).unwrap();
        let rendered = out(Format::Rdjsonl);
        let lines: Vec<Value> = rendered
            .lines()
            .map(|l| serde_json::from_str(l).unwrap())
            .collect();
        assert_eq!(lines.len(), 5);
        for (i, line) in lines.iter().enumerate() {
            assert_valid(&validator, line, &format!("rdjsonl line {i}"));
        }
        let severities: Vec<&str> = lines
            .iter()
            .map(|l| l["severity"].as_str().unwrap())
            .collect();
        assert_eq!(
            severities,
            ["ERROR", "WARNING", "INFO", "WARNING", "WARNING"]
        );
        assert_eq!(lines[3]["location"]["range"], json!({"start": {"line": 1}}));
        assert_eq!(lines[1]["suggestions"][0]["text"], "X");
        // The root notice names no file, so rdjsonl leaves it out.
        assert!(
            !rendered.contains("directory-entries-skipped"),
            "{rendered}"
        );
    }

    #[test]
    fn codeclimate_validates_and_keeps_descriptions_on_one_line() {
        let validator = jsonschema::draft7::new(&fixture("codeclimate-issue.schema.json")).unwrap();
        let issues: Vec<Value> = serde_json::from_str(&out(Format::CodeClimate)).unwrap();
        assert_eq!(issues.len(), 5);
        for (i, issue) in issues.iter().enumerate() {
            assert_valid(&validator, issue, &format!("codeclimate issue {i}"));
        }
        let severities: Vec<&str> = issues
            .iter()
            .map(|i| i["severity"].as_str().unwrap())
            .collect();
        assert_eq!(severities, ["major", "minor", "info", "minor", "minor"]);
        assert!(!issues[0]["description"].as_str().unwrap().contains('\n'));
        // The root notice names no file, so Code Climate leaves it out.
        assert!(
            issues
                .iter()
                .all(|i| i["check_name"] != "directory-entries-skipped")
        );
    }

    /// The report with two `extract-unsupported` notices for `DOC1_PATH` after its root notice
    /// that names no file.
    fn report_with_file_notices() -> Report {
        let mut value = serde_json::to_value(report()).unwrap();
        let notices = value["notices"].as_array_mut().unwrap();
        for kind in ["mermaid", "plantuml"] {
            notices.push(json!({
                "code": "extract-unsupported",
                "level": "info",
                "message": format!("Skipped a {kind} diagram."),
                "path": DOC1_PATH,
                "data": {"document": DOC1_PATH, "kind": kind},
            }));
        }
        serde_json::from_value(value).unwrap()
    }

    fn render_file_notices(format: Format) -> String {
        render(format, &report_with_file_notices(), &sources()).unwrap()
    }

    #[test]
    fn rdjsonl_puts_a_file_notice_at_line_1_column_1() {
        let validator =
            jsonschema::draft7::new(&fixture("reviewdog-diagnostic.schema.json")).unwrap();
        let rendered = render_file_notices(Format::Rdjsonl);
        let lines: Vec<Value> = rendered
            .lines()
            .map(|l| serde_json::from_str(l).unwrap())
            .collect();
        for (i, line) in lines.iter().enumerate() {
            assert_valid(&validator, line, &format!("rdjsonl line {i}"));
        }
        let notices: Vec<(&Value, &Value)> = lines
            .iter()
            .filter(|l| l["code"]["value"] == "extract-unsupported")
            .map(|l| (&l["severity"], &l["location"]))
            .collect();
        let at = json!({"path": DOC1_PATH, "range": {"start": {"column": 1, "line": 1}}});
        let info = json!("INFO");
        assert_eq!(notices, [(&info, &at), (&info, &at)], "{rendered}");
        assert!(
            !rendered.contains("directory-entries-skipped"),
            "{rendered}"
        );
    }

    #[test]
    fn codeclimate_puts_a_file_notice_on_line_1_of_its_file() {
        let validator = jsonschema::draft7::new(&fixture("codeclimate-issue.schema.json")).unwrap();
        let issues: Vec<Value> =
            serde_json::from_str(&render_file_notices(Format::CodeClimate)).unwrap();
        for (i, issue) in issues.iter().enumerate() {
            assert_valid(&validator, issue, &format!("codeclimate issue {i}"));
        }
        let notices: Vec<&Value> = issues
            .iter()
            .filter(|i| i["check_name"] == "extract-unsupported")
            .collect();
        assert_eq!(notices.len(), 2);
        for n in &notices {
            assert_eq!(
                n["location"],
                json!({"lines": {"begin": 1, "end": 1}, "path": DOC1_PATH})
            );
            assert_eq!(n["severity"], "info");
        }
        assert_ne!(notices[0]["fingerprint"], notices[1]["fingerprint"]);
        assert!(issues.iter().all(|i| i["location"]["path"] != "."));
    }

    #[test]
    fn checkstyle_puts_a_file_notice_in_a_file_of_its_own() {
        let xml = render_file_notices(Format::Checkstyle);
        let doc = roxmltree::Document::parse(&xml).unwrap();
        let notices: Vec<_> = doc
            .descendants()
            .filter(|n| n.attribute("source") == Some("extract-unsupported"))
            .map(|e| {
                (
                    e.parent_element().and_then(|f| f.attribute("name")),
                    e.attribute("severity"),
                    e.attribute("line"),
                )
            })
            .collect();
        let at = (Some(DOC1_PATH), Some("info"), None);
        assert_eq!(notices, [at, at], "{xml}");
        assert!(!xml.contains("directory-entries-skipped"), "{xml}");
        assert!(!xml.contains("<file name=\".\">"), "{xml}");
    }

    #[test]
    fn junit_names_each_notice_case_apart() {
        let xml = render_file_notices(Format::Junit);
        let doc = roxmltree::Document::parse(&xml).unwrap();
        let cases: Vec<(Option<&str>, Option<&str>, String)> = doc
            .descendants()
            .filter(|n| n.has_tag_name("testsuite") && n.attribute("name") == Some("slopvac"))
            .flat_map(|s| s.children().filter(|n| n.has_tag_name("testcase")))
            .map(|c| {
                (
                    c.attribute("classname"),
                    c.attribute("name"),
                    c.descendants()
                        .filter(roxmltree::Node::is_text)
                        .filter_map(|n| n.text())
                        .collect(),
                )
            })
            .collect();
        assert_eq!(
            cases,
            [
                (
                    Some("."),
                    Some("directory-entries-skipped 1"),
                    "info directory-entries-skipped: Skipped 4 files.".to_owned()
                ),
                (
                    Some(DOC1_PATH),
                    Some("extract-unsupported 1"),
                    "info extract-unsupported: Skipped a mermaid diagram.".to_owned()
                ),
                (
                    Some(DOC1_PATH),
                    Some("extract-unsupported 2"),
                    "info extract-unsupported: Skipped a plantuml diagram.".to_owned()
                ),
            ]
        );
    }

    #[test]
    fn junit_failures_follow_the_gate_not_the_warnings() {
        let xml = out(Format::Junit);
        let doc = roxmltree::Document::parse(&xml).unwrap();
        let root = doc.root_element();
        assert_eq!(root.attribute("tests"), Some("8"));
        assert_eq!(root.attribute("failures"), Some("1"));
        let suites: Vec<_> = root
            .children()
            .filter(roxmltree::Node::is_element)
            .collect();
        assert_eq!(suites.len(), 3);
        // The root notice is a passing case in the `slopvac` suite after the documents.
        assert_eq!(
            (
                suites[2].attribute("name"),
                suites[2].attribute("tests"),
                suites[2].attribute("failures")
            ),
            (Some("slopvac"), Some("1"), Some("0"))
        );
        let cases: Vec<_> = suites[2]
            .children()
            .filter(|n| n.has_tag_name("testcase"))
            .collect();
        assert_eq!(cases.len(), 1, "{xml}");
        let notice = cases[0]
            .children()
            .find(|n| n.has_tag_name("system-out"))
            .and_then(|n| n.text());
        assert_eq!(
            notice,
            Some("info directory-entries-skipped: Skipped 4 files.")
        );
        assert_eq!(suites[0].attribute("name"), Some(DOC1_PATH));
        assert_eq!(
            (
                suites[0].attribute("tests"),
                suites[0].attribute("failures")
            ),
            (Some("5"), Some("1"))
        );
        assert_eq!(
            (
                suites[1].attribute("tests"),
                suites[1].attribute("failures")
            ),
            (Some("2"), Some("0"))
        );
        let failure_count = doc
            .descendants()
            .filter(|n| n.has_tag_name("failure"))
            .count();
        assert_eq!(failure_count, 1);
        let failure = doc
            .descendants()
            .find(|n| n.has_tag_name("failure"))
            .unwrap();
        assert!(
            failure
                .attribute("message")
                .unwrap()
                .contains("exceeds the budget")
        );
        // The error finding's text survives as system-out on a passing case.
        let first_out = doc
            .descendants()
            .find(|n| n.has_tag_name("system-out"))
            .unwrap();
        assert!(
            first_out
                .text()
                .unwrap()
                .contains("<img src=x onerror=alert(1)>")
        );
    }

    #[test]
    fn junit_passes_when_every_gate_passes_even_with_warnings() {
        let mut r = report();
        r.documents[0].gate = Gate::passed();
        let xml = render(Format::Junit, &r, &sources()).unwrap();
        let doc = roxmltree::Document::parse(&xml).unwrap();
        assert_eq!(doc.root_element().attribute("failures"), Some("0"));
        assert_eq!(
            doc.descendants()
                .filter(|n| n.has_tag_name("failure"))
                .count(),
            0
        );
    }

    #[test]
    fn checkstyle_parses_and_attribute_whitespace_round_trips() {
        let xml = out(Format::Checkstyle);
        let doc = roxmltree::Document::parse(&xml).unwrap();
        let files: Vec<_> = doc
            .descendants()
            .filter(|n| n.has_tag_name("file"))
            .collect();
        // The root notice names no file, so checkstyle leaves it out.
        assert_eq!(files.len(), 2);
        assert!(!xml.contains("directory-entries-skipped"), "{xml}");
        assert_eq!(files[0].attribute("name"), Some(DOC1_PATH));
        let errors: Vec<_> = files[0]
            .children()
            .filter(roxmltree::Node::is_element)
            .collect();
        assert_eq!(errors.len(), 4);
        assert_eq!(errors[0].attribute("message"), Some(NASTY));
        let severities: Vec<_> = errors
            .iter()
            .map(|e| e.attribute("severity").unwrap())
            .collect();
        assert_eq!(severities, ["error", "warning", "info", "warning"]);
    }

    /// Conformance: H1
    #[test]
    fn html_is_inert_and_accessible() {
        let page = Html::parse_document(&out(Format::Html));
        let sel = |s: &str| Selector::parse(s).unwrap();
        assert_eq!(page.select(&sel("h1")).count(), 1);
        assert_eq!(page.select(&sel("html[lang=en]")).count(), 1);
        assert_eq!(page.select(&sel("title")).count(), 1);
        assert_eq!(page.select(&sel("main")).count(), 1);
        for forbidden in [
            "script",
            "img",
            "iframe",
            "link",
            "object",
            "embed",
            "form",
            "[onerror]",
            "[src]",
            "[srcset]",
            "[poster]",
            "base",
            "meta[http-equiv]",
        ] {
            assert_eq!(page.select(&sel(forbidden)).count(), 0, "{forbidden}");
        }
        let first_link = page.select(&sel("a")).next().unwrap();
        assert_eq!(first_link.value().attr("href"), Some("#findings"));
        assert!(page.select(&sel("#findings")).next().is_some());
        let headers = page.select(&sel("th")).collect::<Vec<_>>();
        assert_ne!(headers.len(), 0);
        assert!(
            headers
                .iter()
                .all(|h| matches!(h.value().attr("scope"), Some("col" | "row")))
        );
        let tables = page.select(&sel("table")).count();
        assert_eq!(page.select(&sel("table > caption")).count(), tables);
        // Headings never skip a level: h1 then h2 only.
        assert_eq!(page.select(&sel("h3, h4, h5, h6")).count(), 0);
        // The hostile message appears as text, not as markup.
        let text: String = page.root_element().text().collect();
        assert!(text.contains("<img src=x onerror=alert(1)>"));
        for word in [
            "FAIL",
            "PASS",
            "error",
            "warning",
            "suggestion",
            "UNCHECKED",
        ] {
            assert!(text.contains(word), "{word}");
        }
        let styles = page
            .select(&sel("style"))
            .next()
            .unwrap()
            .text()
            .collect::<String>();
        assert!(!styles.contains("http"));
        // No stylesheet fetch: the report loads nothing, so the style block has no
        // `url(` and no `@import`. Only an anchor may carry an `href`.
        assert!(!styles.contains("url(") && !styles.contains("@import"));
        assert_eq!(page.select(&sel("[href]:not(a)")).count(), 0);
        assert!(
            styles.contains("prefers-color-scheme") && styles.contains("prefers-reduced-motion")
        );
    }

    #[test]
    fn rule_links_use_the_docs_base() {
        let options = RenderOptions {
            docs_base: Some("https://example.test/slopvac/".into()),
        };
        let want = "https://example.test/slopvac/v3/rules/orwell/not-un/";
        assert_eq!(
            options.rule_url("orwell", "orwell.not-un").as_deref(),
            Some("https://example.test/slopvac/v3/rules/orwell/not-un/")
        );
        assert_eq!(
            options
                .rule_url("prose-inflation", "prose-inflation.slop-lexicon")
                .as_deref(),
            Some("https://example.test/slopvac/v3/rules/prose-inflation/slop-lexicon/")
        );
        let sarif: Value = serde_json::from_str(
            &render_with(Format::Sarif, &report(), &sources(), &options).unwrap(),
        )
        .unwrap();
        assert_eq!(
            sarif["runs"][0]["tool"]["driver"]["rules"][0]["helpUri"],
            want
        );
        let rd = render_with(Format::Rdjsonl, &report(), &sources(), &options).unwrap();
        let first: Value = serde_json::from_str(rd.lines().next().unwrap()).unwrap();
        assert_eq!(first["code"]["url"], want);
        let json: Value = serde_json::from_str(
            &render_with(Format::Json, &report(), &sources(), &options).unwrap(),
        )
        .unwrap();
        assert_eq!(json["documents"][0]["findings"][0]["help_url"], want);
        let none = RenderOptions { docs_base: None };
        let plain_json: Value =
            serde_json::from_str(&render_with(Format::Json, &report(), &sources(), &none).unwrap())
                .unwrap();
        assert!(
            plain_json["documents"][0]["findings"][0]
                .get("help_url")
                .is_none()
        );
        let plain: Value = serde_json::from_str(
            &render_with(Format::Sarif, &report(), &sources(), &none).unwrap(),
        )
        .unwrap();
        assert!(
            plain["runs"][0]["tool"]["driver"]["rules"][0]
                .get("helpUri")
                .is_none()
        );
    }

    /// The report with its first finding moved to the rule `alpha:style.example`, in the category
    /// `alpha:style` of the plugin `alpha`.
    fn report_with_a_plugin_finding() -> Report {
        let mut value = serde_json::to_value(report()).unwrap();
        let first = &mut value["documents"][0]["findings"][0];
        first["rule_id"] = json!("alpha:style.example");
        first["plugin"] = json!("alpha");
        first["category"] = json!("alpha:style");
        first["provenance"]["plugin"] = json!("alpha");
        serde_json::from_value(value).unwrap()
    }

    /// One rule id stored twice: the first finding in the category `orwell`, the second in
    /// `style`. The decoder accepts it.
    fn report_with_a_rule_in_two_categories() -> Report {
        let mut value = serde_json::to_value(report()).unwrap();
        let findings = value["documents"][0]["findings"].as_array_mut().unwrap();
        let mut second = findings[0].clone();
        second["category"] = json!("style");
        findings.insert(1, second);
        serde_json::from_value(value).unwrap()
    }

    #[test]
    fn json_and_sarif_link_a_rule_id_stored_in_two_categories_alike() {
        let options = RenderOptions {
            docs_base: Some("https://example.test/slopvac/".into()),
        };
        let report = report_with_a_rule_in_two_categories();
        let json: Value = serde_json::from_str(
            &render_with(Format::Json, &report, &sources(), &options).unwrap(),
        )
        .unwrap();
        let sarif: Value = serde_json::from_str(
            &render_with(Format::Sarif, &report, &sources(), &options).unwrap(),
        )
        .unwrap();
        let findings = &json["documents"][0]["findings"];
        assert_eq!(findings[0]["rule_id"], findings[1]["rule_id"]);
        assert_ne!(findings[0]["category"], findings[1]["category"]);
        let want = "https://example.test/slopvac/v3/rules/orwell/not-un/";
        assert_eq!(findings[0]["help_url"], want);
        assert_eq!(findings[1]["help_url"], want);
        let rules = sarif["runs"][0]["tool"]["driver"]["rules"]
            .as_array()
            .unwrap();
        let rule = rules
            .iter()
            .find(|r| r["id"] == findings[0]["rule_id"])
            .unwrap();
        assert_eq!(rule["helpUri"], want);
    }

    #[test]
    fn a_rule_of_another_plugin_has_no_documentation_link() {
        let options = RenderOptions {
            docs_base: Some("https://example.test/slopvac/".into()),
        };
        let report = report_with_a_plugin_finding();
        let sarif: Value = serde_json::from_str(
            &render_with(Format::Sarif, &report, &sources(), &options).unwrap(),
        )
        .unwrap();
        let rules = sarif["runs"][0]["tool"]["driver"]["rules"]
            .as_array()
            .unwrap();
        assert_eq!(rules[0]["id"], "alpha:style.example");
        assert!(rules[0].get("helpUri").is_none(), "{}", rules[0]);
        // The core rules after it keep their pages.
        assert!(rules[1]["helpUri"].as_str().is_some(), "{}", rules[1]);

        let rd = render_with(Format::Rdjsonl, &report, &sources(), &options).unwrap();
        let lines: Vec<Value> = rd
            .lines()
            .map(|l| serde_json::from_str(l).unwrap())
            .collect();
        assert_eq!(lines[0]["code"]["value"], "alpha:style.example");
        assert!(lines[0]["code"].get("url").is_none(), "{}", lines[0]);
        assert!(lines[1]["code"]["url"].as_str().is_some(), "{}", lines[1]);
    }

    #[test]
    fn a_stored_help_url_does_not_survive_a_render_without_a_docs_base() {
        let report: Report =
            serde_json::from_value(read("conformance/lint-report/valid/finding-help-url.json"))
                .unwrap();
        let none = RenderOptions { docs_base: None };
        let text = "x".repeat(60) + "\n";
        let sources: HashMap<String, String> = report
            .documents
            .iter()
            .map(|d| (d.path.to_string(), text.repeat(200)))
            .collect();
        let json: Value =
            serde_json::from_str(&render_with(Format::Json, &report, &sources, &none).unwrap())
                .unwrap();
        let sarif: Value =
            serde_json::from_str(&render_with(Format::Sarif, &report, &sources, &none).unwrap())
                .unwrap();
        // The fixture stores a help_url, so the keys absent below are the policy's doing.
        assert!(
            serde_json::to_string(&report).unwrap().contains("help_url"),
            "the fixture has no stored help_url"
        );
        let findings = json["documents"][0]["findings"].as_array().unwrap();
        assert!(findings.iter().all(|f| f.get("help_url").is_none()));
        let rules = sarif["runs"][0]["tool"]["driver"]["rules"]
            .as_array()
            .unwrap();
        assert!(rules.iter().all(|r| r.get("helpUri").is_none()));
    }

    #[test]
    fn json_omits_help_url_for_a_plugin_finding_when_a_docs_base_is_set() {
        let options = RenderOptions {
            docs_base: Some("https://example.test/slopvac/".into()),
        };
        let report = report_with_a_plugin_finding();
        let json: Value = serde_json::from_str(
            &render_with(Format::Json, &report, &sources(), &options).unwrap(),
        )
        .unwrap();
        let findings = &json["documents"][0]["findings"];
        assert_eq!(findings[0]["rule_id"], "alpha:style.example");
        assert!(findings[0].get("help_url").is_none(), "{}", findings[0]);
        assert!(
            findings[1]["help_url"].as_str().is_some(),
            "{}",
            findings[1]
        );
    }

    #[test]
    fn default_docs_base_comes_from_docs_site_toml() {
        let path = format!("{}/../../docs/site.toml", env!("CARGO_MANIFEST_DIR"));
        let default = RenderOptions::default().docs_base;
        match std::fs::read_to_string(path) {
            Ok(text) => {
                let line = text
                    .lines()
                    .find(|l| l.trim_start().starts_with("site_url"))
                    .unwrap();
                let want = line.split('=').nth(1).unwrap().trim().trim_matches('"');
                assert_eq!(default.as_deref(), Some(want));
            }
            Err(_) => assert_eq!(default, None),
        }
    }

    /// A finding with no origin keeps the fingerprint it had before binary hosts: the path,
    /// the rule, the start and the message (slopvac-8l4.20.12).
    #[test]
    fn codeclimate_fingerprints_of_plain_text_findings_do_not_change() {
        let issues: Vec<Value> = serde_json::from_str(&out(Format::CodeClimate)).unwrap();
        let prints: Vec<&str> = issues
            .iter()
            .map(|i| i["fingerprint"].as_str().unwrap())
            .collect();
        assert_eq!(prints, PINNED_FINGERPRINTS);
    }

    const PINNED_FINGERPRINTS: [&str; 5] = [
        "9394d05dec89842e",
        "b8b455c43927155d",
        "e4cbef74b9ee62bf",
        "2fe852719ef3b4c5",
        "137b4494d1d4eb99",
    ];

    #[test]
    fn spanless_findings_need_no_source_in_sarif_and_rdjsonl() {
        let mut r = report();
        for doc in &mut r.documents {
            doc.findings.retain(|f| f.extent().is_none());
        }
        for format in [Format::Sarif, Format::Rdjsonl] {
            render(format, &r, &NoSources).unwrap();
        }
    }

    /// Parse `#rgb` or `#rrggbb`.
    fn hex(color: &str) -> [f64; 3] {
        let h = color.trim_start_matches('#');
        let h = if h.len() == 3 {
            h.chars().flat_map(|c| [c, c]).collect::<String>()
        } else {
            h.to_owned()
        };
        let channel = |i: usize| f64::from(u8::from_str_radix(&h[i..i + 2], 16).unwrap()) / 255.0;
        [channel(0), channel(2), channel(4)]
    }

    fn luminance(color: &str) -> f64 {
        let [r, g, b] = hex(color).map(|c| {
            if c <= 0.039_28 {
                c / 12.92
            } else {
                ((c + 0.055) / 1.055).powf(2.4)
            }
        });
        0.2126 * r + 0.7152 * g + 0.0722 * b
    }

    /// WCAG 2.x contrast ratio.
    fn contrast(a: &str, b: &str) -> f64 {
        let (la, lb) = (luminance(a), luminance(b));
        (la.max(lb) + 0.05) / (la.min(lb) + 0.05)
    }

    /// The `--name:value` pairs of the first `:root{...}` block at or after `from`.
    fn root_vars(css: &str, from: usize) -> (HashMap<String, String>, usize) {
        let start = css[from..].find(":root{").unwrap() + from + ":root{".len();
        let end = css[start..].find('}').unwrap() + start;
        let vars = css[start..end]
            .split(';')
            .filter_map(|decl| decl.split_once(':'))
            .filter(|(name, _)| name.starts_with("--"))
            .map(|(name, value)| (name.trim_start_matches("--").to_owned(), value.to_owned()))
            .collect();
        (vars, end)
    }

    /// Conformance: H2
    #[test]
    fn html_colours_meet_wcag_aa_in_both_schemes_and_focus_is_visible() {
        let page = Html::parse_document(&out(Format::Html));
        let css: String = page
            .select(&Selector::parse("style").unwrap())
            .next()
            .unwrap()
            .text()
            .collect();
        let (light, after_light) = root_vars(&css, 0);
        let media = css.find("prefers-color-scheme:dark").unwrap();
        assert!(media > after_light, "the dark scheme follows the light one");
        let (dark, _) = root_vars(&css, media);
        for (scheme, vars) in [("light", &light), ("dark", &dark)] {
            for text in ["fg", "muted", "pass", "fail"] {
                for ground in ["bg", "panel"] {
                    let ratio = contrast(&vars[text], &vars[ground]);
                    assert!(ratio >= 4.5, "{scheme}: {text} on {ground} is {ratio:.2}");
                }
            }
            for ground in ["bg", "panel"] {
                let ratio = contrast(&vars["focus"], &vars[ground]);
                assert!(
                    ratio >= 3.0,
                    "{scheme}: focus ring on {ground} is {ratio:.2}"
                );
            }
            // Table borders and panel outlines use --muted: UI components need 3:1.
            assert!(
                contrast(&vars["muted"], &vars["bg"]) >= 3.0,
                "{scheme}: border"
            );
        }
        // A visible focus indicator on each interactive element, drawn with the focus colour.
        for selector in ["a:focus", "summary:focus"] {
            let rule = css
                .split('}')
                .find(|r| r.contains(selector))
                .unwrap_or_else(|| panic!("{selector}"));
            assert!(
                rule.contains("outline:3px solid var(--focus)"),
                "{selector}: {rule}"
            );
        }
    }

    #[test]
    fn contrast_helper_matches_known_ratios() {
        assert!((contrast("#000", "#fff") - 21.0).abs() < 1e-9);
        assert!((contrast("#767676", "#fff") - 4.54).abs() < 0.01);
    }

    /// A report whose documents have nothing unchecked and one root notice of `level`.
    fn sarif_successful(level: &str) -> Value {
        let mut value = serde_json::to_value(report()).unwrap();
        value["documents"][0]["unchecked"] = json!([]);
        value["notices"] = json!([{"code": "input-unreadable", "level": level, "message": "x.md: NotFound", "path": "x.md"}]);
        let report: Report = serde_json::from_value(value).unwrap();
        let sarif: Value =
            serde_json::from_str(&render(Format::Sarif, &report, &sources()).unwrap()).unwrap();
        sarif["runs"][0]["invocations"][0]["executionSuccessful"].clone()
    }

    #[test]
    fn sarif_run_with_a_warning_root_notice_is_not_successful() {
        assert_eq!(sarif_successful("warning"), json!(false));
    }

    #[test]
    fn sarif_run_with_only_an_info_root_notice_is_successful() {
        assert_eq!(sarif_successful("info"), json!(true));
    }

    #[rstest::rstest]
    #[case::info("info", true)]
    #[case::warning("warning", false)]
    fn sarif_success_follows_the_level_of_a_document_unchecked_entry(
        #[case] level: &str,
        #[case] successful: bool,
    ) {
        let mut value = serde_json::to_value(report()).unwrap();
        value["notices"] = json!([]);
        for doc in value["documents"].as_array_mut().unwrap() {
            doc["unchecked"] = json!([]);
        }
        value["documents"][0]["unchecked"] = json!([{"code": "comment-rules-not-run", "level": level, "message": "x", "path": DOC1_PATH}]);
        let report: Report = serde_json::from_value(value).unwrap();
        let sarif: Value =
            serde_json::from_str(&render(Format::Sarif, &report, &sources()).unwrap()).unwrap();
        assert_eq!(
            sarif["runs"][0]["invocations"][0]["executionSuccessful"],
            json!(successful)
        );
    }
}
