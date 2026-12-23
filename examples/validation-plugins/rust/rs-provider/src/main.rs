//! Validation plugin `rs-provider`: the provider sentinel and its refusal on the Rust SDK. It
//! opens no connection.
//!
//! The hook `probe` answers each item `VP-REVIEW` under the requested model name. For the
//! model `vp-malformed` it returns a Completion with an empty model name, which the SDK
//! refuses before it answers (`internal-error`). The SDK echoes item ids itself, so the item-id
//! mismatch has its own raw wire fixture, `rs-provider-wire`.

use slopvac_plugin::{Completion, Context, HookError, Item, Plugin, SetupError, Task};

#[expect(
    clippy::unnecessary_wraps,
    reason = "the hook trait returns a Result; this hook never fails"
)]
fn probe(_item: &Item, _task: Task, model: &str, _ctx: &Context) -> Result<Completion, HookError> {
    let name = if model == "vp-malformed" { "" } else { model };
    Ok(Completion::new("VP-REVIEW", name))
}

fn main() -> Result<(), SetupError> {
    Plugin::new("rs-provider", "1.0.0")?
        .provider("probe", probe)?
        .run()
}
