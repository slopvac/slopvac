"""The workspace keeps the dependency floors its members declared before they inherited them.

A member that moved to `workspace = true` takes the workspace requirement, so a workspace entry
lower than the member's old one lets a fresh resolution pick a version the member excluded
(slopvac-8l4.21.47).
"""

from __future__ import annotations

import tomllib
from pathlib import Path

import pytest

ROOT = Path(__file__).resolve().parents[1]

# The floors the members declared inline: slopvac-model's `toml` dev-dependency and
# slopvac-report's `roxmltree` dev-dependency.
FLOORS = {"toml": "1.2.1", "roxmltree": "0.21.2"}


def requirement(entry: str | dict[str, object]) -> str:
    return entry if isinstance(entry, str) else str(entry["version"])


def version_tuple(text: str) -> tuple[int, ...]:
    return tuple(int(part) for part in text.lstrip("^=~ ").split("."))


def keeps_floor(req: str, floor: str) -> bool:
    """A caret requirement's minimum is its own version, padded to the floor's length."""
    got, want = version_tuple(req), version_tuple(floor)
    got += (0,) * (len(want) - len(got))
    return got >= want


@pytest.mark.parametrize(
    ("req", "keeps"),
    [("0.21.1", False), ("0.20", False), ("0.21.2", True), ("0.21.3", True), ("0.22", True), ("1", True)],
)
def test_the_floor_check_accepts_only_requirements_at_or_above_the_floor(req: str, keeps: bool) -> None:
    assert keeps_floor(req, "0.21.2") is keeps


def test_inherited_requirements_keep_the_member_floors() -> None:
    deps = tomllib.loads((ROOT / "Cargo.toml").read_text())["workspace"]["dependencies"]
    below = {n: requirement(deps[n]) for n in FLOORS if not keeps_floor(requirement(deps[n]), FLOORS[n])}
    assert below == {}
