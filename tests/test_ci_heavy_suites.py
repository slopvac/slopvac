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
    ("slopvac::it", "golden::golden::heavy_rule_examples::config_1___legacy__::profile_1___strict__"): (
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


def reports(root: Path, cases: list[str], skip: tuple[str, str] | None = None) -> None:
    """The four reports the heavy-suites job downloads, one per partition and profile, as
    ``<partition>/<profile>/junit.xml`` under ``root``, each holding ``cases``. ``skip`` leaves
    out that (partition, profile) report."""
    for partition in suites.PARTITIONS:
        for profile in suites.PROFILES:
            if (partition, profile) != skip:
                _ = report(root / partition / profile, cases)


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
    reports(tmp_path, all_cases())
    assert suites.main([str(tmp_path)]) == 0


@pytest.mark.parametrize("suite", sorted(suites.SUITES))
def test_a_suite_with_no_test_left_fails_while_the_rest_stays_green(tmp_path, capsys, suite):
    # The review's case: both HTML snapshot tests deleted, every other test still green.
    reports(tmp_path, all_cases(drop=suite))
    assert suites.main([str(tmp_path)]) == 1
    assert f"no test of the {suite} suite passed" in capsys.readouterr().err


@pytest.mark.parametrize("child", ["failure", "error", "skipped"])
def test_a_test_that_did_not_pass_does_not_count(tmp_path, child):
    reports(tmp_path, all_cases(drop="migration-e2e", child=child))
    assert suites.main([str(tmp_path)]) == 1


def test_a_flaky_test_that_passed_on_a_retry_counts(tmp_path):
    reports(tmp_path, all_cases(drop="golden", child="flakyFailure"))
    assert suites.main([str(tmp_path)]) == 0


def test_the_html_snapshot_names_count_only_in_the_report_crate():
    tests = [(b if s != "html-snapshots" else "slopvac::it", n) for (b, n), s in ONE_OF_EACH.items()]
    assert suites.missing_suites(tests) == ["html-snapshots"]


def test_a_name_that_only_contains_the_suite_path_does_not_count():
    # The module filter allows one leading module, not any prefix.
    tests = [(b, n) for (b, n), s in ONE_OF_EACH.items() if s != "golden"]
    tests.append(("slopvac::it", "a::b::golden::case"))
    assert suites.missing_suites(tests) == ["golden"]


@pytest.mark.parametrize("prefix", ["heavy_", "nightly_"])
def test_a_tier_prefix_on_any_name_segment_keeps_the_test_in_its_suite(prefix):
    # .config/nextest.toml picks a test's tier by a `heavy_` or `nightly_` prefix on a function
    # or module name. A test renamed that way is still the same suite's test, so heavy-suites
    # must still count it.
    for (binary, name), suite in ONE_OF_EACH.items():
        segments = name.split("::")
        for index in range(len(segments)):
            renamed = "::".join(
                prefix + segment if n == index else segment for n, segment in enumerate(segments)
            )
            others = [(b, n) for (b, n), s in ONE_OF_EACH.items() if s != suite]
            assert suites.missing_suites([*others, (binary, renamed)]) == [], renamed


def test_the_four_reports_are_read_together(tmp_path):
    cases = all_cases()
    paths = [(p, q) for p in suites.PARTITIONS for q in suites.PROFILES]
    for n, (partition, profile) in enumerate(paths):
        report(tmp_path / partition / profile, cases[n :: len(paths)])
    assert suites.main([str(tmp_path)]) == 0


@pytest.mark.parametrize("partition", suites.PARTITIONS)
@pytest.mark.parametrize("profile", suites.PROFILES)
def test_a_missing_report_fails_though_the_others_pass_every_suite(
    tmp_path, capsys, partition, profile
):
    # Each partition uploads both profiles' reports in one artifact, so a downloaded artifact
    # can still lack one. The other three hold a passed test of every suite.
    reports(tmp_path, all_cases(), skip=(partition, profile))
    assert suites.main([str(tmp_path)]) == 2
    assert f"{partition}/{profile}/junit.xml" in capsys.readouterr().err


def test_no_report_is_incomplete_not_a_pass(tmp_path):
    assert suites.main([str(tmp_path)]) == 2


def test_an_unreadable_report_is_incomplete(tmp_path):
    reports(tmp_path, all_cases())
    path = tmp_path / suites.PARTITIONS[-1] / suites.PROFILES[-1] / "junit.xml"
    path.write_text("<testsuites>", encoding="utf-8")
    assert suites.main([str(tmp_path)]) == 2
