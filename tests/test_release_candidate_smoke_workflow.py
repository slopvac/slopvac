"""The `run:` steps of .github/workflows/release-candidate-smoke.yml.

The networked smoke test itself runs only on dispatch. These tests run the steps as
written, and the `homebrew-smoke` pre-commit hook runs them whenever the workflow changes.
"""

from __future__ import annotations

import importlib.util
import os
import subprocess
import sys
from pathlib import Path
from typing import Any

import pytest
import yaml

ROOT = Path(__file__).resolve().parents[1]
WORKFLOW = ROOT / ".github" / "workflows" / "release-candidate-smoke.yml"
_SPEC = importlib.util.spec_from_file_location(
    "candidate_smoke", ROOT / "scripts" / "release" / "candidate_smoke.py"
)
assert _SPEC is not None and _SPEC.loader is not None
smoke = importlib.util.module_from_spec(_SPEC)
sys.modules[_SPEC.name] = smoke
_SPEC.loader.exec_module(smoke)


@pytest.fixture(scope="module")
def workflow():
    return yaml.safe_load(WORKFLOW.read_text(encoding="utf-8"))


@pytest.mark.parametrize(
    ("ref", "code"),
    [("refs/heads/main", 0), ("refs/heads/feature", 1), ("refs/tags/rc/v3.0.0-rc.14", 1)],
)
def test_the_verify_job_first_requires_a_dispatch_on_main(workflow, ref, code):
    first = workflow["jobs"]["verify"]["steps"][0]
    done = subprocess.run(
        ["bash", "-c", first["run"]], env={**os.environ, "GITHUB_REF": ref},
        capture_output=True, text=True, check=False,
    )
    assert done.returncode == code, done.stdout + done.stderr


def test_the_evidence_waits_for_verify_and_every_target_install(workflow):
    # The evidence job emits a record for every supported target, so every target must have
    # an install leg and the job must wait for all of them to succeed.
    jobs = workflow["jobs"]
    legs = jobs["install"]["strategy"]["matrix"]["include"]
    assert sorted(leg["target"] for leg in legs) == sorted(smoke.TARGETS)
    assert jobs["install"]["needs"] == "verify"
    assert set(jobs["evidence"]["needs"]) == {"verify", "install"}
    assert "if" not in jobs["evidence"]


def _install_step(workflow, name: str) -> dict[str, Any]:
    return next(s for s in workflow["jobs"]["install"]["steps"] if s.get("name") == name)


def _archive(tmp_path: Path, mode: int) -> Path:
    """A work directory whose assets/ holds an archive with a `slopvac` of `mode`."""
    work, staging = tmp_path / "work", tmp_path / "staging" / "slopvac-x"
    staging.mkdir(parents=True)
    (staging / "slopvac").write_text("#!/bin/sh\n", encoding="utf-8")
    (staging / "slopvac").chmod(mode)
    (work / "assets").mkdir(parents=True)
    subprocess.run(
        ["tar", "-czf", str(work / "assets" / "a.tar.gz"), "-C", str(staging.parent), "slopvac-x"],
        check=True,
    )
    return work


@pytest.mark.parametrize(("mode", "code"), [(0o755, 0), (0o644, 1)])
def test_the_archive_binary_runs_only_as_packaged(workflow, tmp_path, mode, code):
    step = _install_step(workflow, "Unpack the archive and run it")
    work = _archive(tmp_path, mode)
    # Stand-ins for `uv` and `python3`, which record that check-binary ran.
    stubs = tmp_path / "bin"
    stubs.mkdir()
    for name in ("uv", "python3"):
        (stubs / name).write_text(f"#!/bin/sh\necho \"$@\" > '{tmp_path}/ran'\n", encoding="utf-8")
        (stubs / name).chmod(0o755)
    done = subprocess.run(
        ["bash", "-c", step["run"]], cwd=work, capture_output=True, text=True, check=False,
        env={
            **os.environ, "PATH": f"{stubs}:{os.environ['PATH']}",
            "ARCHIVE": "a.tar.gz", "TAG": "t",
        },
    )
    assert (done.returncode == 0) == (code == 0), done.stdout + done.stderr
    assert (tmp_path / "ran").exists() == (code == 0)
