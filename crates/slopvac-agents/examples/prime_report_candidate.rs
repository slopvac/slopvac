//! Print `slopvac prime report` as a release candidate renders it for a user whose consent is
//! `on`.
//!
//! Every local build is a stable build, so the binary never shows this branch. The prose gate
//! (`scripts/ci/gate_prime_prose.sh`) lints this output. The values reach the library the same
//! way the binary passes them, through `Settings`.

use std::io::Write as _;
use std::path::Path;

use slopvac_agents::prime::{self, ReportChannel, ReportConsent, Settings};

fn main() -> Result<(), Box<dyn std::error::Error>> {
    let settings = Settings {
        report_channel: ReportChannel::Candidate,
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
