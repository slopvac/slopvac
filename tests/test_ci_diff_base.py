"""scripts/ci/diff_base.py resolves the one diff base that the changed-files list and its selectors share."""

from __future__ import annotations

import importlib.util
import json
import os
import subprocess
import sys
from pathlib import Path

import pytest
import yaml

ROOT = Path(__file__).resolve().parents[1]
SCRIPTS = ROOT / "scripts" / "ci"


def load_script(name: str):
    spec = importlib.util.spec_from_file_location(name, SCRIPTS / f"{name}.py")
    assert spec is not None and spec.loader is not None
    module = importlib.util.module_from_spec(spec)
    sys.modules[name] = module
    spec.loader.exec_module(module)
    return module


DIFF_BASE = load_script("diff_base")
OS_SURFACE = load_script("os_surface")
TS_SDK_PATHS = load_script("ts_sdk_paths")


def git(repo: Path, *args: str) -> str:
    env = {
        "GIT_AUTHOR_NAME": "t",
        "GIT_AUTHOR_EMAIL": "t@example.invalid",
        "GIT_COMMITTER_NAME": "t",
        "GIT_COMMITTER_EMAIL": "t@example.invalid",
        "GIT_CONFIG_GLOBAL": os.devnull,
        "GIT_CONFIG_NOSYSTEM": "1",
        "PATH": os.environ["PATH"],
    }
    proc = subprocess.run(
        ["git", "-C", str(repo), *args], env=env, capture_output=True, text=True, check=True
    )
    return proc.stdout.strip()


@pytest.fixture(scope="module")
def queue(tmp_path_factory) -> tuple[Path, str, str]:
    """A queue checkout: main at A, the entry ahead B deletes Cargo.lock, this entry C on top.

    refs/remotes/origin/held already holds C. Returns the repository, A and B.
    """
    repo = tmp_path_factory.mktemp("queue")
    (repo / "Cargo.lock").write_text("")
    git(repo, "init", "-q")
    git(repo, "add", ".")
    git(repo, "commit", "-qm", "A")
    main = git(repo, "rev-parse", "HEAD")
    git(repo, "update-ref", "refs/remotes/origin/main", main)
    git(repo, "rm", "-q", "Cargo.lock")
    git(repo, "commit", "-qm", "B")
    ahead = git(repo, "rev-parse", "HEAD")
    git(repo, "commit", "-q", "--allow-empty", "-m", "C")
    git(repo, "update-ref", "refs/remotes/origin/held", "HEAD")
    return repo, main, ahead


def test_a_merge_group_diffs_from_its_merge_base_with_main_and_from_the_entry_ahead(queue):
    repo, main, ahead = queue
    # A..C holds the deletion by the entry ahead; B..C holds this entry's own changes.
    env = {
        "EVENT_NAME": "merge_group",
        "QUEUE_BASE_REF": "refs/heads/main",
        "QUEUE_BASE_SHA": ahead,
    }
    assert DIFF_BASE.diff_bases(env, repo) == (main, ahead)


# An entry ahead: diff_bases passes it on without reading it.
AHEAD = {"QUEUE_BASE_SHA": "b"}


@pytest.mark.parametrize(
    ("env", "expected"),
    [
        ({"EVENT_NAME": "pull_request", "PR_BASE_SHA": "abc"}, ("abc", "abc")),
        ({"EVENT_NAME": "pull_request"}, ("", "")),
        ({"EVENT_NAME": "merge_group", "QUEUE_BASE_REF": "", **AHEAD}, ("", "")),
        ({"EVENT_NAME": "merge_group", "QUEUE_BASE_REF": "refs/heads/gone", **AHEAD}, ("", "")),
        # The branch holds the group already: its diff would be empty.
        ({"EVENT_NAME": "merge_group", "QUEUE_BASE_REF": "refs/heads/held", **AHEAD}, ("", "")),
        # No entry ahead to diff this entry's own changes from.
        ({"EVENT_NAME": "merge_group", "QUEUE_BASE_REF": "refs/heads/main"}, ("", "")),
        ({"EVENT_NAME": "push", "QUEUE_BASE_REF": "refs/heads/main"}, ("", "")),
    ],
)
def test_a_base_the_event_or_git_cannot_give_is_unknown(queue, env, expected):
    repo, _, _ = queue
    assert DIFF_BASE.diff_bases(env, repo) == expected


def test_an_unknown_base_writes_an_empty_sha(tmp_path, monkeypatch):
    output = tmp_path / "github-output"
    monkeypatch.setenv("EVENT_NAME", "push")
    monkeypatch.setenv("GITHUB_OUTPUT", str(output))
    assert DIFF_BASE.main() == 0
    assert output.read_text() == "sha=\nentry_sha=\n"


@pytest.mark.parametrize(
    ("workflow", "selector"),
    [("test.yml", "os_surface.py plan"), ("ts-sdk.yml", "ts_sdk_paths.py")],
)
def test_the_list_and_its_selector_read_the_one_base(workflow, selector):
    jobs = yaml.safe_load((ROOT / ".github" / "workflows" / workflow).read_text())["jobs"]
    steps = {step.get("id"): step for step in jobs["changes"]["steps"]}
    shared = "${{ steps.base.outputs.sha }}"
    assert steps["base"]["run"] == "python3 scripts/ci/diff_base.py"
    assert steps["changed"]["with"]["base-sha"] == shared
    assert steps["changed"]["if"] == "steps.base.outputs.sha != ''"
    (step,) = [s for s in steps.values() if s.get("run", "").endswith(selector)]
    assert step["env"]["BASE_SHA"] == shared
    assert step["env"]["ENTRY_BASE_SHA"] == "${{ steps.base.outputs.entry_sha }}"
    assert steps["base"]["env"]["QUEUE_BASE_SHA"] == "${{ github.event.merge_group.base_sha }}"


def outputs(path: Path) -> dict[str, str]:
    pairs = [line.split("=", 1) for line in path.read_text().splitlines()]
    return {name: value for name, value in pairs}


def test_a_queue_entry_that_deletes_what_the_entry_ahead_added_runs_its_jobs(
    tmp_path, monkeypatch
):
    # A -> B -> C: the entry ahead (B) adds a root config file and this entry (C) deletes it.
    # The checkout's origin/main is A, so the group diff A..C holds no trace of the file.
    repo = tmp_path / "queue"
    repo.mkdir()
    (repo / "README.md").write_text("")
    git(repo, "init", "-q")
    git(repo, "add", ".")
    git(repo, "commit", "-qm", "A")
    main = git(repo, "rev-parse", "HEAD")
    git(repo, "update-ref", "refs/remotes/origin/main", main)
    (repo / "ci-tool.toml").write_text("")
    git(repo, "add", ".")
    git(repo, "commit", "-qm", "B")
    ahead = git(repo, "rev-parse", "HEAD")
    git(repo, "rm", "-q", "ci-tool.toml")
    git(repo, "commit", "-qm", "C")
    monkeypatch.chdir(repo)
    monkeypatch.setattr(OS_SURFACE, "ROOT", repo)

    resolved = tmp_path / "base-output"
    for name, value in {
        "EVENT_NAME": "merge_group",
        "QUEUE_BASE_REF": "refs/heads/main",
        "QUEUE_BASE_SHA": ahead,
        "GITHUB_OUTPUT": str(resolved),
    }.items():
        monkeypatch.setenv(name, value)
    assert DIFF_BASE.main() == 0
    bases = outputs(resolved)
    # Both bases are known, so neither selector below falls back to a full run.
    assert bases == {"sha": main, "entry_sha": ahead}
    # What actions/changed-files lists from the shared base: no deleted file.
    listed = git(repo, "diff", "--name-only", "--diff-filter=d", bases["sha"], "HEAD")
    monkeypatch.setenv("CHANGED_FILES", json.dumps(listed.split()))
    monkeypatch.setenv("BASE_SHA", bases["sha"])
    monkeypatch.setenv("ENTRY_BASE_SHA", bases.get("entry_sha", ""))

    legs = tmp_path / "plan-output"
    monkeypatch.setenv("GITHUB_OUTPUT", str(legs))
    assert OS_SURFACE.plan(os.environ) == 0
    rows = json.loads(outputs(legs)["os_legs"])
    assert [row["name"] for row in rows] == ["linux-arm64", "linux-x64-musl", "linux-arm64-musl"]

    sdk = tmp_path / "sdk-output"
    monkeypatch.setenv("GITHUB_OUTPUT", str(sdk))
    assert TS_SDK_PATHS.main() == 0
    assert outputs(sdk) == {"sdk": "true"}
