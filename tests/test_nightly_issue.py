"""The tracking issue of a failed nightly lists the jobs that failed."""

from __future__ import annotations

import importlib.util
import sys
from pathlib import Path

SCRIPT = Path(__file__).resolve().parents[1] / "scripts" / "ci" / "nightly_issue.py"
SPEC = importlib.util.spec_from_file_location("nightly_issue", SCRIPT)
assert SPEC is not None and SPEC.loader is not None
issue = importlib.util.module_from_spec(SPEC)
sys.modules[SPEC.name] = issue
SPEC.loader.exec_module(issue)


def test_failed_and_cancelled_jobs_count_and_skipped_ones_do_not():
    needs = {
        "heavy": {"result": "failure"},
        "codeql": {"result": "cancelled"},
        "since": {"result": "success"},
        "plugins-check": {"result": "skipped"},
    }
    assert issue.failing_jobs(needs) == ["codeql", "heavy"]


def test_an_all_green_run_has_no_failing_job():
    assert issue.failing_jobs({"heavy": {"result": "success"}}) == []


def test_the_report_names_the_run_and_each_failing_job():
    body = issue.report(["heavy"], "https://example/run/1", "abc")
    assert "https://example/run/1" in body and "- `heavy`" in body
