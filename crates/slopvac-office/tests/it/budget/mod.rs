//! The shared `xml-nodes` budget of a container (threat-model C5), measured part by part.
//! Kept out of `fixture` because the CLI's binary threat tests reuse `fixture` and do not
//! link `slopvac-office`.
#![allow(
    clippy::expect_used,
    clippy::panic,
    clippy::unwrap_used,
    dead_code,
    unreachable_pub,
    reason = "test-support module shared by several test binaries; each uses a subset"
)]

use slopvac_extract::{BinaryFormat, BudgetName, Failure, Reply};
use slopvac_office::{Limits, Package, extract_with, parse_xml};

/// The XML nodes of the largest XML part of the container in `bytes`, and of all its XML
/// parts together: for each part, the lowest [`Limits::xml_nodes`] that parses it.
pub fn xml_nodes(bytes: &[u8]) -> (u32, u32) {
    let mut package = Package::open(bytes, &Limits::default()).expect("open container");
    let names: Vec<Vec<u8>> = package.names().map(<[u8]>::to_vec).collect();
    let (mut largest, mut total) = (0, 0);
    for name in names {
        let part = package.read(&name).expect("read entry").expect("entry");
        if parse_xml(&part, &Limits::default()).is_err() {
            continue;
        }
        let nodes = (1..=Limits::default().xml_nodes)
            .find(|&xml_nodes| {
                let limits = Limits {
                    xml_nodes,
                    ..Limits::default()
                };
                parse_xml(&part, &limits).is_ok()
            })
            .expect("a node limit that parses the part");
        largest = largest.max(nodes);
        total += nodes;
    }
    (largest, total)
}

/// C5: the XML parts of the container `bytes` share one `xml-nodes` budget that its total
/// node count meets exactly: the read succeeds at the total and fails one node below it,
/// so a part that goes uncharged is caught. A part charged twice fails the first check.
pub fn assert_tight_node_budget(format: BinaryFormat, bytes: &[u8]) {
    let (_, total) = xml_nodes(bytes);
    let at = |xml_nodes| {
        let limits = Limits {
            xml_nodes,
            ..Limits::default()
        };
        extract_with(format, bytes, &limits)
    };
    assert!(matches!(at(total), Reply::Read(_)), "{:?}", at(total));
    assert_eq!(
        at(total - 1),
        Reply::Failed(Failure::Budget {
            budget: BudgetName::parse("xml-nodes"),
            limit: u64::from(total - 1),
        })
    );
}
