"""The weekly nightly run tests the whole suite on every heavy leg (slopvac-8l4.23.177.106).

The real expressions of nightly.yml run through tests.workflow_expr, so swapping the scope
branches or dropping the weekly run's bypass of the unchanged-main skip fails here.
"""

from __future__ import annotations

import pytest

from tests.workflow_expr import evaluate, render, value
from tests.workflow_files import load

NIGHTLY = load("nightly.yml")
CRONS = [entry["cron"] for entry in NIGHTLY["on"]["schedule"]]
WEEKLY = [cron for cron in CRONS if cron.split()[4].isdigit()]
DAILY = [cron for cron in CRONS if cron not in WEEKLY]


def test_monday_runs_once_and_every_other_day_runs_the_daily_schedule() -> None:
    assert (WEEKLY, DAILY) == (["41 3 * * 1"], ["41 3 * * 0,2-6"])
    # The same hour, so Monday's run replaces the daily one instead of adding a second run.
    assert WEEKLY[0].split()[:2] == DAILY[0].split()[:2]


@pytest.mark.parametrize(
    ("event", "schedule", "changed", "runs", "scope", "title"),
    [
        ("schedule", "41 3 * * 1", "true", True, "full", "Nightly (full suite)"),
        ("schedule", "41 3 * * 1", "false", True, "full", "Nightly (full suite)"),
        ("schedule", "41 3 * * 0,2-6", "true", True, "surface", "Nightly"),
        ("schedule", "41 3 * * 0,2-6", "false", False, "surface", "Nightly"),
        ("workflow_dispatch", None, "false", True, "surface", "Nightly"),
    ],
    ids=["weekly", "weekly-unchanged-main", "daily", "daily-unchanged-main", "dispatch"],
)
def test_the_weekly_schedule_alone_runs_the_full_scope(
    event: str, schedule: str | None, changed: str, runs: bool, scope: str, title: str
) -> None:
    context = {
        "github.event_name": event,
        "github.event.schedule": schedule,
        "needs.since.outputs.changed": changed,
    }
    heavy = NIGHTLY["jobs"]["heavy"]
    issue_env = NIGHTLY["jobs"]["nightly-issue"]["steps"][-1]["env"]
    assert {
        "runs": evaluate(heavy["if"], context),
        "scope": value(heavy["with"]["scope"], context),
        "issue scope": value(issue_env["NIGHTLY_SCOPE"], context),
        "title": render(NIGHTLY["run-name"], context),
    } == {"runs": runs, "scope": scope, "issue scope": scope, "title": title}
