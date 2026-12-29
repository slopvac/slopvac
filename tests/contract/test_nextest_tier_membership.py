"""The real nextest membership of the `ci-pr`, `ci`, `nightly` and `perf` profiles.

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

from tests.test_nextest_tiers import PROFILES, exact_selectors, parts

REPO = Path(__file__).resolve().parents[2]
BINARY = "slopvac-plugins::it"
# The queue list holds no `slopvac-plugins::it` test since the test challenge tiering; its
# `slopvac::it` cases stand in for the queue tests.
QUEUE_BINARY = "slopvac::it"
# The run copy's stress test: only the nightly tier runs it.
STRESS = "runner_start::stress::plugins_started_at_once_reach_initialize_in_every_round"
# A timing budget test nested in its former file's module: only the `perf` profile runs it.
PERF_BUDGET = (
    "claims::perf_budget::comparing_a_long_repetitive_text_takes_linear_time::case_1_letter"
)
# The corpus goldens of the 2.x-equivalent rule set that the merge queue runs. They are named
# here and not read from the queue list, so deleting their entries there fails.
QUEUE_CORPUS_GOLDENS = (
    "golden::golden::corpus_documents::config_1___legacy__::profile_1___strict__",
    "golden::golden::corpus_documents::config_1___legacy__::profile_2___normal__",
)
# Tests of 1 s or more in the linux-x64 JUnit of pull-request runs (2.08, 2.25 and 1.68 s, mean
# of five runs) that carry no PR-justified reason: only the nightly tier runs them.
NIGHTLY_ONLY = (
    (
        "slopvac::it",
        "lint_synced_plugins::a_plugin_style_that_allows_a_word_gives_the_notice_and_core_term_casing_still_reports_it",
    ),
    (
        "slopvac::it",
        "migration_e2e::migration_e2e::preserve_keeps_the_2x_level_of_every_rule_in_each_document::case_2_directives_steering",
    ),
    ("slopvac-engine::it", "fix::fixed_text_matches_the_2x_reference"),
)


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
def listing(profile: str, binary: str = BINARY) -> dict[str, str]:
    """Each test of `binary` (`PACKAGE::TARGET`) and its `filter-match` status under `profile`."""
    package, target = binary.split("::")
    argv = ["cargo", "nextest", "list", "--locked", "--message-format", "json", "--profile", profile]
    argv += ["-p", package, "--test", target]
    done = subprocess.run(argv, cwd=REPO, capture_output=True, text=True, check=True, timeout=1800)
    suite = json.loads(done.stdout)["rust-suites"][binary]
    return {name: case["filter-match"]["status"] for name, case in suite["testcases"].items()}


def membership(
    name: str, binary: str = BINARY, profiles: tuple[str, ...] = ("nightly", "ci", "ci-pr")
) -> dict[str, str]:
    return {profile: listing(profile, binary).get(name, "absent") for profile in profiles}


@cache
def discovered() -> frozenset[tuple[str, str]]:
    """Each (binary ID, test name) that the workspace holds on this platform, in every profile."""
    argv = ["cargo", "nextest", "list", "--workspace", "--locked", "--ignore-default-filter"]
    argv += ["--message-format", "json"]
    done = subprocess.run(argv, cwd=REPO, capture_output=True, text=True, check=True, timeout=1800)
    suites = json.loads(done.stdout)["rust-suites"]
    return frozenset((binary, name) for binary, s in suites.items() for name in s["testcases"])


def test_every_exact_selector_of_the_tier_lists_names_a_discovered_test() -> None:
    """nextest takes an exact name that matches nothing without a word.

    The renamed test or rstest case then leaves its list and runs in pull requests.
    """
    selectors = {
        selector
        for profile in ("ci", "ci-pr", "nightly")
        for selector in exact_selectors(PROFILES[profile]["default-filter"])
    }
    assert len(selectors) > 700
    assert sorted(selectors - discovered()) == []


def test_the_stress_test_is_discovered_in_nightly_only() -> None:
    assert membership(STRESS) == {"nightly": "matches", "ci": "mismatch", "ci-pr": "mismatch"}


def test_the_queue_tests_run_in_ci_and_in_no_other_tier() -> None:
    _, _, queue = parts()
    names = [name for binary, name in exact_selectors(queue) if binary == QUEUE_BINARY]
    assert names
    got = {name: membership(name, QUEUE_BINARY) for name in names}
    want = {name: {"nightly": "mismatch", "ci": "matches", "ci-pr": "mismatch"} for name in names}
    assert got == want


def test_the_strict_and_normal_corpus_goldens_run_in_ci_and_in_no_other_tier() -> None:
    got = {name: membership(name, QUEUE_BINARY) for name in QUEUE_CORPUS_GOLDENS}
    want = {"nightly": "mismatch", "ci": "matches", "ci-pr": "mismatch"}
    assert got == {name: want for name in QUEUE_CORPUS_GOLDENS}


def test_a_nested_perf_budget_test_runs_in_the_perf_profile_only() -> None:
    got = membership(PERF_BUDGET, "slopvac-agents::it", ("perf", "nightly", "ci", "ci-pr"))
    assert got == {"perf": "matches", "nightly": "mismatch", "ci": "mismatch", "ci-pr": "mismatch"}


def test_the_costly_tests_run_in_nightly_and_in_no_other_tier() -> None:
    got = {name: membership(name, binary) for binary, name in NIGHTLY_ONLY}
    want = {"nightly": "matches", "ci": "mismatch", "ci-pr": "mismatch"}
    assert got == {name: want for _, name in NIGHTLY_ONLY}
