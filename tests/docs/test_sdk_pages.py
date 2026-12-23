"""The SDK sections of the docs site: generation, the publication gate and llms inclusion.

The tests compare page inventories and embedded file contents, never prose.
"""

from __future__ import annotations

import dataclasses
import sys
from pathlib import Path

import pytest

ROOT = Path(__file__).resolve().parents[2]
sys.path.insert(0, str(ROOT / "scripts" / "docs"))

import build_site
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
    assert "(python.md)" in pages["sdk/index.md"]
    assert "(typescript.md)" not in pages["sdk/index.md"]


def test_pages_embed_the_committed_sources() -> None:
    pages = sdk_pages.generate_sdk(ALL)
    assert (ROOT / sdk_pages.RUST_EXAMPLE).read_text().rstrip("\n") in pages["sdk/rust.md"]
    assert (ROOT / sdk_pages.PYTHON_STUB).read_text().rstrip("\n") in pages["sdk/python.md"]
    for name in sdk_pages.TS_PUBLIC:
        declaration = (ROOT / sdk_pages.TS_DECLARATIONS / f"{name}.d.ts").read_text()
        assert declaration.rstrip("\n") in pages["sdk/typescript.md"]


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
    assert "https://x.org/v3/sdk/rust/" in out["llms.txt"]
    assert "https://x.org/v3/sdk/python/" not in out["llms.txt"]
    assert "Source: https://x.org/v3/sdk/rust/" in out["llms-full.txt"]
    assert "](../" not in out["llms-full.txt"]


def test_llms_without_a_published_language_has_no_sdk_section() -> None:
    out = llms.generate_llms(PAGES, "https://x.org/", "v3")
    assert "/sdk/" not in out["llms.txt"] + out["llms-full.txt"]


def test_llms_refuses_a_published_section_that_is_missing() -> None:
    with pytest.raises(SystemExit, match="published but missing"):
        llms.generate_llms(PAGES, "https://x.org/", "v3", published={"python"})


def test_the_unreleased_sdk_guard_lifts_per_language() -> None:
    guarded = {
        **PAGES, **sdk_pages.generate_sdk({"rust"}),
        "guides/quick-start.md": "# Quick start\n\nInstall the Python SDK.\n",
    }
    with pytest.raises(SystemExit, match="unshipped"):
        llms.generate_llms(guarded, "https://x.org/", "v3", published={"rust"})
    pages = {**guarded, **sdk_pages.generate_sdk({"python"})}
    assert "llms.txt" in llms.generate_llms(pages, "https://x.org/", "v3", published={"python"})


def test_site_toml_gate_rejects_an_unknown_language_or_a_non_boolean(tmp_path: Path) -> None:
    base = (ROOT / "docs" / "site.toml").read_text().split("[sdk]")[0]
    for body in ("go = true", 'rust = "yes"'):
        path = tmp_path / "site.toml"
        path.write_text(f"{base}[sdk]\n{body}\n")
        with pytest.raises(SystemExit, match=r"\[sdk\]"):
            build_site.load_site(path)


def test_the_committed_site_publishes_no_sdk_yet() -> None:
    assert build_site.load_site().sdk_published == frozenset()


def test_real_build_with_every_language_published() -> None:
    site = dataclasses.replace(build_site.load_site(), sdk_published=ALL)
    pages = build_site.build(site)
    assert {p for p in pages if p.startswith("sdk/")} == {"sdk/index.md", *(f"sdk/{lang}.md" for lang in ALL)}
    assert build_site.broken_links(pages) == []
    assert all(f"/sdk/{lang}/" in pages["llms.txt"] for lang in ALL)
    assert "sdk/index.md" in pages["index.md"]
