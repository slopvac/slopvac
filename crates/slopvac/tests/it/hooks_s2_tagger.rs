//! Contract tests for the tagger hook (hook wiring design r3, section 1 and "Trust and
//! routing (shared)"). Each test names the contract sentence it pins. They are black-box: a
//! fixture plugin tags text, and the tests assert on `--format json` and on the plugin's own
//! request log.
//!
//! These tests fail until the tagger adapter exists, by design.
#![allow(
    clippy::assert_is_empty,
    clippy::cast_possible_truncation,
    clippy::format_push_string,
    clippy::needless_pass_by_value,
    clippy::expect_used,
    clippy::panic,
    clippy::unwrap_used,
    reason = "test code: a panic is a failed test"
)]
#![cfg(unix)]

use crate::hooks_s2_support;

use hooks_s2_support::{FREE, WORD, World, config, extractor, span_of, tagger};
use rstest::rstest;
use serde_json::{Value, json};

const SENT1: &str = "The zorbleflux is odd here.";
const SENT2: &str = "The zorbleflux is odd there.";

/// A document with the word in two sentences and a free word in a third paragraph.
fn text() -> String {
    format!("{SENT1} {SENT2}\n\nAlso quuxblat.\n")
}

fn tag(kind: &str, (start, end): (usize, usize), confidence: f64) -> Value {
    json!({"kind": kind, "span": {"start": start, "end": end}, "confidence": confidence,
           "evidence": "fixture"})
}

/// `[hooks] taggers = [...]` for the listed `hooks`.
fn cfg(hooks: &[&str]) -> String {
    let list: Vec<String> = hooks.iter().map(|h| format!("{h:?}")).collect();
    config("", &format!("[hooks]\ntaggers = [{}]\n", list.join(", ")))
}

/// A trusted world with the `domain` tagger, listed in `[hooks]`, that tags `SENT1` with
/// `acme-sentinel` for the text of [`text`].
fn world() -> World {
    let world = World::new(
        &[tagger("domain", &["acme-sentinel"])],
        &cfg(&["acme:domain"]),
    );
    world.trust();
    world.write("doc.md", text());
    script_tags(
        &world,
        &[tag("acme-sentinel", span_of(&text(), SENT1), 1.0)],
    );
    world
}

/// The tagger `domain` answers every document with `tags`.
fn script_tags(world: &World, tags: &[Value]) {
    world.script(&json!({"hooks": {"domain": {"default": {"tags": tags}}}}));
}

/// Lint `doc.md` and return the run.
fn lint(world: &World) -> hooks_s2_support::Run {
    world.lint(&["doc.md"])
}

/// **Enable.** `[hooks] taggers = ["acme:domain"]`. The manifest hook declares `tags`, the
/// context kinds it may emit, as a list of at least one slug.
///
/// A fixture plugin tags a sentence `acme-sentinel`, and a plugin rule fires only in that
/// context.
#[test]
fn a_listed_tagger_tags_a_sentence_and_a_gated_rule_fires_only_in_it() {
    let world = world();

    let run = lint(&world);

    let requests = world.requests("tagger/tag");
    assert_eq!(requests.len(), 1, "{requests:?}");
    assert_eq!(requests[0]["tagger"], "domain");
    assert_eq!(requests[0]["documents"][0]["text"], text());
    let hits = run.matched("doc.md", WORD);
    assert_eq!(hits.len(), 1, "only the tagged sentence: {}", run.report);
    let (start, end) = span_of(&text(), SENT1);
    let at = hits[0]["span"]["start"].as_u64().unwrap() as usize;
    assert!((start..end).contains(&at), "{hits:?}");
    assert!(
        hits[0]["contexts"]
            .as_array()
            .unwrap()
            .contains(&json!("acme-sentinel"))
    );
    assert!(
        run.doc("doc.md")["contexts_seen"]
            .as_array()
            .unwrap()
            .contains(&json!("acme-sentinel"))
    );
    assert_eq!(run.unchecked("doc.md"), Vec::<String>::new());
}

/// A listed plugin whose hook isn't named in `[hooks]` stays off: the process never
/// starts, and the gated rule never fires.
#[test]
fn a_tagger_hook_that_hooks_does_not_name_changes_nothing() {
    let world = World::new(
        &[tagger("domain", &["acme-sentinel"])],
        &config("", "[hooks]\ntaggers = []\n"),
    );
    world.trust();
    world.write("doc.md", text());
    script_tags(
        &world,
        &[tag("acme-sentinel", span_of(&text(), SENT1), 1.0)],
    );

    let run = lint(&world);

    assert_eq!(world.spawns(), 0, "the plugin started");
    world.assert_no_requests();
    assert!(run.matched("doc.md", WORD).is_empty(), "{}", run.report);
    assert!(
        !run.matched("doc.md", FREE).is_empty(),
        "the document is linted: {}",
        run.report
    );
}

/// A code plugin's process starts only for a route, and an untrusted plugin never starts.
///
/// Preflight calls `TrustGate::state` and accepts only an authorized hash: `Untrusted` is
/// `plugin-untrusted`, and the command stops with exit 2 before any document is linted.
#[test]
fn an_untrusted_tagger_plugin_never_starts() {
    let world = World::new(
        &[tagger("domain", &["acme-sentinel"])],
        &cfg(&["acme:domain"]),
    );
    world.sync();
    world.write("doc.md", text());

    let run = lint(&world);

    run.assert_refused("plugin-untrusted");
    assert_eq!(world.spawns(), 0, "the plugin started");
    // The hint names the plugin, because `plugins trust` without an id is a usage error.
    let notice = run.report["notices"]
        .as_array()
        .and_then(|all| all.iter().find(|n| n["code"] == "plugin-untrusted"))
        .unwrap_or_else(|| panic!("no plugin-untrusted notice: {}", run.report));
    let message = notice["message"].as_str().unwrap_or_default();
    assert!(
        message.ends_with("plugins trust acme`"),
        "the hint omits the plugin id: {message}"
    );
}

/// Order. `collect_tags_with` runs every registered tagger over the same `DocumentView`, so
/// no tagger reads another's tags.
///
/// Order therefore changes no successful result while each tagger's emissions stay the same,
/// and the S2 tagger test permutes `taggers` to assert identical reports.
#[test]
fn nightly_permuting_the_tagger_list_changes_no_report_and_no_tagger_reads_another() {
    let hooks = [
        tagger("alpha", &["acme-sentinel"]),
        tagger("beta", &["acme-other"]),
    ];
    let world = World::new(&hooks, &cfg(&["acme:alpha", "acme:beta"]));
    world.trust();
    world.write("doc.md", text());
    world.script(&json!({"hooks": {
        "alpha": {"default": {"tags": [tag("acme-sentinel", span_of(&text(), SENT1), 1.0)]}},
        "beta": {"default": {"tags": [tag("acme-other", span_of(&text(), SENT2), 1.0)]}},
    }}));

    let forward = lint(&world);
    world.write_config(&cfg(&["acme:beta", "acme:alpha"]));
    let backward = lint(&world);

    assert_eq!(forward.report["documents"], backward.report["documents"]);
    assert_eq!(forward.code, backward.code);
    let requests = world.requests("tagger/tag");
    assert_eq!(
        requests.len(),
        4,
        "each run calls both taggers: {requests:?}"
    );
    for request in &requests {
        for doc in request["documents"].as_array().unwrap() {
            assert!(doc.get("tags").is_none(), "a tagger saw tags: {doc}");
            assert_eq!(doc["text"], text());
        }
    }
    assert_eq!(forward.matched("doc.md", WORD).len(), 1);
}

/// Reserved kinds. Each code tagger's `tags` and `<plugin>:tagger/<id>` go through
/// `check_taggers` before spawn. A collision is `plugin-tagger-collision` with exit 2.
///
/// `security` is declared by a built-in genre, and `procedure` is a tag kind that a core
/// tagger emits (refused at load).
#[rstest]
#[case::genre_declared_tag("security")]
#[case::core_tag_procedure("procedure")]
fn a_code_tagger_may_not_emit_a_reserved_kind(#[case] kind: &str) {
    let world = World::new(&[tagger("domain", &[kind])], &cfg(&["acme:domain"]));
    world.trust();
    world.write("doc.md", text());

    let run = lint(&world);

    run.assert_refused("plugin-tagger-collision");
    assert_eq!(world.spawns(), 0, "the refusal comes before the spawn");
}

/// Reserved kinds. A reused tagger id is refused: a code tagger's `<plugin>:tagger/<id>` may
/// not repeat the id of a declarative tagger of the same plugin.
#[test]
fn heavy_a_code_tagger_may_not_reuse_a_declarative_tagger_id() {
    let yaml = "schema_version: 3\nid: domain\ntag: acme-decl\nmatch:\n  - pattern: 'zq-nothing'\n";
    let world = World::with_files(
        &[tagger("domain", &["acme-sentinel"])],
        &cfg(&["acme:domain"]),
        &[("taggers/t.yaml", yaml)],
        "taggers = [\"taggers/t.yaml\"]",
    );
    world.trust();
    world.write("doc.md", text());

    let run = lint(&world);

    run.assert_refused("plugin-tagger-collision");
    assert_eq!(world.spawns(), 0);
}

/// Reply validation. For each document, before any tag is built: every tag's `kind` is in
/// the hook's declared `tags`; every span lies inside the document text, on character
/// boundaries; confidence is finite and in 0 to 1.
///
/// A failure rejects the document's whole reply with `plugin-output-invalid`. The document is
/// linted without the plugin's tags, and the code goes into `unchecked`. The reply here holds
/// one valid tag and one bad tag, so the valid tag must not survive.
#[rstest]
#[case::undeclared_kind(json!({"kind": "acme-other", "span": {"start": 0, "end": 3}, "confidence": 1.0, "evidence": "x"}))]
#[case::span_past_the_end(json!({"kind": "acme-sentinel", "span": {"start": 0, "end": 9999}, "confidence": 1.0, "evidence": "x"}))]
#[case::span_inside_a_character(json!({"kind": "acme-sentinel", "span": {"start": 2, "end": 5}, "confidence": 1.0, "evidence": "x"}))]
#[case::confidence_above_one(json!({"kind": "acme-sentinel", "span": {"start": 0, "end": 3}, "confidence": 1.5, "evidence": "x"}))]
#[case::confidence_below_zero(json!({"kind": "acme-sentinel", "span": {"start": 0, "end": 3}, "confidence": -0.5, "evidence": "x"}))]
fn heavy_one_bad_tag_rejects_the_whole_reply_for_that_document(#[case] bad: Value) {
    // `ü` is two bytes, so the span 2..5 starts inside it.
    let doc = format!("Zürich: {SENT1}\n\nAlso quuxblat.\n");
    let world = world();
    world.write("doc.md", &doc);
    script_tags(
        &world,
        &[tag("acme-sentinel", span_of(&doc, SENT1), 1.0), bad],
    );

    let run = lint(&world);

    assert_eq!(
        run.unchecked("doc.md"),
        ["plugin-output-invalid"],
        "{}",
        run.report
    );
    assert!(
        run.matched("doc.md", WORD).is_empty(),
        "a tag of a rejected reply was used"
    );
    assert!(
        !run.matched("doc.md", FREE).is_empty(),
        "the document is still linted"
    );
    assert_eq!(run.doc("doc.md")["gate"]["passed"], false);
    assert_eq!(run.code, Some(2));
}

/// Reply validation, boundaries: confidence 0 and 1, and a span over the whole text, are all
/// valid.
#[rstest]
#[case::confidence_one(1.0, false)]
#[case::confidence_zero(0.0, false)]
#[case::whole_text(1.0, true)]
fn heavy_the_edges_of_the_valid_range_are_accepted(#[case] confidence: f64, #[case] whole: bool) {
    let world = world();
    let doc = text();
    let span = if whole {
        (0, doc.len())
    } else {
        span_of(&doc, SENT1)
    };
    script_tags(&world, &[tag("acme-sentinel", span, confidence)]);

    let run = lint(&world);

    assert_eq!(
        run.unchecked("doc.md"),
        Vec::<String>::new(),
        "{}",
        run.report
    );
    assert_ne!(run.code, Some(2), "{}", run.stderr);
}

/// Budget. The ceiling is `source_len / 64 + 65,536`. Plugin tags go into the same `TagSink` as
/// raw emissions, so the tags of several taggers add up against one ceiling, and a reply that
/// holds more tags than the sink has room for is a breach. A breach is
/// `context-budget-exceeded` for the document.
///
/// A short document has no raw emission. Each of six taggers returns 13,000 tags, the most that
/// one 1 MiB message of the fixture holds. Four fit under the ceiling together, and the fifth
/// reply holds more tags than the 13,536 that are left.
#[test]
fn nightly_the_tags_of_several_taggers_add_up_against_one_ceiling() {
    const KINDS: [&str; 6] = ["acme-a", "acme-b", "acme-c", "acme-d", "acme-e", "acme-f"];
    let ids = ["t1", "t2", "t3", "t4", "t5", "t6"];
    let hooks: Vec<_> = ids
        .iter()
        .zip(KINDS)
        .map(|(id, kind)| tagger(id, &[kind]))
        .collect();
    let listed = |n: usize| {
        let names: Vec<String> = ids[..n].iter().map(|id| format!("acme:{id}")).collect();
        cfg(&names.iter().map(String::as_str).collect::<Vec<_>>())
    };
    let world = World::new(&hooks, &listed(4));
    world.trust();
    world.write("doc.md", text());
    let behaviors: serde_json::Map<String, Value> = ids
        .iter()
        .zip(KINDS)
        .map(|(id, kind)| {
            (
                (*id).to_owned(),
                json!({"repeat": {"kind": kind, "n": 13_000}}),
            )
        })
        .collect();
    world.script(&json!({ "hooks": behaviors }));
    let fits = lint(&world);
    assert!(
        !fits.reported("doc.md", "context-budget-exceeded"),
        "four replies fit: {}\n{}",
        fits.report,
        fits.stderr
    );
    world.write_config(&listed(6));

    let run = lint(&world);

    assert!(
        run.reported("doc.md", "context-budget-exceeded"),
        "{}\n{}",
        run.report,
        run.stderr
    );
    assert_eq!(run.code, Some(2));
}

/// No memoization. The run sends one request per document on every run.
///
/// Two files with identical text are two documents of the request, and a second run sends
/// them again.
#[test]
fn nightly_every_document_is_sent_and_nothing_is_cached_across_runs() {
    let world = world();
    world.write("a.md", text());
    world.write("b.md", text());

    world.lint(&["a.md", "b.md"]);
    let first = world.documents("tagger/tag");
    world.lint(&["a.md", "b.md"]);
    let second = world.documents("tagger/tag");

    assert_eq!(first.len(), 2, "{first:?}");
    assert_eq!(second.len(), 4, "{second:?}");
    assert_ne!(first[0]["id"], first[1]["id"]);
}

/// Failure. A per-document error leaves the document without the plugin's tags, with the code
/// in `unchecked`. The incomplete gate reason then fails it, and the run exits 2.
#[test]
fn heavy_a_per_document_tagger_error_leaves_that_document_unchecked_and_fails_the_gate() {
    let world = world();
    let bad = format!("{SENT1} marker-bad\n\nAlso quuxblat.\n");
    world.write("bad.md", &bad);
    world.write("good.md", text());
    world.script(&json!({"hooks": {"domain": {"results": [
        {"when": "marker-bad", "result": {"error": {"code": -32603, "message": "fixture"}}},
        {"when": null, "result": {"tags": [tag("acme-sentinel", span_of(&text(), SENT1), 1.0)]}},
    ]}}}));

    let run = world.lint(&["bad.md", "good.md"]);

    assert!(!run.unchecked("bad.md").is_empty(), "{}", run.report);
    assert!(run.matched("bad.md", WORD).is_empty());
    assert_eq!(run.doc("bad.md")["gate"]["passed"], false);
    assert!(run.unchecked("good.md").is_empty(), "{}", run.report);
    assert_eq!(
        run.matched("good.md", WORD).len(),
        1,
        "the other document stands"
    );
    assert_eq!(run.report["summary"]["passed"], false);
    assert_eq!(run.code, Some(2));
}

/// Failure. A dead process leaves the document without the plugin's tags, with the code in
/// `unchecked`, and the run exits 2.
#[test]
fn a_tagger_process_that_dies_leaves_the_document_unchecked() {
    let world = world();
    world.script(&json!({"die_on": "tagger/tag"}));

    let run = lint(&world);

    assert!(
        run.unchecked("doc.md")
            .contains(&"plugin-exited".to_owned()),
        "{}",
        run.report
    );
    assert!(run.matched("doc.md", WORD).is_empty());
    assert!(
        !run.matched("doc.md", FREE).is_empty(),
        "the document is still linted"
    );
    assert_eq!(run.doc("doc.md")["gate"]["passed"], false);
    assert_eq!(run.code, Some(2));
}

/// Failure. A request-level error leaves the document without the plugin's tags, in
/// `unchecked`, and the run exits 2.
#[test]
fn a_tagger_request_error_leaves_the_document_unchecked() {
    let world = world();
    world.script(&json!({"request_error": {"method": "tagger/tag", "code": -32603}}));

    let run = lint(&world);

    assert!(!run.unchecked("doc.md").is_empty(), "{}", run.report);
    assert!(run.matched("doc.md", WORD).is_empty());
    assert_eq!(run.code, Some(2));
}

/// Failure. A reply that omits the whole document entry is not a success: a result holds
/// exactly one entry per document (plugin-protocol.md, section 5.3), so a missing entry makes
/// the result invalid.
#[test]
fn a_tagger_result_that_omits_the_document_is_plugin_output_invalid() {
    let world = world();
    world.script(&json!({"hooks": {"domain": {"omit_when": "zorbleflux"}}}));

    let run = lint(&world);

    assert!(
        run.unchecked("doc.md")
            .contains(&"plugin-output-invalid".to_owned()),
        "{}",
        run.report
    );
    assert_eq!(run.code, Some(2));
}

/// Failure. Each segment of a binary or extracted file goes to the tagger as its own
/// document.
#[test]
fn each_extracted_segment_goes_to_the_tagger_as_its_own_document() {
    let hooks = [
        tagger("domain", &["acme-sentinel"]),
        extractor("asciidoc", &[".adoc"]),
    ];
    let world = World::new(
        &hooks,
        &config(
            "",
            "[hooks]\ntaggers = [\"acme:domain\"]\n\n[hooks.extractors]\n\".adoc\" = \"acme:asciidoc\"\n",
        ),
    );
    world.trust();
    let source = "= Title\n\nFirst verbatim para.\n\n*Second* converted para.\n";
    world.write("guide.adoc", source);
    let first = span_of(source, "First verbatim para.");
    let second = span_of(source, "*Second* converted para.");
    world.script(&json!({"hooks": {"asciidoc": {"default": {"segments": [
        {"span": {"start": first.0, "end": first.1}, "context": "prose"},
        {"span": {"start": second.0, "end": second.1}, "text": "Second converted para.",
         "context": "prose"},
    ]}}}}));

    world.lint(&["guide.adoc"]);

    let sent: Vec<String> = world
        .documents("tagger/tag")
        .iter()
        .map(|d| d["text"].as_str().unwrap().to_owned())
        .collect();
    assert_eq!(sent.len(), 2, "{sent:?}");
    assert!(
        sent.contains(&"First verbatim para.".to_owned()),
        "{sent:?}"
    );
    assert!(
        sent.contains(&"Second converted para.".to_owned()),
        "{sent:?}"
    );
}

/// Negotiated claims. A reply that adds `tags` outside the manifest's list for that hook is
/// `plugin-declaration-mismatch`, and the plugin is killed.
#[test]
fn heavy_a_reply_that_adds_a_tag_kind_is_a_declaration_mismatch() {
    let world = world();
    world.script(&json!({"init_hooks": [
        {"kind": "tagger", "id": "domain", "tags": ["acme-sentinel", "acme-extra"]},
    ]}));

    let run = lint(&world);

    assert!(
        run.reported("doc.md", "plugin-declaration-mismatch"),
        "{}\n{}",
        run.report,
        run.stderr
    );
    assert_eq!(run.code, Some(2));
    assert!(
        world.requests("tagger/tag").is_empty(),
        "the killed plugin got a request"
    );
}

/// Negotiated claims. A routed hook that the reply omits fails each route to it with
/// `plugin-hook-missing`.
#[test]
fn heavy_a_routed_tagger_that_the_reply_omits_is_plugin_hook_missing() {
    let world = world();
    world.script(&json!({"init_omit": ["domain"]}));

    let run = lint(&world);

    assert!(
        run.reported("doc.md", "plugin-hook-missing"),
        "{}\n{}",
        run.report,
        run.stderr
    );
    assert_eq!(run.code, Some(2));
    assert!(world.requests("tagger/tag").is_empty());
}

/// **Document path.** With `document-path` granted, each `Document` carries the path of the file
/// relative to the project root (plugin-protocol.md, sections 4.2 and 8.1); without the grant it
/// carries no `path` key. A file named by its absolute path still shows relative to the root. A
/// label that cannot be a protocol path, such as a file name with a backslash, goes without one.
/// PR-justified: a plugin trust, a lint, a second trust and two lints. The grant is negotiated at
/// the plugin's start, so only a started code plugin can show what the host sends.
#[test]
fn a_tagger_gets_the_document_path_only_when_granted() {
    let world = world();
    world.write("docs/a.md", text());
    world.write("a\\b.md", text());
    let absolute = world.project().join("docs/a.md");
    let absolute = absolute.to_str().unwrap();
    let paths = || -> Vec<Option<Value>> {
        world
            .documents("tagger/tag")
            .iter()
            .map(|d| d.as_object().unwrap().get("path").cloned())
            .collect()
    };

    let ungranted = world.lint(&[absolute]);
    let before = paths();
    world.offer_document_path();
    world.trust();
    let granted = world.lint(&[absolute]);
    let unrepresentable = world.lint(&["a\\b.md"]);

    for run in [&ungranted, &granted, &unrepresentable] {
        assert_ne!(run.code, Some(2), "{}", run.stderr);
    }
    assert_eq!(before, [None]);
    assert_eq!(paths(), [None, Some(json!("docs/a.md")), None]);
}
