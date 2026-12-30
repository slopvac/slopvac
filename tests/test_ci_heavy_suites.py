"""scripts/ci/heavy_suites.py: each moved Rust suite passed a test in the heavy tier's JUnit."""

from __future__ import annotations

import importlib.util
import sys
from pathlib import Path

import pytest

SCRIPT = Path(__file__).resolve().parents[1] / "scripts" / "ci" / "heavy_suites.py"
SPEC = importlib.util.spec_from_file_location("heavy_suites", SCRIPT)
assert SPEC is not None and SPEC.loader is not None
suites = importlib.util.module_from_spec(SPEC)
sys.modules[SPEC.name] = suites
SPEC.loader.exec_module(suites)

# One passing test of each suite, as nextest names them, with the suite each stands for.
ONE_OF_EACH = {
    ("slopvac::it", "golden::golden::rule_examples::config_1___legacy__::profile_1___strict__"): (
        "golden"
    ),
    ("slopvac-engine::it", "accuracy::accuracy::no_rule_regressed_against_the_baseline"): (
        "accuracy"
    ),
    (
        "slopvac::it",
        "stdin::compat::preserve::invalid_utf8_names_stdin_and_the_first_bad_byte",
    ): "compat-preserve",
    ("slopvac-config::it", "conformance::conformance::invalid_configs_fail_at_the_listed_pointer"): (
        "conformance"
    ),
    ("slopvac-report::it", "snapshots_all_formats::html"): "html-snapshots",
    ("slopvac-report::it", "snapshots_all_formats::binary_html"): "html-snapshots",
    (
        "slopvac::it",
        "migration_e2e::migration_e2e::a_backup_name_with_an_invalid_byte_is_not_merged_with_a_"
        "replacement_character_name",
    ): "migration-e2e",
}
UNRELATED = ("slopvac::it", "stdin::a_flagged_comment_on_stdin_fails_the_run")


def junit_case(binary: str, name: str, child: str = "") -> str:
    inner = f"<{child}/>" if child else ""
    return f'<testcase name="{name}" classname="{binary}">{inner}</testcase>'


def report(directory: Path, cases: list[str]) -> Path:
    """A nextest JUnit report, with the setup-script suite nextest writes first."""
    directory.mkdir(parents=True, exist_ok=True)
    path = directory / "junit.xml"
    path.write_text(
        '<?xml version="1.0" encoding="UTF-8"?><testsuites name="nextest-run">'
        '<testsuite name="@setup-script:offline-update-check">'
        '<testcase name="offline-update-check" classname="@setup-script:offline-update-check"/>'
        "</testsuite>"
        f'<testsuite name="all">{"".join(cases)}</testsuite></testsuites>',
        encoding="utf-8",
    )
    return path


def all_cases(drop: str | None = None, child: str = "") -> list[str]:
    """One passing test per suite and an unrelated one. The tests of ``drop`` are left out,
    or, with ``child``, carry that element."""
    cases = [junit_case(*UNRELATED)]
    for (binary, name), suite in ONE_OF_EACH.items():
        if suite == drop and not child:
            continue
        cases.append(junit_case(binary, name, child if suite == drop else ""))
    return cases


def test_the_sample_names_one_test_of_every_suite():
    assert set(ONE_OF_EACH.values()) == set(suites.SUITES)
    assert suites.missing_suites(ONE_OF_EACH) == []


def test_reports_with_a_passed_test_of_each_suite_pass(tmp_path):
    report(tmp_path / "ci", all_cases())
    assert suites.main([str(tmp_path)]) == 0


@pytest.mark.parametrize("suite", sorted(suites.SUITES))
def test_a_suite_with_no_test_left_fails_while_the_rest_stays_green(tmp_path, capsys, suite):
    # The review's case: both HTML snapshot tests deleted, every other test still green.
    report(tmp_path / "ci", all_cases(drop=suite))
    assert suites.main([str(tmp_path)]) == 1
    assert f"no test of the {suite} suite passed" in capsys.readouterr().err


@pytest.mark.parametrize("child", ["failure", "error", "skipped"])
def test_a_test_that_did_not_pass_does_not_count(tmp_path, child):
    report(tmp_path / "ci", all_cases(drop="migration-e2e", child=child))
    assert suites.main([str(tmp_path)]) == 1


def test_a_flaky_test_that_passed_on_a_retry_counts(tmp_path):
    report(tmp_path / "ci", all_cases(drop="golden", child="flakyFailure"))
    assert suites.main([str(tmp_path)]) == 0


def test_the_html_snapshot_names_count_only_in_the_report_crate():
    tests = [(b if s != "html-snapshots" else "slopvac::it", n) for (b, n), s in ONE_OF_EACH.items()]
    assert suites.missing_suites(tests) == ["html-snapshots"]


def test_a_name_that_only_contains_the_suite_path_does_not_count():
    # The module filter allows one leading module, not any prefix.
    tests = [(b, n) for (b, n), s in ONE_OF_EACH.items() if s != "golden"]
    tests.append(("slopvac::it", "a::b::golden::case"))
    assert suites.missing_suites(tests) == ["golden"]


def test_the_partitions_reports_are_read_together(tmp_path):
    cases = all_cases()
    report(tmp_path / "junit-linux-x64-1of2" / "ci", cases[: len(cases) // 2])
    report(tmp_path / "junit-linux-x64-2of2" / "nightly", cases[len(cases) // 2 :])
    assert suites.main([str(tmp_path)]) == 0


def test_no_report_is_incomplete_not_a_pass(tmp_path):
    assert suites.main([str(tmp_path)]) == 2


def test_an_unreadable_report_is_incomplete(tmp_path):
    (tmp_path / "junit.xml").write_text("<testsuites>", encoding="utf-8")
    assert suites.main([str(tmp_path)]) == 2
