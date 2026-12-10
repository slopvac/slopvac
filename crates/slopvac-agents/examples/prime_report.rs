//! Print `slopvac prime report` for a user whose consent is `on`, as a build of the channel
//! named by the one argument renders it: `candidate` or `stable`.
//!
//! The binary takes its channel from its own version, so it shows only one of these branches.
//! The prose gate (`scripts/ci/gate_prime_prose.sh`) lints both from this output, whatever the
//! version of the checkout. The values reach the library the same way the binary passes them,
//! through `Settings`.

use std::io::Write as _;
use std::path::Path;

use slopvac_agents::prime::{self, ReportChannel, ReportConsent, Settings};

fn main() -> Result<(), Box<dyn std::error::Error>> {
    let report_channel = match std::env::args().nth(1).as_deref() {
        Some("candidate") => ReportChannel::Candidate,
        Some("stable") => ReportChannel::Stable,
        _ => return Err("usage: prime_report <candidate|stable>".into()),
    };
    let settings = Settings {
        report_channel,
        report_consent: ReportConsent::On,
        ..Settings::default()
    };
    // The report topic names no command list, so an empty tree is enough. A root that does not
    // exist holds no `.slopvac/PRIME.md`, so no project notes follow the topic.
    let text = prime::render(
        Some("report"),
        &settings,
        &clap::Command::new("slopvac"),
        Path::new("/nonexistent"),
    )?;
    std::io::stdout().lock().write_all(text.as_bytes())?;
    Ok(())
}
