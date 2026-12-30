"""The release-version guards: what each accepts and refuses."""

from __future__ import annotations

import importlib.util
import json
import os
import shutil
import subprocess
import sys
from pathlib import Path

import pytest

from tests.workflow_expr import render
from tests.workflow_files import load

ROOT = Path(__file__).resolve().parents[1]
SCRIPT = ROOT / "scripts" / "ci" / "check_release_guards.py"
_spec = importlib.util.spec_from_file_location("check_release_guards", SCRIPT)
assert _spec and _spec.loader
guards = importlib.util.module_from_spec(_spec)
sys.modules[_spec.name] = guards
_spec.loader.exec_module(guards)

PACKAGES = [".", "packages/slopvac-plugin", "plugins/terms"]


@pytest.mark.parametrize(
    ("base", "head", "ok"),
    [
        ("3.0.0-rc.13", "3.0.0-rc.14", True),
        ("3.0.0-rc.13", "3.0.0", True),
        ("3.0.0-rc.13", "3.0.0-rc.13", True),
        ("3.0.0-rc.13", "0.1.1", False),
        ("3.0.0-rc.13", "3.0.0-rc.15", False),
        ("3.0.0-rc.13", "3.0.1-rc.14", False),
        ("3.0.0-rc.13", "3.1.0-rc.1", False),
        # A stable base: the next cycle starts at the first candidate of a later version
        # (docs/release/candidates.md), and at nothing else.
        ("3.0.0", "3.1.0-rc.1", True),
        ("3.0.0", "3.0.1-rc.1", True),
        ("3.0.0", "4.0.0-rc.1", True),
        ("3.0.0", "3.1.0-rc.2", False),
        ("3.0.0", "3.1.0-rc", False),
        ("3.0.0", "3.0.0-rc.1", False),
        ("3.0.0", "2.9.0-rc.1", False),
        ("3.0.0", "3.0.1", False),
    ],
)
def test_release_version(base: str, head: str, ok: bool) -> None:
    assert (guards.check_release_version({".": base}, {".": head}) == []) is ok


@pytest.mark.parametrize(
    ("base", "head"),
    [
        ({}, {".": "3.0.0-rc.1"}),
        ([], {".": "3.0.0-rc.1"}),
        ({".": "3.0.0-rc.13"}, {".": 3}),
        ({".": "3.0.0-rc.13"}, {".": "3.0.0-rc.14\n::error::forged"}),
        ({".": "3.0.0-rc.13\n::warning::forged"}, {".": "3.0.0-rc.14"}),
        ({".": "3.0.0-rc.13"}, {".": "3.0.0-rc.14\n"}),
        ({".": "3.0.0"}, {".": "3.01.0-rc.1"}),
        ({".": "3.0.0-rc.13"}, {".": "3.0.0-rc.1\u0664"}),
    ],
    ids=[
        "no-root-entry",
        "not-an-object",
        "not-a-string",
        "multiline-head",
        "multiline-base",
        "trailing-newline",
        "leading-zero",
        "non-ascii-digit",
    ],
)
def test_a_malformed_manifest_fails_without_echoing_its_text(base, head) -> None:
    errors = guards.check_release_version(base, head)
    assert errors and not any("forged" in e or "\n" in e for e in errors)


@pytest.mark.parametrize(
    ("mode", "head", "ok"),
    [
        ("candidate", "3.0.0-rc.13", True),
        # In candidate mode a stable version at rest would restart the count at rc.1.
        ("candidate", "3.0.0", False),
        # Stable mode holds the candidate until the stable release PR merges, then X.Y.Z.
        ("stable", "3.0.0-rc.13", True),
        ("stable", "3.0.0", True),
        ("stable", "3.0", False),
        ("candidate", "3.0", False),
    ],
)
def test_resting_version(mode: str, head: str, ok: bool) -> None:
    assert (guards.check_resting_version({".": head}, mode) == []) is ok


def test_an_unknown_release_mode_is_an_error() -> None:
    with pytest.raises(ValueError, match="release mode"):
        guards.check_resting_version({".": "3.0.0-rc.13"}, "final")


@pytest.mark.parametrize(
    ("body", "files", "ok"),
    [
        ("Release-As: 0.1.1", ["plugins/terms/a.md", ".slopvac/plugins.lock"], False),
        ("Release-As: 0.1.1", ["plugins/terms/a.md", "plugins/terms/b.md"], True),
        ("fix\n\nRelease-As: 0.1.1\n", ["docs/a.md", "crates/x.rs"], True),
        ("Release-As: 0.1.1", ["plugins/terms/a.md", "packages/slopvac-plugin/x.py"], False),
        ("no footer", ["plugins/terms/a.md", "docs/a.md"], True),
        ("Release-As: 0.1.1", ["plugins/terms-extra/a.md", "plugins/terms/b.md"], False),
    ],
)
def test_release_as_stays_in_one_package(body: str, files: list[str], ok: bool) -> None:
    assert (guards.check_release_as(body, files, PACKAGES) == []) is ok


def test_a_package_name_is_reported_as_json() -> None:
    packages = [*PACKAGES, "plugins/x\n::error::forged"]
    errors = guards.check_release_as(
        "Release-As: 1.0.0", ["plugins/x\n::error::forged/a.md", "docs/a.md"], packages
    )
    assert errors and not any("\n" in e for e in errors)


def _inputs(tmp_path: Path, head: str, body: str, files: list[str]) -> list[str]:
    (tmp_path / "base.json").write_text(json.dumps({".": "3.0.0-rc.13"}))
    (tmp_path / "head.json").write_text(json.dumps({".": head}))
    (tmp_path / "config.json").write_text(json.dumps({"packages": dict.fromkeys(PACKAGES, {})}))
    (tmp_path / "body.md").write_text(body)
    (tmp_path / "files.txt").write_text("\0".join(files) + "\0")
    return [
        f"--{name}={tmp_path / file}"
        for name, file in [
            ("base-manifest", "base.json"),
            ("head-manifest", "head.json"),
            ("config", "config.json"),
            ("body-file", "body.md"),
            ("files-file", "files.txt"),
        ]
    ]


@pytest.mark.parametrize(
    ("head", "head_ref", "body", "files", "code"),
    [
        ("0.1.1", "release-please--branches--main", "", ["docs/a.md"], 1),
        ("3.0.0-rc.13", "feat/x", "", ["docs/a.md"], 0),
        # Between releases main holds the last candidate, so the next release PR bumps rc.N.
        ("3.0.0", "feat/x", "", ["docs/a.md"], 1),
        ("3.0.0-rc.13", "feat/x", "Release-As: 0.1.1", ["plugins/terms/a", "docs/a.md"], 1),
        ("3.0.0-rc.13", "feat/x", "Release-As: 0.1.1", ["plugins/terms/a\ndocs.md"], 0),
    ],
    ids=[
        "release-pr-version",
        "not-a-release-pr",
        "a-stable-manifest-at-rest",
        "footer-two-packages",
        "nul-separated",
    ],
)
def test_main_reads_files_and_sets_the_exit_code(
    tmp_path: Path,
    monkeypatch: pytest.MonkeyPatch,
    head: str,
    head_ref: str,
    body: str,
    files: list[str],
    code: int,
) -> None:
    # The rows hold in candidate mode, whichever mode the repository is in now.
    monkeypatch.setattr(guards, "RELEASE_MODE", "candidate")
    argv = _inputs(tmp_path, head, body, files)
    assert guards.main([*argv, f"--head-ref={head_ref}"]) == code


@pytest.mark.parametrize(
    ("head_repo", "code"),
    [("slopvac/slopvac", 0), ("someone/slopvac", 1)],
    ids=["release-pr", "fork-named-like-a-release-pr"],
)
def test_the_workflow_passes_the_branch_only_for_a_pull_request_from_this_repository(
    tmp_path: Path, monkeypatch: pytest.MonkeyPatch, head_repo: str, code: int
) -> None:
    # An otherwise-valid RC-to-stable manifest change from a branch named release-please--test:
    # from this repository the next-version check passes it; from a fork the step passes no
    # ref, so the candidate-mode resting-state check refuses the stable manifest.
    monkeypatch.setattr(guards, "RELEASE_MODE", "candidate")
    (step,) = [
        s
        for s in load("release-guards.yml")["jobs"]["release-guards"]["steps"]
        if "check_release_guards.py" in s.get("run", "")
    ]
    context = {
        "github.repository": "slopvac/slopvac",
        "github.event.pull_request.head.ref": "release-please--test",
        "github.event.pull_request.head.repo.full_name": head_repo,
    }
    head_ref = render(step["env"]["HEAD_REF"], context)
    argv = _inputs(tmp_path, "3.0.0", "", [".release-please-manifest.json"])
    assert guards.main([*argv, f"--head-ref={head_ref}"]) == code


def _git(repo: Path, *args: str) -> None:
    subprocess.run(["git", "-C", str(repo), *args], check=True, capture_output=True)


@pytest.mark.parametrize(
    ("changed", "code"),
    [(["plugins/terms/x\ndocs.md"], 0), (["plugins/terms/x.md", "docs/a.md"], 1)],
    ids=["one-package", "two-packages"],
)
def test_the_workflow_step_reads_the_merge_commit_diff(
    tmp_path: Path, changed: list[str], code: int
) -> None:
    # The step runs on the event's merge commit: its first parent is the base, so the diff
    # is the pull request's change, with no API call and no file-count cap.
    if shutil.which("git") is None:
        pytest.skip("git is not installed")
    repo = tmp_path / "repo"
    (repo / "scripts" / "ci").mkdir(parents=True)
    shutil.copy(SCRIPT, repo / "scripts" / "ci" / SCRIPT.name)
    (repo / ".release-please-manifest.json").write_text(json.dumps({".": "3.0.0-rc.13"}))
    config = {"packages": dict.fromkeys(PACKAGES, {})}
    (repo / "release-please-config.json").write_text(json.dumps(config))
    _git(repo, "init", "-q", "-b", "main")
    identity = ("-c", "user.name=t", "-c", "user.email=t@t")
    _git(repo, "add", ".")
    _git(repo, *identity, "commit", "-q", "-m", "base")
    _git(repo, "checkout", "-q", "-b", "pr")
    for path in changed:
        (repo / path).parent.mkdir(parents=True, exist_ok=True)
        (repo / path).write_text("x")
    _git(repo, "add", ".")
    _git(repo, *identity, "commit", "-q", "-m", "change")
    _git(repo, "checkout", "-q", "main")
    _git(repo, *identity, "merge", "-q", "--no-ff", "-m", "merge", "pr")

    (step,) = [
        s for s in load("release-guards.yml")["jobs"]["release-guards"]["steps"] if "run" in s
    ]
    env = {
        **os.environ,
        "HEAD_REF": "feat/x",
        "BODY": "fix\n\nRelease-As: 0.1.1\n",
        # The step's `mktemp -d` lands under tmp_path, not in the caller's temp directory.
        "TMPDIR": str(tmp_path),
    }
    done = subprocess.run(
        ["bash", "-e", "-c", step["run"]],
        cwd=repo,
        env=env,
        capture_output=True,
        text=True,
        check=False,
    )
    assert done.returncode == code, done.stderr
