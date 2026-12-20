"""The source archive leaves out the fuzz fixtures and seeds."""

from __future__ import annotations

import subprocess
from pathlib import Path

import pytest

ROOT = Path(__file__).resolve().parents[1]


def _tracked(prefix: str) -> str:
    out = subprocess.run(
        ["git", "ls-files", "-z", prefix],
        cwd=ROOT,
        check=True,
        capture_output=True,
        text=True,
    ).stdout
    paths = [p for p in out.split("\0") if p]
    assert paths, f"no tracked files under {prefix}"
    return paths[0]


@pytest.mark.parametrize("prefix", ["fuzz/fixtures", "fuzz/seeds"])
def test_fuzz_data_is_export_ignored(prefix: str) -> None:
    _tracked(prefix)
    # export-ignore on a directory drops its whole subtree from the archive.
    out = subprocess.run(
        ["git", "check-attr", "export-ignore", "--", prefix],
        cwd=ROOT,
        check=True,
        capture_output=True,
        text=True,
    ).stdout
    assert out.strip().endswith("export-ignore: set"), out


def test_archive_omits_fuzz_data() -> None:
    listing = subprocess.run(
        ["git", "archive", "HEAD"],
        cwd=ROOT,
        check=True,
        capture_output=True,
    ).stdout
    names = subprocess.run(
        ["tar", "-t"], input=listing, check=True, capture_output=True
    ).stdout.decode()
    leaked = [n for n in names.splitlines() if n.startswith(("fuzz/fixtures", "fuzz/seeds"))]
    assert not leaked
