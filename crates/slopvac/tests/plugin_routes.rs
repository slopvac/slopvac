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

/// The manifest hooks of the plugin: a `binary-extractor` hook `office` that reads docx, a
/// `tagger` hook `sentinel` that may emit `acme-sentinel`, and one correctly declared hook of
/// each other kind that `[hooks]` routes.
const HOOKS: &str = "[{ kind = \"binary-extractor\", id = \"office\", formats = [\"docx\"] }, \
     { kind = \"tagger\", id = \"sentinel\", tags = [\"acme-sentinel\"] }, \
     { kind = \"extractor\", id = \"adoc\", suffixes = [\".adoc\"] }, \
     { kind = \"scorer\", id = \"grade\" }, \
     { kind = \"fixer\", id = \"mend\" }, \
     { kind = \"reporter\", id = \"html\" }, \
     { kind = \"recipe\", id = \"setup\", harnesses = [\"zed\"] }]";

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

/// A world whose plugin offers the `office` and `sentinel` hooks and answers each extract with
/// [`SENTINEL`] as the locator. The plugin is synced but not trusted.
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

/// `slopvac doctor --format json` with `env` set: the `routes` of the report, which must fit the
/// published schema.
fn doctor_routes_with(world: &World, env: &[(&str, &str)]) -> Value {
    let out = world
        .slopvac()
        .envs(env.iter().copied())
        .args(["doctor", "--format", "json"])
        .output()
        .expect("run");
    let report: Value = serde_json::from_slice(&out.stdout).unwrap();
    let schema = support::published_validator("doctor-report.schema.json");
    let errors: Vec<String> = schema.iter_errors(&report).map(|e| e.to_string()).collect();
    assert!(errors.is_empty(), "{errors:#?}\n{report}");
    report["routes"].clone()
}

/// `slopvac doctor --format json`: the `routes` of the report.
fn doctor_routes(world: &World) -> Value {
    doctor_routes_with(world, &[])
}

const ROUTED: &str =
    "[formats]\ndocx = \"provider:office\"\n\n[hooks]\ntaggers = [\"provider:sentinel\"]\n";

/// A `[formats]` route to a trusted plugin: the plugin starts once, its extract request is in
/// its log, and the locator that only its reply holds is in the JSON report. The host's unit
/// tests cover one host serving several kinds, since `lint` calls no `[hooks]` kind yet.
#[test]
fn a_trusted_plugin_starts_once_and_its_reply_reaches_the_report() {
    let world = world("[formats]\ndocx = \"provider:office\"\n");
    world
        .slopvac()
        .args(["--offline", "plugins", "trust", "provider"])
        .assert()
        .success();

    let (code, report, err) = lint(&world);

    // The fixture answers no `tagger/tag` request, so the tagger's failure makes the run
    // incomplete. The extract reply still reaches the report.
    assert_eq!(code, Some(2), "{report}\n{err}");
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
/// plugin starts once, for the tagger request of the first document. The fixture answers no
/// tagger request, so the document is unchecked and the run is incomplete. `--explain-config`
/// of that run shows the route with its source and the value it replaced, and starts nothing.
#[test]
fn an_untrusted_hooks_route_stops_lint_and_a_trusted_one_stops_as_unsupported_unspawned() {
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

    assert_eq!(code, Some(2), "{report}\n{err}");
    assert_eq!(world.spawns(), 1, "{err}");
    assert_eq!(
        report["documents"][0]["unchecked"][0]["code"], "method-not-found",
        "{report}"
    );

    // `--explain-config` matches no text and calls no hook, so it shows the route that `lint`
    // routes, with its source and the value that it replaced, and starts nothing more.
    fs::write(
        world.project().join("base.toml"),
        "schema_version = 3\n\n[hooks]\ntaggers = [\"provider:office\"]\n",
    )
    .unwrap();
    world.write_config(
        "schema_version = 3\nextends = [\"base.toml\"]\n\n[[plugins]]\nid = \"provider\"\n\
         source = \"plugins/provider\"\n\n[hooks]\ntaggers = [\"provider:sentinel\"]\n",
    );
    let out = world
        .slopvac()
        .args(["lint", "--explain-config", "--format", "json", "notes.md"])
        .output()
        .expect("run");
    let doc: Value = serde_json::from_slice(&out.stdout).unwrap_or(Value::Null);

    assert_eq!(out.status.code(), Some(0), "{doc}\n{}", stderr(&out));
    let taggers = doc["inputs"][0]["settings"]
        .as_array()
        .and_then(|s| s.iter().find(|s| s["key"] == "hooks.taggers"))
        .unwrap_or_else(|| panic!("no hooks.taggers setting: {doc}"));
    assert_eq!(
        (&taggers["value"], &taggers["source"], &taggers["replaced"]),
        (
            &json!(["provider:sentinel"]),
            &json!({"layer": "project", "file": "slopvac.toml", "line": 9, "column": 1}),
            &json!([{
                "value": ["provider:office"],
                "source": {"layer": "extends", "file": "base.toml", "line": 4, "column": 1},
            }]),
        ),
        "{taggers}"
    );
    assert_eq!(world.spawns(), 1, "the explanation started the plugin");
}

/// Lint `world` with each `(name, extra config)` in `cases` after the plugin entry, and assert
/// that each run exits 2 with the one notice `want` of its case, lints no document and starts
/// nothing. The plugin is synced and trusted once, since its trust does not depend on the config.
fn assert_each_stops_lint(world: &World, cases: &[(&str, &str, &str)]) {
    world
        .slopvac()
        .args(["--offline", "plugins", "trust", "provider"])
        .assert()
        .success();
    fs::write(world.project().join("guide.docx"), docx("Plain words.")).unwrap();
    for (name, extra, want) in cases {
        world.write_config(&config(extra));

        let (code, report, err) = lint_files(world, &["guide.docx", "notes.md"]);

        assert_eq!(code, Some(2), "{name}: {err}");
        assert_eq!(notice_codes(&report), [*want], "{name}: {report}\n{err}");
        assert_eq!(report["documents"], json!([]), "{name}: {report}");
        assert_eq!(world.spawns(), 0, "{name}");
    }
}

/// A `[hooks]` route of each kind that `lint` does not call yet stops the run with
/// `config-hook-unsupported` before any document and any spawn, though the plugin is trusted and
/// its manifest declares the hook as the route needs: no route is accepted and then ignored.
#[test]
fn a_trusted_and_declared_route_of_a_kind_lint_does_not_call_stops_lint_before_any_spawn() {
    let world = world("");

    assert_each_stops_lint(
        &world,
        &[
            (
                "tagger",
                "[hooks]\ntaggers = [\"provider:sentinel\"]\n",
                UNSUPPORTED,
            ),
            (
                "extractor",
                "[hooks.extractors]\n\".adoc\" = \"provider:adoc\"\n",
                UNSUPPORTED,
            ),
            (
                "scorer",
                "[[hooks.scorers]]\nhook = \"provider:grade\"\nmin = 1\n",
                UNSUPPORTED,
            ),
            (
                "fixer",
                "[[hooks.fixers]]\nhook = \"provider:mend\"\nrules = [\"provider:*\"]\n",
                UNSUPPORTED,
            ),
            (
                "reporter",
                "[hooks]\nreporters = [\"provider:html\"]\n",
                UNSUPPORTED,
            ),
            (
                "recipe",
                "[hooks]\nrecipes = [\"provider:setup\"]\n",
                UNSUPPORTED,
            ),
        ],
    );
}

const UNSUPPORTED: &str = "config-hook-unsupported";

/// A route that the manifest does not declare with the kind or the claim the key needs stops
/// `lint` with `config-hook-unclaimed` before any spawn, and so does an options table for a hook
/// that no reporter or recipe list names, with `config-hook-options-invalid`. Each check comes
/// before the kind check, so none of these runs reports `config-hook-unsupported`.
#[test]
fn a_route_the_manifest_does_not_claim_stops_lint_before_any_spawn() {
    let world = world("");

    assert_each_stops_lint(
        &world,
        &[
            (
                "unknown_hook",
                "[hooks]\ntaggers = [\"provider:nope\"]\n",
                "config-hook-unclaimed",
            ),
            (
                "wrong_kind",
                "[hooks]\ntaggers = [\"provider:office\"]\n",
                "config-hook-unclaimed",
            ),
            (
                "unlisted_plugin",
                "[hooks]\ntaggers = [\"acme:sentinel\"]\n",
                "config-hook-unclaimed",
            ),
            (
                "unclaimed_suffix",
                "[hooks.extractors]\n\".zzq\" = \"provider:adoc\"\n",
                "config-hook-unclaimed",
            ),
            (
                "built_in_suffix",
                "[hooks.extractors]\n\".tpl.md\" = \"provider:adoc\"\n",
                "config-invalid-value",
            ),
            (
                "options_without_a_selector",
                "[hooks]\ntaggers = [\"provider:sentinel\"]\n\n\
                 [hooks.options.\"provider:sentinel\"]\nx = 1\n",
                "config-hook-options-invalid",
            ),
        ],
    );
}

/// `slopvac doctor` reports each route with its status, before and after trust, and starts no
/// plugin. A trusted tagger route is `unsupported`, as `lint` refuses it, and a route to a
/// trusted plugin that the config no longer lists is `unclaimed`, as `lint` refuses it. A
/// malformed `SLOPVAC_TRUST` makes each route `refused` with the code `trust-env-invalid`, not
/// `not-installed`, since the plugin is installed.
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
    let bad_trust = doctor_routes_with(&world, &[("SLOPVAC_TRUST", "not-a-hash")]);
    // The plugin stays locked and trusted, but the config no longer lists it, so a run does not
    // load it and refuses its routes as unclaimed.
    world.write_config(&format!("schema_version = 3\n\n{ROUTED}"));
    let unlisted = doctor_routes(&world);

    let entry = |kind: &str, hook: &str, status: &str| json!({"kind": kind, "hook": hook, "status": status, "code": null});
    assert_eq!(
        before,
        json!([
            entry("binary-extractor", "provider:office", "untrusted"),
            entry("tagger", "provider:sentinel", "untrusted"),
        ])
    );
    assert_eq!(
        after,
        json!([
            entry("binary-extractor", "provider:office", "ready"),
            entry("tagger", "provider:sentinel", "unsupported"),
        ])
    );
    let refused = |kind: &str, hook: &str| json!({"kind": kind, "hook": hook, "status": "refused", "code": "trust-env-invalid"});
    assert_eq!(
        bad_trust,
        json!([
            refused("binary-extractor", "provider:office"),
            refused("tagger", "provider:sentinel"),
        ])
    );
    assert_eq!(
        unlisted,
        json!([
            entry("binary-extractor", "provider:office", "unclaimed"),
            entry("tagger", "provider:sentinel", "unclaimed"),
        ])
    );
    assert_eq!(world.spawns(), 0);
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
