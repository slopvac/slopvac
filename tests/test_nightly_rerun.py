"""Nightly re-runs, once, the one heavy leg of a first attempt that GitHub never started."""

from __future__ import annotations

import copy
import importlib.util
import io
import json
import os
import subprocess
import sys
from pathlib import Path

import pytest
import yaml

ROOT = Path(__file__).resolve().parents[1]
SCRIPT = ROOT / "scripts" / "ci" / "nightly_rerun.py"
WORKFLOW = ROOT / ".github" / "workflows" / "nightly-rerun.yml"
HEAVY = ROOT / ".github" / "workflows" / "heavy.yml"
# The three jobs of Nightly run 51037264752 attempt 1 that did not succeed, as the jobs
# API returned them (bead slopvac-8l4.14.115): a `supply-chain / audit` failure with
# 35 steps, the macOS leg GitHub never started, and the heavy gate that failed on it.
INCIDENT = (
    ROOT / "tests" / "fixtures" / "nightly-51037264752-attempt1-unsuccessful-jobs.jsonl"
)
UNACQUIRED_ID = 157576320914

SPEC = importlib.util.spec_from_file_location("nightly_rerun", SCRIPT)
assert SPEC and SPEC.loader
nightly_rerun = importlib.util.module_from_spec(SPEC)
SPEC.loader.exec_module(nightly_rerun)


def incident_jobs() -> list[dict]:
    return [json.loads(line) for line in INCIDENT.read_text("utf-8").splitlines()]


def unacquired() -> dict:
    (job,) = [job for job in incident_jobs() if job["id"] == UNACQUIRED_ID]
    return job


def changed(**fields) -> dict:
    job = copy.deepcopy(unacquired())
    for key, value in fields.items():
        if value is KeyError:
            del job[key]
        else:
            job[key] = value
    return job


def decide(
    monkeypatch, capsys, jobs, conclusion="failure", attempt="1"
) -> tuple[int, str]:
    monkeypatch.setattr(
        sys, "stdin", io.StringIO("\n".join(json.dumps(job) for job in jobs))
    )
    code = nightly_rerun.main(["--conclusion", conclusion, "--attempt", attempt])
    return code, capsys.readouterr().out


def test_the_incident_selects_only_the_leg_that_never_started(monkeypatch, capsys):
    assert decide(monkeypatch, capsys, incident_jobs()) == (0, f"job={UNACQUIRED_ID}\n")


@pytest.mark.parametrize(
    "job",
    [
        pytest.param(changed(name="supply-chain / audit"), id="not-a-heavy-leg"),
        pytest.param(changed(name="heavy / heavy-gate"), id="the-heavy-gate"),
        pytest.param(changed(runner_id=1000222908), id="assigned-runner-id"),
        pytest.param(
            changed(runner_name="GitHub Actions 1000222908"), id="assigned-runner-name"
        ),
        pytest.param(
            changed(steps=[{"number": 1, "name": "Set up job"}]), id="started-steps"
        ),
        pytest.param(changed(conclusion="failure"), id="failed-not-cancelled"),
        pytest.param(changed(run_attempt=2), id="a-later-attempt"),
        pytest.param(changed(steps=KeyError), id="missing-steps"),
        pytest.param(changed(steps=None), id="null-steps"),
        pytest.param(changed(runner_id=KeyError), id="missing-runner-id"),
        pytest.param(changed(runner_id=None), id="null-runner-id"),
        pytest.param(changed(runner_id=False), id="boolean-runner-id"),
        pytest.param(changed(runner_name=KeyError), id="missing-runner-name"),
        pytest.param(changed(runner_name=None), id="null-runner-name"),
        pytest.param(changed(run_attempt=KeyError), id="missing-run-attempt"),
    ],
)
def test_a_job_that_may_have_started_or_is_not_a_heavy_leg_is_not_rerun(
    monkeypatch, capsys, job
):
    assert decide(monkeypatch, capsys, [job]) == (0, "job=none\n")


@pytest.mark.parametrize(
    ("conclusion", "attempt"),
    [("failure", "2"), ("cancelled", "1"), ("success", "1")],
)
def test_only_a_failed_first_attempt_reruns(monkeypatch, capsys, conclusion, attempt):
    assert decide(monkeypatch, capsys, incident_jobs(), conclusion, attempt) == (
        0,
        "job=none\n",
    )


def test_two_legs_that_never_started_rerun_neither(monkeypatch, capsys):
    other = changed(id=157576320915, name="heavy / Rust (linux-arm64)")
    assert decide(monkeypatch, capsys, [*incident_jobs(), other]) == (0, "job=none\n")


@pytest.mark.parametrize("stdin", ["not json", "[1]"])
def test_input_that_is_not_json_objects_exits_2(monkeypatch, stdin):
    monkeypatch.setattr(sys, "stdin", io.StringIO(stdin))
    assert nightly_rerun.main(["--conclusion", "failure", "--attempt", "1"]) == 2


def test_the_recognized_legs_are_the_heavy_matrix():
    rows = yaml.safe_load(HEAVY.read_text("utf-8"))["jobs"]["rust"]["strategy"]["matrix"][
        "include"
    ]
    names = {
        f"heavy / Rust ({row['name']}{' {}/{}'.format(row['part'], row['parts']) if 'parts' in row else ''})"
        for row in rows
    }
    assert names == nightly_rerun.HEAVY_LEGS


def rerun_step() -> str:
    steps = yaml.safe_load(WORKFLOW.read_text("utf-8"))["jobs"]["rerun"]["steps"]
    (run,) = [step["run"] for step in steps if "run" in step]
    return run


STUB_GH = """#!/usr/bin/env python3
import json, sys
args = sys.argv[1:]
with open({log!r}, "a") as log:
    log.write(json.dumps(args) + "\\n")
endpoint = [arg for arg in args if arg.startswith("repos/")]
if endpoint and "/jobs?" in endpoint[0]:
    sys.stdout.write(open({jobs!r}).read())
elif endpoint == ["repos/slopvac/slopvac/actions/runs/51037264752"]:
    print({live!r})
"""


def run_workflow_step(tmp_path: Path, live: str) -> list[list[str]]:
    """Run the workflow's step script with a stub `gh` that serves the incident's jobs."""
    bin_dir = tmp_path / "bin"
    bin_dir.mkdir()
    log = tmp_path / "gh.log"
    gh = bin_dir / "gh"
    gh.write_text(STUB_GH.format(log=str(log), jobs=str(INCIDENT), live=live))
    gh.chmod(0o755)
    (bin_dir / "python3").symlink_to(sys.executable)
    env = {
        "PATH": f"{bin_dir}{os.pathsep}{os.environ['PATH']}",
        "GH_TOKEN": "unused",
        "GH_REPO": "slopvac/slopvac",
        "RUN_ID": "51037264752",
        "CONCLUSION": "failure",
        "ATTEMPT": "1",
        "RUNNER_TEMP": str(tmp_path),
    }
    subprocess.run(
        ["bash", "-c", rerun_step()], cwd=ROOT, env=env, check=True, capture_output=True
    )
    return [json.loads(line) for line in log.read_text("utf-8").splitlines()]


READ_JOBS = [
    "api",
    "--paginate",
    "repos/slopvac/slopvac/actions/runs/51037264752/attempts/1/jobs?per_page=100",
    "--jq",
    ".jobs[]",
]
READ_LIVE = [
    "api",
    "repos/slopvac/slopvac/actions/runs/51037264752",
    "--jq",
    '"\\(.status) \\(.run_attempt)"',
]


def test_the_workflow_reruns_only_the_job_that_never_started(tmp_path):
    # One job-specific request; no run-wide re-run and no request for the audit job.
    assert run_workflow_step(tmp_path, "completed 1") == [
        READ_JOBS,
        READ_LIVE,
        [
            "api",
            "-X",
            "POST",
            f"repos/slopvac/slopvac/actions/jobs/{UNACQUIRED_ID}/rerun",
        ],
    ]


@pytest.mark.parametrize("live", ["in_progress 2", "completed 2", "queued 1"])
def test_the_workflow_sends_nothing_once_the_run_moved_past_attempt_1(tmp_path, live):
    assert run_workflow_step(tmp_path, live) == [READ_JOBS, READ_LIVE]
