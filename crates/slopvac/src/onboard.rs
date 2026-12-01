//! `slopvac onboard`: print the agent onboarding text (compat rows `cmd:onboard` and
//! `behavior:onboard-output`).
//!
//! As in 2.x, the command skips the config preflight and refuses arguments.

use clap::Command;
use slopvac_messages::Catalog;

use crate::cli_messages::CliPhrase;

/// What `slopvac onboard` prints.
#[derive(Debug, Catalog)]
enum OnboardText {
    /// The onboarding text: where steering comes from and that `prime` has the workflow.
    #[code("cli-onboard-text")]
    #[text(
        "# Slopvac agent setup\n\n\
         Run `slopvac init` for generic `AGENTS.md` steering. Add `--harness <name>`,\n\
         once per harness, to write that harness's steering and its `slopvac-prose`\n\
         skill instead. `slopvac setup --list` names the harnesses, and\n\
         `slopvac setup <harness>` installs one into an existing project. The managed\n\
         block stays intentionally small.\n\n\
         Run `slopvac prime` whenever you need the current detailed lint workflow."
    )]
    Text,
}

/// Entries of the onboard catalog, for the registry.
pub(crate) fn message_entries() -> &'static [slopvac_messages::Entry] {
    <OnboardText as Catalog>::entries()
}

/// The `onboard` subcommand.
pub(crate) fn command() -> Command {
    Command::new("onboard").about(CliPhrase::HelpOnboardAbout.as_static())
}

/// The bytes `slopvac onboard` writes to stdout. 2.x ended the text with a blank line, and
/// so does this.
pub(crate) fn output() -> String {
    let mut text = slopvac_messages::render(&OnboardText::Text);
    text.push_str("\n\n");
    text
}
