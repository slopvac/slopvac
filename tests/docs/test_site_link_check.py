"""The docs-site link gate must fail on a broken link or anchor, at both bases."""

from __future__ import annotations

import dataclasses
import os
import posixpath
import shutil
import subprocess
import sys
from pathlib import Path

import pytest

ROOT = Path(__file__).resolve().parents[2]
sys.path.insert(0, str(ROOT / "scripts" / "docs"))

import build_site
import mdlinks
import sdk_pages

SCRIPT = ROOT / "scripts" / "ci" / "check_site_links.sh"
REQUIRE = "SLOPVAC_REQUIRE_LYCHEE"

pytestmark = pytest.mark.skipif(
    shutil.which("lychee") is None and not os.environ.get(REQUIRE),
    reason=f"lychee is not installed (the docs-site job sets {REQUIRE} and installs it)",
)


def _site(
    tmp_path: Path, prefix: str, target: str, home: str = "/v3/index.html"
) -> tuple[Path, Path]:
    """A site whose nested page links to `target` and whose landing page links to
    `home`; returns (link root, site dir)."""
    root = tmp_path / "root"
    dist = tmp_path / "dist"
    nested = dist / "v3" / "rules" / "deep"
    nested.mkdir(parents=True)
    (dist / "index.html").write_text(f'<a href="{prefix}{home}">v3</a>')
    (dist / "v3" / "index.html").write_text("<p>section index</p>")
    (dist / "v3" / "guide").mkdir()
    (dist / "v3" / "guide" / "index.html").write_text('<h2 id="present">Present</h2>')
    (nested / "page.html").write_text(f'<a href="{prefix}{target}">link</a>')
    root.mkdir()
    if prefix:
        (root / prefix.strip("/")).symlink_to(dist)
        return root, root / prefix.strip("/")
    return dist, dist


def _check(
    tmp_path: Path, prefix: str, target: str, home: str = "/v3/index.html"
) -> subprocess.CompletedProcess[str]:
    link_root, site = _site(tmp_path, prefix, target, home)
    env = {
        **os.environ,
        "LINK_ROOT": str(link_root),
        "LINK_SITE": str(site),
        "LINK_OUT": str(tmp_path / "out" / "report.md"),
    }
    return subprocess.run(
        ["bash", str(SCRIPT)],
        cwd=ROOT,
        env=env,
        capture_output=True,
        text=True,
        check=False,
    )


@pytest.mark.parametrize("prefix", ["/slopvac", ""], ids=["pages-base", "root-base"])
def test_a_broken_link_on_a_nested_page_fails_the_check(tmp_path, prefix):
    result = _check(tmp_path, prefix, "/v3/missing.html")
    assert result.returncode != 0, result.stdout + result.stderr
    # The maintainer sees which link broke without opening an artifact.
    assert "missing.html" in result.stderr


@pytest.mark.parametrize("prefix", ["/slopvac", ""], ids=["pages-base", "root-base"])
def test_a_broken_link_on_the_landing_page_fails_the_check(tmp_path, prefix):
    result = _check(tmp_path, prefix, "/v3/index.html", home="/v3/gone/")
    assert result.returncode != 0, result.stdout + result.stderr
    assert "gone" in result.stderr


@pytest.mark.parametrize("prefix", ["/slopvac", ""], ids=["pages-base", "root-base"])
def test_a_landing_link_to_a_missing_anchor_of_a_built_page_fails_the_check(tmp_path, prefix):
    # The anchor is an id Astro would have to generate; the page is there, the id is not.
    result = _check(tmp_path, prefix, "/v3/index.html", home="/v3/guide/index.html#absent")
    assert result.returncode != 0, result.stdout + result.stderr
    assert "absent" in result.stderr


@pytest.mark.parametrize("prefix", ["/slopvac", ""], ids=["pages-base", "root-base"])
def test_a_landing_link_to_an_anchor_of_a_built_page_passes_the_check(tmp_path, prefix):
    result = _check(tmp_path, prefix, "/v3/index.html", home="/v3/guide/index.html#present")
    assert result.returncode == 0, result.stdout + result.stderr


@pytest.mark.parametrize("prefix", ["/slopvac", ""], ids=["pages-base", "root-base"])
def test_a_directory_link_with_an_anchor_is_resolved_to_its_index_page(tmp_path, prefix):
    # The sidebar links `/v3/guide/#present`; lychee drops the slash, so the gate must
    # read the fragment from the directory's index.html.
    good = _check(tmp_path / "good", prefix, "/v3/index.html", home="/v3/guide/#present")
    assert good.returncode == 0, good.stdout + good.stderr
    bad = _check(tmp_path / "bad", prefix, "/v3/index.html", home="/v3/guide/#absent")
    assert bad.returncode != 0, bad.stdout + bad.stderr
    assert "absent" in bad.stderr


@pytest.mark.parametrize("prefix", ["/slopvac", ""], ids=["pages-base", "root-base"])
def test_a_valid_nested_page_passes_the_check(tmp_path, prefix):
    result = _check(tmp_path, prefix, "/v3/index.html")
    assert result.returncode == 0, result.stdout + result.stderr


def test_a_site_without_pages_fails_the_check(tmp_path):
    (tmp_path / "site").mkdir()
    (tmp_path / "site" / "v3").mkdir()
    env = {
        **os.environ,
        "LINK_ROOT": str(tmp_path / "site"),
        "LINK_SITE": str(tmp_path / "site"),
        "LINK_OUT": str(tmp_path / "r.md"),
    }
    result = subprocess.run(
        ["bash", str(SCRIPT)],
        cwd=ROOT,
        env=env,
        capture_output=True,
        text=True,
        check=False,
    )
    assert result.returncode != 0
    assert "no built page" in result.stderr


# The generated API reference sits beside the pages: rustdoc at /api/ and pdoc at /api/python/.
# `pages_artifact.py` writes `api/index.html` before the docs-site job copies `api/` to both bases.
API_ARTIFACTS = ("api/slopvac_plugin/index.html", "api/python/index.html", "api/index.html")


@pytest.fixture(scope="module")
def all_enabled_pages() -> dict[str, str]:
    """The real build with every SDK language published, whatever docs/site.toml says."""
    site = dataclasses.replace(
        build_site.load_site(), sdk_published=frozenset(sdk_pages.LANGUAGES)
    )
    return build_site.build(site)


def _route(page: str) -> str:
    stem = page.removesuffix(".md").removesuffix("index").rstrip("/")
    return f"v3/{stem}/index.html" if stem else "v3/index.html"


def _render(pages: dict[str, str], site: Path, prefix: str) -> None:
    """Write each built Markdown page as the HTML page of its route, with its links resolved.

    A link to another page becomes the absolute route under `prefix`; the relative API links
    of an SDK section stay relative, as the real site keeps them, so the check reads them from
    the page where they sit.
    """
    for page, text in pages.items():
        if not page.endswith(".md"):
            continue
        hrefs = []
        for link in mdlinks.find_links(text, any_target=True):
            resolved = posixpath.normpath(
                posixpath.join(posixpath.dirname(page), link.target)
            )
            if resolved in pages and resolved.endswith(".md"):
                hrefs.append(f"{prefix}/{_route(resolved)}")
            elif "api/" in link.target and not link.target.startswith(("http", "#")):
                hrefs.append(link.target)
        target = site / _route(page)
        target.parent.mkdir(parents=True, exist_ok=True)
        target.write_text("".join(f'<a href="{h}">x</a>' for h in hrefs))


def _sdk_site(
    tmp_path: Path, prefix: str, staged: tuple[str, ...], pages: dict[str, str]
) -> tuple[Path, Path]:
    """The all-enabled build rendered as pages, with only the API files in `staged` present."""
    link_root, site = _site(tmp_path, prefix, "/v3/index.html")
    _render(pages, site, prefix)
    for artifact in staged:
        (site / artifact).parent.mkdir(parents=True, exist_ok=True)
        (site / artifact).write_text("<p>api</p>")
    return link_root, site


def _check_sdk(
    tmp_path: Path, prefix: str, staged: tuple[str, ...], pages: dict[str, str]
) -> subprocess.CompletedProcess[str]:
    link_root, site = _sdk_site(tmp_path, prefix, staged, pages)
    env = {
        **os.environ,
        "LINK_ROOT": str(link_root),
        "LINK_SITE": str(site),
        "LINK_OUT": str(tmp_path / "out" / "report.md"),
    }
    return subprocess.run(
        ["bash", str(SCRIPT)],
        cwd=ROOT,
        env=env,
        capture_output=True,
        text=True,
        check=False,
    )


@pytest.mark.parametrize("prefix", ["/slopvac", ""], ids=["pages-base", "root-base"])
def test_every_sdk_section_reaches_its_api_reference_at_both_bases(
    tmp_path, prefix, all_enabled_pages
):
    rendered = tmp_path / "probe"
    _render(all_enabled_pages, rendered, prefix)
    # The home page reaches the SDK index, and the index reaches each section.
    assert f"{prefix}/v3/sdk/index.html" in (rendered / "v3/index.html").read_text()
    index = (rendered / "v3/sdk/index.html").read_text()
    assert all(
        f"{prefix}/v3/sdk/{lang}/index.html" in index for lang in sdk_pages.LANGUAGES
    )
    result = _check_sdk(tmp_path, prefix, API_ARTIFACTS, all_enabled_pages)
    assert result.returncode == 0, result.stdout + result.stderr


@pytest.mark.parametrize("missing", API_ARTIFACTS)
@pytest.mark.parametrize("prefix", ["/slopvac", ""], ids=["pages-base", "root-base"])
def test_an_sdk_section_fails_the_check_when_its_api_reference_is_not_staged(
    tmp_path, prefix, missing, all_enabled_pages
):
    staged = tuple(a for a in API_ARTIFACTS if a != missing)
    result = _check_sdk(tmp_path, prefix, staged, all_enabled_pages)
    assert result.returncode != 0, result.stdout + result.stderr
    assert missing.removeprefix("api/") in result.stderr


@pytest.mark.parametrize("prefix", ["/slopvac", ""], ids=["pages-base", "root-base"])
def test_a_broken_link_on_an_api_page_fails_the_check(
    tmp_path, prefix, all_enabled_pages
):
    link_root, site = _sdk_site(tmp_path, prefix, API_ARTIFACTS, all_enabled_pages)
    (site / API_ARTIFACTS[0]).write_text('<a href="no-such-page">x</a>')
    env = {
        **os.environ,
        "LINK_ROOT": str(link_root),
        "LINK_SITE": str(site),
        "LINK_OUT": str(tmp_path / "out" / "report.md"),
    }
    result = subprocess.run(
        ["bash", str(SCRIPT)],
        cwd=ROOT,
        env=env,
        capture_output=True,
        text=True,
        check=False,
    )
    assert result.returncode != 0, result.stdout + result.stderr
    assert "no-such-page" in result.stderr
