"""The merge queue's release build (release-build.yml): it reads what heavy.yml writes, and its
terminal `verdict` passes only when every other job succeeded and the release files were kept."""

from __future__ import annotations

import importlib.util
import json
import os
import subprocess
import sys
from pathlib import Path
from typing import Any

import pytest

from tests.workflow_files import load

ROOT = Path(__file__).resolve().parents[1]
_SUITES_SPEC = importlib.util.spec_from_file_location(
    "heavy_suites", ROOT / "scripts" / "ci" / "heavy_suites.py"
)
assert _SUITES_SPEC is not None and _SUITES_SPEC.loader is not None
heavy_suites = importlib.util.module_from_spec(_SUITES_SPEC)
sys.modules[_SUITES_SPEC.name] = heavy_suites
_SUITES_SPEC.loader.exec_module(heavy_suites)


def test_the_suite_check_reads_the_heavy_tier_s_linux_x64_reports():
    # heavy.yml names each leg's JUnit artifact `junit-<leg>[-<part>of<parts>]`; the whole
    # suite runs on linux-x64 in every scope, split in two partitions.
    job = load("release-build.yml")["jobs"]["heavy-suites"]
    assert job["needs"] == "heavy"
    heavy = load("heavy.yml")
    rows = heavy["jobs"]["rust"]["strategy"]["matrix"]["include"]
    linux = [f"junit-linux-x64-{r['part']}of{r['parts']}" for r in rows if r["name"] == "linux-x64"]
    downloads = [s for s in job["steps"] if str(s.get("uses", "")).startswith("actions/download-artifact@")]
    assert sorted(s["with"]["name"] for s in downloads) == sorted(linux) == [
        "junit-linux-x64-1of2",
        "junit-linux-x64-2of2",
    ]
    assert {s["with"]["path"] for s in downloads} == {f"junit/{name}" for name in linux}
    # The script requires a report of each profile from each downloaded partition.
    assert list(heavy_suites.PARTITIONS) == linux
    (upload,) = [
        s
        for s in heavy["jobs"]["rust"]["steps"]
        if str(s.get("uses", "")).startswith("actions/upload-artifact@")
    ]
    assert upload["with"]["path"].split() == [
        f"target/nextest/{profile}/junit.xml" for profile in heavy_suites.PROFILES
    ]
    (check,) = [s for s in job["steps"] if "heavy_suites.py" in s.get("run", "")]
    assert check["run"] == "python3 scripts/ci/heavy_suites.py junit"
    assert "if" not in check


JOBS = load("release-build.yml")["jobs"]
OTHER_JOBS = sorted(set(JOBS) - {"verdict"})
# The `needs` context: each job's result and outputs.
Needs = dict[str, dict[str, Any]]


def passing_needs() -> Needs:
    """The `needs` context of a release build whose every job succeeded."""
    needs: Needs = {name: {"result": "success", "outputs": {}} for name in OTHER_JOBS}
    needs["release-gate"]["outputs"] = {"passed": "true"}
    needs["release-dist"]["outputs"] = {"artifact-id": "5"}
    return needs


def verdict(needs: Needs) -> int:
    """The exit code of the verdict's check for `needs`."""
    (step,) = JOBS["verdict"]["steps"]
    assert step["env"] == {"NEEDS": "${{ toJSON(needs) }}"}
    env = {"PATH": os.environ["PATH"], "NEEDS": json.dumps(needs)}
    return subprocess.run(["bash", "-c", step["run"]], env=env, check=False).returncode


def test_the_verdict_passes_a_release_build_whose_every_job_succeeded():
    assert verdict(passing_needs()) == 0


@pytest.mark.parametrize("job", OTHER_JOBS)
@pytest.mark.parametrize("result", ["skipped", "failure", "cancelled"])
def test_the_verdict_fails_when_any_job_did_not_succeed(job, result):
    # A candidate's skipped `archives` included: a stable version builds them too.
    needs = passing_needs()
    needs[job]["result"] = result
    assert verdict(needs) == 1


@pytest.mark.parametrize(
    ("job", "output"),
    [
        # A job inside release-gate.yml (axe, the TypeScript SDK referee) skipped: its call still
        # reports success, but the gate's own verdict did not pass.
        ("release-gate", "passed"),
        # release-dist succeeded without uploading the one artifact the tag reads.
        ("release-dist", "artifact-id"),
    ],
)
def test_the_verdict_fails_without_the_evidence_a_successful_call_does_not_give(job, output):
    needs = passing_needs()
    del needs[job]["outputs"][output]
    assert verdict(needs) == 1


def test_the_linux_archives_build_on_dist_s_own_runner_image():
    """A stable release ships these archives instead of a build of dist's own local job, so they
    keep that job's glibc floor: dist 0.34 builds every Linux target on Ubuntu 22.04 (glibc 2.35).
    A build on a newer image links newer glibc symbols and stops running on older systems."""
    legs = load("release-build.yml")["jobs"]["archives"]["strategy"]["matrix"]["include"]
    linux = {leg["target"]: leg["os"] for leg in legs if "linux" in leg["target"]}
    assert linux == {
        "x86_64-unknown-linux-gnu": "ubuntu-22.04",
        "aarch64-unknown-linux-gnu": "ubuntu-22.04-arm",
        "x86_64-unknown-linux-musl": "ubuntu-22.04",
    }
