//! Print the clap command tree and the plugin hook kinds as JSON.
//!
//! `cargo run -p slopvac --example cli-inventory` prints one JSON object for the GA
//! walk-through coverage check (`scripts/release/walkthrough_coverage.py`). It reads the
//! tree through clap's public API after `build()`, so hidden commands such as `cli-reference`
//! and the built-in `--help` and `--version` options appear, each marked `hidden` where clap
//! hides it. It changes nothing in the tree.
#![allow(clippy::expect_used, reason = "test code: a panic is a failed test")]

use std::io::Write as _;

use clap::{Arg, Command};
use serde_json::{Value, json};
use slopvac_plugins::HookKind;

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
    let inventory = json!({ "commands": commands, "hook_kinds": hooks });
    let text = serde_json::to_string_pretty(&inventory).expect("the inventory serializes");
    writeln!(std::io::stdout().lock(), "{text}")
}
