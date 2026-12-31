//! Contract tests for the environment of a code plugin (config.md, section 1.3.1;
//! plugins.md, section 2; plugin-protocol.md, section 11.1), through the installed binary.
//!
//! The fixture plugin records the environment it started with (`environ.json`, read from
//! `/proc/self/environ` on Linux), so each test compares the whole child environment, names
//! and values, with what the contract allows: the host's constants `PATH=/usr/bin:/bin` and
//! `LANG=C.UTF-8`, and each variable that both the root config's `[[plugins]]` entry and the
//! manifest name and the slopvac process sets. Every parent value differs from the constants,
//! so an inherited variable cannot pass.
#![allow(
    clippy::expect_used,
    clippy::panic,
    clippy::unwrap_used,
    reason = "test code: a panic is a failed test"
)]
#![cfg(target_os = "linux")]

use std::collections::BTreeMap;

use crate::hooks_s2_support;

use hooks_s2_support::{World, tagger};
use rstest::rstest;
use serde_json::json;
use slopvac_fs::fork_fence::FencedCommand as _;

/// The value of `TOKEN` in the slopvac process, a synthetic secret.
const SECRET: &str = "synthetic-secret-c0ffee42";

/// The `[[plugins]]` entry for the fixture plugin at `source`, with `env` when given.
fn entry(source: &str, env: Option<&[&str]>) -> String {
    let env = env.map_or_else(String::new, |names| {
        let list: Vec<String> = names.iter().map(|n| format!("{n:?}")).collect();
        format!("env = [{}]\n", list.join(", "))
    });
    format!("[[plugins]]\nid = \"acme\"\nsource = \"{source}\"\n{env}")
}

/// A root config with `head` (such as `extends`) and `plugins`, routing the tagger when
/// `routed`.
fn root_config(head: &str, plugins: &str, routed: bool) -> String {
    let hooks = if routed {
        "[hooks]\ntaggers = [\"acme:domain\"]\n"
    } else {
        ""
    };
    format!("schema_version = 3\n{head}\n{plugins}\n{hooks}")
}

/// The manifest lines of an `env` list, or none.
fn manifest_env(env: Option<&[&str]>) -> String {
    env.map_or_else(String::new, |names| {
        let list: Vec<String> = names.iter().map(|n| format!("{n:?}")).collect();
        format!("env = [{}]\n", list.join(", "))
    })
}

/// The parent environment of every run: values that differ from the host's constants.
fn parent() -> Vec<(&'static str, String)> {
    let path = std::env::var("PATH").unwrap_or_default();
    vec![
        ("TOKEN", SECRET.to_owned()),
        ("OTHER", "other-parent".to_owned()),
        ("LANG", "fr_FR.UTF-8".to_owned()),
        ("LC_ALL", "de_DE.UTF-8".to_owned()),
        ("PATH", format!("/opt/parent-bin:{path}")),
    ]
}

/// A world whose root config and plain config hold `head` and the `[[plugins]]` text
/// `plugins`, whose manifest lists `manifest`, with the parent environment.
fn world(head: &str, plugins: &str, manifest: Option<&[&str]>) -> World {
    world_with(head, plugins, manifest, &[])
}

/// Like [`world`], with the parent variables `extra` set as well.
fn world_with(
    head: &str,
    plugins: &str,
    manifest: Option<&[&str]>,
    extra: &[(&str, &str)],
) -> World {
    let world = World::with_plugin_lines(
        &[tagger("domain", &["acme-sentinel"])],
        &root_config(head, plugins, true),
        &[],
        "",
        &manifest_env(manifest),
    )
    .with_plain(&root_config(head, plugins, false));
    let vars = parent();
    let vars: Vec<(&str, &str)> = vars
        .iter()
        .map(|(k, v)| (*k, v.as_str()))
        .chain(extra.iter().copied())
        .collect();
    let world = world.with_parent_env(&vars);
    world.write("doc.md", "Some text.\n");
    world
}

/// The `<code>` of every `error[<code>]:` line of `stderr`, in order.
fn error_codes(stderr: &str) -> Vec<&str> {
    stderr
        .lines()
        .filter_map(|l| l.strip_prefix("error["))
        .filter_map(|l| l.split_once("]:"))
        .map(|(code, _)| code)
        .collect()
}

/// The host's constants and `extra`, as the plugin must see them.
fn baseline_and(extra: &[(&str, &str)]) -> BTreeMap<String, String> {
    [("PATH", "/usr/bin:/bin"), ("LANG", "C.UTF-8")]
        .iter()
        .chain(extra)
        .map(|(k, v)| ((*k).to_owned(), (*v).to_owned()))
        .collect()
}

/// Sync and trust the plugin under its plain config, then lint: the environment the plugin
/// started with, or `None` with the trust step's standard error when trust refused it.
fn launch(world: &World) -> Result<BTreeMap<String, String>, String> {
    let sync = world.plugins_step(&["--offline", "plugins", "sync"]);
    assert!(
        sync.status.success(),
        "{}",
        String::from_utf8_lossy(&sync.stderr)
    );
    let trust = world.plugins_step(&["--offline", "plugins", "trust", "acme"]);
    if !trust.status.success() {
        let stderr = String::from_utf8_lossy(&trust.stderr).into_owned();
        let run = world.lint(&["doc.md"]);
        assert_eq!(run.code, Some(2), "{}\n{}", run.report, run.stderr);
        assert_eq!(world.spawns(), 0, "a refused plugin started");
        return Err(stderr);
    }
    let run = world.lint(&["doc.md"]);
    assert_eq!(run.code, Some(0), "{}\n{}", run.report, run.stderr);
    assert_eq!(world.spawns(), 1, "the plugin started once");
    Ok(world
        .plugin_environ()
        .expect("the plugin recorded its environment"))
}

/// The consent matrix: a variable reaches the plugin only when the config entry and the
/// manifest both name it and the slopvac process sets it. `PATH` and `LANG` are the host's
/// own: a grant of either by both sides is refused, not passed over the constant. A locale
/// category such as `LC_ALL` may be granted.
#[rstest]
#[case::neither_side(None, None, Ok(vec![]))]
#[case::the_config_only(Some(&["TOKEN"][..]), None, Ok(vec![]))]
#[case::the_manifest_only(None, Some(&["TOKEN"][..]), Ok(vec![]))]
#[case::both_sides(Some(&["TOKEN"][..]), Some(&["TOKEN"][..]), Ok(vec![("TOKEN", SECRET)]))]
#[case::both_sides_but_one_unset(
    Some(&["TOKEN", "UNSET_ONE"][..]),
    Some(&["TOKEN", "UNSET_ONE"][..]),
    Ok(vec![("TOKEN", SECRET)])
)]
#[case::each_side_another_name(Some(&["TOKEN"][..]), Some(&["OTHER"][..]), Ok(vec![]))]
#[case::a_locale_category(Some(&["LC_ALL"][..]), Some(&["LC_ALL"][..]), Ok(vec![("LC_ALL", "de_DE.UTF-8")]))]
#[case::lang(Some(&["LANG"][..]), Some(&["LANG"][..]), Err("LANG"))]
#[case::path(Some(&["PATH"][..]), Some(&["PATH"][..]), Err("PATH"))]
fn heavy_a_plugin_receives_only_what_both_sides_grant(
    #[case] config_env: Option<&[&str]>,
    #[case] manifest: Option<&[&str]>,
    #[case] want: Result<Vec<(&str, &str)>, &str>,
) {
    let world = world("", &entry("plugins/acme", config_env), manifest);
    match (launch(&world), want) {
        (Ok(got), Ok(extra)) => assert_eq!(got, baseline_and(&extra)),
        (Err(stderr), Err(name)) => {
            // `plugins trust` withholds the detail, which can name paths outside the project.
            assert_eq!(
                error_codes(&stderr),
                ["plugin-usage"],
                "the grant of {name} is refused: {stderr}"
            );
            assert!(!stderr.contains("fr_FR"), "no value shown: {stderr}");
        }
        (got, want) => panic!("got {got:?}, want {want:?}"),
    }
}

/// `plugins trust` records, and lint starts the plugin with, the platform baseline of the
/// host: on Unix `PATH=/usr/bin:/bin` and `LANG=C.UTF-8`, whatever the parent sets, through
/// the loader of the installed binary (plugin-protocol.md, section 11.1). A loader that passed
/// another `PATH` fails here, at trust or at the spawn.
#[test]
fn heavy_trust_and_lint_give_a_plugin_the_unix_path_and_locale() {
    let world = world("", &entry("plugins/acme", None), None);
    let env = launch(&world).expect("the plugin is trusted and starts");
    assert_eq!(env.get("PATH").map(String::as_str), Some("/usr/bin:/bin"));
    assert_eq!(env.get("LANG").map(String::as_str), Some("C.UTF-8"));
}

/// The launcher passes each granted variable as `SLOPVAC_PLUGIN_ENV_<name>=<value>`, and Linux
/// refuses an environment string longer than 128 KiB with its terminator (`MAX_ARG_STRLEN` on
/// 4 KiB pages). A grant whose encoded string is at that bound launches and the plugin sees the
/// value; one byte more is refused by `plugins trust`, so no trusted plugin fails to start.
#[rstest]
#[case::at_the_launcher_bound(0)]
#[case::one_byte_past_it(1)]
fn heavy_a_grant_is_bounded_by_the_launcher_encoding(#[case] over: usize) {
    let len = (128 << 10) - "SLOPVAC_PLUGIN_ENV_BIG=".len() - 1 + over;
    let big = "x".repeat(len);
    let world = world_with(
        "",
        &entry("plugins/acme", Some(&["BIG"])),
        Some(&["BIG"]),
        &[("BIG", &big)],
    );
    match (launch(&world), over) {
        (Ok(got), 0) => assert_eq!(got, baseline_and(&[("BIG", &big)])),
        (Err(stderr), 1) => assert_eq!(error_codes(&stderr), ["plugin-usage"], "{stderr}"),
        (got, _) => panic!(
            "over {over}: got {:?}",
            got.map(|env| env.get("BIG").map(String::len))
        ),
    }
}

/// A grant comes only from the `[[plugins]]` entries of the root config file itself. A file
/// that it extends lists the plugin for the run but grants nothing. A config that a plugin
/// ships is such an extended file, so a plugin cannot grant itself a variable.
#[test]
fn heavy_an_extended_config_grants_no_variable() {
    let granting = format!(
        "schema_version = 3\n\n{}",
        entry("plugins/acme", Some(&["TOKEN"]))
    );
    let world = world("extends = [\"base.toml\"]", "", Some(&["TOKEN"]));
    world.write("base.toml", &granting);
    assert_eq!(launch(&world).unwrap(), baseline_and(&[]));
}

/// Sync and trust the plugin under the root's plain config, whose `[[plugins]]` entry grants
/// what the test gave it.
fn trust_root(world: &World) {
    for step in [
        &["--offline", "plugins", "sync"][..],
        &["--offline", "plugins", "trust", "acme"],
    ] {
        let out = world.plugins_step(step);
        assert!(
            out.status.success(),
            "{}",
            String::from_utf8_lossy(&out.stderr)
        );
    }
}

/// The tail of a nested config: an `env` list on its `[[plugins]]` entry when given, and the
/// route of the tagger, so the run starts the plugin for the inputs under it.
fn nested_tail(env: Option<&[&str]>) -> String {
    format!(
        "{}\n[hooks]\ntaggers = [\"acme:domain\"]\n",
        manifest_env(env)
    )
}

/// The `data` of each `plugin-env-nested-ignored` notice of `report`, in report order, with
/// its level checked.
fn env_ignored(report: &serde_json::Value) -> Vec<serde_json::Value> {
    report["notices"]
        .as_array()
        .into_iter()
        .flatten()
        .filter(|n| n["code"] == "plugin-env-nested-ignored")
        .inspect(|n| assert_eq!(n["level"], "warning", "{n}"))
        .map(|n| n["data"].clone())
        .collect()
}

/// The `env` entries of a nested config grant nothing, even when that config owns its lock and
/// its trust: a run whose root config is above it starts the plugin of the nested set with the
/// baseline alone (config.md, section 1.3.1), whatever the nested entry and the manifest name.
/// Here the nested set is the only one the run starts.
#[test]
fn heavy_a_nested_config_never_widens_the_grant_of_the_root_config() {
    let world = world(
        "",
        &entry("plugins/acme", Some(&["TOKEN"])),
        Some(&["TOKEN", "OTHER"]),
    );
    // `child` trusts the nested plugin under a config without `env`: the baseline launch.
    world.child("sub", &nested_tail(Some(&["TOKEN", "OTHER"])));
    world.write("sub/doc.md", "Some text.\n");
    let run = world.lint(&["sub/doc.md"]);
    assert_eq!(run.code, Some(0), "{}\n{}", run.report, run.stderr);
    assert_eq!(world.plugin_environs(), [baseline_and(&[])]);
}

/// In one run, the set of the root config gets the root's grant and the set of a nested config
/// with its own lock and trust gets the baseline: each start shows its own environment.
#[test]
fn nightly_the_root_set_is_granted_and_a_nested_set_is_not() {
    let world = world(
        "",
        &entry("plugins/acme", Some(&["TOKEN"])),
        Some(&["TOKEN", "OTHER"]),
    );
    trust_root(&world);
    world.child("sub", &nested_tail(Some(&["TOKEN", "OTHER"])));
    world.write("sub/doc.md", "Some text.\n");
    let run = world.lint(&["doc.md", "sub/doc.md"]);
    assert_eq!(run.code, Some(0), "{}\n{}", run.report, run.stderr);
    let mut want = vec![baseline_and(&[("TOKEN", SECRET)]), baseline_and(&[])];
    want.sort();
    assert_eq!(world.plugin_environs(), want);
}

/// The same nested config grants its entries when its directory is the run root: run from
/// that directory, or named by `--config`. Trust there records the granted launch.
#[rstest]
#[case::run_from_its_directory(true)]
#[case::named_by_config(false)]
fn heavy_a_nested_config_grants_when_it_is_the_run_root(#[case] from_dir: bool) {
    let world = world(
        "",
        &entry("plugins/acme", Some(&["TOKEN"])),
        Some(&["TOKEN", "OTHER"]),
    );
    world.child("sub", &nested_tail(Some(&["TOKEN", "OTHER"])));
    world.step_in("sub", &["--offline", "plugins", "trust", "acme"]);
    world.write("sub/doc.md", "Some text.\n");
    let run = if from_dir {
        world.lint_in("sub", &["doc.md"])
    } else {
        world.lint(&["--config", "sub/slopvac.toml", "sub/doc.md"])
    };
    assert_eq!(run.code, Some(0), "{}\n{}", run.report, run.stderr);
    assert_eq!(
        world.plugin_environs(),
        [baseline_and(&[
            ("TOKEN", SECRET),
            ("OTHER", "other-parent")
        ])]
    );
    assert_eq!(env_ignored(&run.report), Vec::<serde_json::Value>::new());
}

/// A run reports `plugin-env-nested-ignored` once for each nested config whose `[[plugins]]`
/// entries list variables, however many of its inputs the run reads, naming the config file
/// and the plugin and no value. Two such configs that list the same plugin each get their
/// own notice, so the count is per config and not per plugin or per run. A nested config
/// without `env` gets none, and the notice leaves the run complete.
#[test]
fn nightly_a_nested_config_with_env_entries_gets_one_notice() {
    let world = world(
        "",
        &entry("plugins/acme", Some(&["TOKEN"])),
        Some(&["TOKEN", "OTHER"]),
    );
    trust_root(&world);
    world.child("sub", &nested_tail(Some(&["TOKEN", "OTHER"])));
    world.child("other", &nested_tail(Some(&["OTHER"])));
    world.child("plain", &nested_tail(None));
    for dir in ["sub", "other", "plain"] {
        world.write(&format!("{dir}/a.md"), "Some text.\n");
        world.write(&format!("{dir}/b.md"), "More text.\n");
    }
    let run = world.lint(&["doc.md", "sub", "other", "plain"]);
    assert_eq!(run.code, Some(0), "{}\n{}", run.report, run.stderr);
    assert_eq!(
        env_ignored(&run.report),
        [
            json!({"config": "sub/slopvac.toml", "plugins": ["acme"]}),
            json!({"config": "other/slopvac.toml", "plugins": ["acme"]}),
        ]
    );
    assert!(!run.report.to_string().contains(SECRET), "{}", run.report);
    assert!(!run.stderr.contains(SECRET), "{}", run.stderr);
}

/// A plugin that receives a variable and echoes its value to standard error before it fails:
/// the value is in neither the JSON report, its notices, nor standard error with the debug log
/// on. The failure itself is reported.
#[test]
fn heavy_a_secret_that_the_plugin_echoes_reaches_no_output() {
    let world = world(
        "",
        &entry("plugins/acme", Some(&["TOKEN"])),
        Some(&["TOKEN"]),
    );
    let sync = world.plugins_step(&["--offline", "plugins", "sync"]);
    assert!(sync.status.success());
    let trust = world.plugins_step(&["--offline", "plugins", "trust", "acme"]);
    assert!(trust.status.success());
    world.script(&json!({"echo_token_at_init": true}));
    let out = world
        .slopvac()
        .env("SLOPVAC_LOG", "debug")
        .args(["lint", "--format", "json", "doc.md"])
        .output_fenced()
        .expect("run");
    let stdout = String::from_utf8_lossy(&out.stdout);
    let stderr = String::from_utf8_lossy(&out.stderr);
    assert_eq!(world.spawns(), 1, "the plugin started");
    assert_eq!(
        world
            .plugin_environ()
            .unwrap()
            .get("TOKEN")
            .map(String::as_str),
        Some(SECRET),
        "the plugin received the value"
    );
    let report: serde_json::Value = serde_json::from_slice(&out.stdout).unwrap();
    let codes: Vec<&str> = report["documents"][0]["unchecked"]
        .as_array()
        .into_iter()
        .flatten()
        .chain(report["notices"].as_array().into_iter().flatten())
        .filter_map(|n| n["code"].as_str())
        .collect();
    assert!(!stdout.contains(SECRET), "{stdout}");
    assert!(!stderr.contains(SECRET), "{stderr}");
    assert!(codes.contains(&"plugin-exited"), "{report}");
    assert!(
        stderr.contains("withheld because the plugin receives environment variables"),
        "the debug log shows the line by its length: {stderr}"
    );
}

/// A synthetic 32-byte secret in hex, generated once, that only this test grants.
const HEADLINE_SECRET: &str = "9f3c2a7d51e84b06c9a1f27e3d8b5c40a6e19d72f04b3c8e5a17d29b6f0c3e84";

/// Every format `lint --format` takes, from the one list the CLI takes them from.
fn formats() -> impl Iterator<Item = &'static str> {
    slopvac_report::Format::ALL
        .into_iter()
        .map(slopvac_report::Format::name)
}

/// The two stderr modes: plain, and escaped for the job log under GitHub Actions, whose
/// escaped bytes are checked again.
const MODES: [(&str, Option<&str>); 2] = [("plain", None), ("actions", Some("true"))];

/// The headline guarantee (config.md, section 1.3.1): a plugin granted `SLOPVAC_TEST_SECRET`
/// echoes it into every field it answers with (the converted text of an extracted segment, the
/// evidence of a tag, the message of a per-document error), and the exact value reaches neither
/// standard output, standard error with the debug log on, nor a report file `--out` writes,
/// in any format, with stderr plain or escaped for GitHub Actions. The JSON report shows the
/// redaction marker, so the value did reach the host.
#[test]
fn nightly_every_format_redacts_a_value_that_a_granted_plugin_echoes() {
    use hooks_s2_support::{FREE, extractor};
    let name = "SLOPVAC_TEST_SECRET";
    let echo = format!("@@ENV:{name}@@");
    let plugins = format!("{}env = [\"{name}\"]\n", entry("plugins/acme", None));
    let routed = format!(
        "schema_version = 3\n{plugins}\n[hooks]\ntaggers = [\"acme:domain\"]\n\n\
         [hooks.extractors]\n\".adoc\" = \"acme:asciidoc\"\n"
    );
    let world = World::with_plugin_lines(
        &[
            tagger("domain", &["acme-sentinel"]),
            extractor("asciidoc", &[".adoc"]),
        ],
        &routed,
        &[],
        "",
        &manifest_env(Some(&[name])),
    )
    .with_plain(&format!("schema_version = 3\n{plugins}"))
    .with_parent_env(&[(name, HEADLINE_SECRET)]);
    let guide = format!("= Title\n\nPara {FREE} here.\n");
    world.write("guide.adoc", &guide);
    world.write("tagged.md", format!("Tagme {FREE}.\n"));
    world.write("failed.md", "Failme.\n");
    let para = hooks_s2_support::span_of(&guide, &format!("Para {FREE} here."));
    world.script(&json!({"hooks": {
        "asciidoc": {"default": {"segments": [{
            "span": {"start": para.0, "end": para.1},
            "context": "prose",
            "text": format!("{echo} {FREE} {echo}."),
        }]}},
        "domain": {"results": [
            {"when": "Tagme", "result": {"tags": [{
                "kind": "acme-sentinel", "span": {"start": 0, "end": 5},
                "confidence": 1, "evidence": echo,
            }]}},
            {"when": "Failme", "result": {"error": {"code": -32603, "message": echo}}},
        ]},
    }}));
    world.sync();
    world.trust();
    let files = ["guide.adoc", "tagged.md", "failed.md"];
    for (format, (mode, actions)) in formats().flat_map(|f| MODES.map(|m| (f, m))) {
        for out in [None, Some(format!("report.{mode}.{format}"))] {
            let mut args = vec!["lint", "--format", format];
            if let Some(path) = &out {
                args.extend(["--out", path.as_str()]);
            }
            args.extend(files);
            let mut cmd = world.slopvac();
            cmd.env("SLOPVAC_LOG", "debug")
                .env_remove("GITHUB_ACTIONS")
                .env_remove("SLOPVAC_STDERR_RELAYED");
            if let Some(value) = actions {
                cmd.env("GITHUB_ACTIONS", value);
            }
            let run = cmd.args(&args).output_fenced().expect("run");
            let written = out.as_ref().map(|p| {
                std::fs::read(world.project().join(p)).expect("the report file is written")
            });
            for (stream, bytes) in [
                ("stdout", &run.stdout),
                ("stderr", &run.stderr),
                ("file", written.as_ref().unwrap_or(&Vec::new())),
            ] {
                let text = String::from_utf8_lossy(bytes);
                assert!(
                    !text.contains(HEADLINE_SECRET),
                    "{format} {mode} {out:?}: the value is in {stream}: {text}"
                );
            }
            if format == "json" && out.is_none() && actions.is_none() {
                let report: serde_json::Value = serde_json::from_slice(&run.stdout)
                    .unwrap_or_else(|e| panic!("{e}: {}", String::from_utf8_lossy(&run.stdout)));
                // Each echoed field reached the host: the segment was linted, the tag was
                // taken, and the error failed its document.
                let docs = report["documents"].as_array().expect("documents");
                let by_path = |p: &str| docs.iter().find(|d| d["path"] == p).expect(p);
                for path in ["guide.adoc", "tagged.md"] {
                    assert_eq!(
                        by_path(path)["findings"][0]["matched_text"],
                        FREE,
                        "{report}"
                    );
                }
                assert_eq!(
                    by_path("failed.md")["unchecked"][0]["code"],
                    "plugin-output-invalid",
                    "{report}"
                );
            }
        }
    }
    let environ = world.plugin_environ().unwrap();
    assert_eq!(
        environ.get(name).map(String::as_str),
        Some(HEADLINE_SECRET),
        "the plugin received the value"
    );
    a_granted_binary_part_is_redacted_in_every_format(name);
    a_granted_recipe_path_is_shown_and_written_nowhere();
}

/// Every file below `dir` whose name or bytes hold `secret`. A directory or file that cannot
/// be read fails the test, so no unread file passes as clean.
fn files_holding(dir: &std::path::Path, secret: &str) -> Vec<std::path::PathBuf> {
    let mut found = Vec::new();
    if !dir.exists() {
        return found;
    }
    let read = std::fs::read_dir(dir).unwrap_or_else(|e| panic!("{}: {e}", dir.display()));
    for e in read {
        let path = e
            .unwrap_or_else(|e| panic!("{}: {e}", dir.display()))
            .path();
        if path.to_string_lossy().contains(secret) {
            found.push(path.clone());
        }
        if path.is_dir() {
            found.extend(files_holding(&path, secret));
        } else {
            let bytes = std::fs::read(&path).unwrap_or_else(|e| panic!("{}: {e}", path.display()));
            if String::from_utf8_lossy(&bytes).contains(secret) {
                found.push(path);
            }
        }
    }
    found
}

/// The headline guarantee for a binary extractor: a granted extractor names a part it does not
/// read with the value, and no format shows it on either stream or in its `--out` file.
fn a_granted_binary_part_is_redacted_in_every_format(name: &str) {
    use crate::review_plugin::World;
    const HOOKS: &str = "[{ kind = \"binary-extractor\", id = \"office\", formats = [\"docx\"] }]";
    let config = format!(
        "schema_version = 3\n\n[[plugins]]\nid = \"provider\"\nsource = \"plugins/provider\"\n\
         env = [\"{name}\"]\n\n[formats]\ndocx = \"provider:office\"\n"
    );
    let world = World::with_hooks_env(("", ""), &config, HOOKS, &[name]);
    for step in [
        &["plugins", "sync"][..],
        &["plugins", "trust", "provider"][..],
    ] {
        world
            .slopvac()
            .env(name, HEADLINE_SECRET)
            .arg("--offline")
            .args(step)
            .assert()
            .success();
    }
    world.script(&json!({
        "offer_hooks": [{"kind": "binary-extractor", "id": "office", "formats": ["docx"]}],
        "unsupported_part_env": name,
    }));
    std::fs::write(
        world.project().join("report.docx"),
        crate::binary_run::zip(&[
            ("[Content_Types].xml", DOCX_TYPES.as_bytes()),
            ("_rels/.rels", DOCX_RELS.as_bytes()),
            ("word/document.xml", DOCX_BODY.as_bytes()),
        ]),
    )
    .unwrap();
    for (format, (mode, actions)) in formats().flat_map(|f| MODES.map(|m| (f, m))) {
        // Both output routes run with the same debug log and Actions setting, so a leak that
        // only direct output under Actions shows is not missed.
        for out in [None, Some(format!("binary.{mode}.{format}"))] {
            let mut args = vec!["lint", "--format", format];
            if let Some(path) = &out {
                args.extend(["--out", path.as_str()]);
            }
            args.push("report.docx");
            let mut cmd = world
                .slopvac()
                .env(name, HEADLINE_SECRET)
                .env("SLOPVAC_LOG", "debug")
                .env_remove("GITHUB_ACTIONS")
                .env_remove("SLOPVAC_STDERR_RELAYED");
            if let Some(value) = actions {
                cmd = cmd.env("GITHUB_ACTIONS", value);
            }
            let run = cmd.args(&args).output().expect("run");
            let report = match &out {
                Some(path) => std::fs::read(world.project().join(path))
                    .unwrap_or_else(|e| panic!("binary {format} {mode}: {path}: {e}")),
                None => run.stdout.clone(),
            };
            for (stream, bytes) in [
                ("stdout", &run.stdout),
                ("stderr", &run.stderr),
                ("report", &report),
            ] {
                let text = String::from_utf8_lossy(bytes);
                assert!(
                    !text.contains(HEADLINE_SECRET),
                    "binary {format} {mode} {out:?}: the value is in {stream}: {text}"
                );
            }
            assert!(
                report.windows(9).any(|w| w == b"[redacted"),
                "binary {format} {mode} {out:?}: the part reached the report, redacted: {}",
                String::from_utf8_lossy(&report)
            );
        }
    }
    assert_eq!(
        files_holding(&world.project(), HEADLINE_SECRET),
        Vec::<std::path::PathBuf>::new()
    );
}

/// The headline guarantee for a recipe: a path that holds the granted value is shown by no
/// setup mode and written nowhere, journal included.
fn a_granted_recipe_path_is_shown_and_written_nowhere() {
    use crate::hooks_s5::{World, write};
    let world = World::granted(HEADLINE_SECRET);
    world.plan(&[write("docs/{env:TOKEN}.md", "x\n")]);
    for args in [
        &[][..],
        &["--format", "json"][..],
        &["--diff"][..],
        &["--apply"][..],
        &["--apply", "--format", "json"][..],
    ] {
        let run = world.setup(args);
        assert!(
            !format!("{}{}", run.stdout, run.stderr).contains(HEADLINE_SECRET),
            "recipe {args:?}: {}{}",
            run.stdout,
            run.stderr
        );
        assert_eq!(run.code, Some(2), "{args:?}: {}", run.stderr);
    }
    for dir in [world.project(), world.home(), world.outside()] {
        assert_eq!(
            files_holding(&dir, HEADLINE_SECRET),
            Vec::<std::path::PathBuf>::new()
        );
    }
    assert!(world.journal().is_empty(), "{:?}", world.journal());
}

/// The `[Content_Types].xml` of a one-paragraph Word document.
const DOCX_TYPES: &str = "<?xml version=\"1.0\"?><Types xmlns=\"http://schemas.openxmlformats.org/package/2006/content-types\"><Override PartName=\"/word/document.xml\" ContentType=\"application/vnd.openxmlformats-officedocument.wordprocessingml.document.main+xml\"/></Types>";
/// Its `_rels/.rels`.
const DOCX_RELS: &str = "<?xml version=\"1.0\"?><Relationships xmlns=\"http://schemas.openxmlformats.org/package/2006/relationships\"><Relationship Id=\"rId1\" Type=\"http://schemas.openxmlformats.org/officeDocument/2006/relationships/officeDocument\" Target=\"word/document.xml\"/></Relationships>";
/// Its `word/document.xml`, one paragraph.
const DOCX_BODY: &str = "<?xml version=\"1.0\"?><w:document xmlns:w=\"http://schemas.openxmlformats.org/wordprocessingml/2006/main\"><w:body><w:p><w:r><w:t>We leverage synergy.</w:t></w:r></w:p></w:body></w:document>";

/// The `matched_text` of every finding of `doc.md` in `run`, in order.
fn matched_texts(run: &hooks_s2_support::Run) -> Vec<String> {
    run.doc("doc.md")["findings"]
        .as_array()
        .expect("findings")
        .iter()
        .map(|f| f["matched_text"].as_str().expect("matched_text").to_owned())
        .collect()
}

/// Lint `file`, reading `text`, with the plugin granted `name` (set to `value`) when
/// `granted`, and assert the plugin started: the run.
fn lint_granting(
    name: &str,
    value: &str,
    (file, text): (&str, &str),
    granted: bool,
) -> hooks_s2_support::Run {
    let names = [name];
    let grant = granted.then_some(&names[..]);
    let world = world_with("", &entry("plugins/acme", grant), grant, &[(name, value)]);
    world.write(file, text);
    for step in [
        &["--offline", "plugins", "sync"][..],
        &["--offline", "plugins", "trust", "acme"][..],
    ] {
        let out = world.plugins_step(step);
        assert!(
            out.status.success(),
            "{}",
            String::from_utf8_lossy(&out.stderr)
        );
    }
    let run = world.lint(&[file]);
    assert_eq!(world.spawns(), 1, "the plugin started once: {}", run.stderr);
    assert_eq!(
        world
            .plugin_environ()
            .expect("the plugin recorded its environment")
            .get(name)
            .map(String::as_str),
        granted.then_some(value),
        "the plugin received the grant"
    );
    run
}

/// A granted value under 8 bytes is not redacted (config.md, section 1.3.1): `CI=true` leaves
/// the report of `true.md`, whose path and text hold `true`, as the run without the grant
/// shows it.
#[test]
fn nightly_a_short_granted_value_leaves_the_report_unchanged() {
    let doc = ("true.md", "The CI=true flag is true; we leverage it.\n");
    let [granted, plain] = [true, false].map(|g| lint_granting("CI", "true", doc, g));
    assert_eq!(plain.doc("true.md")["path"], "true.md", "{}", plain.report);
    assert_eq!(granted.report["documents"], plain.report["documents"]);
    assert!(
        !granted.report.to_string().contains("[redacted:"),
        "{}",
        granted.report
    );
}

/// A granted value of 8 bytes or more is redacted wherever host output holds it, ordinary
/// findings included, for that run only (config.md, section 1.3.1): a grant of
/// `SHARED=leverage` shows `[redacted:SHARED]` as the text a finding matched and in its message,
/// and the same input without the grant keeps the word.
#[test]
fn nightly_a_granted_value_in_ordinary_text_is_redacted_for_that_run_only() {
    let doc = ("doc.md", "We leverage synergy.\n");
    let [granted, plain] = [true, false].map(|g| lint_granting("SHARED", "leverage", doc, g));
    let (shown, kept) = (matched_texts(&granted), matched_texts(&plain));
    assert!(kept.contains(&"leverage".to_owned()), "{kept:?}");
    assert_eq!(
        shown,
        kept.iter()
            .map(|m| m.replace("leverage", "[redacted:SHARED]"))
            .collect::<Vec<_>>()
    );
    assert!(
        !granted.report.to_string().contains("leverage"),
        "{}",
        granted.report
    );
}

/// A nested reporter trusted with a grant from its own directory is refused from above:
/// the run from the parent gives it the baseline, which that trust does not cover. The run
/// stops before any reporter renders, so standard error holds the refusal once, as its typed
/// error, then the `plugin-env-nested-ignored` warning once, and the plugin never starts. The
/// backslash in the config's path is escaped once.
///
/// PR-justified: about 1.4 s on a debug build. Only the built binary checks the trust preflight,
/// that no plugin spawns, exit 2 and the exact standard error together, and catching a break of
/// this command-line output nightly is too late.
#[test]
fn a_refused_nested_reporter_keeps_the_nested_env_warning() {
    use hooks_s2_support::reporter;
    let world = World::with_plugin_lines(
        &[tagger("domain", &["acme-sentinel"]), reporter("html")],
        &root_config("", &entry("plugins/acme", None), false),
        &[],
        "",
        &manifest_env(Some(&["TOKEN"])),
    )
    .with_parent_env(&[("TOKEN", SECRET)]);
    world.sync();
    world.child_trusted_as_root(
        r"su\b",
        "env = [\"TOKEN\"]\n\n[hooks]\nreporters = [\"acme:html\"]\n",
    );
    world.write(r"su\b/doc.md", "Some text.\n");
    let run = world.run(&["lint", "--format", "plugin:acme:html", r"su\b/doc.md"]);
    assert_eq!(run.code, Some(2), "{}", run.stderr);
    assert_eq!(world.spawns(), 0, "a refused reporter started");
    snapbox::assert_data_eq!(
        run.stderr.as_str(),
        snapbox::IntoData::raw(snapbox::str![[r"
error[plugin-untrusted]: plugin acme is not trusted; run `slopvac plugins trust acme`
warning: `su\\b/slopvac.toml` lists environment variables for plugin `acme`, but only the run's root config grants them, so these entries were ignored and any launch of the plugin uses the baseline environment; run slopvac from that directory or pass `--config` to grant them

"]])
    );
    assert!(!run.stderr.contains(SECRET), "{}", run.stderr);
}

/// A nested config whose `[[plugins]]` entry lists variables for a data plugin gets no
/// `plugin-env-nested-ignored` notice: a data plugin has no process, so the list has no effect
/// on it (config.md, section 1.3.1).
#[test]
fn a_nested_data_plugin_with_env_gets_no_notice() {
    let dir = tempfile::tempdir().unwrap();
    let home = dir.path().join("home");
    let project = dir.path().join("project");
    let sub = project.join("sub");
    std::fs::create_dir_all(&sub).unwrap();
    std::fs::write(project.join("slopvac.toml"), "schema_version = 3\n").unwrap();
    std::fs::write(sub.join("slopvac.toml"), "schema_version = 3\n").unwrap();
    std::fs::write(sub.join("a.md"), "Some text.\n").unwrap();
    let slopvac = |cwd: &std::path::Path| {
        let mut cmd = std::process::Command::new(assert_cmd::cargo::cargo_bin("slopvac"));
        cmd.current_dir(cwd)
            .env("SLOPVAC_NO_UPDATE_CHECK", "1")
            .env("HOME", &home)
            .env("XDG_CACHE_HOME", home.join("cache"))
            .env("XDG_CONFIG_HOME", home.join("config"))
            .env("XDG_DATA_HOME", home.join("data"))
            .env("XDG_STATE_HOME", home.join("state"))
            .env("TOKEN", SECRET);
        for var in ["SLOPVAC_OFFLINE", "SLOPVAC_LOG", "SLOPVAC_TRUST", "CI"] {
            cmd.env_remove(var);
        }
        cmd
    };
    for args in [
        &["plugins", "new", "demo"][..],
        &["--offline", "plugins", "add", "demo", "--source", "./demo"],
    ] {
        let out = slopvac(&sub).args(args).output_fenced().unwrap();
        assert!(out.status.success(), "{args:?}: {out:?}");
    }
    let config = std::fs::read_to_string(sub.join("slopvac.toml")).unwrap();
    std::fs::write(
        sub.join("slopvac.toml"),
        format!("{config}env = [\"TOKEN\"]\n"),
    )
    .unwrap();
    // The trust hash of a directory read in place, named by its id and path text.
    let lock = slopvac_plugins::lock::read_project_lock(&sub, true).unwrap();
    let slopvac_plugins::lock::SourceKind::Path(rel) = lock.plugins()[0].source.kind() else {
        panic!("a path source");
    };
    let trust = slopvac_plugins::trust::data_trust_hash(
        "demo",
        &slopvac_plugins::lock::Digest::of_path_source(rel).to_string(),
    );
    let out = slopvac(&project)
        .env("SLOPVAC_TRUST", trust.to_string())
        .args(["--offline", "lint", "--format", "json", "sub/a.md"])
        .output_fenced()
        .unwrap();
    let report: serde_json::Value = serde_json::from_slice(&out.stdout).unwrap();
    assert_eq!(out.status.code(), Some(0), "{report}");
    assert_eq!(env_ignored(&report), Vec::<serde_json::Value>::new());
}
