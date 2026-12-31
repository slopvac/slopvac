"""scripts/ci/ts_sdk_paths.py decides whether a change touches the TypeScript SDK."""

from __future__ import annotations

import json
import os
import subprocess
import sys
from pathlib import Path

import pytest

ROOT = Path(__file__).resolve().parents[1]
SCRIPT = ROOT / "scripts" / "ci" / "ts_sdk_paths.py"


def _git(repo: Path, *args: str) -> str:
    env = {**os.environ, "GIT_CONFIG_GLOBAL": os.devnull, "GIT_CONFIG_SYSTEM": os.devnull}
    out = subprocess.run(
        ["git", "-c", "user.name=t", "-c", "user.email=t@t", *args],
        cwd=repo,
        capture_output=True,
        text=True,
        check=True,
        env=env,
    )
    return out.stdout.strip()


def _run(repo: Path, files: str, base: str, **queue: str) -> str:
    output = repo / "out"
    env = {**os.environ, "EVENT_NAME": "pull_request", "CHANGED_FILES": files, "BASE_SHA": base}
    env |= {"GITHUB_OUTPUT": str(output), **queue}
    subprocess.run([sys.executable, str(SCRIPT)], cwd=repo, env=env, check=True, capture_output=True)
    return output.read_text().strip()


@pytest.fixture
def repo(tmp_path: Path) -> tuple[Path, str]:
    """A repository whose HEAD deletes docs/gone.md and packages/slopvac-plugin-ts/gone.ts."""
    _git(tmp_path, "init", "-q")
    for name in ("docs/gone.md", "packages/slopvac-plugin-ts/gone.ts", "docs/stay.md"):
        (tmp_path / name).parent.mkdir(parents=True, exist_ok=True)
        (tmp_path / name).write_text("x")
    _git(tmp_path, "add", ".")
    _git(tmp_path, "commit", "-qm", "base")
    base = _git(tmp_path, "rev-parse", "HEAD")
    return tmp_path, base


@pytest.mark.parametrize(
    ("files", "expected"),
    [
        (["docs/a.md"], "false"),
        ([], "false"),
        (["Cargo.lock"], "true"),
        (["crates/slopvac-plugin-node/src/lib.rs"], "true"),
        (["crates/slopvac-plugin-nodejs/x.rs"], "false"),
        (["packages/slopvac-plugin-ts/package.json"], "true"),
        (["schemas/v3/plugin-protocol.schema.json"], "true"),
        ([".github/workflows/ts-sdk.yml"], "true"),
        (["docs/a.md", "scripts/ci/x.py"], "true"),
    ],
)
def test_listed_files_decide(repo, files, expected):
    root, base = repo
    assert _run(root, json.dumps(files), base) == f"sdk={expected}"


@pytest.mark.parametrize("raw", ["", "not json", '{"a": 1}', "[1, 2]"])
def test_an_unreadable_list_runs_the_sdk_jobs(repo, raw):
    root, base = repo
    assert _run(root, raw, base) == "sdk=true"


def test_a_missing_base_runs_the_sdk_jobs(repo):
    root, _ = repo
    assert _run(root, "[]", "") == "sdk=true"


def test_a_deleted_sdk_file_counts_though_the_list_omits_it(repo):
    root, base = repo
    (root / "packages/slopvac-plugin-ts/gone.ts").unlink()
    _git(root, "commit", "-qam", "delete")
    assert _run(root, "[]", base) == "sdk=true"


def test_a_deleted_docs_file_does_not_count(repo):
    root, base = repo
    (root / "docs/gone.md").unlink()
    _git(root, "commit", "-qam", "delete")
    assert _run(root, "[]", base) == "sdk=false"


def _queue_run(root: Path, base: str, ref: str = "refs/heads/main") -> str:
    """This entry's run, with BASE_SHA the entry ahead, as merge_group.base_sha gives it."""
    return _run(root, "[]", base, EVENT_NAME="merge_group", QUEUE_BASE_REF=ref)


def test_a_deletion_by_an_entry_ahead_in_the_queue_counts(repo):
    root, base = repo
    _git(root, "update-ref", "refs/remotes/origin/main", base)
    _git(root, "rm", "-q", "packages/slopvac-plugin-ts/gone.ts")
    _git(root, "commit", "-qm", "entry ahead")
    ahead = _git(root, "rev-parse", "HEAD")
    _git(root, "commit", "-q", "--allow-empty", "-m", "this entry")
    assert _queue_run(root, ahead) == "sdk=true"


@pytest.mark.parametrize("ref", ["", "refs/heads/gone", "refs/heads/main"])
def test_a_queue_base_git_cannot_tell_runs_the_sdk_jobs(repo, ref):
    root, base = repo
    # main already holds HEAD, so a diff from their merge base would be empty.
    _git(root, "update-ref", "refs/remotes/origin/main", base)
    assert _queue_run(root, base, ref) == "sdk=true"
