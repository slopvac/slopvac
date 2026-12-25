"""The workspace keeps the dependency floors its members declared before they inherited them.

A member that moved to `workspace = true` takes the workspace requirement, so a workspace entry
lower than the member's old one lets a fresh resolution pick a version the member excluded
(slopvac-8l4.21.47).
"""

from __future__ import annotations

import tomllib
from pathlib import Path

ROOT = Path(__file__).resolve().parents[1]

# The floors the members declared inline: slopvac-model's `toml` dev-dependency and
# slopvac-report's `roxmltree` dev-dependency.
FLOORS = {"toml": "1.2.1", "roxmltree": "0.21.2"}


def requirement(entry: str | dict[str, object]) -> str:
    return entry if isinstance(entry, str) else str(entry["version"])


def test_inherited_requirements_keep_the_member_floors() -> None:
    deps = tomllib.loads((ROOT / "Cargo.toml").read_text())["workspace"]["dependencies"]
    assert {name: requirement(deps[name]) for name in FLOORS} == FLOORS
