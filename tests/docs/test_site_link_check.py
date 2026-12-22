"""The docs-site link gate must fail on a broken link in a nested page, at both bases."""

from __future__ import annotations

import os
import shutil
import subprocess
from pathlib import Path

import pytest

ROOT = Path(__file__).resolve().parents[2]
SCRIPT = ROOT / "scripts" / "ci" / "check_site_links.sh"
REQUIRE = "SLOPVAC_REQUIRE_LYCHEE"

pytestmark = pytest.mark.skipif(
    shutil.which("lychee") is None and not os.environ.get(REQUIRE),
    reason=f"lychee is not installed (the docs-site job sets {REQUIRE} and installs it)",
)


def _site(tmp_path: Path, prefix: str, target: str) -> tuple[Path, Path]:
    """A site whose nested page links to `target`; returns (link root, site dir)."""
    root = tmp_path / "root"
    dist = tmp_path / "dist"
    nested = dist / "v3" / "rules" / "deep"
    nested.mkdir(parents=True)
    (dist / "index.html").write_text(f'<a href="{prefix}/v3/index.html">v3</a>')
    (dist / "v3" / "index.html").write_text("<p>section index</p>")
    (nested / "page.html").write_text(f'<a href="{prefix}{target}">link</a>')
    root.mkdir()
    if prefix:
        (root / prefix.strip("/")).symlink_to(dist)
        return root, root / prefix.strip("/")
    return dist, dist


def _check(tmp_path: Path, prefix: str, target: str) -> subprocess.CompletedProcess[str]:
    link_root, site = _site(tmp_path, prefix, target)
    env = {
        **os.environ,
        "LINK_ROOT": str(link_root),
        "LINK_SITE": str(site),
        "LINK_OUT": str(tmp_path / "out" / "report.md"),
    }
    return subprocess.run(
        ["bash", str(SCRIPT)], cwd=ROOT, env=env, capture_output=True, text=True, check=False
    )


@pytest.mark.parametrize("prefix", ["/slopvac", ""], ids=["pages-base", "root-base"])
def test_a_broken_link_on_a_nested_page_fails_the_check(tmp_path, prefix):
    result = _check(tmp_path, prefix, "/v3/missing.html")
    assert result.returncode != 0, result.stdout + result.stderr
    # The maintainer sees which link broke without opening an artifact.
    assert "missing.html" in result.stderr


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
        ["bash", str(SCRIPT)], cwd=ROOT, env=env, capture_output=True, text=True, check=False
    )
    assert result.returncode != 0
    assert "no built page" in result.stderr
