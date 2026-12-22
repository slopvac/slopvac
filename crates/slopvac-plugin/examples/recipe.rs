//! A recipe plugin: plans one configuration file for the `demo` harness. It writes nothing; the
//! host applies the plan.
//!
//! Build with `cargo build -p slopvac-plugin --example recipe`. The manifest entry is
//! `{ kind = "recipe", id = "demo", harnesses = ["demo"] }`.

use serde_json::{Map, Value};
use slopvac_plugin::{Context, HookError, Plugin, RecipeFile, SetupError};

#[expect(
    clippy::unnecessary_wraps,
    reason = "a hook returns the shape of its trait"
)]
fn demo(
    harness: &str,
    _options: &Map<String, Value>,
    _ctx: &Context,
) -> Result<Vec<RecipeFile>, HookError> {
    let mut content = String::from("# slopvac lint settings for ");
    content.push_str(harness);
    content.push('\n');
    Ok(vec![RecipeFile::write(".demo/slopvac.toml", content)])
}

fn main() -> Result<(), SetupError> {
    Plugin::new("example-recipe", "1.0.0")?
        .recipe("demo", &["demo"], demo)?
        .run()
}
