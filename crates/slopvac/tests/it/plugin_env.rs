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
fn a_plugin_receives_only_what_both_sides_grant(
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
fn trust_and_lint_give_a_plugin_the_unix_path_and_locale() {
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
fn a_grant_is_bounded_by_the_launcher_encoding(#[case] over: usize) {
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
fn an_extended_config_grants_no_variable() {
    let granting = format!(
        "schema_version = 3\n\n{}",
        entry("plugins/acme", Some(&["TOKEN"]))
    );
    let world = world("extends = [\"base.toml\"]", "", Some(&["TOKEN"]));
    world.write("base.toml", &granting);
    assert_eq!(launch(&world).unwrap(), baseline_and(&[]));
}

/// A nested config that lists the plugin with a wider `env` never widens the grant of the
/// root config, whose `[[plugins]]` and `[hooks]` a routed run takes for every input
/// (config.md, section 1.3.5).
#[test]
fn a_nested_config_never_widens_the_grant_of_the_root_config() {
    let world = world(
        "",
        &entry("plugins/acme", Some(&["TOKEN"])),
        Some(&["TOKEN", "OTHER"]),
    );
    world.write(
        "sub/slopvac.toml",
        format!(
            "schema_version = 3\n\n{}",
            entry("../plugins/acme", Some(&["TOKEN", "OTHER"]))
        ),
    );
    world.write("sub/doc.md", "Some text.\n");
    let sync = world.plugins_step(&["--offline", "plugins", "sync"]);
    assert!(sync.status.success());
    let trust = world.plugins_step(&["--offline", "plugins", "trust", "acme"]);
    assert!(trust.status.success());
    let run = world.lint(&["sub/doc.md"]);
    assert_eq!(run.code, Some(0), "{}\n{}", run.report, run.stderr);
    assert_eq!(
        world.plugin_environ().expect("the plugin started"),
        baseline_and(&[("TOKEN", SECRET)])
    );
}

/// A plugin that receives a variable and echoes its value to standard error before it fails:
/// the value is in neither the JSON report, its notices, nor standard error with the debug log
/// on. The failure itself is reported.
#[test]
fn a_secret_that_the_plugin_echoes_reaches_no_output() {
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
