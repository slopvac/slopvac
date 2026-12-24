"""The `rule-text` hook compares the frozen semicolon list with the base of the change.

`scripts/ci/check_rule_text.py` reads the base from `RULE_TEXT_BASE`. The `hooks: prek` step of
the `fast-checks` job sets it to the pull request base, or to the merge queue base, and fails
when the event carries none. Without it the queue, which runs prek over all files, would
compare the list with the candidate's own `HEAD`, and an id the queue base dropped could
return.
"""

from __future__ import annotations

import json
import os
import shutil
import subprocess
from pathlib import Path
from typing import Any

import pytest
import yaml

from tests.workflow_expr import render

ROOT = Path(__file__).resolve().parents[1]
WORKFLOW = ROOT / ".github" / "workflows" / "test.yml"
SCRIPT = ROOT / "scripts" / "ci" / "check_rule_text.py"
FROZEN = "tests/contract/fixtures/semicolon-messages.txt"
CATEGORY = "crates/slopvac-plugin-loader/core/categories/prose-craft.json"
# Two ids of the list when it landed, so INITIAL allows both.
FIRST = "core:prose-craft.politeness"
SECOND = "core:prose-craft.self-reference"


def _hook_step() -> dict[str, Any]:
    jobs = yaml.safe_load(WORKFLOW.read_text(encoding="utf-8"))["jobs"]
    [step] = [s for s in jobs["fast-checks"]["steps"] if s.get("name") == "hooks: prek"]
    return step


def test_the_hook_step_reads_both_bases_from_the_event() -> None:
    env = _hook_step()["env"]
    assert env["BASE_SHA"] == "${{ github.event.pull_request.base.sha }}"
    assert env["QUEUE_BASE_SHA"] == "${{ github.event.merge_group.base_sha }}"


@pytest.fixture
def run_step(tmp_path: Path):
    """Run the step's script with stub `mise` and `prek`. The stub prek records its call."""
    stubs = tmp_path / "stubs"
    stubs.mkdir()
    calls = tmp_path / "prek-calls.jsonl"
    _ = (stubs / "mise").write_text(f"#!/bin/sh\necho {stubs}\n")
    _ = (stubs / "prek").write_text(
        "#!/usr/bin/env python3\n"
        "import json, os, sys\n"
        f"with open({str(calls)!r}, 'a') as f:\n"
        "    f.write(json.dumps({'argv': sys.argv[1:],"
        " 'base': os.environ.get('RULE_TEXT_BASE')}) + '\\n')\n"
    )
    for stub in ("mise", "prek"):
        (stubs / stub).chmod(0o755)
    step = _hook_step()

    def run(event: str, pr_base: str = "", queue_base: str = ""):
        context = {
            "github.event_name": event,
            "github.event.pull_request.base.sha": pr_base,
            "github.event.merge_group.base_sha": queue_base,
            "github.workspace": str(tmp_path),
            "steps.hooks-tree.outputs.dir": str(tmp_path),
        }
        env = {
            "PATH": f"{stubs}:{os.environ['PATH']}",
            "HOOK_TOOLS": "python",
            **{k: render(str(v), context) for k, v in step["env"].items()},
        }
        done = subprocess.run(
            ["bash", "-c", render(step["run"], context)],
            cwd=tmp_path,
            env=env,
            capture_output=True,
            text=True,
            check=False,
        )
        recorded = (
            [json.loads(line) for line in calls.read_text().splitlines()]
            if calls.exists()
            else []
        )
        calls.unlink(missing_ok=True)
        return done, recorded

    return run


def test_the_merge_queue_passes_its_base_to_the_hook(run_step) -> None:
    done, calls = run_step("merge_group", queue_base="b" * 40)
    assert done.returncode == 0, done.stderr
    assert calls == [
        {"argv": ["run", "--show-diff-on-failure", "--all-files"], "base": "b" * 40}
    ]


def test_a_pull_request_passes_its_base_to_the_hook(run_step) -> None:
    done, calls = run_step("pull_request", pr_base="a" * 40)
    assert done.returncode == 0, done.stderr
    assert calls == [
        {
            "argv": [
                "run", "--show-diff-on-failure", "--from-ref", "a" * 40, "--to-ref", "HEAD",
            ],
            "base": "a" * 40,
        }
    ]


@pytest.mark.parametrize("event", ["merge_group", "pull_request"])
def test_an_event_without_its_base_fails_before_the_hooks_run(run_step, event: str) -> None:
    done, calls = run_step(event)
    assert done.returncode != 0
    assert calls == []
    assert "no base commit" in done.stdout + done.stderr


# --- the script against a throwaway repository -----------------------------------------------


def _git(repo: Path, *args: str) -> str:
    return subprocess.run(
        ["git", "-C", str(repo), *args], capture_output=True, text=True, check=True
    ).stdout.strip()


def _commit(repo: Path, first_message: str, listed: list[str]) -> str:
    category = {
        "id": "prose-craft",
        "rules": [
            {"id": "politeness", "message": first_message},
            {"id": "self-reference", "message": "c; d"},
        ],
    }
    _ = (repo / CATEGORY).write_text(json.dumps(category), encoding="utf-8")
    _ = (repo / FROZEN).write_text("".join(f"{i}\n" for i in listed), encoding="utf-8")
    _ = _git(repo, "add", "-A")
    _ = _git(repo, "commit", "--quiet", "--allow-empty", "-m", "state")
    return _git(repo, "rev-parse", "HEAD")


@pytest.fixture
def repo(tmp_path: Path) -> Path:
    """A repository holding the script and one core category, with two listed offenders."""
    repo = tmp_path / "repo"
    for rel in (CATEGORY, FROZEN, "scripts/ci/check_rule_text.py"):
        (repo / rel).parent.mkdir(parents=True, exist_ok=True)
    _ = shutil.copy(SCRIPT, repo / "scripts" / "ci" / "check_rule_text.py")
    _ = _git(repo.parent, "init", "--quiet", str(repo))
    _ = _git(repo, "config", "user.email", "t@example.invalid")
    _ = _git(repo, "config", "user.name", "t")
    _ = _git(repo, "config", "commit.gpgsign", "false")
    return repo


def _check(repo: Path, base: str) -> subprocess.CompletedProcess[str]:
    env = {k: v for k, v in os.environ.items() if k != "PRE_COMMIT_FROM_REF"}
    env["RULE_TEXT_BASE"] = base
    return subprocess.run(
        ["python3", "scripts/ci/check_rule_text.py"],
        cwd=repo,
        env=env,
        capture_output=True,
        text=True,
        check=False,
    )


def test_an_id_the_queue_base_dropped_cannot_return(repo: Path) -> None:
    _ = _commit(repo, "a; b", [FIRST, SECOND])
    # The queue base fixed the first message and dropped its id.
    base = _commit(repo, "fixed", [SECOND])
    # The candidate, from a stale base, restores both. Its HEAD compares clean with itself.
    _ = _commit(repo, "a; b", [FIRST, SECOND])
    done = _check(repo, base)
    assert done.returncode == 1
    assert done.stderr.splitlines() == [
        f"check_rule_text: {FIRST}: added to the list, which only shrinks"
    ]


def test_a_candidate_that_keeps_the_queue_base_list_passes(repo: Path) -> None:
    _ = _commit(repo, "a; b", [FIRST, SECOND])
    base = _commit(repo, "fixed", [SECOND])
    _ = _commit(repo, "fixed", [SECOND])
    done = _check(repo, base)
    assert (done.returncode, done.stderr) == (0, "")


def test_an_empty_base_fails_closed(repo: Path) -> None:
    _ = _commit(repo, "a; b", [FIRST, SECOND])
    done = _check(repo, "")
    assert done.returncode == 2
    assert "base '' is not a commit" in done.stderr
