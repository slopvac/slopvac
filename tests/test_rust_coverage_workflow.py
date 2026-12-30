"""The nightly coverage report merges two nextest profiles.

`ci` leaves out the `nightly_` tests (.config/nextest.toml), so a coverage job that collects
one profile twice publishes an LCOV report without them.
"""

from __future__ import annotations

import shlex

from tests.workflow_files import load


def test_coverage_collects_the_ci_and_nightly_profiles_before_the_lcov_report() -> None:
    steps = load("rust-coverage.yml")["jobs"]["coverage"]["steps"]
    commands = [shlex.split(step.get("run", "")) for step in steps]
    collected = {
        index: argv[argv.index("--profile") + 1]
        for index, argv in enumerate(commands)
        if argv[:3] == ["cargo", "llvm-cov", "nextest"] and "--no-report" in argv
    }
    lcov = [
        index
        for index, argv in enumerate(commands)
        if argv[:3] == ["cargo", "llvm-cov", "report"] and "--lcov" in argv
    ]
    assert sorted(collected.values()) == ["ci", "nightly"]
    assert len(lcov) == 1 and max(collected) < lcov[0]
