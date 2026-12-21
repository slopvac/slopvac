"""The project URL in the lint package metadata names the repository.

The 2.x registry comparison in test_reporting_contract.py runs once before 3.0. This check does
not import the package, so it keeps running in every recurring lane.
"""

from __future__ import annotations

import tomllib
from pathlib import Path

ROOT = Path(__file__).resolve().parents[1]
REPOSITORY_URL = "https://github.com/slopvac/slopvac"


def test_the_lint_package_names_this_repository():
    path = ROOT / "packages" / "slopvac-lint" / "pyproject.toml"
    project = tomllib.loads(path.read_text(encoding="utf-8"))["project"]
    assert project["urls"]["Repository"] == REPOSITORY_URL
