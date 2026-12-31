"""The validation-plugins page renders one table row per entry of the index."""

from __future__ import annotations

import re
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

[[plugin]]
id = "py-tagger"
type = "code"
language = "python"
decorator = "tagger"
path = "python/py-tagger"
fixture = "tagger"
sentinel = "one tag"
refusal = "span past the text"
cards = ["S3"]
pr = false
"""


def _ids_by_heading(published: set[str], index: Path) -> dict[str, list[str]]:
    """The plugin column of the generated page, grouped by the heading above each table."""
    page = validation_plugin_pages.generate_validation_plugins(published, index)[
        "guides/validation-plugins.md"
    ]
    ids: dict[str, list[str]] = {}
    for line in page.splitlines():
        if line.startswith("## "):
            ids[line[3:]] = []
        elif line.startswith("| `"):
            ids[list(ids)[-1]].append(line.split(" | ")[0][2:])
    return ids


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
        (
            "`py-tagger`",
            "code",
            "python",
            "`tagger`",
            "one tag",
            "span past the text",
            "S3",
        ),
    ]
    page = validation_plugin_pages.generate_validation_plugins({"rust", "python"}, index)[
        "guides/validation-plugins.md"
    ]
    table = [line for line in page.splitlines() if line.startswith("| `")]
    assert len(table) == 3
    assert "a \\| b" in table[0]


def test_the_repository_index_gives_a_row_per_pack() -> None:
    packs = [
        d
        for lang in ("data", "rust", "ts", "python")
        for d in (ROOT / "examples" / "validation-plugins" / lang).iterdir()
        if (d / "slopvac-plugin.toml").is_file()
    ]
    assert len(validation_plugin_pages.rows()) == len(packs)


def test_the_page_lists_only_the_published_languages_and_the_data_packs(tmp_path: Path) -> None:
    index = tmp_path / "index.toml"
    index.write_text(INDEX)
    assert _ids_by_heading({"python"}, index) == {
        "Python": ["`py-tagger`"],
        "Data-only packs": ["`data-full`"],
    }
    assert _ids_by_heading({"rust", "python"}, index) == {
        "Rust": ["`rs-tagger`"],
        "Python": ["`py-tagger`"],
        "Data-only packs": ["`data-full`"],
    }
    assert validation_plugin_pages.generate_validation_plugins(set(), index) == {}


def test_the_introduction_does_not_promise_a_refusal_to_a_pack_that_has_none() -> None:
    page = validation_plugin_pages.generate_validation_plugins(
        {"rust", "typescript", "python"}
    )["guides/validation-plugins.md"]
    none = [r for r in validation_plugin_pages.rows() if r[5].startswith("none")]
    assert none, "the index lists a pack with no refusal"
    assert "Each has a valid sentinel and one refusal" not in page
    assert "`none`" in page.split("| Plugin")[0]


def test_a_reporter_refusal_is_the_document_invalid_exit_and_no_output_file() -> None:
    reporters = [
        r for r in validation_plugin_pages.rows() if r[0] in ("`rs-reporter`", "`ts-reporter`", "`py-reporter`")
    ]
    assert len(reporters) == 3
    for row in reporters:
        refusal = row[5]
        assert "`document-invalid`" in refusal, row
        assert "exit 2" in refusal, row
        assert "no `--out` file" in refusal, row


def test_every_table_links_its_sources_under_the_repository_url(tmp_path: Path) -> None:
    index = tmp_path / "index.toml"
    index.write_text(INDEX)
    page = validation_plugin_pages.generate_validation_plugins(
        {"rust", "python"}, index, "https://x.test/tree/v1"
    )["guides/validation-plugins.md"]
    links = {
        line.split("`")[1]: re.findall(r"\]\((\S+?)\)", line)
        for line in page.splitlines()
        if line.startswith("| `")
    }
    base = "https://x.test/tree/v1/examples/validation-plugins"
    assert links == {
        "rs-tagger": [f"{base}/rust/rs-tagger", f"{base}/fixtures/tagger"],
        "py-tagger": [f"{base}/python/py-tagger", f"{base}/fixtures/tagger"],
        "data-full": [f"{base}/data/data-full", f"{base}/fixtures/data-full"],
    }
