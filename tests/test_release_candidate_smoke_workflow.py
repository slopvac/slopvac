"""The static contract of .github/workflows/release-candidate-smoke.yml.

The networked smoke test itself runs only on dispatch. These checks read the workflow
file, so the `homebrew-smoke` pre-commit hook runs them whenever it changes.
"""

from __future__ import annotations

import importlib.util
import os
import re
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


def test_it_runs_only_on_dispatch_with_a_tag(workflow):
    triggers = workflow[True]  # YAML 1.1 reads the `on` key as True.
    assert set(triggers) == {"workflow_dispatch"}
    assert set(triggers["workflow_dispatch"]["inputs"]) == {"tag"}


def test_its_token_only_reads_and_it_uses_no_secret(workflow):
    assert workflow["permissions"] == {"contents": "read"}
    assert all("permissions" not in job for job in workflow["jobs"].values())
    assert all("environment" not in job for job in workflow["jobs"].values())
    text = WORKFLOW.read_text(encoding="utf-8")
    assert "secrets." not in text
    assert re.findall(r"\$\{\{\s*github\.token\s*\}\}", text)


def test_it_installs_on_every_target(workflow):
    legs = workflow["jobs"]["install"]["strategy"]["matrix"]["include"]
    assert sorted(leg["target"] for leg in legs) == sorted(smoke.TARGETS)


def test_the_evidence_waits_for_every_install(workflow):
    job = workflow["jobs"]["evidence"]
    assert set(job["needs"]) == {"verify", "install"}
    assert "if" not in job


def test_the_tag_reaches_the_shell_only_through_the_environment(workflow):
    for job in workflow["jobs"].values():
        for step in job["steps"]:
            assert "inputs." not in step.get("run", ""), step.get("name")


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
    jobs = workflow["jobs"]
    assert jobs["install"]["needs"] == "verify"
    assert "verify" in jobs["evidence"]["needs"]


def _install_step(workflow, name: str) -> dict[str, Any]:
    return next(s for s in workflow["jobs"]["install"]["steps"] if s.get("name") == name)


def test_every_binary_check_reads_the_report_schema_through_the_locked_script(workflow):
    runs = [
        step["run"]
        for job in workflow["jobs"].values()
        for step in job["steps"]
        if "check-binary" in step.get("run", "")
    ]
    assert len(runs) == 3
    locked = "uv run --locked --script scripts/release/candidate_smoke.py check-binary"
    for run in runs:
        assert run.count("check-binary") == run.count(locked), run
    assert (ROOT / "scripts" / "release" / "candidate_smoke.py.lock").is_file()


def test_the_alpine_image_is_pinned_by_digest(workflow):
    step = _install_step(workflow, "Install the wheel in Alpine and run it")
    assert re.fullmatch(r"\S+:\S+@sha256:[0-9a-f]{64}", step["env"]["IMAGE"])
    assert '"$IMAGE" sh -ec' in step["run"]


# --- the pre-commit hook ------------------------------------------------------------


@pytest.fixture(scope="module")
def release_smoke_hook() -> dict[str, Any]:
    config = yaml.safe_load((ROOT / ".pre-commit-config.yaml").read_text(encoding="utf-8"))
    hooks = [h for repo in config["repos"] for h in repo.get("hooks", [])]
    return next(h for h in hooks if h["id"] == "homebrew-smoke")


@pytest.mark.parametrize(
    "path",
    [
        ".github/workflows/release-candidate-smoke.yml",
        "scripts/release/candidate_smoke.py",
        "tests/test_release_candidate_smoke_workflow.py",
    ],
)
def test_the_release_smoke_hook_runs_this_module_when_the_workflow_changes(
    release_smoke_hook, path
):
    assert re.search(release_smoke_hook["files"], path)
    assert "tests/test_release_candidate_smoke_workflow.py" in release_smoke_hook["entry"].split()
