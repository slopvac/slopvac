//! The host's outcome and text for every host-read case of the protocol acceptance corpus,
//! pinned by one snapshot (bead slopvac-8l4.9.216.2).
//!
//! A refusal code is an umbrella, so `protocol_acceptance.rs` alone would not see a change of
//! the host's wording or of the rule that refused a case. This test reads every case whose kind
//! the host reads, in sidecar file-name order, and compares one row per case,
//! `<area>/<case>\t<outcome>\t<texts>`, with `snapshots/protocol_host_text__host_text.snap`.
//! The comparison is of the whole text, so a changed, missing, extra or repeated row fails.
//!
//! The snapshot was recorded once from the host of the merge base (`8522b3cc`), before the
//! `slopvac-plugin` core existed, by `scripts/record_protocol_host_text.sh`. This test only
//! compares: it never writes the snapshot. Rerun the script only when a reviewed change of host
//! text is intended, and review the diff of the `.snap` file.
#![cfg(unix)]

#[expect(
    clippy::expect_used,
    clippy::panic,
    clippy::unwrap_used,
    reason = "shared test support: a panic is a failed test"
)]
mod common;

mod acceptance;

use std::collections::BTreeSet;
use std::fmt::Write as _;

use acceptance::{HostReader, ProtocolReader, load_all, readers_of, take_notes};

/// The rows of every host-read case, one per line, in sidecar file-name order.
#[expect(clippy::expect_used, reason = "test code: a panic is a failed test")]
fn host_rows() -> String {
    let mut host = HostReader::default();
    let mut seen = BTreeSet::new();
    let mut rows = String::new();
    for case in load_all() {
        let (on_host, _) = readers_of(case.kind()).expect("a listed kind");
        if !on_host {
            continue;
        }
        assert!(seen.insert(case.name.clone()), "case {} twice", case.name);
        take_notes();
        let got = host.read(&case);
        let area = case.meta["area"].as_str().expect("area");
        writeln!(rows, "{area}/{}\t{got:?}\t{:?}", case.name, take_notes()).expect("write");
    }
    rows
}

#[test]
fn the_host_text_of_every_case_is_the_merge_base_text() {
    insta::assert_snapshot!("host_text", host_rows());
}
