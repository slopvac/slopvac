//! Hook wiring S6: `slopvac setup --list` with plugin recipes (design r3, section 6.1).
//!
//! Setup prints no JSON. These tests look only for identifiers (harness and plugin names) and
//! compare the lines of two recipes with each other, never with fixed wording.
#![cfg(unix)]
#![allow(
    clippy::expect_used,
    clippy::unwrap_used,
    clippy::panic,
    reason = "test code: a panic is a failed test"
)]

mod hooks_s6;

use hooks_s6::{Plugin, World, config};

/// Two plugins with the same recipe shape; `beta` is untrusted. Both are listed.
fn two_plugins() -> World {
    World::new(
        &[
            Plugin::new("acme").recipe("zed", &["zed"]),
            Plugin::new("beta").recipe("zed", &["zed"]).untrusted(),
        ],
        &config(&["acme", "beta"], &["acme:zed", "beta:zed"], ""),
    )
}

/// The index of the first stdout line whose first word is `word`.
fn line_starting(stdout: &str, word: &str) -> Option<usize> {
    stdout
        .lines()
        .position(|l| l.split_whitespace().next() == Some(word))
}

/// "`--list` ... spawns nothing."
#[test]
fn list_starts_no_plugin() {
    let w = two_plugins();
    w.setup(&["--list"]).assert_ok();
    assert_eq!(w.all_spawns(), 0);
}

/// "`--list` prints built-ins, then each listed recipe from its manifest with its route
/// status."
#[test]
fn list_prints_the_built_ins_then_each_listed_recipe() {
    let w = two_plugins();
    let run = w.setup(&["--list"]);
    run.assert_ok();
    let last_builtin = slopvac_agents::harness::names()
        .into_iter()
        .map(|name| {
            line_starting(&run.stdout, name)
                .unwrap_or_else(|| panic!("no line for the built-in {name}\n{}", run.stdout))
        })
        .max()
        .unwrap();
    for plugin in ["acme", "beta"] {
        let at = run
            .stdout
            .lines()
            .position(|l| l.contains(plugin))
            .unwrap_or_else(|| panic!("no line for {plugin}\n{}", run.stdout));
        assert!(
            at > last_builtin,
            "{plugin} before a built-in\n{}",
            run.stdout
        );
    }
}

/// "`--list` prints ... each listed recipe from its manifest with its route status." (an
/// untrusted recipe is listed from its manifest, and its status differs from a trusted one)
#[test]
fn list_shows_an_untrusted_recipe_with_another_status_than_a_trusted_one() {
    let w = two_plugins();
    let run = w.setup(&["--list"]);
    run.assert_ok();
    let norm = |plugin: &str| -> Vec<String> {
        run.lines_with(plugin)
            .iter()
            .map(|l| l.replace(plugin, "<plugin>"))
            .collect()
    };
    let (acme, beta) = (norm("acme"), norm("beta"));
    assert!(!acme.is_empty() && !beta.is_empty(), "{}", run.stdout);
    assert_ne!(
        acme, beta,
        "same status for trusted and untrusted\n{}",
        run.stdout
    );
    assert_eq!(w.spawns("beta"), 0);
}

/// "`--list` prints built-ins, then each listed recipe" (absence: a recipe that `recipes` does
/// not list is not printed).
#[test]
fn list_omits_a_recipe_that_recipes_does_not_list() {
    let w = World::new(
        &[
            Plugin::new("acme").recipe("zed", &["zed"]),
            Plugin::new("beta").recipe("vim", &["vim"]),
        ],
        &config(&["acme", "beta"], &["acme:zed"], ""),
    );
    let run = w.setup(&["--list"]);
    run.assert_ok();
    assert!(!run.lines_with("acme").is_empty(), "{}", run.stdout);
    assert!(run.lines_with("beta").is_empty(), "{}", run.stdout);
    assert_eq!(w.all_spawns(), 0);
}
