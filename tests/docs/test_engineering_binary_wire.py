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
    source = (plugins / "binary.rs").read_text() + (
        plugins / "protocol" / "requests.rs"
    ).read_text()
    for name in HAND_WRITTEN:
        assert f"struct {name}" in source or f"enum {name}" in source, name


def layout_line() -> str:
    return next(
        item
        for item in ENGINEERING.splitlines()
        if item.startswith("- `slopvac-extract` is a leaf crate")
    )


def test_the_layout_names_the_validator_that_plugins_shares_with_extract() -> None:
    line = layout_line()
    assert "validate.rs" in line
    assert "`slopvac-plugins` depends on `slopvac-extract`" in line


def test_the_layout_links_resolve_to_existing_symbols() -> None:
    line = layout_line()
    links = {
        "Engine::read": ("crates/slopvac-engine/src/binary.rs", "fn read("),
        "checked": ("crates/slopvac-plugins/src/binary.rs", "fn checked("),
        "formats.rs": ("crates/slopvac/src/rule_catalog/formats.rs", "fn try_extract("),
        "protocol.rs": (
            "crates/slopvac-plugins/src/protocol.rs",
            "slopvac_extract::BinaryFormat::from_id",
        ),
    }
    for label, (path, symbol) in links.items():
        assert f"[`{label}`](../{path})" in line, label
        assert symbol in (ROOT / path).read_text(), (path, symbol)
    assert ".rs:" not in line, "link symbols, not line numbers"


def test_the_layout_names_both_reasons_for_the_extract_dependency() -> None:
    line = layout_line()
    assert "for two reasons" in line
    assert "the wire adapter calls the validator" in line
    assert "slopvac_extract::BinaryFormat::from_id" in line


def test_the_departure_states_the_real_copy_gain_and_tradeoff() -> None:
    row = departure_row()
    assert "copies each file" not in row
    assert "already owned by the calling path" in row
    assert "What sharing would cost" in row
    assert "What it would buy" in row
