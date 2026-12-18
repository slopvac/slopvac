"""docs/engineering.md records the plugins -> extract edge and the hand-written binary wire types."""

from __future__ import annotations

from pathlib import Path

ROOT = Path(__file__).resolve().parents[2]
ENGINEERING = (ROOT / "docs" / "engineering.md").read_text()

HAND_WRITTEN = [
    "BinaryDocument",
    "BinaryExtractParams",
    "WireSegment",
    "WireSpan",
    "WireUnsupported",
    "WireOutcome",
    "WireRead",
]


def departure_row() -> str:
    rows = [
        line
        for line in ENGINEERING.split("## Approved departures", 1)[1].splitlines()
        if line.startswith("| ") and "BinaryExtractParams" in line
    ]
    assert len(rows) == 1, "one departure row records the hand-written binary wire types"
    return rows[0]


def test_the_departures_table_records_every_hand_written_binary_wire_type() -> None:
    row = departure_row()
    for name in HAND_WRITTEN:
        assert f"`{name}`" in row, name
    assert "protocol/requests.rs" in row
    assert "slopvac-plugins/src/binary.rs" in row


def test_every_recorded_type_exists_in_the_source() -> None:
    plugins = ROOT / "crates" / "slopvac-plugins" / "src"
    source = (plugins / "binary.rs").read_text() + (plugins / "protocol" / "requests.rs").read_text()
    for name in HAND_WRITTEN:
        assert f"struct {name}" in source or f"enum {name}" in source, name


def test_the_layout_names_the_validator_that_plugins_shares_with_extract() -> None:
    line = next(
        item for item in ENGINEERING.splitlines() if item.startswith("- `slopvac-extract` is a leaf crate")
    )
    assert "validate.rs" in line
    assert "`slopvac-plugins` depends on `slopvac-extract`" in line


def test_the_layout_links_both_validator_call_sites() -> None:
    line = next(
        item
        for item in ENGINEERING.splitlines()
        if item.startswith("- `slopvac-extract` is a leaf crate")
    )
    assert "(../crates/slopvac-engine/src/binary.rs)" in line
    assert "(../crates/slopvac-plugins/src/binary.rs)" in line
    assert "slopvac-engine/src/binary.rs:1155" in line
    assert "slopvac-plugins/src/binary.rs:259" in line
    engine = (ROOT / "crates/slopvac-engine/src/binary.rs").read_text().splitlines()
    wire = (ROOT / "crates/slopvac-plugins/src/binary.rs").read_text().splitlines()
    assert "validate(" in engine[1154]
    assert "fn checked" in wire[258]
    assert "wire adapter is the reason `slopvac-plugins` depends on `slopvac-extract`" in line
