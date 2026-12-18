"""Artifact validation of job `comment` in reviewdog.yml (scripts/ci/fetch_reviewdog_artifacts.py)."""

from __future__ import annotations

import io
import os
import subprocess
import zipfile
from pathlib import Path

import pytest
import yaml

ROOT = Path(__file__).resolve().parents[1]
WORKFLOW_PATH = ROOT / ".github" / "workflows" / "reviewdog.yml"
WORKFLOW = yaml.safe_load(WORKFLOW_PATH.read_text())
SCRIPT = "scripts/ci/fetch_reviewdog_artifacts.py"


def zip_bytes(members: dict[str, bytes]) -> bytes:
    buf = io.BytesIO()
    with zipfile.ZipFile(buf, "w", zipfile.ZIP_DEFLATED) as zf:
        for name, data in members.items():
            zf.writestr(name, data)
    return buf.getvalue()


def art(art_id: int, name: str, size: int = 100, expired: bool = False) -> dict:
    return {"id": art_id, "name": name, "size": size, "expired": expired}


@pytest.fixture
def fetch_mod():
    from scripts.ci import fetch_reviewdog_artifacts as mod

    return mod


def run_process(mod, tmp_path: Path, artifacts: list[dict], payloads: dict[int, bytes]):
    findings = tmp_path / f"findings{len(list(tmp_path.iterdir()))}"
    findings.mkdir()
    listing = {"total": len(artifacts), "artifacts": artifacts}
    taken = mod.process(listing, tmp_path, findings, 1_000_000, lambda i: payloads[i])
    return taken, findings


PROSE = zip_bytes({"pr-number": b"7", "findings.sarif": b"{}"})
SHELL = zip_bytes({"pr-number": b"7", "findings.checkstyle": b"<x/>"})
GOOD = {"reviewdog-prose": PROSE, "reviewdog-shellcheck": SHELL, "slopvac-findings": b""}


def test_unknown_artifacts_are_ignored_and_known_ones_processed(fetch_mod, tmp_path):
    arts = [
        art(1, "junit-linux-x64"),
        art(2, "reviewdog-prose"),
        art(3, "slopvac-codeclimate"),
        art(4, "reviewdog-shellcheck"),
        art(5, "slopvac-findings"),
    ]
    taken, findings = run_process(fetch_mod, tmp_path, arts, {2: PROSE, 4: SHELL})
    assert taken == ["reviewdog-prose", "reviewdog-shellcheck"]
    assert (findings / "reviewdog-prose" / "findings.sarif").read_bytes() == b"{}"
    assert (findings / "reviewdog-shellcheck" / "pr-number").read_bytes() == b"7"
    assert not (findings / "junit-linux-x64").exists()


@pytest.mark.parametrize("name", ["reviewdog-prose", "reviewdog-shellcheck", "slopvac-findings"])
def test_a_duplicate_known_name_is_refused(fetch_mod, tmp_path, name):
    arts = [art(1, name), art(2, name)]
    with pytest.raises(fetch_mod.Rejected, match="duplicate"):
        run_process(fetch_mod, tmp_path, arts, {1: GOOD[name], 2: GOOD[name]})


def test_a_duplicate_unknown_name_is_not_an_error(fetch_mod, tmp_path):
    taken, _ = run_process(fetch_mod, tmp_path, [art(1, "junit"), art(2, "junit")], {})
    assert taken == []


def test_known_artifacts_stay_untrusted(fetch_mod, tmp_path):
    evil = zip_bytes({"pr-number": b"7", "../escape": b"x"})
    with pytest.raises(fetch_mod.Rejected, match="unexpected entries"):
        run_process(fetch_mod, tmp_path, [art(1, "reviewdog-prose")], {1: evil})
    with pytest.raises(fetch_mod.Rejected, match="size"):
        run_process(fetch_mod, tmp_path, [art(1, "reviewdog-shellcheck", size=0)], {})


def test_the_workflow_runs_the_script_and_inlines_no_python():
    comment = WORKFLOW["jobs"]["comment"]
    runs = [s.get("run", "") for s in comment["steps"]]
    assert any(SCRIPT in r for r in runs)
    assert not any("python3 - <<" in r for r in runs)
    assert comment["permissions"]["contents"] == "read"
    assert any(
        "actions/checkout" in s.get("uses", "") and SCRIPT in s["with"]["sparse-checkout"]
        for s in comment["steps"]
    )


def run_result_step(results: list[str]) -> int:
    step = WORKFLOW["jobs"]["result"]["steps"][0]["run"]
    env = {"PATH": os.environ["PATH"], "RESULTS": " ".join(results)}
    return subprocess.run(["bash", "-c", step], env=env, capture_output=True, check=False).returncode


@pytest.mark.parametrize(
    ("results", "code"),
    [
        (["success", "success", "success"], 0),
        (["success", "skipped", "skipped"], 0),
        (["success", "failure", "success"], 1),
        (["success", "success", "failure"], 1),
        (["success", "cancelled", "success"], 1),
    ],
)
def test_a_failing_comment_job_is_not_reported_as_success(results, code):
    result = WORKFLOW["jobs"]["result"]
    assert set(result["needs"]) == {"eligible", "comment", "comment-v3"}
    assert "always()" in result["if"]
    assert run_result_step(results) == code


def test_no_job_hides_failure():
    for name, job in WORKFLOW["jobs"].items():
        assert "continue-on-error" not in job, name
        for step in job["steps"]:
            assert "continue-on-error" not in step, (name, step.get("name"))
