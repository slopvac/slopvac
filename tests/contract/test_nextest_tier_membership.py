"""The real nextest membership of the `ci-pr`, `ci` and `nightly` tiers in `slopvac-plugins::it`.

`cargo nextest list --message-format json` under each profile reports which discovered test that
profile's default filter selects. The checks name the tests exactly, so a renamed module (one
that keeps its source file through `#[path]`) drops its tests out of the listing and fails here,
where a check that rebuilt the names from the source would not. The `contracts` lane runs this
with nextest and a warm cargo cache; the offline pre-commit hook does not.
"""

from __future__ import annotations

import json
import os
import shutil
import subprocess
from functools import cache
from pathlib import Path

import pytest

from tests.test_nextest_tiers import parts, queue_tests

REPO = Path(__file__).resolve().parents[2]
BINARY = "slopvac-plugins::it"
# The run copy's stress test: only the nightly tier runs it.
STRESS = "runner_start::stress::plugins_started_at_once_reach_initialize_in_every_round"


def _has_nextest() -> bool:
    if not shutil.which("cargo"):
        return False
    done = subprocess.run(["cargo", "nextest", "--version"], capture_output=True, check=False)
    return done.returncode == 0


pytestmark = pytest.mark.skipif(
    not _has_nextest() and not os.environ.get("SLOPVAC_REQUIRE_NEXTEST"),
    reason="cargo-nextest is not installed (CI sets SLOPVAC_REQUIRE_NEXTEST)",
)


@cache
def listing(profile: str) -> dict[str, str]:
    """Each test of `slopvac-plugins::it` and its `filter-match` status under `profile`."""
    argv = ["cargo", "nextest", "list", "--locked", "--message-format", "json", "--profile", profile]
    argv += ["-p", "slopvac-plugins", "--test", "it"]
    done = subprocess.run(argv, cwd=REPO, capture_output=True, text=True, check=True, timeout=1800)
    suite = json.loads(done.stdout)["rust-suites"][BINARY]
    return {name: case["filter-match"]["status"] for name, case in suite["testcases"].items()}


def membership(name: str) -> dict[str, str]:
    return {profile: listing(profile).get(name, "absent") for profile in ("nightly", "ci", "ci-pr")}


def test_the_stress_test_is_discovered_in_nightly_only() -> None:
    assert membership(STRESS) == {"nightly": "matches", "ci": "mismatch", "ci-pr": "mismatch"}


def test_the_queue_tests_run_in_ci_and_in_no_other_tier() -> None:
    _, _, queue = parts()
    names = [name for binary, name in queue_tests(queue) if binary == BINARY]
    assert names
    got = {name: membership(name) for name in names}
    want = {name: {"nightly": "mismatch", "ci": "matches", "ci-pr": "mismatch"} for name in names}
    assert got == want
