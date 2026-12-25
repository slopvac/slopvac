"""The 2.x oracle pin in tests/golden/v3/README.md names a commit this checkout descends from.

`scripts/ci/oracle_pin.py` holds the check; the `changes` job of test.yml runs it with full
history. The controls build their own repository, so the refusals do not depend on the
history of this checkout.
"""

from __future__ import annotations

import importlib.util
import re
import subprocess
from pathlib import Path

import pytest

ROOT = Path(__file__).resolve().parents[1]
_SPEC = importlib.util.spec_from_file_location("oracle_pin", ROOT / "scripts/ci/oracle_pin.py")
assert _SPEC is not None and _SPEC.loader is not None
oracle_pin = importlib.util.module_from_spec(_SPEC)
_SPEC.loader.exec_module(oracle_pin)

README = ROOT / oracle_pin.README
TAG = oracle_pin.TAG


def _require_history(sha: str) -> None:
    shallow = oracle_pin.git(ROOT, "rev-parse", "--is-shallow-repository").stdout.strip()
    if shallow == "true" and oracle_pin.git(ROOT, "cat-file", "-e", f"{sha}^{{commit}}").returncode:
        pytest.skip("a shallow clone lacks the oracle commit; the changes job checks it")


def test_the_recipe_pins_an_ancestor_commit_that_holds_the_recording_tools():
    text = README.read_text(encoding="utf-8")
    _, sha = oracle_pin.pinned(text)
    assert sha is not None
    _require_history(sha)
    assert oracle_pin.pin_problems(text) == []


def test_the_recipe_names_the_commit_before_the_tag_alias():
    text = README.read_text(encoding="utf-8")
    lines = [line for line in text.splitlines() if line.startswith(("- commit: `", "- tag: `"))]
    assert [line.split(":")[0] for line in lines] == ["- commit", "- tag"]


def _commit(repo: Path, files: dict[str, str], *parents: str) -> str:
    """A commit in `repo` whose tree holds `files`, with `parents`; its SHA."""
    index = repo / ".git" / "scratch-index"
    env = {"GIT_INDEX_FILE": str(index), "GIT_AUTHOR_NAME": "t", "GIT_AUTHOR_EMAIL": "t@t",
           "GIT_COMMITTER_NAME": "t", "GIT_COMMITTER_EMAIL": "t@t",
           "GIT_AUTHOR_DATE": "2000-01-01T00:00:00Z", "GIT_COMMITTER_DATE": "2000-01-01T00:00:00Z"}  # fmt: skip
    index.unlink(missing_ok=True)

    def run(*args: str, stdin: str | None = None) -> str:
        return subprocess.run(["git", "-C", str(repo), *args], input=stdin, env=env,
                              capture_output=True, text=True, check=True).stdout.strip()  # fmt: skip

    for path, body in files.items():
        blob = run("hash-object", "-w", "--stdin", stdin=body)
        run("update-index", "--add", "--cacheinfo", f"100644,{blob},{path}")
    tree = run("write-tree")
    return run("commit-tree", tree, *[a for p in parents for a in ("-p", p)], stdin="c")


@pytest.fixture
def history(tmp_path):
    """A repository: `pin` holds the tools, HEAD descends from it, `other` does not."""
    subprocess.run(["git", "init", "-q", str(tmp_path)], check=True)
    tools = {tool: "" for tool in oracle_pin.TOOLS}
    pin = _commit(tmp_path, tools)
    head = _commit(tmp_path, {"README.md": ""}, pin)
    other = _commit(tmp_path, {**tools, "other": ""})  # an existing commit off HEAD's history
    bare = _commit(tmp_path, {"README.md": ""})
    subprocess.run(["git", "-C", str(tmp_path), "update-ref", "HEAD", head], check=True)
    return tmp_path, {"pin": pin, "other": other, "bare": bare}


def _recipe(sha: str) -> str:
    return f"- commit: `{sha}`\n- tag: `{TAG}`, an alias\n"


def test_the_control_repository_accepts_the_ancestor_pin(history):
    repo, shas = history
    assert oracle_pin.pin_problems(_recipe(shas["pin"]), repo) == []


def test_an_existing_commit_outside_the_ancestry_is_refused(history):
    repo, shas = history
    sha = shas["other"]
    assert oracle_pin.pin_problems(_recipe(sha), repo) == [f"{sha} is not an ancestor of HEAD"]


def test_a_missing_object_is_refused(history):
    repo, _ = history
    sha = "0" * 40
    assert oracle_pin.pin_problems(_recipe(sha), repo) == [f"{sha} is not a commit in this repository"]


def test_a_tag_that_names_another_commit_is_refused(history):
    repo, shas = history
    subprocess.run(["git", "-C", str(repo), "tag", TAG, shas["other"]], check=True)
    assert oracle_pin.pin_problems(_recipe(shas["pin"]), repo) == [
        f"tag {TAG} names {shas['other']}, not {shas['pin']}"
    ]


def test_a_tag_that_peels_to_no_commit_is_refused(history):
    repo, shas = history
    tree = oracle_pin.git(repo, "rev-parse", f"{shas['pin']}^{{tree}}").stdout.strip()
    subprocess.run(["git", "-C", str(repo), "tag", TAG, tree], check=True)
    assert oracle_pin.pin_problems(_recipe(shas["pin"]), repo) == [
        f"tag {TAG} does not peel to a commit, so `git worktree add` cannot use it"
    ]


def test_a_missing_tag_is_accepted(history):
    repo, shas = history
    assert oracle_pin.git(repo, "rev-parse", "-q", "--verify", f"refs/tags/{TAG}").returncode != 0
    assert oracle_pin.pin_problems(_recipe(shas["pin"]), repo) == []


def test_a_commit_without_the_recording_tools_is_refused(history):
    repo, shas = history
    sha = shas["bare"]
    assert oracle_pin.pin_problems(_recipe(sha), repo) == [
        f"{sha} is not an ancestor of HEAD",
        *(f"{sha} has no {tool}" for tool in oracle_pin.TOOLS),
    ]


def test_every_file_that_names_the_oracle_with_a_commit_names_the_same_commit():
    _, sha = oracle_pin.pinned(README.read_text(encoding="utf-8"))
    found = oracle_pin.git(
        ROOT, "grep", "-n", "-I", "-E", f"{TAG}.*[0-9a-f]{{40}}|[0-9a-f]{{40}}.*{TAG}"
    )
    lines = found.stdout.splitlines()
    others = {hit for line in lines for hit in re.findall(r"\b[0-9a-f]{40}\b", line) if hit != sha}
    assert sha is not None and len(lines) > 1 and not others
