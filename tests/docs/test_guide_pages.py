"""Hand-written guides under docs/guides/ reach the site at guides/<slug>/."""

from __future__ import annotations

import functools
import json
import os
import re
import subprocess
import sys
import tomllib
from pathlib import Path, PurePosixPath

import pytest

ROOT = Path(__file__).resolve().parents[2]
sys.path.insert(0, str(ROOT / "scripts" / "docs"))

import build_site
import guide_pages
import llms
import mdlinks
import nav
import starlight
import validation_plugin_pages

REPO = "https://github.com/example/repo"
TAG = "v9.9.9"


def _guides(tmp_path: Path, **files: str) -> Path:
    directory = tmp_path / "guides"
    directory.mkdir()
    for name, text in files.items():
        (directory / f"{name}.md").write_text(text)
    return directory


def test_each_guide_becomes_a_page_and_the_index_lists_them(tmp_path: Path) -> None:
    directory = _guides(
        tmp_path, beta="# Beta guide\n\nText.\n", alpha="\n# Alpha\n\nText.\n"
    )
    pages = guide_pages.generate_guides(directory, REPO, tag=TAG)
    assert sorted(pages) == ["guides/alpha.md", "guides/beta.md", "guides/index.md"]
    assert pages["guides/alpha.md"].startswith("# Alpha\n")
    assert pages["guides/index.md"].splitlines()[4:] == [
        "- [Alpha](alpha.md)",
        "- [Beta guide](beta.md)",
    ]


def test_links_to_guides_stay_relative_and_other_files_point_at_the_repository(
    tmp_path: Path,
) -> None:
    directory = _guides(
        tmp_path,
        a="# A\n\n[b](b.md#x) [c](../contract/c.md) [d](../../.github/w.yml) "
        "[e](../../dir) `[no](../skip.md)`\n",
        b="# B\n",
    )
    text = guide_pages.generate_guides(directory, REPO, tag=TAG)["guides/a.md"]
    assert text.splitlines()[2] == (
        f"[b](b.md#x) [c]({REPO}/blob/{TAG}/docs/contract/c.md) "
        f"[d]({REPO}/blob/{TAG}/.github/w.yml) [e]({REPO}/blob/{TAG}/dir) "
        "`[no](../skip.md)`"
    )


def test_no_guides_give_no_pages(tmp_path: Path) -> None:
    assert guide_pages.generate_guides(_guides(tmp_path), REPO, tag=TAG) == {}


def test_real_guides_are_published_with_resolving_links() -> None:
    pages = build_site.build(build_site.load_site())
    assert "guides/choosing-review-models.md" in pages
    assert build_site.broken_links(pages) == []
    placed = {
        item["target"]
        for section in json.loads(pages[nav.NAV_FILE])["sections"]
        for item in section["items"]
    }
    published = {p for p in pages if p.startswith("guides/") and p != "guides/index.md"}
    assert published
    assert all(f"({Path(p).name})" in pages["guides/index.md"] for p in published)
    assert published <= placed
    # The guide index is reachable from the site index and from the sidebar data.
    index_targets = {link.target for link in mdlinks.find_links(pages["index.md"])}
    assert "guides/index.md" in index_targets
    assert "guides/index.md" in placed


def test_starlight_routes_a_guide_at_v3_guides_slug(tmp_path: Path) -> None:
    directory = _guides(tmp_path, a="# A\n\n[b](b.md)\n", b="# B\n")
    pages = guide_pages.generate_guides(directory, REPO, tag=TAG)
    starlight.write_site(pages, tmp_path / "site", "v3", "https://x.org", "/")
    page = tmp_path / "site/src/content/docs/v3/guides/a.md"
    assert 'title: "A"' in page.read_text()
    assert "[b](../b/)" in page.read_text()


def test_a_guide_named_index_is_refused(tmp_path: Path) -> None:
    directory = _guides(tmp_path, index="# Mine\n", a="# A\n")
    with pytest.raises(SystemExit, match="reserved"):
        guide_pages.generate_guides(directory, REPO, tag=TAG)


def test_a_guide_symlink_is_refused(tmp_path: Path) -> None:
    outside = tmp_path / "outside.md"
    outside.write_text("# Secret\n")
    directory = _guides(tmp_path, a="# A\n")
    (directory / "leak.md").symlink_to(outside)
    with pytest.raises(SystemExit, match="symlink"):
        guide_pages.generate_guides(directory, REPO, tag=TAG)


def test_empty_guides_dir_builds_a_page_set_without_broken_links(
    tmp_path: Path,
) -> None:
    pages = build_site.build(build_site.load_site(), guides_dir=_guides(tmp_path))
    assert {p for p in pages if p.startswith("guides/")} == {
        "guides/examples.md",
        "guides/index.md",
        "guides/install.md",
        "guides/validation-plugins.md",
    }
    assert build_site.broken_links(pages) == []


@functools.cache
def _vp_entries() -> tuple[tuple[str, str], ...]:
    index = tomllib.loads(validation_plugin_pages.INDEX.read_text())
    return tuple((e["language"], e["id"]) for e in index["plugin"])


def _vp_ids(language: str) -> set[str]:
    return {i for lang, i in _vp_entries() if lang == language}


def _vp_page(published: set[str]) -> dict[str, str]:
    return validation_plugin_pages.generate_validation_plugins(published)


def test_validation_plugins_page_with_python_published_names_only_python_packs() -> None:
    page = _vp_page({"python"})[
        "guides/validation-plugins.md"
    ]
    assert all(f"`{i}`" in page for i in _vp_ids("python") | _vp_ids("data"))
    assert not any(f"`{i}`" in page for i in _vp_ids("rust") | _vp_ids("typescript"))
    assert "The Rust and TypeScript SDKs are not published yet." in page
    assert "cargo add" not in page and "npm" not in page


def test_validation_plugins_page_with_every_sdk_published_names_every_pack() -> None:
    page = _vp_page({"rust", "typescript", "python"})[
        "guides/validation-plugins.md"
    ]
    for language in ("python", "rust", "typescript", "data"):
        assert all(f"`{i}`" in page for i in _vp_ids(language))
    assert "not published yet" not in page


def test_validation_plugins_page_is_absent_when_no_sdk_is_published() -> None:
    assert _vp_page(set()) == {}


def test_the_llms_gate_accepts_the_notice_for_one_unpublished_sdk() -> None:
    published = {"python", "rust"}
    pages = _vp_page(published)
    assert llms.forbidden_problems(pages, list(pages), published=published) == []
    assert "The SDK for TypeScript is not published yet." in pages[
        "guides/validation-plugins.md"
    ]


def test_starlight_keeps_root_relative_links_and_titles(tmp_path: Path) -> None:
    directory = _guides(
        tmp_path,
        a="# A\n\n[cli](/slopvac/v3/cli/) [b](b.md#x \"The B\") [c](../c.md 'T')\n",
        b="# B\n",
    )
    pages = guide_pages.generate_guides(directory, REPO, tag=TAG)
    assert "[cli](/slopvac/v3/cli/)" in pages["guides/a.md"]
    assert f"[c]({REPO}/blob/{TAG}/docs/c.md 'T')" in pages["guides/a.md"]
    starlight.write_site(pages, tmp_path / "site", "v3", "https://x.org", "/")
    text = (tmp_path / "site/src/content/docs/v3/guides/a.md").read_text()
    assert '[cli](/slopvac/v3/cli/) [b](../b/#x "The B")' in text


def test_starlight_rewrites_link_with_escaped_quote_in_title(tmp_path: Path) -> None:
    directory = _guides(tmp_path, a='# A\n\n[B](b.md "Say \\"hi\\"")\n', b="# B\n")
    pages = guide_pages.generate_guides(directory, REPO, tag=TAG)
    starlight.write_site(pages, tmp_path / "site", "v3", "https://x.org", "/")
    text = (tmp_path / "site/src/content/docs/v3/guides/a.md").read_text()
    assert '[B](../b/ "Say \\"hi\\"")' in text


def test_angle_bracket_link_destination_is_refused_naming_the_guide(
    tmp_path: Path,
) -> None:
    directory = _guides(tmp_path, a="# A\n\n[B](<b.md>)\n", b="# B\n")
    with pytest.raises(SystemExit, match=r"a\.md.*angle-bracket"):
        guide_pages.generate_guides(directory, REPO, tag=TAG)


def test_angle_brackets_in_code_are_not_refused(tmp_path: Path) -> None:
    directory = _guides(tmp_path, a="# A\n\n`[B](<b.md>)`\n\n```\n[B](<b.md>)\n```\n")
    assert "guides/a.md" in guide_pages.generate_guides(
        directory, REPO, tag=TAG, enforce_provenance=False
    )


def test_the_sidebar_is_the_navigation_tree_in_its_order(tmp_path: Path) -> None:
    directory = _guides(
        tmp_path,
        a="---\nsection: get-started\norder: 2\n---\n# A\n",
        b="---\nsection: get-started\norder: 1\nlabel: Bee\n---\n# B\n",
        c="# C\n",
    )
    pages = guide_pages.generate_guides(directory, REPO, tag=TAG)
    pages.update(build_site.navigation(pages, directory))
    starlight.write_site(pages, tmp_path / "site", "v3", "https://x.org", "/")
    docs = tmp_path / "site/src/content/docs"
    routes = {p.relative_to(docs).as_posix() for p in docs.rglob("*.md")}
    assert {"v3/guides/index.md", "v3/guides/a.md", "v3/guides/b.md"} <= routes
    sidebar = json.loads((tmp_path / "site/generated/sidebar.json").read_text())
    assert [g["label"] for g in sidebar] == ["Get started", "Guides", "Contributing"]
    migrate = f"{build_site.REPO_URL}/blob/{build_site.RELEASE_TAG}/docs/migrate-2-to-3.md"
    assert [(g["label"], [(i["label"], i.get("slug") or i["link"]) for i in g["items"]]) for g in sidebar[:2]] == [
        ("Get started", [("Bee", "v3/guides/b"), ("A", "v3/guides/a"), ("Migrate from 2.x", migrate)]),
        ("Guides", [("All guides", "v3/guides"), ("C", "v3/guides/c")]),
    ]
    assert not (tmp_path / "site/public/nav.json").exists()


def _untracked(paths: set[str], root: Path) -> list[str]:
    """The paths that name no file or directory in the Git index of ``root``."""
    command = ["git", "-C", str(root), "ls-files", "-z"]
    listed = subprocess.run(command, check=True, capture_output=True, text=True).stdout
    tracked = {
        str(part)
        for name in filter(None, listed.split("\0"))
        for part in (PurePosixPath(name), *PurePosixPath(name).parents)
    }
    return sorted(path for path in paths if path.rstrip("/") not in tracked)


def test_an_untracked_file_is_not_a_tracked_path(tmp_path: Path) -> None:
    env = {k: v for k, v in os.environ.items() if not k.startswith("GIT_")}
    (tmp_path / "dir").mkdir()
    (tmp_path / "dir/tracked.md").write_text("t\n")
    (tmp_path / "local.md").write_text("l\n")
    subprocess.run(["git", "init", "-q", str(tmp_path)], check=True, env=env)
    subprocess.run(["git", "-C", str(tmp_path), "add", "dir/tracked.md"], check=True, env=env)
    assert _untracked({"dir", "dir/tracked.md", "local.md"}, tmp_path) == ["local.md"]


def test_real_guide_links_to_the_repository_name_tracked_paths() -> None:
    # A link with no site route falls back to the file at the release tag, so the file
    # must be in the tree.
    pages = build_site.build(build_site.load_site())
    prefix = f"{build_site.REPO_URL}/blob/{build_site.RELEASE_TAG}/"
    linked = {
        path
        for name, page in pages.items()
        if name.startswith("guides/")
        for path in re.findall(re.escape(prefix) + r"([^)#?\s]+)", page)
    }
    assert _untracked(linked, ROOT) == []
