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
use slopvac_agents::setup;
use slopvac_agents::setup_output::{self, HarnessSource, Output, SetupMode};
use slopvac_config::{Discovery, LoadedConfig};
use slopvac_model::SchemaVersion;
use slopvac_plugins::HookKind;
use slopvac_plugins::hooks::RecipeFile;

use crate::env::Env;
use crate::errors::CliError;
use crate::plugin_host::{self, ExpectedLaunch, RouteKind};
use crate::rule_catalog::messages::RuleCatalogError;

/// The refusal of a `--apply`, `--allow-path` or `--diff` given to a built-in harness. A built-in
/// install has no plan to preview, so `--diff` would otherwise write the steering files that
/// its reader asked only to see.
pub(crate) fn recipe_only(m: &ArgMatches) -> Result<(), CliError> {
    for (flag, set) in [
        ("--apply", m.get_flag("apply")),
        ("--diff", m.get_flag("diff")),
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
    let config = load_config(m)?;
    let not_allowed = || {
        CliError::from(RuleCatalogError::HookNotAllowed {
            hook: slopvac_sanitize::line(target),
            key: "hooks.recipes".to_owned(),
        })
    };
    let Some(config) = config else {
        return Err(not_allowed());
    };
    let labels = plugin_host::FileLabels::default();
    plugin_host::check_options(
        &config,
        &plugin_host::hook_routes(&config, &labels),
        &labels,
    )?;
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
        let (hook, expected) =
            routed_hook(&config, plugin, harness, offline_flag).ok_or_else(not_allowed)??;
        let planned = plan(&config, (plugin, &hook, &expected), harness, offline_flag)?;
        owner.trust_hash = planned.trust_hash;
        let files = planned.files;
        let recipe = Recipe::new(&root, &state_dir, owner, policy)
            .map_err(|e| crate::owners::agents_error(&e, &root))?
            .withholding(planned.withheld);
        if m.get_flag("apply") {
            recipe.apply(&files)
        } else if m.get_flag("check") {
            recipe.check(&files)
        } else {
            recipe.show(&files)
        }
    };
    let mode = if m.get_flag("remove") {
        SetupMode::Remove
    } else if m.get_flag("apply") {
        SetupMode::Apply
    } else if m.get_flag("check") {
        SetupMode::Check
    } else {
        SetupMode::Plan
    };
    finish(&report, &root, &View::of(m, mode), out, err_out)
}

/// Print the document of a built-in install, check or removal. A notice goes to `err_out`, so
/// standard output holds the document alone.
pub(crate) fn built_in_json(
    m: &ArgMatches,
    outcome: &setup::Outcome,
    out: &mut dyn Write,
    err_out: &mut dyn Write,
) -> Result<u8, CliError> {
    let mode = if m.get_flag("remove") {
        SetupMode::Remove
    } else if m.get_flag("check") {
        SetupMode::Check
    } else {
        SetupMode::Apply
    };
    let document = Output {
        schema_version: SchemaVersion,
        mode,
        harnesses: Vec::new(),
        files: outcome
            .files
            .iter()
            .map(setup_output::SetupFile::builtin)
            .collect(),
        exit: outcome.exit,
    };
    write_json(out, &document)?;
    for notice in &outcome.notices {
        let line = slopvac_report::render_notice(notice);
        // The document is the result; a broken error stream must not hide it.
        if writeln!(err_out, "{line}").is_err() {
            break;
        }
    }
    Ok(outcome.exit)
}

/// How a command prints its report.
struct View {
    json: bool,
    diff: bool,
    mode: SetupMode,
}

impl View {
    fn of(m: &ArgMatches, mode: SetupMode) -> Self {
        Self {
            json: setup::json(m),
            diff: m.get_flag("diff"),
            mode,
        }
    }
}

fn write_json(out: &mut dyn Write, document: &Output) -> Result<(), CliError> {
    let text = serde_json::to_string_pretty(document)
        .map_err(|e| CliError::from_text("setup-io", e.to_string()))?;
    crate::owners::write(out, &format!("{text}\n"))
}

/// The nearest project config of the `--root` directory.
fn load_config(m: &ArgMatches) -> Result<Option<std::sync::Arc<LoadedConfig>>, CliError> {
    let start = m
        .get_one::<PathBuf>("root")
        .cloned()
        .unwrap_or_else(|| PathBuf::from("."));
    Discovery::new(crate::lint_settings::presets())
        .nearest(&start)
        .map_err(|e| crate::engine::config_error(&e, &start))
}

/// The qualified `<plugin>:<harness>` that the bare `harness` names: the one listed recipe hook
/// that claims it. `None` when no listed hook claims it, so the built-in path reports an
/// unknown harness.
///
/// # Errors
/// `setup-harness-collision` when two listed hooks claim it, within one plugin (refused at its
/// load) or across plugins, before any process starts. A collision for another harness is not
/// one for this name.
pub(crate) fn resolve_bare(m: &ArgMatches, harness: &str) -> Result<Option<String>, CliError> {
    let Some(config) = load_config(m)? else {
        return Ok(None);
    };
    let routes: Vec<_> = plugin_host::hook_routes(&config, &plugin_host::FileLabels::default())
        .into_iter()
        .filter(|r| r.kind == RouteKind::Recipe)
        .collect();
    let mut claimants: Vec<(String, String)> = Vec::new();
    let mut seen = std::collections::BTreeSet::new();
    for route in &routes {
        if seen.insert(route.plugin.clone()) {
            claimants.extend(plugin_claims(&route.plugin, &routes, &config, harness)?);
        }
    }
    single_claimant(&claimants, harness)
}

/// The listed recipe hooks of `plugin` that claim `harness`, as `(plugin, hook)` pairs.
///
/// # Errors
/// The plugin's own `setup-harness-collision` when it concerns `harness`. Any other refusal,
/// including a collision for another harness, is reported when the recipe runs; here it claims
/// nothing, and the plugin never starts.
fn plugin_claims(
    plugin: &str,
    routes: &[plugin_host::Route],
    config: &LoadedConfig,
    harness: &str,
) -> Result<Vec<(String, String)>, CliError> {
    match plugin_host::declared_recipes(plugin, config) {
        Ok(declared) => Ok(declared
            .into_iter()
            .filter(|(hook, claims)| {
                claims.iter().any(|c| c == harness)
                    && routes.iter().any(|r| r.plugin == plugin && &r.hook == hook)
            })
            .map(|(hook, _)| (plugin.to_owned(), hook))
            .collect()),
        Err(e)
            if e.code == slopvac_plugin_loader::harness_collision_code()
                && slopvac_plugin_loader::harness_collision_concerns(&e.message, harness) =>
        {
            Err(e)
        }
        Err(_) => Ok(Vec::new()),
    }
}

/// The one recipe that claims `harness`, if any.
///
/// # Errors
/// `setup-harness-collision` when more than one listed hook claims it.
fn single_claimant(
    claimants: &[(String, String)],
    harness: &str,
) -> Result<Option<String>, CliError> {
    match claimants {
        [] => Ok(None),
        [(plugin, _)] => Ok(Some(format!("{plugin}:{harness}"))),
        many => {
            let labels: Vec<String> = many.iter().map(|(p, h)| format!("{p}:{h}")).collect();
            Err(CliError::from_text(
                slopvac_plugin_loader::harness_collision_code(),
                slopvac_plugin_loader::harness_collision(harness, &labels),
            ))
        }
    }
}

/// `setup --list`: the built-in harnesses, then each harness that a listed recipe claims, with
/// the route status of its hook. The manifests are read and nothing is spawned.
pub(crate) fn list(
    m: &ArgMatches,
    offline_flag: bool,
    out: &mut dyn Write,
) -> Result<u8, CliError> {
    let root = m
        .get_one::<PathBuf>("root")
        .cloned()
        .unwrap_or_else(|| PathBuf::from("."));
    let builtin =
        setup::builtin_files(&root).map_err(|e| crate::owners::agents_error(&e, &root))?;
    let config = load_config(m)?;
    let mut recipes = Vec::new();
    if let Some(config) = &config {
        let labels = plugin_host::FileLabels::default();
        let routes = plugin_host::hook_routes(config, &labels);
        plugin_host::check_options(config, &routes, &labels)?;
        for route in routes.iter().filter(|r| r.kind == RouteKind::Recipe) {
            let status = plugin_host::route_status(route, Some(config), true, offline_flag);
            let claims = plugin_host::declared_recipes(&route.plugin, config)
                .ok()
                .and_then(|d| d.into_iter().find(|(h, _)| *h == route.hook))
                .map_or_else(|| vec!["-".to_owned()], |(_, claims)| claims);
            for harness in claims {
                recipes.push(setup_output::SetupHarness {
                    name: harness,
                    source: HarnessSource::Recipe,
                    files: Vec::new(),
                    plugin: Some(route.plugin.clone()),
                    hook: Some(route.hook.clone()),
                    status: Some(status.code().unwrap_or_else(|| status.as_str()).to_owned()),
                });
            }
        }
    }
    if setup::json(m) {
        let harnesses = builtin
            .into_iter()
            .map(|(name, files)| setup_output::SetupHarness {
                name,
                source: HarnessSource::BuiltIn,
                files,
                plugin: None,
                hook: None,
                status: None,
            })
            .chain(recipes)
            .collect();
        let document = Output {
            schema_version: SchemaVersion,
            mode: SetupMode::List,
            harnesses,
            files: Vec::new(),
            exit: 0,
        };
        write_json(out, &document)?;
        return Ok(0);
    }
    for (name, files) in &builtin {
        let line = slopvac_sanitize::line(&format!("{name:8} {}", files.join("  ")));
        crate::owners::write(out, &format!("{line}\n"))?;
    }
    for r in &recipes {
        let line = setup::recipe_list_line(
            &slopvac_sanitize::line(&r.name),
            &slopvac_sanitize::line(r.plugin.as_deref().unwrap_or_default()),
            &slopvac_sanitize::line(r.hook.as_deref().unwrap_or_default()),
            r.status.as_deref().unwrap_or_default(),
        );
        crate::owners::write(out, &format!("{line}\n"))?;
    }
    Ok(0)
}

/// The recipe hook of `plugin` that the allowlist lists and that passes the checks of a run
/// with the claim `harness`: loaded, declared with that kind and claim, locked, installed,
/// trusted and allowed offline. `None` when the allowlist lists no recipe of the plugin, and the
/// refusal of the last listed hook when none passes: a listed sibling that does not claim the
/// harness refuses with `config-hook-unclaimed`, whatever an unlisted hook claims. With the hook
/// comes the lock entry and the launch that the check approved, which the plan's start pins.
fn routed_hook(
    config: &LoadedConfig,
    plugin: &str,
    harness: &str,
    offline_flag: bool,
) -> Option<Result<(String, ExpectedLaunch), CliError>> {
    let mut last: Option<Result<(String, ExpectedLaunch), CliError>> = None;
    for mut route in plugin_host::hook_routes(config, &plugin_host::FileLabels::default())
        .into_iter()
        .filter(|r| r.kind == RouteKind::Recipe && r.plugin == plugin)
    {
        route.claim = Some(harness.to_owned());
        match plugin_host::check_route(&route, Some(config), true, offline_flag) {
            Ok(expected) => return Some(Ok((route.hook, expected))),
            Err(e) => last = Some(Err(e)),
        }
    }
    last
}

/// The `[hooks.options."<key>"]` table as one object. The config holds a table as leaf paths, so
/// the object is rebuilt from them, and each leaf takes the value of the last layer that sets it.
fn recipe_options(config: &LoadedConfig, key: &str) -> serde_json::Value {
    let mut leaves = std::collections::BTreeSet::new();
    for setting in config.files.iter().flat_map(|f| f.settings.iter()) {
        if let [hooks, options, hook, leaf @ ..] = setting.path.as_slice()
            && hooks == "hooks"
            && options == "options"
            && hook == key
            && !leaf.is_empty()
        {
            leaves.insert(leaf.to_vec());
        }
    }
    let mut table = serde_json::Map::new();
    for leaf in leaves {
        let mut path = vec!["hooks", "options", key];
        path.extend(leaf.iter().map(String::as_str));
        let Some(value) = config.project_value(&path) else {
            continue;
        };
        insert_leaf(&mut table, &leaf, value);
    }
    serde_json::Value::Object(table)
}

/// Put `value` at `path` of `table`, creating the objects on the way.
fn insert_leaf(
    table: &mut serde_json::Map<String, serde_json::Value>,
    path: &[String],
    value: serde_json::Value,
) {
    let Some((name, rest)) = path.split_first() else {
        return;
    };
    if rest.is_empty() {
        table.insert(name.clone(), value);
        return;
    }
    let slot = table
        .entry(name.clone())
        .or_insert_with(|| serde_json::Value::Object(serde_json::Map::new()));
    if !slot.is_object() {
        *slot = serde_json::Value::Object(serde_json::Map::new());
    }
    if let Some(inner) = slot.as_object_mut() {
        insert_leaf(inner, rest, value);
    }
}

/// What a recipe hook planned.
struct Planned {
    /// The plan.
    files: Vec<RecipeFile>,
    /// The trust hash of the launch that planned the writes: the one the run's check approved and
    /// the spawn gate pinned, never the lock digest, which for a directory is only its path.
    trust_hash: String,
    /// Whether the plugin receives environment variables, so that no error may show a path it
    /// chose (config.md, section 1.3.1).
    withheld: bool,
}

/// Start the plugin, ask the recipe `hook` for its plan for `harness`, and shut it down. The start is pinned to `expected`, what the
/// route check approved: a lock entry that changed since refuses with `plugin-lock-changed`,
/// and a launch with another trust hash with `plugin-launch-changed`.
fn plan(
    config: &LoadedConfig,
    (plugin, hook, expected): (&str, &str, &ExpectedLaunch),
    harness: &str,
    offline_flag: bool,
) -> Result<Planned, CliError> {
    let env = crate::env::SystemEnv;
    let offline = crate::offline::project(offline_flag, &env, Some(config));
    let options = recipe_options(config, &format!("{plugin}:{hook}"));
    let refused = |code: &'static str, message: String| CliError::from_text(code, message);
    crate::run::with_plugin_runner(
        true,
        &env,
        &config.root,
        Some(config),
        true,
        |runner, loader| {
            runner
                .require_trust_env()
                .map_err(|e| refused(e.code(), e.to_string()))?;
            let entry = runner
                .lock_entry(plugin)
                .map_err(|e| refused(e.code(), e.to_string()))?;
            let locked = expected
                .unchanged(plugin, entry)
                .map_err(|e| refused(e.slopvac_code(), e.to_string()))?;
            let (loaded, spec) = loader
                .try_load(&locked)
                .map_err(|e| refused(e.code(), e.to_string()))?;
            let started = runner
                .start_pinned(
                    &loaded,
                    spec,
                    &plugin_host::host_config(offline),
                    expected.launch(),
                )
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
            // The plan holds only once the plugin shut down within its caps: what the final drain
            // finds, such as output past a cap, refuses the plan, so nothing is written (threat
            // model P3). A failure of the request itself comes first.
            let name = started.name().to_owned();
            let withheld = started.withholds_text();
            let drained = plugin_host::finished(started.shutdown().run_failure(&name), None);
            let planned = planned?;
            if let Some(failure) = drained.into_iter().next() {
                return Err(failure);
            }
            Ok(Planned {
                files: planned,
                trust_hash: expected.launch().to_string(),
                withheld,
            })
        },
    )
}

/// Print the lines, report every error but the last on `err_out`, and return the last as the
/// command's error, or the exit code.
fn finish(
    report: &Report,
    root: &std::path::Path,
    view: &View,
    out: &mut dyn Write,
    err_out: &mut dyn Write,
) -> Result<u8, CliError> {
    if view.json {
        let document = Output {
            schema_version: SchemaVersion,
            mode: view.mode,
            harnesses: Vec::new(),
            files: report
                .rows
                .iter()
                .map(|r| setup_output::SetupFile::of(r, view.diff))
                .collect(),
            exit: report.exit,
        };
        write_json(out, &document)?;
    } else {
        for line in &report.lines {
            crate::owners::write(out, &format!("{line}\n"))?;
        }
        if view.diff {
            for row in &report.rows {
                if let Some(content) = &row.content {
                    let shown = slopvac_sanitize::line(&row.path);
                    crate::owners::write(out, &format!("--- {shown}\n"))?;
                    crate::owners::write(out, &slopvac_sanitize::terminal(content))?;
                    if !content.ends_with('\n') {
                        crate::owners::write(out, "\n")?;
                    }
                }
            }
        }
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

#[cfg(test)]
#[allow(clippy::unwrap_used, reason = "test code: a panic is a failed test")]
mod tests {
    use super::*;

    /// A `plugins sync` between the route check and the plan's start changes the lock entry:
    /// the plan refuses with `plugin-lock-changed` before anything starts, as a lint run does,
    /// rather than start the entry it reads then.
    #[test]
    fn a_lock_entry_changed_after_the_route_check_refuses_the_plan() {
        let dir = tempfile::tempdir().unwrap();
        let root = std::fs::canonicalize(dir.path()).unwrap();
        std::fs::create_dir_all(root.join(".slopvac")).unwrap();
        std::fs::write(
            root.join(".slopvac/plugins.lock"),
            format!(
                "schema_version = 3\n[[plugins]]\nid = \"acme\"\nkind = \"code\"\n\
                 version = \"2.0.0\"\nslopvac_api = 1\n\
                 source = \"oci://registry.example/acme/acme:1.0.0\"\n\
                 digest = \"sha256:{}\"\n",
                "1".repeat(64)
            ),
        )
        .unwrap();
        let config = slopvac_config::load_text(
            &root.join("slopvac.toml"),
            "slopvac.toml",
            "schema_version = 3\n[[plugins]]\nid = \"acme\"\n\
             source = \"oci://registry.example/acme/acme:1.0.0\"\n"
                .to_owned(),
            crate::lint_settings::presets(),
        )
        .expect("the config loads");
        let expected = ExpectedLaunch::unstarted("acme");

        let planned = plan(&config, ("acme", "r", &expected), "h", true);

        assert_eq!(planned.err().map(|e| e.code), Some("plugin-lock-changed"));
    }
}
