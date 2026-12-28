"""Each trusted nextest selector of the release gate lists the tests it exists to run.

Three crates link their integration tests into one `it` binary, so a test there is named after
its former file first (`stdin::compat::preserve::...`). Each case below runs `cargo nextest list`
with the exact filterset of `TRUSTED_COMMANDS` and checks that it selects a named test that
moved into an `it` binary, and, where one exists, a test of a crate that kept its own binaries.
A filterset that still matched only the old names would pass `--no-tests=fail` on the untouched
crates' tests alone, so the moved tests would drop out of the gate unseen.
"""

from __future__ import annotations

import importlib.util
import json
import os
import shutil
import subprocess
import sys
from pathlib import Path

import pytest

REPO = Path(__file__).resolve().parents[2]

SPEC = importlib.util.spec_from_file_location("release_gate", REPO / "scripts/release_gate.py")
assert SPEC is not None and SPEC.loader is not None
gate = importlib.util.module_from_spec(SPEC)
sys.modules[SPEC.name] = gate
SPEC.loader.exec_module(gate)


def _has_nextest() -> bool:
    if not shutil.which("cargo"):
        return False
    done = subprocess.run(
        ["cargo", "nextest", "--version"], capture_output=True, text=True, check=False
    )
    return done.returncode == 0


needs_nextest = pytest.mark.skipif(
    not _has_nextest() and not os.environ.get("SLOPVAC_REQUIRE_NEXTEST"),
    reason="cargo-nextest is not installed (CI sets SLOPVAC_REQUIRE_NEXTEST)",
)

# Per gate item: the packages to list, the tests it must select and tests it must not.
CASES = {
    "compat-preserve": (
        ["slopvac"],
        [("slopvac::it", "stdin::compat::preserve::invalid_utf8_names_stdin_and_the_first_bad_byte")],
        [("slopvac::it", "stdin::a_flagged_comment_on_stdin_fails_the_run")],
    ),
    "conformance": (
        ["slopvac", "slopvac-config"],
        [
            (
                "slopvac::it",
                "conformance_log_paths::conformance::"
                "log_records_label_a_path_relative_to_the_root_or_as_external",
            ),
            ("slopvac-config::it", "conformance::conformance::invalid_configs_fail_at_the_listed_pointer"),
        ],
        [],
    ),
    "golden": (
        ["slopvac"],
        [("slopvac::it", "golden::golden::rule_examples::config_1___legacy__::profile_1___strict__")],
        [],
    ),
    "accuracy": (
        ["slopvac-engine"],
        [("slopvac-engine::it", "accuracy::accuracy::an_untracked_rule_file_is_not_loaded")],
        [],
    ),
    "migration-e2e": (
        ["slopvac"],
        [
            (
                "slopvac::it",
                "migration_e2e::migration_e2e::"
                "a_backup_name_with_an_invalid_byte_is_not_merged_with_a_replacement_character_name",
            )
        ],
        [],
    ),
    "perf-budgets": (
        ["slopvac", "slopvac-agents"],
        [
            ("slopvac::it", "perf_budget::perf_budget::markdown_lint_cost_grows_linearly_with_the_input"),
            (
                "slopvac-agents::it",
                "claims::perf_budget::comparing_a_long_repetitive_text_takes_linear_time::case_1_letter",
            ),
        ],
        [],
    ),
}


def _selected(packages: list[str], expression: str) -> set[tuple[str, str]]:
    argv = ["cargo", "nextest", "list", "--locked", "--message-format", "json"]
    for package in packages:
        argv += ["-p", package]
    done = subprocess.run(
        [*argv, "-E", expression], cwd=REPO, capture_output=True, text=True, check=True, timeout=1800
    )
    suites = json.loads(done.stdout)["rust-suites"]
    return {
        (binary, name)
        for binary, suite in suites.items()
        for name, case in suite["testcases"].items()
        if case["filter-match"]["status"] == "matches"
    }


def test_every_module_selector_of_the_gate_has_a_case() -> None:
    module_items = {
        key for key, argv in gate.TRUSTED_COMMANDS.items() if "([a-z0-9_]+::)?" in argv[-1]
    }
    assert module_items == set(CASES)


@needs_nextest
@pytest.mark.parametrize("item", sorted(CASES))
def test_the_trusted_selector_lists_the_moved_tests(item: str) -> None:
    packages, wanted, unwanted = CASES[item]
    argv = gate.TRUSTED_COMMANDS[item]
    assert argv[-2] == "-E"
    selected = _selected(packages, argv[-1])
    assert set(wanted) <= selected, sorted(set(wanted) - selected)
    assert not set(unwanted) & selected
