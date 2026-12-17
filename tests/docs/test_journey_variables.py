"""Journey Preconditions name variables that the `cli-rc-wheel` recipe must set (R0J-003)."""

from __future__ import annotations

import re
import subprocess
from pathlib import Path

import pytest

JOURNEYS = Path(__file__).resolve().parents[2] / "docs" / "journeys"
SH_BLOCK = re.compile(r"```(?:sh|bash)\n(.*?)```", re.S)
ASSIGN = re.compile(r"(?:^|[\s;(])(?:export\s+|local\s+)?([A-Za-z_][A-Za-z0-9_]*)=", re.M)
FOR_VAR = re.compile(r"\bfor (\w+) in")
USE = re.compile(r"\$\{?([A-Z_][A-Z0-9_]*)")
ENVIRONMENT = {"HOME", "PATH", "PWD", "TMPDIR", "OPTIND"}


def recipe() -> str:
    text = (JOURNEYS / "README.md").read_text()
    match = re.search(r"### `cli-rc-wheel`.*?```sh\n(.*?)```", text, re.S)
    assert match, "cli-rc-wheel recipe not found"
    return match.group(1)


def assigned(text: str) -> set[str]:
    return set(ASSIGN.findall(text)) | set(FOR_VAR.findall(text))


def test_every_uppercase_variable_a_journey_uses_is_set_by_recipe_or_journey() -> None:
    recipe_set = assigned(recipe()) | ENVIRONMENT
    missing: dict[str, list[str]] = {}
    for journey in sorted(JOURNEYS.glob("J*/journey.md")):
        code = "\n".join(SH_BLOCK.findall(journey.read_text()))
        unset = set(USE.findall(code)) - assigned(code) - recipe_set
        if unset:
            missing[journey.parent.name] = sorted(unset)
    assert missing == {}


@pytest.mark.parametrize("name", ["REPO", "JLIB", "JFIX", "JDIR"])
def test_recipe_derives_path_variables_from_the_checkout(name: str) -> None:
    lines = [ln for ln in recipe().splitlines() if ln.startswith(("set -eu", "REPO=", "JLIB=", "JFIX=", "JDIR=", "test -f"))]
    script = "\n".join(lines) + f'\nprintf %s "${name}"\n'
    repo = JOURNEYS.parents[1]
    done = subprocess.run(["sh", "-c", script], env={"PATH": "/usr/bin:/bin", "REPO": str(repo)}, capture_output=True, text=True, check=True)
    assert Path(done.stdout).is_absolute()
    assert Path(done.stdout).exists()


def test_recipe_stops_when_repo_is_unset() -> None:
    lines = [ln for ln in recipe().splitlines() if ln.startswith(("set -eu", "REPO="))]
    done = subprocess.run(["sh", "-c", "\n".join(lines)], env={"PATH": "/usr/bin:/bin"}, capture_output=True, text=True, check=False)
    assert done.returncode != 0
    assert "REPO" in done.stderr
