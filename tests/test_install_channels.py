"""What each install channel verifies today (policies.md section 1.2.1, threat-model K16 to K19).

The rows that are still pending have a strict expected failure here, so the change that
meets the requirement must also remove its marker.
"""

from __future__ import annotations

import re
import tomllib
from pathlib import Path

import pytest
import yaml

ROOT = Path(__file__).resolve().parents[1]
RELEASE = ROOT / ".github" / "workflows" / "release.yml"
GENERATED = ROOT / "tests" / "fixtures" / "release.generated.yml"
PYPI = ROOT / ".github" / "workflows" / "publish-pypi.yml"
ACTION = ROOT / "action.yml"
DIST = ROOT / "dist-workspace.toml"


def load(path: Path) -> dict:
    return yaml.safe_load(path.read_text())


def steps(job: dict) -> list[dict]:
    return job["steps"]


def downloads(job: dict) -> list[dict]:
    return [
        s["with"]
        for s in steps(job)
        if s.get("uses", "").startswith("actions/download-artifact@")
    ]


def formula_edits(workflow: dict) -> list[str]:
    """The commands of the tap job that could change a formula after it was signed."""
    job = workflow["jobs"]["publish-homebrew-formula"]
    edits = []
    for s in steps(job):
        script = s.get("run", "")
        for line in script.splitlines():
            if re.search(
                r"\bbrew\b|\bsed\s+-i|\bruby\b|\bperl\s+-\w*i|\b(cp|mv|tee)\b.*Formula/|>\s*\S*Formula/",
                line,
            ):
                edits.append(line.strip())
    return edits


def test_the_release_builds_a_shell_installer_and_a_formula():
    dist = tomllib.loads(DIST.read_text())["dist"]
    assert set(dist["installers"]) == {"shell", "homebrew"}


def test_the_release_signs_every_dist_artifact_but_the_manifests():
    """The installer and the formula are dist artifacts, so both get a signature."""
    job = load(RELEASE)["jobs"]["sign"]
    assert downloads(job) == [
        {"pattern": "artifacts-*", "path": "artifacts", "merge-multiple": True}
    ]
    cleanup = next(s for s in steps(job) if s.get("name") == "Cleanup")["run"]
    removed = [
        line.split()[2:]
        for line in cleanup.splitlines()
        if line.strip().startswith("rm ")
    ]
    assert removed == [
        ["artifacts/*-dist-manifest.json"],
        ["artifacts/dist-manifest.json"],
    ]
    sign = next(s for s in steps(job) if s.get("name") == "Sign the release artifacts")
    assert "release_signing.py sign artifacts" in sign["run"]


def test_the_tap_job_runs_after_the_signatures_are_verified():
    release = load(RELEASE)["jobs"]
    assert "host" in release["publish-homebrew-formula"]["needs"]
    assert "sign" in release["host"]["needs"]
    verify = next(
        s
        for s in steps(release["host"])
        if s.get("name") == "Verify the signatures against the committed key"
    )
    assert "release_signing.py verify-dir artifacts" in verify["run"]


def test_the_tap_receives_the_signed_formula_bytes():
    """K17: the formula comes from the signed artifacts, and no step edits it."""
    workflow = load(RELEASE)
    job = workflow["jobs"]["publish-homebrew-formula"]
    assert downloads(job) == [
        {"pattern": "artifacts-*", "path": "Formula/", "merge-multiple": True}
    ]
    assert formula_edits(workflow) == []


def test_the_formula_check_catches_the_rewrite_in_the_generated_workflow():
    """cargo-dist's own job runs `brew style --fix` on the formula after signing."""
    edits = formula_edits(load(GENERATED))
    assert any("brew style" in e and "--fix" in e for e in edits), edits


def test_candidate_wheels_are_signed_before_the_pypi_upload():
    jobs = load(PYPI)["jobs"]
    assert downloads(jobs["sign"])[0]["pattern"] == "{archive,wheels}-*"
    assert "sign" in jobs["publish"]["needs"]
    assert "needs.sign.result == 'success'" in jobs["publish"]["if"]


@pytest.mark.xfail(
    strict=True, reason="pending slopvac-8l4.13.134: stable wheels are not signed"
)
def test_stable_wheels_are_signed_before_the_pypi_upload():
    sign_if = load(PYPI)["jobs"]["sign"]["if"]
    assert "stable != 'true'" not in sign_if


@pytest.mark.xfail(
    strict=True,
    reason="pending slopvac-8l4.13.135: an empty version installs the newest release",
)
def test_the_action_never_installs_an_unpinned_slopvac():
    install = next(
        s
        for s in load(ACTION)["runs"]["steps"]
        if s.get("name") == "Install slopvac"
    )["run"]
    assert not re.search(r"uv tool install\b[^\n\"]*\bslopvac\s*$", install, re.M)
