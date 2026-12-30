//! `slopvac lint` routes a binary format that the `[formats]` table maps to the mapped hook
//! (config.md, section 1.3.3; plugin-protocol.md, section 5.5.1, check H43).
//!
//! The plugin is the real plugin process of `review_plugin`, offered with a `binary-extractor`
//! hook. It records each `binary-extractor/extract` request, so a test sees which hook got
//! which file. Nothing in the binary is replaced.
#![allow(
    clippy::expect_used,
    clippy::panic,
    clippy::unwrap_used,
    reason = "test code: a panic is a failed test"
)]
#![cfg(unix)]

use crate::binary_run;
use crate::review_plugin;

use std::fs;

use slopvac_fs::fork_fence::FencedCommand as _;

use review_plugin::{World, stderr};
use rstest::rstest;
use serde_json::{Value, json};

/// The manifest hooks of the plugin: one `binary-extractor` hook `office` that reads docx and
/// pptx.
const HOOKS: &str =
    "[{ kind = \"binary-extractor\", id = \"office\", formats = [\"docx\", \"pptx\"] }]";

/// The config that lists the plugin and sets `[formats]` to `formats`.
fn config(formats: &str) -> String {
    format!(
        "schema_version = 3\n\n[[plugins]]\nid = \"provider\"\nsource = \"plugins/provider\"\n\n\
         [formats]\n{formats}"
    )
}

/// A trusted plugin with the `office` hook in its `initialize` reply, and `formats` as the table.
fn world(formats: &str) -> World {
    let world = World::with_hooks(("", ""), &config(formats), HOOKS);
    world.trust();
    world.script(&json!({
        "offer_hooks": [{"kind": "binary-extractor", "id": "office", "formats": ["docx", "pptx"]}],
    }));
    world
}

/// A Word document whose one paragraph reads `text`.
fn docx(text: &str) -> Vec<u8> {
    docx_with(text, &[])
}

/// As [`docx`], with a stored `padding.bin` entry of `padding` bytes.
fn docx_with(text: &str, padding: &[u8]) -> Vec<u8> {
    let main = "application/vnd.openxmlformats-officedocument.wordprocessingml.document.main+xml";
    let rel = "http://schemas.openxmlformats.org/officeDocument/2006/relationships/officeDocument";
    let types = format!(
        "<?xml version=\"1.0\"?><Types xmlns=\"http://schemas.openxmlformats.org/package/2006/content-types\"><Override PartName=\"/word/document.xml\" ContentType=\"{main}\"/></Types>"
    );
    let rels = format!(
        "<?xml version=\"1.0\"?><Relationships xmlns=\"http://schemas.openxmlformats.org/package/2006/relationships\"><Relationship Id=\"rId1\" Type=\"{rel}\" Target=\"word/document.xml\"/></Relationships>"
    );
    let body = format!(
        "<?xml version=\"1.0\"?><w:document xmlns:w=\"http://schemas.openxmlformats.org/wordprocessingml/2006/main\"><w:body><w:p><w:r><w:t>{text}</w:t></w:r></w:p></w:body></w:document>"
    );
    let mut entries: Vec<(&str, &[u8])> = vec![
        ("[Content_Types].xml", types.as_bytes()),
        ("_rels/.rels", rels.as_bytes()),
        ("word/document.xml", body.as_bytes()),
    ];
    if !padding.is_empty() {
        entries.push(("padding.bin", padding));
    }
    binary_run::zip(&entries)
}

/// The extract requests the plugin received: `(extractor, format)` for each document.
fn extracts(world: &World) -> Vec<(String, String)> {
    fs::read_to_string(world.logs().join("extracts"))
        .unwrap_or_default()
        .lines()
        .map(|l| {
            let v: Value = serde_json::from_str(l).unwrap();
            (
                v["extractor"].as_str().unwrap().to_owned(),
                v["format"].as_str().unwrap().to_owned(),
            )
        })
        .collect()
}

/// `slopvac lint --format json` on the files `names`: the exit code, the report and stderr.
fn lint(world: &World, files: &[(&str, Vec<u8>)]) -> (Option<i32>, Value, String) {
    lint_with(world, &[], files)
}

/// As [`lint`], with the global options `global` before `lint`.
fn lint_with(
    world: &World,
    global: &[&str],
    files: &[(&str, Vec<u8>)],
) -> (Option<i32>, Value, String) {
    for (name, bytes) in files {
        fs::write(world.project().join(name), bytes).unwrap();
    }
    let mut cmd = world
        .slopvac()
        .args(global)
        .args(["lint", "--format", "json"]);
    for (name, _) in files {
        cmd = cmd.arg(name);
    }
    let out = cmd.output().expect("run");
    let report = serde_json::from_slice(&out.stdout).unwrap_or(Value::Null);
    (out.status.code(), report, stderr(&out))
}

/// The report document at `path`.
fn document<'a>(report: &'a Value, path: &str) -> &'a Value {
    report["documents"]
        .as_array()
        .and_then(|docs| docs.iter().find(|d| d["path"] == path))
        .unwrap_or_else(|| panic!("no document {path}: {report}"))
}

/// The `unchecked` codes of the document at `path`.
fn unchecked<'a>(report: &'a Value, path: &str) -> Vec<&'a str> {
    document(report, path)["unchecked"]
        .as_array()
        .unwrap()
        .iter()
        .filter_map(|u| u["code"].as_str())
        .collect()
}

/// H43, mapped: the plugin hook that `[formats]` names reads the file, the built-in does not,
/// and the plugin's text is linted.
#[test]
fn a_format_mapped_to_a_plugin_hook_goes_to_that_hook() {
    let world = world("docx = \"provider:office\"\n");

    let (code, report, err) = lint(&world, &[("guide.docx", docx("Plain words."))]);

    // The run extracts a container once to choose its settings and once to lint it, as it
    // does with the built-in extractor.
    let sent = extracts(&world);
    assert!(!sent.is_empty(), "the plugin got no request");
    assert!(
        sent.iter()
            .all(|(hook, format)| hook == "office" && format == "docx"),
        "{sent:?}"
    );
    assert_eq!(
        unchecked(&report, "guide.docx"),
        Vec::<&str>::new(),
        "{report}\n{err}"
    );
    let findings = document(&report, "guide.docx")["findings"]
        .as_array()
        .unwrap();
    assert!(
        findings.iter().any(|f| f["rule_id"] == binary_run::RULE),
        "the plugin's text `We leverage synergy.` is linted: {report}"
    );
    assert_ne!(code, Some(2), "{err}");
    assert_eq!(world.spawns(), 1);
}

/// A mapping to the built-in extractor keeps the file in the host: the plugin records no start,
/// and the format is not ambiguous.
#[test]
fn a_format_mapped_to_the_built_in_goes_to_the_built_in() {
    let world = world("docx = \"core:office\"\n");

    let (code, report, err) = lint(&world, &[("guide.docx", docx("We leverage synergy."))]);

    assert_eq!(
        unchecked(&report, "guide.docx"),
        Vec::<&str>::new(),
        "{report}\n{err}"
    );
    assert_ne!(code, Some(2), "{err}");
    assert_eq!(world.spawns(), 0, "the plugin started");
}

/// Without a mapping for the format, the plugin and the built-in both claim it: no extractor
/// reads the file, it is `binary-format-ambiguous`, and the plugin records no start.
#[test]
fn an_unmapped_format_two_hooks_claim_stays_ambiguous() {
    let world = world("pptx = \"provider:office\"\n");

    let (code, report, err) = lint(&world, &[("guide.docx", docx("We leverage synergy."))]);

    assert_eq!(
        unchecked(&report, "guide.docx"),
        ["binary-format-ambiguous"],
        "{report}"
    );
    let message = document(&report, "guide.docx")["unchecked"][0]["message"]
        .as_str()
        .unwrap();
    for named in [
        "`plugin provider:office`",
        "`core:office`",
        "`formats.docx`",
    ] {
        assert!(message.contains(named), "{named} not in {message}");
    }
    assert_eq!(code, Some(2), "{err}");
    assert_eq!(world.spawns(), 0, "the plugin started");
}

/// A failure of the mapped hook makes that document unchecked under the failure's code and
/// the run exit 2, while another document of the run still lints. No text the plugin sent
/// reaches the report or stderr.
#[rstest]
#[case::exited_during_the_call(json!({"extract": "exit"}), None, "plugin-exited")]
#[case::invalid_output(json!({"extract": "invalid"}), None, "plugin-output-invalid")]
#[case::too_large_for_the_plugin(json!({}), Some(1_100_000), "message-too-large")]
fn heavy_a_failure_of_the_mapped_hook_leaves_its_document_unchecked(
    #[case] mut script: Value,
    #[case] padding: Option<usize>,
    #[case] want: &str,
) {
    let world = world("docx = \"provider:office\"\n");
    script["offer_hooks"] =
        json!([{"kind": "binary-extractor", "id": "office", "formats": ["docx", "pptx"]}]);
    world.script(&script);
    let padding = vec![0_u8; padding.unwrap_or(0)];

    let (code, report, err) = lint(
        &world,
        &[
            ("guide.docx", docx_with("Plain words.", &padding)),
            ("notes.md", b"# Notes\n\nWe leverage synergy.\n".to_vec()),
        ],
    );

    assert_eq!(unchecked(&report, "guide.docx"), [want], "{report}\n{err}");
    assert!(
        !document(&report, "notes.md")["findings"]
            .as_array()
            .unwrap()
            .is_empty(),
        "the other document still lints: {report}"
    );
    assert_eq!(code, Some(2), "{err}");
    let all = format!("{report}{err}");
    assert!(!all.contains("PLUGIN-SECRET"), "plugin text leaked: {all}");
}

// The cases of `heavy_a_failure_of_the_mapped_hook_leaves_its_document_unchecked` that run in the nightly tier.
#[rstest]
#[case::timed_out_at_the_start(json!({"init": "hang"}), None, "plugin-timeout")]
fn nightly_a_failure_of_the_mapped_hook_leaves_its_document_unchecked(
    #[case] script: Value,
    #[case] padding: Option<usize>,
    #[case] want: &str,
) {
    heavy_a_failure_of_the_mapped_hook_leaves_its_document_unchecked(script, padding, want);
}

/// `lint --explain-config` reads a binary input through the extractor that `[formats]` maps it
/// to, so it shuts that plugin down and counts its last output before it settles its exit code,
/// as `lint` does (threat model P3). The extraction succeeds in both cases; at `shutdown` the
/// plugin sends `noise` unsolicited messages. 1,000 is its cap and leaves the explanation
/// complete; 1,001 crosses it during the final drain only, which makes the explanation
/// incomplete with the protocol violation.
#[rstest]
#[case::at_the_cap(1000, 0, &[][..])]
#[case::past_the_cap(1001, 2, &["plugin-protocol-violation"][..])]
fn heavy_an_explanation_counts_the_final_drain_of_the_mapped_extractor(
    #[case] noise: usize,
    #[case] want_code: i32,
    #[case] want_errors: &[&str],
) {
    let world = world("docx = \"provider:office\"\n");
    world.script(&json!({
        "offer_hooks": [{"kind": "binary-extractor", "id": "office", "formats": ["docx", "pptx"]}],
        "shutdown_noise": noise,
    }));
    fs::write(world.project().join("guide.docx"), docx("Plain words.")).unwrap();

    let out = world
        .slopvac()
        .args(["lint", "--explain-config", "--format", "json", "guide.docx"])
        .output()
        .expect("run");

    let err = stderr(&out);
    assert_eq!(world.spawns(), 1, "{err}");
    assert!(
        !extracts(&world).is_empty(),
        "the extractor got no request: {err}"
    );
    let explained: Value = serde_json::from_slice(&out.stdout).expect("an explanation on stdout");
    let inputs: Vec<&Value> = explained["inputs"]
        .as_array()
        .unwrap()
        .iter()
        .map(|input| &input["path"])
        .collect();
    assert_eq!(inputs, ["guide.docx"], "{explained}");
    let codes: Vec<&str> = err
        .lines()
        .filter_map(|l| l.strip_prefix("error[")?.split_once(']'))
        .map(|(code, _)| code)
        .collect();
    assert_eq!(codes, want_errors, "{err}");
    assert_eq!(out.status.code(), Some(want_code), "{err}");
}

/// A mapped plugin that is not trusted never starts: the run's preflight refuses it under the
/// trust gate's code before any document is linted, and the run exits 2.
#[test]
fn an_untrusted_mapped_plugin_stops_the_run_before_any_document_and_never_starts() {
    let world = World::with_hooks(("", ""), &config("docx = \"provider:office\"\n"), HOOKS);
    world
        .slopvac()
        .args(["--offline", "plugins", "sync"])
        .assert()
        .success();

    let (code, report, err) = lint(
        &world,
        &[
            ("guide.docx", docx("Plain words.")),
            ("notes.md", b"# Notes\n\nWe leverage synergy.\n".to_vec()),
        ],
    );

    assert_eq!(code, Some(2), "{err}");
    assert_eq!(
        report["notices"][0]["code"], "plugin-untrusted",
        "{report}\n{err}"
    );
    assert_eq!(
        report["documents"],
        json!([]),
        "no document was linted: {report}"
    );
    assert_eq!(world.spawns(), 0, "an untrusted plugin started");
}

/// A mapped plugin that declares `network = true` never starts under `--offline`: the run's
/// preflight refuses it under `offline-network-needed` before any document, and the run exits 2.
#[test]
fn a_mapped_network_plugin_never_starts_offline() {
    let world = World::with_network_hooks(("", ""), &config("docx = \"provider:office\"\n"), HOOKS);
    world.trust();
    world.script(&json!({
        "offer_hooks": [{"kind": "binary-extractor", "id": "office", "formats": ["docx", "pptx"]}],
    }));

    let (code, report, err) = lint_with(
        &world,
        &["--offline"],
        &[("guide.docx", docx("Plain words."))],
    );

    assert_eq!(code, Some(2), "{err}");
    assert_eq!(
        report["notices"][0]["code"], "offline-network-needed",
        "{report}\n{err}"
    );
    assert_eq!(
        report["documents"],
        json!([]),
        "no document was linted: {report}"
    );
    assert_eq!(world.spawns(), 0, "a network plugin started offline");
}

/// Invalid output on the probe's request is the document's failure even when the plugin
/// answers a later request: the run reports `plugin-output-invalid` and exits 2.
#[test]
fn a_failure_on_the_first_request_is_not_lost_to_a_later_success() {
    let world = world("docx = \"provider:office\"\n");
    world.script(&json!({
        "offer_hooks": [{"kind": "binary-extractor", "id": "office", "formats": ["docx", "pptx"]}],
        "extract": "invalid_first",
    }));

    let (code, report, err) = lint(&world, &[("guide.docx", docx("Plain words."))]);

    assert_eq!(
        unchecked(&report, "guide.docx"),
        ["plugin-output-invalid"],
        "{report}\n{err}"
    );
    assert_eq!(code, Some(2), "{err}");
}

/// The config location in `config-format-unclaimed` is escaped: a control character in the
/// name of an extended file never reaches stderr raw.
#[test]
fn an_unclaimed_mapping_escapes_the_config_file_name() {
    let world = world("");
    let base = "base\u{1b}[31m.toml";
    fs::write(
        world.project().join(base),
        "schema_version = 3\n\n[formats]\ndocx = \"acme:office\"\n",
    )
    .unwrap();
    world.write_config(
        "schema_version = 3\nextends = [\"base\\u001b[31m.toml\"]\n\n[[plugins]]\n\
         id = \"provider\"\nsource = \"plugins/provider\"\n",
    );

    let (code, _, err) = lint(&world, &[("guide.docx", docx("Plain words."))]);

    assert_eq!(code, Some(2), "{err}");
    let line = err
        .lines()
        .find(|l| l.starts_with("error[config-format-unclaimed]: "))
        .unwrap_or_else(|| panic!("no config-format-unclaimed error:\n{err}"));
    assert!(line.contains("base"), "{line}");
    assert!(
        !err.contains('\u{1b}'),
        "a raw control character reached stderr: {err:?}"
    );
}

/// A mapping that names no hook of the format stops the run with `config-format-unclaimed`,
/// which names the key and every hook that reads the format.
#[rstest]
#[case::unknown_plugin("docx = \"acme:office\"\n", "acme:office")]
#[case::unknown_hook("docx = \"provider:slides\"\n", "provider:slides")]
#[case::hook_without_the_format("odt = \"provider:office\"\n", "provider:office")]
#[case::unknown_built_in("docx = \"core:diagrams\"\n", "core:diagrams")]
fn heavy_a_mapping_to_a_hook_that_does_not_read_the_format_is_refused(
    #[case] formats: &str,
    #[case] hook: &str,
) {
    let world = world(formats);

    let (code, _, err) = lint(&world, &[("guide.docx", docx("Plain words."))]);

    assert_eq!(code, Some(2), "{err}");
    let line = err
        .lines()
        .find(|l| l.starts_with("error[config-format-unclaimed]: "))
        .unwrap_or_else(|| panic!("no config-format-unclaimed error:\n{err}"));
    assert!(line.contains(&format!("`{hook}`")), "{line}");
    assert!(line.contains("slopvac.toml"), "{line}");
    assert_eq!(world.spawns(), 0, "the plugin started");
}

/// The mapped plugin-and-built-in case of `binary-format-routing.json`, run through the
/// binary: only the mapped hook gets the file, and the exit is the vector's.
#[test]
fn heavy_the_mapped_plugin_and_built_in_routing_vector_holds() {
    let vectors: Value = serde_json::from_str(include_str!(
        "../../../../schemas/v3/conformance/plugin-protocol/binary-format-routing.json"
    ))
    .unwrap();
    let case = vectors["cases"]
        .as_array()
        .unwrap()
        .iter()
        .find(|c| c["id"] == "plugin-and-built-in-mapped")
        .expect("the vector case");
    let (_, hook) = case["mapping"].as_str().unwrap().split_once(':').unwrap();
    let format = case["format"].as_str().unwrap();
    let world = world(&format!("{format} = \"provider:{hook}\"\n"));
    world.script(&json!({
        "offer_hooks": [{"kind": "binary-extractor", "id": hook, "formats": [format]}],
        "extract_text": "Plain words.",
    }));

    let (code, report, err) = lint(&world, &[("guide.docx", docx("Plain words."))]);

    assert_eq!(
        code.map(i64::from),
        case["exit"].as_i64(),
        "{report}\n{err}"
    );
    let sent = extracts(&world);
    assert!(!sent.is_empty(), "the mapped hook got no request");
    assert!(
        sent.iter().all(|(h, f)| h == hook && f == format),
        "{sent:?}"
    );
    assert_eq!(case["unchecked"], json!([]));
    assert_eq!(
        unchecked(&report, "guide.docx"),
        Vec::<&str>::new(),
        "{report}"
    );
}

/// A nested project at `dir` of `world` that does not extend the root config: a copy of the
/// root config, the plugin and the lock, with the plugin trusted there.
fn nested(world: &World, dir: &str) {
    fn copy_tree(from: &std::path::Path, to: &std::path::Path) {
        fs::create_dir_all(to).unwrap();
        for entry in fs::read_dir(from).unwrap() {
            let entry = entry.unwrap();
            let target = to.join(entry.file_name());
            if entry.file_type().unwrap().is_dir() {
                copy_tree(&entry.path(), &target);
            } else {
                fs::copy(entry.path(), target).unwrap();
            }
        }
    }
    let project = world.project();
    let nested = project.join(dir);
    for sub in ["plugins", ".slopvac"] {
        copy_tree(&project.join(sub), &nested.join(sub));
    }
    fs::copy(project.join("slopvac.toml"), nested.join("slopvac.toml")).unwrap();
    world
        .slopvac()
        .current_dir(&nested)
        .args(["--offline", "plugins", "trust", "provider"])
        .assert()
        .success();
}

/// The plugins of one config end before those of the next config start (config.md, section
/// 1.3.5), in `lint --explain-config` as in `lint`. The root config and `c/` each map docx to
/// their own copy of the extractor; for `a.docx c/b.docx`, the plugin of the root is shut down
/// before the plugin of `c/` is initialized.
#[rstest]
#[case::explain(&["lint", "--explain-config", "--format", "json"][..], 2, "inputs")]
#[case::lint(&["lint", "--format", "json"][..], 4, "documents")]
fn nightly_the_extractor_of_one_config_ends_before_the_next_config_starts(
    #[case] command: &[&str],
    #[case] requests: usize,
    #[case] records: &str,
) {
    let world = world("docx = \"provider:office\"\n");
    nested(&world, "c");
    fs::write(world.project().join("a.docx"), docx("Plain words.")).unwrap();
    fs::write(world.project().join("c/b.docx"), docx("Other words.")).unwrap();

    let out = world
        .fenced()
        .args(command)
        .args(["a.docx", "c/b.docx"])
        .output_fenced()
        .expect("run");

    let err = stderr(&out);
    // `lint` may fail the gate on the words; neither command is incomplete, and each exits.
    assert!(
        matches!(out.status.code(), Some(0 | 1)),
        "{:?}: {err}",
        out.status
    );
    // Each input reaches the output after its plugin is shut down.
    let report: Value = serde_json::from_slice(&out.stdout).expect("a JSON report");
    let paths: Vec<&str> = report[records]
        .as_array()
        .into_iter()
        .flatten()
        .filter_map(|r| r["path"].as_str())
        .collect();
    assert_eq!(paths, ["a.docx", "c/b.docx"], "{report}");
    // The probe reads each container once; `lint` reads it again for the lint.
    assert_eq!(extracts(&world).len(), requests, "{err}");
    let lifecycle: Vec<String> = world
        .methods()
        .into_iter()
        .filter(|m| m == "initialize" || m == "shutdown")
        .collect();
    assert_eq!(
        lifecycle,
        ["initialize", "shutdown", "initialize", "shutdown"],
        "{err}"
    );
}
