"""The validation-plugins page renders one table row per entry of the index."""

from __future__ import annotations

import sys
from pathlib import Path

ROOT = Path(__file__).resolve().parents[2]
sys.path.insert(0, str(ROOT / "scripts" / "docs"))

import validation_plugin_pages

INDEX = """
[[plugin]]
id = "rs-tagger"
type = "code"
language = "rust"
decorator = "tagger"
path = "rust/rs-tagger"
fixture = "tagger"
sentinel = "a | b"
refusal = "span past the text"
cards = ["S1", "S2"]
pr = true

[[plugin]]
id = "data-full"
type = "data"
language = "data"
decorator = "none"
path = "data/data-full"
fixture = "data-full"
sentinel = "every slot"
refusal = "none"
cards = []
pr = false
known_bug_code = "plugin-too-large"
"""


def test_each_entry_is_one_row_with_its_fields(tmp_path: Path) -> None:
    index = tmp_path / "index.toml"
    index.write_text(INDEX)
    assert validation_plugin_pages.rows(index) == [
        (
            "`rs-tagger`",
            "code",
            "rust",
            "`tagger`",
            "a | b",
            "span past the text",
            "S1, S2",
        ),
        (
            "`data-full`",
            "data",
            "data",
            "none",
            "every slot",
            "none; expected to fail today: `plugin-too-large`",
            "",
        ),
    ]
    page = validation_plugin_pages.generate_validation_plugins(index)[
        "guides/validation-plugins.md"
    ]
    table = [line for line in page.splitlines() if line.startswith("| `")]
    assert len(table) == 2
    assert "a \\| b" in table[0]


def test_the_repository_index_gives_a_row_per_pack() -> None:
    packs = [
        d
        for lang in ("data", "rust", "ts")
        for d in (ROOT / "examples" / "validation-plugins" / lang).iterdir()
        if (d / "slopvac-plugin.toml").is_file()
    ]
    assert len(validation_plugin_pages.rows()) == len(packs)


def test_the_gate_opens_only_when_every_sdk_language_is_published(tmp_path: Path) -> None:
    index = tmp_path / "index.toml"
    index.write_text(INDEX)
    assert not validation_plugin_pages.publishable(index)
    assert not validation_plugin_pages.publishable(index, {"rust": False})
    assert validation_plugin_pages.publishable(index, {"rust": True})
