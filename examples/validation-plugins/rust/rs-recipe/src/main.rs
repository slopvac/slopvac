//! Validation plugin `rs-recipe`: the recipe sentinel and its refusal on the Rust SDK.
//!
//! The hook `probe` plans `docs/VP.md` with the content `VP-body` and a newline for the
//! harness `zed`. For the harness `vim` it plans `../outside.md`, a path outside the project,
//! which the SDK refuses before it answers (`internal-error`).

use serde_json::{Map, Value};
use slopvac_plugin::{Context, HookError, Plugin, RecipeFile, SetupError};

#[expect(
    clippy::unnecessary_wraps,
    reason = "the hook trait returns a Result; this hook never fails"
)]
fn probe(
    harness: &str,
    _options: &Map<String, Value>,
    _ctx: &Context,
) -> Result<Vec<RecipeFile>, HookError> {
    let path = if harness == "vim" {
        "../outside.md"
    } else {
        "docs/VP.md"
    };
    Ok(vec![RecipeFile::write(path, "VP-body\n")])
}

fn main() -> Result<(), SetupError> {
    Plugin::new("rs-recipe", "1.0.0")?
        .recipe("probe", &["zed", "vim"], probe)?
        .run()
}
