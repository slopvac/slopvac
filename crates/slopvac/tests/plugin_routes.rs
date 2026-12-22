//! The run's route table and plugin host, end to end (config.md, section 1.3.4; plugin-protocol.md,
//! section 1).
//!
//! The plugin is the real plugin process of `review_plugin`, written into the project by the
//! test and run through the built binary. It declares a `binary-extractor` hook that `[formats]`
//! routes and a `tagger` hook that `[hooks] taggers` routes, and it logs each start and each
//! extract request. Nothing in the binary is replaced.
//!
//! These tests start the binary several times each (sync, trust, lint), so each takes about a
//! second. They guard the trust and claim gates that must hold before any plugin starts, which a
//! pull request that touches routing must not break.
#![allow(
    clippy::expect_used,
    clippy::panic,
    clippy::unwrap_used,
    reason = "test code: a panic is a failed test"
)]
#![cfg(unix)]

mod binary_run;
mod review_plugin;
mod support;

use std::fs;

use review_plugin::{World, stderr};
use serde_json::{Value, json};

/// The manifest hooks of the plugin: a `binary-extractor` hook `office` that reads docx, and a
/// `tagger` hook `sentinel` that may emit `acme-sentinel`.
const HOOKS: &str = "[{ kind = \"binary-extractor\", id = \"office\", formats = [\"docx\"] }, \
     { kind = \"tagger\", id = \"sentinel\", tags = [\"acme-sentinel\"] }]";

/// A locator that only the plugin's reply holds, so its presence in the report proves that the
/// plugin read the file.
const SENTINEL: &str = "acme-sentinel-zq7";

/// The config that lists the plugin, with `extra` after the plugin entry.
fn config(extra: &str) -> String {
    format!(
        "schema_version = 3\n\n[[plugins]]\nid = \"provider\"\nsource = \"plugins/provider\"\n\n\
         {extra}"
    )
}

/// A world whose plugin offers both hooks and answers each extract with [`SENTINEL`] as the
/// locator. The plugin is synced but not trusted.
fn world(extra: &str) -> World {
    let world = World::with_hooks(("", ""), &config(extra), HOOKS);
    world.script(&json!({
        "offer_hooks": [
            {"kind": "binary-extractor", "id": "office", "formats": ["docx"]},
            {"kind": "tagger", "id": "sentinel"},
        ],
        "extract_locator": SENTINEL,
    }));
    world
        .slopvac()
        .args(["--offline", "plugins", "sync"])
        .assert()
        .success();
    world
}

/// A Word document whose one paragraph reads `text`.
fn docx(text: &str) -> Vec<u8> {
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
    binary_run::zip(&[
        ("[Content_Types].xml", types.as_bytes()),
        ("_rels/.rels", rels.as_bytes()),
        ("word/document.xml", body.as_bytes()),
    ])
}

/// `slopvac lint --format json guide.docx notes.md`: the exit code, the report and stderr.
fn lint(world: &World) -> (Option<i32>, Value, String) {
    fs::write(world.project().join("guide.docx"), docx("Plain words.")).unwrap();
    lint_files(world, &["guide.docx", "notes.md"])
}

/// `slopvac lint --format json` on `files`, with `notes.md` written: the exit code, the report
/// and stderr.
fn lint_files(world: &World, files: &[&str]) -> (Option<i32>, Value, String) {
    fs::write(
        world.project().join("notes.md"),
        "# Notes\n\nWe leverage synergy.\n",
    )
    .unwrap();
    let out = world
        .slopvac()
        .args(["lint", "--format", "json"])
        .args(files)
        .output()
        .expect("run");
    let report = serde_json::from_slice(&out.stdout).unwrap_or(Value::Null);
    (out.status.code(), report, stderr(&out))
}

/// The code of each notice of `report`.
fn notice_codes(report: &Value) -> Vec<&str> {
    report["notices"]
        .as_array()
        .into_iter()
        .flatten()
        .filter_map(|n| n["code"].as_str())
        .collect()
}

/// The extract requests the plugin received, as `(hook, format)`.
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

/// `slopvac doctor --format json`: the `routes` of the report.
fn doctor_routes(world: &World) -> Value {
    let out = world
        .slopvac()
        .args(["doctor", "--format", "json"])
        .output()
        .expect("run");
    let report: Value = serde_json::from_slice(&out.stdout).unwrap();
    report["routes"].clone()
}

const ROUTED: &str =
    "[formats]\ndocx = \"provider:office\"\n\n[hooks]\ntaggers = [\"provider:sentinel\"]\n";

/// One host serves every kind the run routes to a plugin: with a `[formats]` route and a
/// `[hooks]` route to the same trusted plugin, the plugin starts once, its extract request is in
/// its log, and the locator that only its reply holds is in the JSON report.
#[test]
fn a_trusted_plugin_starts_once_and_its_reply_reaches_the_report() {
    let world = world(ROUTED);
    world
        .slopvac()
        .args(["--offline", "plugins", "trust", "provider"])
        .assert()
        .success();

    let (code, report, err) = lint(&world);

    assert_ne!(code, Some(2), "{report}\n{err}");
    assert_eq!(world.spawns(), 1, "{err}");
    assert!(
        extracts(&world).contains(&("office".to_owned(), "docx".to_owned())),
        "{:?}",
        extracts(&world)
    );
    let guide = report["documents"]
        .as_array()
        .unwrap()
        .iter()
        .find(|d| d["path"] == "guide.docx")
        .unwrap_or_else(|| panic!("no guide.docx: {report}"));
    let locators: Vec<&str> = guide["findings"]
        .as_array()
        .unwrap()
        .iter()
        .filter_map(|f| f["origin"]["locator"].as_str())
        .collect();
    assert!(locators.contains(&SENTINEL), "{guide}");
}

/// A `[hooks]` route to a plugin that is not trusted stops `lint` before any document and any
/// spawn, with `plugin-untrusted`. Once trusted, the same run passes the preflight, and the
/// tagger, which `lint` does not call yet, starts nothing: the host starts a plugin only for a
/// request.
#[test]
fn an_untrusted_hooks_route_stops_lint_and_a_trusted_one_starts_nothing_unasked() {
    let world = world("[hooks]\ntaggers = [\"provider:sentinel\"]\n");

    let (code, report, err) = lint_files(&world, &["notes.md"]);

    assert_eq!(code, Some(2), "{err}");
    assert_eq!(notice_codes(&report), ["plugin-untrusted"], "{report}");
    assert_eq!(report["documents"], json!([]), "{report}");
    assert_eq!(world.spawns(), 0);

    world
        .slopvac()
        .args(["--offline", "plugins", "trust", "provider"])
        .assert()
        .success();
    let (code, report, err) = lint_files(&world, &["notes.md"]);

    assert_ne!(code, Some(2), "{report}\n{err}");
    assert_eq!(world.spawns(), 0, "a tagger route started the plugin");
}

/// A route that the manifest does not declare with the kind or the claim the key needs stops
/// `lint` with `config-hook-unclaimed` before any spawn, and so does an options table for a hook
/// that no reporter or recipe list names, with `config-hook-options-invalid`.
#[rstest::rstest]
#[case::unknown_hook("[hooks]\ntaggers = [\"provider:nope\"]\n", "config-hook-unclaimed")]
#[case::wrong_kind("[hooks]\ntaggers = [\"provider:office\"]\n", "config-hook-unclaimed")]
#[case::unlisted_plugin("[hooks]\ntaggers = [\"acme:sentinel\"]\n", "config-hook-unclaimed")]
#[case::unclaimed_suffix(
    "[hooks.extractors]\n\".adoc\" = \"provider:sentinel\"\n",
    "config-hook-unclaimed"
)]
#[case::built_in_suffix(
    "[hooks.extractors]\n\".tpl.md\" = \"provider:sentinel\"\n",
    "config-invalid-value"
)]
#[case::options_without_a_selector(
    "[hooks]\ntaggers = [\"provider:sentinel\"]\n\n[hooks.options.\"provider:sentinel\"]\nx = 1\n",
    "config-hook-options-invalid"
)]
fn a_route_the_manifest_does_not_claim_stops_lint_before_any_spawn(
    #[case] extra: &str,
    #[case] want: &str,
) {
    let world = world(extra);
    world
        .slopvac()
        .args(["--offline", "plugins", "trust", "provider"])
        .assert()
        .success();

    let (code, report, err) = lint(&world);

    assert_eq!(code, Some(2), "{err}");
    assert_eq!(notice_codes(&report), [want], "{report}\n{err}");
    assert_eq!(world.spawns(), 0);
}

/// `slopvac doctor` reports each route with its status, before and after trust, and starts no
/// plugin.
#[test]
fn doctor_reports_each_route_and_starts_nothing() {
    let world = world(ROUTED);

    let before = doctor_routes(&world);
    world
        .slopvac()
        .args(["--offline", "plugins", "trust", "provider"])
        .assert()
        .success();
    let after = doctor_routes(&world);

    assert_eq!(
        before,
        json!([
            {"kind": "binary-extractor", "hook": "provider:office", "status": "untrusted"},
            {"kind": "tagger", "hook": "provider:sentinel", "status": "untrusted"},
        ])
    );
    assert_eq!(
        after,
        json!([
            {"kind": "binary-extractor", "hook": "provider:office", "status": "ready"},
            {"kind": "tagger", "hook": "provider:sentinel", "status": "ready"},
        ])
    );
    assert_eq!(world.spawns(), 0);
}

/// `[hooks]` is project-scoped, and a later layer replaces each list: a project config that
/// extends a base sets its own `taggers`, and `--explain-config` names the project file as the
/// source and the base value as replaced.
#[test]
fn a_later_layer_replaces_a_hooks_list_and_explain_config_names_both() {
    let world = world("");
    fs::write(
        world.project().join("base.toml"),
        "schema_version = 3\n\n[hooks]\ntaggers = [\"provider:office\"]\n",
    )
    .unwrap();
    world.write_config(
        "schema_version = 3\nextends = [\"base.toml\"]\n\n[[plugins]]\nid = \"provider\"\n\
         source = \"plugins/provider\"\n\n[hooks]\ntaggers = [\"provider:sentinel\"]\n",
    );
    fs::write(world.project().join("notes.md"), "# Notes\n").unwrap();
    world
        .slopvac()
        .args(["--offline", "plugins", "trust", "provider"])
        .assert()
        .success();

    let out = world
        .slopvac()
        .args(["lint", "--explain-config", "--format", "json", "notes.md"])
        .output()
        .expect("run");
    let doc: Value = serde_json::from_slice(&out.stdout).unwrap();
    let setting = doc["inputs"][0]["settings"]
        .as_array()
        .unwrap()
        .iter()
        .find(|s| s["key"] == "hooks.taggers")
        .unwrap_or_else(|| panic!("no hooks.taggers: {doc}"))
        .clone();

    assert_eq!(setting["value"], json!(["provider:sentinel"]), "{setting}");
    assert_eq!(setting["source"]["file"], "slopvac.toml", "{setting}");
    assert_eq!(
        setting["replaced"][0]["value"],
        json!(["provider:office"]),
        "{setting}"
    );
    assert_eq!(setting["replaced"][0]["source"]["file"], "base.toml");
}

/// `[review] provider` is an allowlist of its own: a `[hooks]` table that does not name the
/// provider leaves `slopvac review` working through it.
#[test]
fn the_review_provider_runs_beside_a_hooks_table_that_does_not_name_it() {
    let world = World::new(
        ("# Doc\n\nOld text.\n", "# Doc\n\nNew text.\n"),
        &format!("{}\n[hooks]\nreporters = []\n", review_plugin::configured()),
    );
    world.trust();

    let out = world.review(&[]);

    assert_eq!(out.status.code(), Some(0), "{}", stderr(&out));
    assert_eq!(world.requests().len(), 1);
}
