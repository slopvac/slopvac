"""The heavy legs' nightly step, run for real on a one-test crate.

This file runs the step's own `run` text with cargo-nextest, so a step that stops running nextest (an `echo`, a
changed flag) fails here. It needs cargo-nextest, so it runs in the `tools` pytest lane
(test-tools installs nextest and sets SLOPVAC_REQUIRE_NEXTEST) and not in the offline
`ci-tier-contracts` pre-commit hook.
"""

from __future__ import annotations

import json
import os
import shutil
import subprocess
from pathlib import Path
from typing import Any

import pytest

from tests.workflow_files import load

ROOT = Path(__file__).resolve().parents[1]


def steps_of(workflow: str, job: str) -> dict[str, dict[str, Any]]:
    return {s["name"]: s for s in load(workflow)["jobs"][job]["steps"]}


def candidate_publishes(heavy: str) -> bool:
    """Whether the candidate's files reach the tag: the merge queue's release build runs the
    heavy tier, and its failure fails `ci-gate`, so the entry does not merge and no tag
    fetches a verified build."""
    assert load("release-build.yml")["jobs"]["heavy"]["uses"] == "./.github/workflows/heavy.yml"
    test = load("test.yml")["jobs"]
    assert test["release-build"]["uses"] == "./.github/workflows/release-build.yml"
    assert "release-build" in test["ci-gate"]["needs"]
    assert "verified" in load("publish-pypi.yml")["jobs"]["publish"]["needs"]
    return heavy == "success"


def _has_nextest() -> bool:
    if not shutil.which("cargo"):
        return False
    done = subprocess.run(["cargo", "nextest", "--version"], capture_output=True, check=False)
    return done.returncode == 0


pytestmark = pytest.mark.skipif(
    not _has_nextest() and not os.environ.get("SLOPVAC_REQUIRE_NEXTEST"),
    reason="cargo-nextest is not installed (test-tools sets SLOPVAC_REQUIRE_NEXTEST)",
)


def one_test_crate(root: Path, nightly_filter: str) -> None:
    """A crate with one test, whose `nightly` profile has the default filter `nightly_filter`."""
    (root / "src").mkdir(parents=True)
    _ = (root / "Cargo.toml").write_text('[package]\nname = "tier"\nversion = "0.0.0"\nedition = "2021"\n')
    _ = (root / "src" / "lib.rs").write_text("#[test]\nfn one() {}\n")
    _ = shutil.copy(ROOT / "rust-toolchain.toml", root / "rust-toolchain.toml")
    (root / ".config").mkdir()
    _ = (root / ".config" / "nextest.toml").write_text(
        f'[profile.ci]\n[profile.nightly]\ninherits = "ci"\ndefault-filter = "{nightly_filter}"\n'
    )
    _ = subprocess.run(["cargo", "generate-lockfile", "--offline"], cwd=root, check=True, timeout=120)


def run_nightly_step(root: Path, target: Path) -> str:
    """Run the full legs' `Test (nightly tier)` step in `root`; the job result its exit gives."""
    step = steps_of("heavy.yml", "rust")["Test (nightly tier)"]
    env = {**os.environ, "PARTITION": "", "EXCLUDE": "", "CARGO_TARGET_DIR": str(target)}
    proc = subprocess.run(["bash", "-c", step["run"]], cwd=root, env=env, check=False, timeout=600)
    return "success" if proc.returncode == 0 else "failure"


def gate_result(rust: str) -> str:
    """The heavy gate's result when the `rust` job ended with `rust`."""
    (gate,) = load("heavy.yml")["jobs"]["heavy-gate"]["steps"]
    needs = json.dumps({"rust": {"result": rust, "outputs": {}}})
    proc = subprocess.run(["bash", "-c", gate["run"]], env={**os.environ, "NEEDS": needs}, check=False)
    return "success" if proc.returncode == 0 else "failure"


def test_an_empty_nightly_tier_fails_the_gate_and_no_candidate_publishes(tmp_path: Path) -> None:
    target = tmp_path / "target"
    outcome = {}
    for name, nightly_filter in (("empty", "none()"), ("one", "all()")):
        crate = tmp_path / name
        one_test_crate(crate, nightly_filter)
        rust = run_nightly_step(crate, target)
        gate = gate_result(rust)
        outcome[name] = (rust, gate, candidate_publishes(gate))
    assert outcome == {
        "empty": ("failure", "failure", False),
        "one": ("success", "success", True),
    }
