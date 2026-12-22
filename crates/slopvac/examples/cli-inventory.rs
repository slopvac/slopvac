//! Print the clap command tree and the plugin hook kinds as JSON.
//!
//! `cargo run -p slopvac --example cli-inventory` prints one JSON object for the GA
//! walk-through coverage check (`scripts/release/walkthrough_coverage.py`). It reads the
//! tree through clap's public API after `build()`, so hidden commands such as `cli-reference`
//! and the built-in `--help` and `--version` options appear, each marked `hidden` where clap
//! hides it. It changes nothing in the tree.

use std::io::Write as _;

use clap::{Arg, ArgAction, Command};
use serde_json::{Value, json};
use slopvac_plugins::HookKind;

/// Invocations `run` handles before clap parses, so the tree cannot list them: `--version
/// --json` (and `-V --json`) dispatch from `version_json_offline_flag` in `run.rs`.
const PRE_CLAP: [&str; 1] = ["version-json"];

fn option(arg: &Arg) -> Option<Value> {
    let long = arg.get_long()?;
    let values: Vec<String> = arg
        .get_possible_values()
        .iter()
        .map(|v| v.get_name().to_owned())
        .collect();
    Some(json!({
        "long": format!("--{long}"),
        "short": arg.get_short().map(|c| format!("-{c}")),
        "hidden": arg.is_hide_set(),
        "builtin": matches!(
            arg.get_action(),
            ArgAction::Help | ArgAction::HelpShort | ArgAction::HelpLong | ArgAction::Version
        ),
        "global": arg.is_global_set(),
        "values": values,
    }))
}

fn walk(cmd: &Command, path: &[String], out: &mut Vec<Value>) {
    let options: Vec<Value> = cmd.get_arguments().filter_map(option).collect();
    out.push(json!({
        "path": path,
        "hidden": cmd.is_hide_set(),
        "options": options,
    }));
    for sub in cmd.get_subcommands() {
        let mut next = path.to_vec();
        next.push(sub.get_name().to_owned());
        walk(sub, &next, out);
    }
}

fn main() -> std::io::Result<()> {
    let mut cmd = slopvac_cli::cli::command();
    cmd.build();
    let mut commands = Vec::new();
    walk(&cmd, &[], &mut commands);
    let hooks: Vec<&str> = HookKind::ALL.into_iter().map(HookKind::as_str).collect();
    let inventory = json!({ "commands": commands, "pre_clap": PRE_CLAP, "hook_kinds": hooks });
    let text = serde_json::to_string_pretty(&inventory).map_err(std::io::Error::other)?;
    writeln!(std::io::stdout().lock(), "{text}")
}
