"""The SDK sections of the docs site: generation, the publication gate and llms inclusion.

The tests compare page inventories and embedded file contents, never prose.
"""

from __future__ import annotations

import sys
from collections.abc import Collection
from pathlib import Path

import pytest

ROOT = Path(__file__).resolve().parents[2]
sys.path.insert(0, str(ROOT / "scripts" / "docs"))

import build_site
import fragments
import guide_pages
import llms
import sdk_pages

ALL = frozenset(sdk_pages.LANGUAGES)
PAGES = {
    "guides/index.md": "# Guides\n",
    "guides/quick-start.md": "# Quick start\n\nText.\n",
    "cli/index.md": "# Command line\n",
    "reference/error-codes.md": "# Error codes\n",
    "config/index.md": "# Configuration\n",
}


def test_no_published_language_gives_no_pages() -> None:
    assert sdk_pages.generate_sdk(set()) == {}


def test_each_published_language_gets_one_page_and_the_index_lists_it() -> None:
    pages = sdk_pages.generate_sdk({"python", "rust"})
    assert sorted(pages) == ["sdk/index.md", "sdk/python.md", "sdk/rust.md"]
    listed = [line for line in pages["sdk/index.md"].splitlines() if line.startswith("- ")]
    assert listed == ["- [Rust SDK](rust.md)", "- [Python SDK](python.md)"]


# The public inputs of each page, named here and not read from `sdk_pages`.
TS_API = "packages/slopvac-plugin-ts/api"
EMBEDDED = {
    "sdk/rust.md": [("crates/slopvac-plugin/examples/scorer.rs", "rust")],
    "sdk/python.md": [("packages/slopvac-plugin/src/slopvac_plugin/_core.pyi", "python")],
    "sdk/typescript.md": [
        (f"{TS_API}/{name}.d.ts", "ts") for name in ("index", "plugin", "errors", "types", "protocol")
    ],
}


@pytest.mark.parametrize("page", sorted(EMBEDDED))
def test_pages_embed_the_committed_sources(page: str) -> None:
    pages = sdk_pages.generate_sdk(ALL)
    for rel, lang in EMBEDDED[page]:
        assert fragments.fence((ROOT / rel).read_text(encoding="utf-8"), lang) in pages[page]


def test_an_unknown_language_stops_the_build() -> None:
    with pytest.raises(SystemExit, match="unknown SDK language"):
        sdk_pages.generate_sdk({"go"})


def test_gate_refuses_a_section_of_an_unpublished_language_and_a_missing_one() -> None:
    pages = set(sdk_pages.generate_sdk({"rust", "python"}))
    assert guide_pages.sdk_gate_problems(pages, {"rust", "python"}) == []
    assert guide_pages.sdk_gate_problems(set(), set()) == []
    assert any("sdk/python.md" in p for p in guide_pages.sdk_gate_problems(pages, {"rust"}))
    assert any("sdk/typescript.md" in p for p in guide_pages.sdk_gate_problems(pages, ALL))
    assert any("sdk/index.md" in p for p in guide_pages.sdk_gate_problems(pages - {"sdk/index.md"}, {"rust", "python"}))


def test_llms_lists_a_published_section_and_only_that_one() -> None:
    pages = {**PAGES, **sdk_pages.generate_sdk({"rust"})}
    out = llms.generate_llms(pages, "https://x.org/", "v3", published={"rust"})
    assert out["llms.txt"].count("\n## SDKs\n\n- [Rust SDK](https://x.org/v3/sdk/rust/)\n") == 1
    assert "/sdk/python/" not in out["llms.txt"] + out["llms-full.txt"]
    assert "\nSource: https://x.org/v3/sdk/rust/\n" in out["llms-full.txt"]
    assert "[slopvac_plugin](https://x.org/api/slopvac_plugin/index.html)" in out["llms-full.txt"]
    assert "](../" not in out["llms-full.txt"]


def test_llms_full_points_a_same_page_link_at_its_page_and_the_index_lists_it() -> None:
    pages = {**PAGES, "guides/quick-start.md": "# Quick start\n\n[up](#quick-start)\n\n```\n[x](#y)\n```\n"}
    out = llms.generate_llms(pages, "https://x.org/", "v3")
    assert "[up](https://x.org/v3/guides/quick-start/#quick-start)" in out["llms-full.txt"]
    assert "[x](#y)" in out["llms-full.txt"]
    assert "(https://x.org/llms-full.txt)" in out["llms.txt"]


def test_llms_without_a_published_language_has_no_sdk_section() -> None:
    out = llms.generate_llms(PAGES, "https://x.org/", "v3")
    assert "/sdk/" not in out["llms.txt"] + out["llms-full.txt"]


def test_llms_refuses_a_published_section_that_is_missing() -> None:
    with pytest.raises(SystemExit, match="published but missing"):
        llms.generate_llms(PAGES, "https://x.org/", "v3", published={"python"})


def _guide_naming(text: str) -> dict[str, str]:
    return {**PAGES, "guides/quick-start.md": f"# Quick start\n\n{text}\n"}


def _refused(text: str, published: Collection[str]) -> bool:
    pages = {**_guide_naming(text), **sdk_pages.generate_sdk(published)}
    try:
        llms.generate_llms(pages, "https://x.org/", "v3", published=published)
    except SystemExit as stop:
        assert "unshipped" in str(stop)
        return True
    return False


@pytest.mark.parametrize(
    ("text", "lifted_by"),
    [
        ("Install the Python SDK.", frozenset({"python"})),
        ("See packages/slopvac-plugin for the package.", frozenset({"python"})),
        ("See packages/slopvac-plugin-ts for the package.", frozenset({"typescript"})),
        ("The crate is crates/slopvac-plugin.", frozenset({"rust"})),
        ("Install the Rust SDK.", frozenset({"rust"})),
        ("Install the TypeScript SDK.", frozenset({"typescript"})),
        ("Run npm install @slopvac/plugin.", frozenset({"typescript"})),
        ("Run pip install slopvac-plugin.", frozenset({"python"})),
        ("Run cargo add slopvac-plugin.", frozenset({"rust"})),
    ],
)
def test_the_unreleased_sdk_guard_lifts_only_for_the_named_language(text: str, lifted_by: frozenset[str]) -> None:
    """Each phrase passes when its own language is published, in either order with the other."""
    others = ALL - lifted_by
    assert not _refused(text, lifted_by)
    assert not _refused(text, ALL)
    assert not _refused(text, lifted_by | {"rust"})
    for other in others:
        assert _refused(text, {other}), other


@pytest.mark.parametrize("published", [{"rust"}, {"python"}, {"typescript"}, {"rust", "python"}])
def test_a_generic_plugin_sdk_phrase_is_not_gated_to_one_language(published: set[str]) -> None:
    assert not _refused("Use the Rust plugin SDK, or any plugin SDK.", published)


def test_a_generic_plugin_sdk_phrase_is_refused_when_no_language_is_published() -> None:
    assert _refused("Use the plugin SDK.", set())


@pytest.mark.parametrize("body", ["go = true", 'rust = "yes"', "python = 1", "typescript = []"])
def test_site_toml_gate_rejects_an_unknown_language_or_a_non_boolean(tmp_path: Path, body: str) -> None:
    path = tmp_path / "site.toml"
    path.write_text(
        'site_url = "https://x.org/"\napi_version = "v3"\n'
        'schema_base = "https://x.org/schemas/v3/"\n'
        f"[sdk]\n{body}\n"
    )
    with pytest.raises(SystemExit, match=r"\[sdk\]"):
        build_site.load_site(path)


def test_the_index_links_the_api_reference() -> None:
    index = sdk_pages.generate_sdk({"python"})["sdk/index.md"]
    assert "](../../api/index.html)" in index
