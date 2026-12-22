//! A provider plugin: answers each item with its own text, as the model `echo`. It opens no
//! connection, so it declares no network.
//!
//! Build with `cargo build -p slopvac-plugin --example provider`. The manifest entry is
//! `{ kind = "provider", id = "echo" }`.

use slopvac_plugin::{Completion, Context, HookError, Item, Plugin, SetupError, Task};

#[expect(
    clippy::unnecessary_wraps,
    reason = "a hook returns the shape of its trait"
)]
fn echo(item: &Item, _task: Task, _model: &str, _ctx: &Context) -> Result<Completion, HookError> {
    Ok(Completion::new(item.text.clone(), "echo"))
}

fn main() -> Result<(), SetupError> {
    Plugin::new("example-provider", "1.0.0")?
        .provider("echo", echo)?
        .run()
}
