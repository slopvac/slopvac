//! The diagram category's description says where its rules run. A PNG with an embedded
//! draw.io, Excalidraw or `PlantUML` source reaches the engine as prose segments, which the
//! prose rules read, so the description must not promise the diagram rules on those sources.
#![allow(clippy::unwrap_used, reason = "test code: a panic is a failed test")]

use slopvac_diagrams::PACK;

#[test]
fn the_description_names_fenced_blocks_and_sends_png_sources_to_the_prose_rules() {
    let (_, json) = PACK[0];
    let description = json
        .lines()
        .find(|l| l.trim_start().starts_with("\"description\""))
        .unwrap();
    assert!(
        !description.contains("Excalidraw and draw.io sources"),
        "{description}"
    );
    assert!(
        description.contains("fenced Mermaid and PlantUML blocks"),
        "{description}"
    );
    assert!(
        description.contains("PNG") && description.contains("prose rules"),
        "{description}"
    );
}
