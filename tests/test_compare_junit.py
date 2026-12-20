"""compare_junit.py compares node IDs and outcomes, which a collection total cannot."""

from __future__ import annotations

import subprocess
import sys
from pathlib import Path

ROOT = Path(__file__).resolve().parents[1]
SCRIPT = ROOT / "scripts" / "ci" / "compare_junit.py"

FAIL = '<failure message="x"/>'
SKIP = '<skipped message="x"/>'


def report(tmp_path: Path, name: str, cases: dict[str, str]) -> Path:
    body = "".join(
        f'<testcase classname="tests.test_a" name="{n}">{o}</testcase>'
        for n, o in cases.items()
    )
    path = tmp_path / name
    path.write_text(
        f'<testsuites><testsuite name="pytest">{body}</testsuite></testsuites>'
    )
    return path


def run(*paths: Path) -> subprocess.CompletedProcess[str]:
    return subprocess.run(
        [sys.executable, str(SCRIPT), *map(str, paths)],
        capture_output=True,
        text=True,
        check=False,
    )


def test_the_same_node_ids_and_outcomes_match(tmp_path):
    cases = {"test_one": "", "test_two": FAIL, "test_three": SKIP}
    result = run(
        report(tmp_path, "a.xml", cases),
        report(tmp_path, "b.xml", dict(reversed(cases.items()))),
    )
    assert result.returncode == 0, result.stdout
    assert "same: 3 test cases" in result.stdout


def test_a_dropped_test_offset_by_an_added_one_differs_with_the_same_total(tmp_path):
    a = report(tmp_path, "a.xml", {"test_one": "", "test_two": ""})
    b = report(tmp_path, "b.xml", {"test_one": "", "test_other": ""})
    result = run(a, b)
    assert result.returncode == 1
    assert "baseline only: tests.test_a::test_two" in result.stdout
    assert "candidate only: tests.test_a::test_other" in result.stdout


def test_swapped_outcomes_differ_with_the_same_totals(tmp_path):
    a = report(tmp_path, "a.xml", {"test_one": "", "test_two": FAIL})
    b = report(tmp_path, "b.xml", {"test_one": FAIL, "test_two": ""})
    result = run(a, b)
    assert result.returncode == 1
    assert "test_one [passed]" in result.stdout
    assert "candidate: failed" in result.stdout


def test_a_skip_counts_as_an_outcome(tmp_path):
    a = report(tmp_path, "a.xml", {"test_one": ""})
    b = report(tmp_path, "b.xml", {"test_one": SKIP})
    assert run(a, b).returncode == 1


def test_an_unreadable_or_empty_report_is_incomplete_not_a_match(tmp_path):
    good = report(tmp_path, "a.xml", {"test_one": ""})
    empty = tmp_path / "empty.xml"
    empty.write_text("<testsuites/>")
    assert run(good, empty).returncode == 2
    assert run(good, tmp_path / "missing.xml").returncode == 2
    assert run(good).returncode == 2


def test_an_xfail_and_a_skip_of_the_same_test_differ(tmp_path):
    xfail = '<skipped type="pytest.xfail" message="x"/>'
    skip = '<skipped type="pytest.skip" message="x"/>'
    result = run(
        report(tmp_path, "a.xml", {"test_one": xfail}),
        report(tmp_path, "b.xml", {"test_one": skip}),
    )
    assert result.returncode == 1, result.stdout
    assert "[xfailed]" in result.stdout and "[skipped]" in result.stdout


def test_two_files_with_the_same_classname_differ(tmp_path):
    def one(name: str, file: str) -> Path:
        path = tmp_path / name
        path.write_text(
            '<testsuites><testsuite name="pytest">'
            f'<testcase file="{file}" classname="tests.foo.test_bar" name="test_example"/>'
            "</testsuite></testsuites>"
        )
        return path

    result = run(
        one("a.xml", "tests/foo/test_bar.py"), one("b.xml", "tests/foo.test_bar.py")
    )
    assert result.returncode == 1, result.stdout
    assert "tests/foo/test_bar.py::tests.foo.test_bar::test_example" in result.stdout
