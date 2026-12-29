"""The weekly nightly run tests the whole suite on every heavy leg (slopvac-8l4.23.177.106)."""

from __future__ import annotations

from tests.workflow_files import load

NIGHTLY = load("nightly.yml")


def test_the_weekly_schedule_is_the_one_that_passes_full_scope() -> None:
    crons = [entry["cron"] for entry in NIGHTLY["on"]["schedule"]]
    weekly = [cron for cron in crons if cron.split()[4] != "*"]
    assert len(weekly) == 1
    heavy = NIGHTLY["jobs"]["heavy"]
    assert f"github.event.schedule == '{weekly[0]}'" in heavy["with"]["scope"]
    assert "'full'" in heavy["with"]["scope"]
    # A weekly run is not skipped because main did not move.
    assert f"github.event.schedule == '{weekly[0]}'" in heavy["if"]
