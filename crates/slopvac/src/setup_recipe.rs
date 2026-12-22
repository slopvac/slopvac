//! `slopvac setup <plugin>:<harness>`: run a plugin recipe through the route checks, then show,
//! check, apply or remove its plan with the root-bound writes of `slopvac_agents::recipe`
//! (hook wiring design, sections 6.1 to 6.5).
//!
//! A plan is asked for only after the `[hooks] recipes` allowlist names a recipe of the plugin
//! that claims the harness, and after the preflight of every route: listed, locked, installed,
//! trusted, not revoked, and allowed by offline mode. `--remove` runs the same preflight and
//! spawns nothing: the journal alone says what to remove.

use std::io::Write;
use std::path::PathBuf;

use clap::ArgMatches;
use slopvac_agents::recipe::{Owner, Policy, Recipe, Report};
use slopvac_config::{Discovery, LoadedConfig};
use slopvac_plugins::HookKind;
use slopvac_plugins::hooks::RecipeFile;

use crate::env::Env;
use crate::errors::CliError;
use crate::plugin_host::{self, RouteKind};
use crate::rule_catalog::messages::RuleCatalogError;

/// The refusal of a `--apply` or `--allow-path` given to a built-in harness.
pub(crate) fn recipe_only(m: &ArgMatches) -> Result<(), CliError> {
    for (flag, set) in [
        ("--apply", m.get_flag("apply")),
        ("--allow-path", m.get_many::<String>("allow-path").is_some()),
    ] {
        if set {
            return Err(CliError::from(RuleCatalogError::RecipeOnly {
                flag: flag.to_owned(),
            }));
        }
    }
    Ok(())
}

/// Run the recipe that `target`, written `<plugin>:<harness>`, names.
pub(crate) fn run(
    m: &ArgMatches,
    target: &str,
    offline_flag: bool,
    env: &dyn Env,
    out: &mut dyn Write,
    err_out: &mut dyn Write,
) -> Result<u8, CliError> {
    let (plugin, harness) = target.split_once(':').unwrap_or((target, ""));
    let start = m
        .get_one::<PathBuf>("root")
        .cloned()
        .unwrap_or_else(|| PathBuf::from("."));
    let config = Discovery::new(crate::lint_settings::presets())
        .nearest(&start)
        .map_err(|e| crate::engine::config_error(&e, &start))?;
    let not_allowed = || {
        CliError::from(RuleCatalogError::HookNotAllowed {
            hook: slopvac_sanitize::line(target),
            key: "hooks.recipes".to_owned(),
        })
    };
    let Some(config) = config else {
        return Err(not_allowed());
    };
    let root = config.root.clone();
    let allow = m
        .get_many::<String>("allow-path")
        .into_iter()
        .flatten()
        .cloned()
        .collect();
    let policy = Policy::new(allow, config.dependencies());
    let state_dir = crate::run::plugin_dirs(env, root.clone())?.state_dir;
    let mut owner = Owner {
        plugin: plugin.to_owned(),
        harness: harness.to_owned(),
        trust_hash: String::new(),
    };
    let report = if m.get_flag("remove") {
        // The same route preflight as a plan, so an untrusted, revoked or unlisted plugin cannot
        // drive a removal through its journal. Nothing is spawned.
        routed_hook(&config, plugin, harness, offline_flag).ok_or_else(not_allowed)??;
        let recipe = Recipe::new(&root, &state_dir, owner, policy)
            .map_err(|e| crate::owners::agents_error(&e, &root))?;
        recipe.remove()
    } else {
        let hook =
            routed_hook(&config, plugin, harness, offline_flag).ok_or_else(not_allowed)??;
        let (files, trust_hash) = plan(&config, plugin, &hook, harness, offline_flag)?;
        owner.trust_hash = trust_hash;
        let recipe = Recipe::new(&root, &state_dir, owner, policy)
            .map_err(|e| crate::owners::agents_error(&e, &root))?;
        if m.get_flag("apply") {
            recipe.apply(&files)
        } else if m.get_flag("check") {
            recipe.check(&files)
        } else {
            recipe.show(&files)
        }
    };
    finish(&report, &root, out, err_out)
}

/// The recipe hook of `plugin` that the allowlist lists and that passes the checks of a run
/// with the claim `harness`: loaded, declared with that kind and claim, locked, installed,
/// trusted and allowed offline. `None` when the allowlist lists no recipe of the plugin, and the
/// refusal of the last listed hook when none passes.
fn routed_hook(
    config: &LoadedConfig,
    plugin: &str,
    harness: &str,
    offline_flag: bool,
) -> Option<Result<String, CliError>> {
    let mut last = None;
    for mut route in plugin_host::hook_routes(config)
        .into_iter()
        .filter(|r| r.kind == RouteKind::Recipe && r.plugin == plugin)
    {
        route.claim = Some(harness.to_owned());
        match plugin_host::check_route(&route, Some(config), offline_flag) {
            Ok(()) => return Some(Ok(route.hook)),
            Err(e) => last = Some(Err(e)),
        }
    }
    last
}

/// Start the plugin, ask the recipe `hook` for its plan for `harness`, and shut it down. The
/// plan and the locked trust hash of the plugin.
fn plan(
    config: &LoadedConfig,
    plugin: &str,
    hook: &str,
    harness: &str,
    offline_flag: bool,
) -> Result<(Vec<RecipeFile>, String), CliError> {
    let env = crate::env::SystemEnv;
    let offline = crate::offline::project(offline_flag, &env, Some(config));
    let options = config
        .project_value(&["hooks", "options", &format!("{plugin}:{hook}")])
        .unwrap_or_else(|| serde_json::Value::Object(serde_json::Map::new()));
    let refused = |code: &'static str, message: String| CliError::new(code, message);
    crate::run::with_plugin_runner(true, &env, &config.root, Some(config), |runner, loader| {
        runner
            .require_trust_env()
            .map_err(|e| refused(e.code(), e.to_string()))?;
        let locked = runner
            .locked_code(plugin)
            .map_err(|e| refused(e.code(), e.to_string()))?;
        let (loaded, spec) = loader
            .try_load(&locked)
            .map_err(|e| refused(e.code(), e.to_string()))?;
        let started = runner
            .start(&loaded, spec, &plugin_host::host_config(offline))
            .map_err(|e| refused(e.code(), e.to_string()))?;
        let planned = if started.offers(HookKind::Recipe, hook) {
            started
                .recipe(hook, harness, &options)
                .map_err(|e| refused(e.slopvac_code(), e.to_string()))
        } else {
            Err(CliError::from(RuleCatalogError::HookMissing {
                hook: slopvac_sanitize::line(&format!("{plugin}:{hook}")),
            }))
        };
        // The plan is final, so the outcome of the shutdown changes nothing.
        drop(started.shutdown());
        Ok((planned?, locked.digest.to_string()))
    })
}

/// Print the lines, report every error but the last on `err_out`, and return the last as the
/// command's error, or the exit code.
fn finish(
    report: &Report,
    root: &std::path::Path,
    out: &mut dyn Write,
    err_out: &mut dyn Write,
) -> Result<u8, CliError> {
    for line in &report.lines {
        crate::owners::write(out, &format!("{line}\n"))?;
    }
    let mut errors: Vec<CliError> = report
        .errors
        .iter()
        .map(|e| crate::owners::agents_error(e, root))
        .collect();
    let Some(last) = errors.pop() else {
        return Ok(report.exit);
    };
    for error in errors {
        // The last error is the command's result; a broken stream must not hide it.
        if writeln!(err_out, "{error}").is_err() {
            break;
        }
    }
    Err(last)
}
