"""The 2.x oracle pin in tests/golden/v3/README.md names a commit this checkout descends from.

The committed 2.x expectations were recorded with the `golden.py` and hybrid launcher of
the last tree that held the 2.x package. The recipe names that tree by tag and commit; a
commit that is not in this history, or that lacks the tools, cannot reproduce the data.
"""

from __future__ import annotations

import re
import subprocess
from pathlib import Path

import pytest

ROOT = Path(__file__).resolve().parents[1]
README = ROOT / "tests" / "golden" / "v3" / "README.md"
TAG = "slopvac-2x-oracle-final"
TOOLS = ("scripts/contract/golden.py", "scripts/contract/golden_reference.py")


def git(*args: str) -> subprocess.CompletedProcess[str]:
    return subprocess.run(
        ["git", "-C", str(ROOT), *args], capture_output=True, text=True, check=False
    )


def pinned(text: str) -> tuple[str | None, str | None]:
    tag = re.search(r"^- tag: `([^`]+)`$", text, re.MULTILINE)
    sha = re.search(r"^- commit: `([0-9a-f]{40})`$", text, re.MULTILINE)
    return (tag and tag.group(1), sha and sha.group(1))


def pin_problems(text: str) -> list[str]:
    """What is wrong with the oracle pin that `text` names; empty when it holds."""
    tag, sha = pinned(text)
    if tag != TAG:
        return [f"the recipe names tag {tag!r}, not {TAG!r}"]
    if sha is None:
        return ["the recipe names no 40-character oracle commit"]
    if git("cat-file", "-e", f"{sha}^{{commit}}").returncode != 0:
        return [f"{sha} is not a commit in this repository"]
    problems = []
    if git("merge-base", "--is-ancestor", sha, "HEAD").returncode != 0:
        problems.append(f"{sha} is not an ancestor of HEAD")
    problems += [
        f"{sha} has no {tool}"
        for tool in TOOLS
        if git("cat-file", "-e", f"{sha}:{tool}").returncode != 0
    ]
    tagged = git("rev-parse", "-q", "--verify", f"refs/tags/{TAG}^{{commit}}")
    if tagged.returncode == 0 and tagged.stdout.strip() != sha:
        problems.append(f"tag {TAG} names {tagged.stdout.strip()}, not {sha}")
    return problems


def _require_history(sha: str) -> None:
    shallow = git("rev-parse", "--is-shallow-repository").stdout.strip() == "true"
    if shallow and git("cat-file", "-e", f"{sha}^{{commit}}").returncode != 0:
        pytest.skip("a shallow clone lacks the oracle commit")


def test_the_recipe_pins_an_ancestor_commit_that_holds_the_recording_tools():
    text = README.read_text(encoding="utf-8")
    _, sha = pinned(text)
    if sha is not None:
        _require_history(sha)
    assert pin_problems(text) == []


def test_a_commit_outside_the_history_is_refused():
    text = README.read_text(encoding="utf-8")
    _, sha = pinned(text)
    assert sha is not None
    other = text.replace(sha, "0" * 40)
    assert pin_problems(other) == [f"{'0' * 40} is not a commit in this repository"]


def test_every_file_that_names_the_oracle_with_a_commit_names_the_same_commit():
    _, sha = pinned(README.read_text(encoding="utf-8"))
    found = git("grep", "-n", "-I", "-E", f"{TAG}.*[0-9a-f]{{40}}|[0-9a-f]{{40}}.*{TAG}")
    others = {
        hit
        for line in found.stdout.splitlines()
        for hit in re.findall(r"\b[0-9a-f]{40}\b", line)
        if hit != sha
    }
    assert sha is not None and not others
