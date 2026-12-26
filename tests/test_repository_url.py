"""The repository URL in the workspace metadata names the repository."""

from __future__ import annotations

import tomllib
from pathlib import Path

ROOT = Path(__file__).resolve().parents[1]
REPOSITORY_URL = "https://github.com/slopvac/slopvac"


def test_the_workspace_names_this_repository():
    path = ROOT / "Cargo.toml"
    package = tomllib.loads(path.read_text(encoding="utf-8"))["workspace"]["package"]
    assert package["repository"] == REPOSITORY_URL
