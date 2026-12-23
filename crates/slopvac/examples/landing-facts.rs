//! Write the facts the landing page states about the code, as JSON.
//!
//! `cargo run -p slopvac --example landing-facts -- <file>` writes the plugin hook kinds,
//! by wire name, and the agent harnesses with what each one supports. The docs build reads
//! the file (`scripts/docs/landing.py`), and `scripts/generated.py` keeps it in step with
//! `HookKind::ALL` and the harness registry, so the page cannot name a hook or a reviewer
//! agent the code does not have.
#![allow(clippy::expect_used, reason = "example code: a panic is a failed run")]

use std::path::PathBuf;

use serde_json::{Value, json};
use slopvac_agents::harness::{HARNESSES, Harness};
use slopvac_plugins::HookKind;

fn harness(h: &Harness) -> Value {
    json!({
        "name": h.name,
        // Every harness has a steering file: the registry holds one for each.
        "steering": true,
        "skills": h.skill_path().expect("registry paths are valid").is_some(),
        "agents": h.agent_format().is_some(),
    })
}

fn main() -> std::io::Result<()> {
    let out = PathBuf::from(
        std::env::args()
            .nth(1)
            .expect("usage: landing-facts <file>"),
    );
    let hooks: Vec<&str> = HookKind::ALL.into_iter().map(HookKind::as_str).collect();
    let harnesses: Vec<Value> = HARNESSES.iter().map(harness).collect();
    let facts = json!({ "hook_kinds": hooks, "harnesses": harnesses });
    let mut text = serde_json::to_string_pretty(&facts).map_err(std::io::Error::other)?;
    text.push('\n');
    std::fs::write(out, text)
}
