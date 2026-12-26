//! Contract tests for the extractor hook (hook wiring design r3, section 2). Each test names
//! the contract sentence it pins. Black-box: a fixture plugin splits `.adoc` files, and the
//! tests assert on `--format json` and on the plugin's request log.
//!
//! These tests fail until the extractor adapter exists, by design.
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
use slopvac_fs::fork_fence::FencedCommand as _;

use std::process::Command;

use hooks_s2_support::{FREE, SWAP, World, config, extractor, span_of};
use rstest::rstest;
use serde_json::{Value, json};

/// The `[hooks]` tables that map `.adoc` to the `asciidoc` hook, plus `extra` top-level text.
fn adoc_cfg(head: &str) -> String {
    config(head, "[hooks.extractors]\n\".adoc\" = \"acme:asciidoc\"\n")
}

/// A trusted world with an `asciidoc` extractor for `.adoc`.
fn world() -> World {
    let world = World::new(&[extractor("asciidoc", &[".adoc"])], &adoc_cfg(""));
    world.trust();
    world
}

fn seg(range: (usize, usize), context: &str) -> Value {
    json!({"span": {"start": range.0, "end": range.1}, "context": context})
}

fn seg_text(range: (usize, usize), context: &str, text: &str) -> Value {
    json!({"span": {"start": range.0, "end": range.1}, "context": context, "text": text})
}

fn segments(world: &World, segments: &[Value]) {
    world.script(&json!({"hooks": {"asciidoc": {"default": {"segments": segments}}}}));
}

/// **Mapping.** `[hooks.extractors]` maps a suffix to a listed hook, such as
/// `".adoc" = "acme:asciidoc"`. Mapped suffixes join `select`: a walked `.adoc` file is read.
///
/// **Input and spans.** The host sends the whole UTF-8 file.
/// **Genre.** `genre` classifies plain text only. A mapped file, which `lint` reads through its
/// hook, is refused with `input-unsupported` and sent to no hook, rather than classified from
/// text that `lint` does not lint.
#[test]
fn genre_refuses_a_mapped_file_that_lint_reads_through_its_hook() {
    let world = world();
    let source = format!("= Title\n\nPara {FREE}.\n");
    world.write("guide.adoc", &source);
    segments(&world, &[seg(span_of(&source, "Para quuxblat."), "prose")]);
    let lint = world.lint(&["guide.adoc"]);
    assert_eq!(
        lint.doc("guide.adoc")["path"],
        "guide.adoc",
        "{}",
        lint.report
    );
    let before = world.requests("extractor/extract").len();

    let genre = world.run(&["genre", "guide.adoc"]);

    assert_eq!(
        (genre.code, genre.stderr.as_str()),
        (
            Some(2),
            "error[input-unsupported]: guide.adoc: genre classifies plain-text files only, \
             and lint reads this one through an extractor\n"
        )
    );
    assert_eq!(world.requests("extractor/extract").len(), before);
}

#[test]
fn a_mapped_suffix_sends_the_whole_file_to_the_hook() {
    let world = world();
    let source = format!("= Title\n\nPara {FREE}.\n");
    world.write("guide.adoc", &source);
    segments(&world, &[seg(span_of(&source, "Para quuxblat."), "prose")]);

    world.lint(&["guide.adoc"]);

    let sent = world.documents("extractor/extract");
    assert_eq!(sent.len(), 1, "{sent:?}");
    assert_eq!(sent[0]["text"], source);
    assert_eq!(
        world.requests("extractor/extract")[0]["extractor"],
        "asciidoc"
    );
}

/// **Mapping back.** Each segment is its own text run. A finding in a segment without
/// converted `text` maps exactly, at `span.start` plus its local offset. A finding in a
/// segment with converted `text` maps to the whole segment span. The segment `context`
/// becomes a tag at confidence 1.
///
/// **No fix.** A finding from an extracted file carries no `fix`.
#[test]
fn a_finding_maps_exactly_in_a_verbatim_segment_and_to_the_whole_span_in_a_converted_one() {
    let world = world();
    let source = format!("= T\n\nFirst {FREE} here.\n\n*Second* {FREE} there.\n");
    world.write("guide.adoc", &source);
    let first = span_of(&source, &format!("First {FREE} here."));
    let second = span_of(&source, &format!("*Second* {FREE} there."));
    segments(
        &world,
        &[
            seg(first, "acme-adoc"),
            seg_text(second, "prose", &format!("Second {FREE} there.")),
        ],
    );

    let run = world.lint(&["guide.adoc"]);

    let hits = run.matched("guide.adoc", FREE);
    assert_eq!(hits.len(), 2, "{}", run.report);
    let exact = span_of(&source, &format!("{FREE} here"));
    let spans: Vec<(u64, u64)> = hits
        .iter()
        .map(|f| {
            (
                f["span"]["start"].as_u64().unwrap(),
                f["span"]["end"].as_u64().unwrap(),
            )
        })
        .collect();
    assert!(
        spans.contains(&(exact.0 as u64, (exact.0 + FREE.len()) as u64)),
        "{spans:?}"
    );
    assert!(
        spans.contains(&(second.0 as u64, second.1 as u64)),
        "{spans:?}"
    );
    for hit in &hits {
        assert!(
            hit.get("fix").is_none(),
            "an extracted finding carries a fix: {hit}"
        );
    }
    let contexts = run.doc("guide.adoc")["contexts_seen"]
        .as_array()
        .unwrap()
        .clone();
    assert!(contexts.contains(&json!("acme-adoc")), "{contexts:?}");
}

/// Control for **No fix**: the same word in a plain `.md` file does carry a `fix`, so the
/// absence above is the extractor's doing.
#[test]
fn a_finding_in_a_markdown_file_carries_a_fix() {
    let world = world();
    world.write("plain.md", format!("Use {SWAP} now.\n"));

    let run = world.lint(&["plain.md"]);

    let hits = run.matched("plain.md", SWAP);
    assert_eq!(hits.len(), 1, "{}", run.report);
    assert!(hits[0].get("fix").is_some(), "{}", hits[0]);
}

/// **No fix.** `--fix` reports `fix-extracted-unavailable` once per such file, and the file
/// stays as it was.
#[test]
fn fix_on_an_extracted_file_reports_once_and_writes_nothing() {
    let world = world();
    let source = format!("{SWAP} and {SWAP}.\n");
    world.write("guide.adoc", &source);
    segments(&world, &[seg((0, source.len() - 1), "prose")]);

    let run = world.lint(&["--fix", "guide.adoc"]);

    let count = run
        .codes("guide.adoc")
        .iter()
        .filter(|c| *c == "fix-extracted-unavailable")
        .count();
    assert_eq!(count, 1, "{}", run.report);
    assert_eq!(
        std::fs::read_to_string(world.project().join("guide.adoc")).unwrap(),
        source
    );
}

/// **Input and spans.** A non-UTF-8 file gets `input-not-utf8` and is not sent.
#[test]
fn a_non_utf8_mapped_file_is_input_not_utf8_and_not_sent() {
    let world = world();
    world.write("guide.adoc", [0x66_u8, 0xff, 0xfe, 0x0a]);

    let run = world.lint(&["guide.adoc"]);

    assert!(
        run.reported("guide.adoc", "input-not-utf8"),
        "{}\n{}",
        run.report,
        run.stderr
    );
    assert!(world.requests("extractor/extract").is_empty());
}

/// **Input and spans.** Segment spans must be in range, on character boundaries, in source
/// order and non-overlapping. Otherwise the reply is `plugin-output-invalid` and the file is
/// unchecked.
#[rstest]
#[case::past_the_end(vec![(0, 9999)])]
#[case::inside_a_character(vec![(0, 1)])]
#[case::out_of_order(vec![(10, 14), (0, 4)])]
#[case::overlapping(vec![(0, 8), (6, 12)])]
fn a_bad_segment_list_makes_the_file_unchecked(#[case] spans: Vec<(usize, usize)>) {
    let world = world();
    // `é` is two bytes at 0..2.
    let source = format!("é {FREE} one two three four.\n");
    world.write("guide.adoc", &source);
    let list: Vec<Value> = spans.into_iter().map(|s| seg(s, "prose")).collect();
    segments(&world, &list);

    let run = world.lint(&["guide.adoc"]);

    assert_eq!(
        run.unchecked("guide.adoc"),
        ["plugin-output-invalid"],
        "{}",
        run.report
    );
    assert_eq!(run.code, Some(2));
}

/// Boundary of the span rule: segments that touch (`end == next start`), and a segment over
/// the whole file, are valid.
#[rstest]
#[case::adjacent(vec![(0, 5), (5, 10)])]
#[case::whole_file(vec![(0, 10)])]
fn touching_segments_and_a_whole_file_segment_are_valid(#[case] spans: Vec<(usize, usize)>) {
    let world = world();
    world.write("guide.adoc", "0123456789");
    let list: Vec<Value> = spans.into_iter().map(|s| seg(s, "prose")).collect();
    segments(&world, &list);

    let run = world.lint(&["guide.adoc"]);

    assert_eq!(
        run.unchecked("guide.adoc"),
        Vec::<String>::new(),
        "{}",
        run.report
    );
}

/// **Suffix spelling.** A key matches `^\.[a-z0-9]+(\.[a-z0-9]+)*$` and is at most 32 bytes.
/// Any other key, an uppercase key included, is `config-invalid-value`.
#[rstest]
#[case::uppercase(".ADOC")]
#[case::no_dot("adoc")]
#[case::bare_dot(".")]
#[case::trailing_dot(".adoc.")]
#[case::empty_segment(".a..b")]
#[case::slash(".a/b")]
#[case::underscore(".a_b")]
#[case::space(".a b")]
fn a_malformed_suffix_key_is_config_invalid_value(#[case] key: &str) {
    let cfg = config(
        "",
        &format!("[hooks.extractors]\n{key:?} = \"acme:asciidoc\"\n"),
    );
    let world = World::new(&[extractor("asciidoc", &[".adoc"])], &cfg);
    world.trust();
    world.write("guide.adoc", "text\n");

    let run = world.lint(&["guide.adoc"]);

    run.assert_refused("config-invalid-value");
    assert_eq!(world.spawns(), 0);
}

/// Boundary of the suffix length: a key of 33 bytes is refused, and one of 32 bytes is
/// accepted.
#[rstest]
#[case::thirty_three_bytes(33, true)]
#[case::thirty_two_bytes(32, false)]
fn the_key_length_limit_is_32_bytes(#[case] len: usize, #[case] refused: bool) {
    let key = format!(".{}", "a".repeat(len - 1));
    assert_eq!(key.len(), len);
    let cfg = config(
        "",
        &format!("[hooks.extractors]\n{key:?} = \"acme:asciidoc\"\n"),
    );
    // The manifest holds suffixes of at most 32 bytes, so a refused key is claimed as `.adoc`.
    let claimed = if refused { ".adoc" } else { &key };
    let world = World::new(&[extractor("asciidoc", &[claimed])], &cfg);
    world.trust();
    world.write(&format!("guide{key}"), "text\n");
    segments(&world, &[seg((0, 4), "prose")]);

    let run = world.lint(&[&format!("guide{key}")]);

    if refused {
        run.assert_refused("config-invalid-value");
        assert_eq!(world.spawns(), 0);
    } else {
        assert_ne!(run.code, Some(2), "{}\n{}", run.report, run.stderr);
        assert_eq!(world.requests("extractor/extract").len(), 1);
    }
}

/// Boundary of the suffix spelling: a two-segment key and a key with digits are accepted.
#[rstest]
#[case::two_segments(".tpl.adoc")]
#[case::digits(".a1.b2")]
fn a_well_formed_suffix_key_is_accepted(#[case] key: &str) {
    let cfg = config(
        "",
        &format!("[hooks.extractors]\n{key:?} = \"acme:asciidoc\"\n"),
    );
    let world = World::new(&[extractor("asciidoc", &[key])], &cfg);
    world.trust();
    world.write(&format!("guide{key}"), "text\n");
    segments(&world, &[seg((0, 4), "prose")]);

    let run = world.lint(&[&format!("guide{key}")]);

    assert_ne!(run.code, Some(2), "{}\n{}", run.report, run.stderr);
    assert_eq!(world.requests("extractor/extract").len(), 1);
}

/// **Suffix spelling.** A file name matches a key when its ASCII-lowercased name ends with the
/// key.
#[test]
fn the_file_name_is_lowercased_before_it_is_matched() {
    let world = world();
    world.write("GUIDE.ADOC", "text\n");
    segments(&world, &[seg((0, 4), "prose")]);

    world.lint(&["GUIDE.ADOC"]);

    assert_eq!(world.documents("extractor/extract").len(), 1);
}

/// **No competition with built-ins.** A key whose last segment is a suffix of the built-in
/// kind table or of the binary table is refused with `config-invalid-value`. For example,
/// `.md` and `.tpl.md` are both refused.
#[rstest]
#[case::markdown(".md")]
#[case::markdown_template(".tpl.md")]
#[case::binary_docx(".docx")]
#[case::binary_double(".x.docx")]
#[case::binary_png(".png")]
fn a_key_that_a_built_in_reads_is_refused(#[case] key: &str) {
    let cfg = config(
        "",
        &format!("[hooks.extractors]\n{key:?} = \"acme:asciidoc\"\n"),
    );
    let world = World::new(&[extractor("asciidoc", &[key])], &cfg);
    world.trust();
    world.write("note.md", "text\n");

    let run = world.lint(&["note.md"]);

    run.assert_refused("config-invalid-value");
    assert_eq!(world.spawns(), 0);
}

/// **No competition with built-ins.** Among mapped keys, the longest match wins.
#[test]
fn the_longest_mapped_key_wins() {
    let hooks = [
        extractor("plain", &[".adoc"]),
        extractor("tpl", &[".tpl.adoc"]),
    ];
    let cfg = config(
        "",
        "[hooks.extractors]\n\".adoc\" = \"acme:plain\"\n\".tpl.adoc\" = \"acme:tpl\"\n",
    );
    let world = World::new(&hooks, &cfg);
    world.trust();
    world.write("a.adoc", "text\n");
    world.write("b.tpl.adoc", "text\n");

    world.lint(&["a.adoc", "b.tpl.adoc"]);

    let mut used: Vec<(String, String)> = world
        .requests("extractor/extract")
        .iter()
        .map(|p| {
            (
                p["extractor"].as_str().unwrap().to_owned(),
                p["documents"][0]["text"].as_str().unwrap().to_owned(),
            )
        })
        .collect();
    used.sort();
    assert_eq!(used.len(), 2, "{used:?}");
    assert_eq!(used[0].0, "plain");
    assert_eq!(used[1].0, "tpl");
}

/// **Discovery.** A walked file is dropped silently when excluded, and `exclude` applies as for
/// text kinds. A mapped suffix is selected by a walk. `lint` reads no ignore file for any kind,
/// so none is tested here.
#[test]
fn a_walked_mapped_file_is_selected_unless_excluded() {
    let world = World::new(
        &[extractor("asciidoc", &[".adoc"])],
        &adoc_cfg("exclude = [\"skip/**\"]\n"),
    );
    world.trust();
    world.write("kept.adoc", "kept text\n");
    world.write("skip/gone.adoc", "excluded text\n");
    segments(&world, &[]);

    let run = world.lint(&["."]);

    let texts: Vec<String> = world
        .documents("extractor/extract")
        .iter()
        .map(|d| d["text"].as_str().unwrap().to_owned())
        .collect();
    assert_eq!(texts, ["kept text\n"], "{}", run.report);
    let paths: Vec<&str> = run.report["documents"]
        .as_array()
        .unwrap()
        .iter()
        .filter_map(|d| d["path"].as_str())
        .collect();
    assert!(paths.iter().all(|p| !p.contains("gone")), "{paths:?}");
}

/// **Discovery.** A named target is skipped with a reason when excluded: the hook gets no
/// request. A named, non-excluded `.adoc` file is selected.
#[test]
fn a_named_excluded_mapped_file_is_skipped_and_never_sent() {
    let world = World::new(
        &[extractor("asciidoc", &[".adoc"])],
        &adoc_cfg("exclude = [\"skip/**\"]\n"),
    );
    world.trust();
    world.write("skip/gone.adoc", "excluded text\n");

    let run = world.lint(&["skip/gone.adoc"]);

    assert!(
        world.requests("extractor/extract").is_empty(),
        "{}",
        run.report
    );
    assert_eq!(world.spawns(), 0);
    let mentioned =
        run.report.to_string().contains("skip/gone.adoc") || run.stderr.contains("skip/gone.adoc");
    assert!(
        mentioned,
        "the skip names a reason for the file: {}\n{}",
        run.report, run.stderr
    );
}

/// **Discovery.** A named mapped file that `exclude` covers keeps its skip reason and also gets
/// the `input-excluded` info notice that names the pattern, as a named text file does.
#[test]
fn a_named_excluded_mapped_file_gets_the_input_excluded_notice() {
    let world = World::new(
        &[extractor("asciidoc", &[".adoc"])],
        &adoc_cfg("exclude = [\"skip/**\"]\n"),
    );
    world.trust();
    world.write("skip/gone.adoc", "excluded text\n");

    let run = world.lint(&["skip/gone.adoc"]);

    let notices = run.report["notices"].as_array().expect("notices");
    let excluded: Vec<&Value> = notices
        .iter()
        .filter(|n| n["code"] == "input-excluded")
        .collect();
    assert_eq!(excluded.len(), 1, "{}", run.report);
    assert_eq!(excluded[0]["level"], "info", "{}", run.report);
    assert_eq!(excluded[0]["path"], "skip/gone.adoc", "{}", run.report);
    let message = excluded[0]["message"].as_str().expect("message");
    assert!(message.contains("skip/**"), "{message}");
    let skipped = notices
        .iter()
        .filter(|n| n["code"] != "input-excluded")
        .any(|n| n["path"] == "skip/gone.adoc");
    assert!(skipped, "the skip reason stays: {}", run.report);
    assert!(
        world.requests("extractor/extract").is_empty(),
        "{}",
        run.report
    );
}

/// **Diff scope.** `--diff` keeps a finding when its mapped span touches a changed line of
/// the file.
#[test]
fn diff_keeps_a_finding_whose_mapped_span_touches_a_changed_line() {
    let world = world();
    let v1 = format!("line one {FREE}\nline two {FREE}\nline three {FREE}\n");
    world.write("guide.adoc", &v1);
    let git = |args: &[&str]| {
        let out = Command::new("git")
            .current_dir(world.project())
            .env_clear()
            .env("PATH", std::env::var_os("PATH").unwrap_or_default())
            .env("HOME", world.project().join("nohome"))
            .env("GIT_CONFIG_NOSYSTEM", "1")
            .args([
                "-c",
                "user.email=t@example.com",
                "-c",
                "user.name=T",
                "-c",
                "commit.gpgsign=false",
            ])
            .args(args)
            .output_fenced()
            .expect("git");
        assert!(
            out.status.success(),
            "{}",
            String::from_utf8_lossy(&out.stderr)
        );
    };
    git(&["init", "-q"]);
    git(&["add", "-A"]);
    git(&["commit", "-q", "-m", "base"]);
    let v2 = v1.replace("line two", "line TWO");
    world.write("guide.adoc", &v2);
    let lines: Vec<(usize, usize)> = v2
        .split_inclusive('\n')
        .scan(0, |at, l| {
            let r = (*at, *at + l.len() - 1);
            *at += l.len();
            Some(r)
        })
        .collect();
    let list: Vec<Value> = lines.iter().map(|r| seg(*r, "prose")).collect();
    segments(&world, &list);

    let run = world.lint(&["guide.adoc", "--diff-working-tree"]);

    let hits = run.matched("guide.adoc", FREE);
    assert_eq!(hits.len(), 1, "{}\n{}", run.report, run.stderr);
    assert_eq!(hits[0]["line"], 2);
}

/// **Empty extraction.** Zero segments add the informational `extract-empty` notice; with no
/// scorer configured the file passes.
#[test]
fn zero_segments_add_an_info_notice() {
    let world = world();
    world.write("guide.adoc", "text\n");
    segments(&world, &[]);

    let run = world.lint(&["guide.adoc"]);

    assert_eq!(run.code, Some(0), "{}\n{}", run.report, run.stderr);
    let notice = run
        .notices("guide.adoc")
        .into_iter()
        .find(|n| n["code"] == "extract-empty")
        .unwrap_or_else(|| panic!("no extract-empty: {}", run.report));
    assert_eq!(notice["level"], "info");
    assert_eq!(run.doc("guide.adoc")["gate"]["passed"], true);
}

/// **Enable (routing).** A listed plugin whose hook no `[hooks]` key names changes nothing: an
/// `.adoc` file is not selected by a walk, and the process never starts.
#[test]
fn an_extractor_hook_without_a_mapping_changes_nothing() {
    let world = World::new(&[extractor("asciidoc", &[".adoc"])], &config("", ""));
    world.trust();
    world.write("guide.adoc", "text\n");
    world.write("note.md", format!("{FREE}\n"));

    let run = world.lint(&["."]);

    assert_eq!(world.spawns(), 0);
    world.assert_no_requests();
    assert!(
        run.report["documents"]
            .as_array()
            .unwrap()
            .iter()
            .all(|d| d["path"] != "guide.adoc")
    );
}

/// **Routes resolve once, before spawn.** An untrusted extractor plugin never starts, and the
/// run exits 2 with `plugin-untrusted` before any document is linted.
#[test]
fn an_untrusted_extractor_plugin_never_starts() {
    let world = World::new(&[extractor("asciidoc", &[".adoc"])], &adoc_cfg(""));
    world.sync();
    world.write("guide.adoc", "text\n");

    let run = world.lint(&["guide.adoc"]);

    run.assert_refused("plugin-untrusted");
    assert_eq!(world.spawns(), 0);
}

/// **Routes resolve once, before spawn.** The manifest declares each routed hook with the kind
/// the route needs, and each extractor claim (`suffixes`) covers the mapped value. A failed
/// check is `config-hook-unclaimed` with exit 2.
#[rstest]
#[case::hook_not_declared("acme:missing", ".adoc", ".adoc")]
#[case::suffix_not_claimed("acme:asciidoc", ".asc", ".adoc")]
fn a_mapping_the_manifest_does_not_claim_is_config_hook_unclaimed(
    #[case] hook: &str,
    #[case] key: &str,
    #[case] claimed: &str,
) {
    let cfg = config("", &format!("[hooks.extractors]\n{key:?} = {hook:?}\n"));
    let world = World::new(&[extractor("asciidoc", &[claimed])], &cfg);
    world.trust();
    world.write(&format!("guide{key}"), "text\n");

    let run = world.lint(&[&format!("guide{key}")]);

    run.assert_refused("config-hook-unclaimed");
    assert_eq!(world.spawns(), 0);
}

/// **Negotiated claims.** A reply that adds `suffixes` outside the manifest's list for that
/// hook is `plugin-declaration-mismatch`, and the plugin is killed.
#[test]
fn a_reply_that_adds_a_suffix_is_a_declaration_mismatch() {
    let world = world();
    world.write("guide.adoc", "text\n");
    world.script(&json!({"init_hooks": [
        {"kind": "extractor", "id": "asciidoc", "suffixes": [".adoc", ".asc"]},
    ]}));

    let run = world.lint(&["guide.adoc"]);

    assert!(
        run.reported("guide.adoc", "plugin-declaration-mismatch"),
        "{}\n{}",
        run.report,
        run.stderr
    );
    assert_eq!(run.code, Some(2));
    assert!(world.requests("extractor/extract").is_empty());
}

/// **Failure.** An extractor process that dies leaves its file unchecked under the failure's
/// code, and the run exits 2.
#[test]
fn an_extractor_process_that_dies_leaves_the_file_unchecked() {
    let world = world();
    world.write("guide.adoc", "text\n");
    world.script(&json!({"die_on": "extractor/extract"}));

    let run = world.lint(&["guide.adoc"]);

    assert!(
        run.unchecked("guide.adoc")
            .contains(&"plugin-exited".to_owned()),
        "{}",
        run.report
    );
    assert_eq!(run.code, Some(2));
}
