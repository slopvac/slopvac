"""Which pytest lanes a change runs.

The routing outcomes come from the plan that scripts/ci/ci_plan.py writes for a class of changed
paths.
"""

from __future__ import annotations

import pytest

from tests.test_ci_routing import LANES


def test_a_code_change_that_no_lane_claims_runs_every_lane():
    # The plan sees `code` and no lane class: an unknown change.
    from tests.test_ci_routing import selected_lanes

    assert selected_lanes({"code"}) == LANES


def test_a_claimed_code_change_does_not_widen():
    from tests.test_ci_routing import selected_lanes

    assert selected_lanes({"code", "py-sdk"}) == {"test-sdk"}


@pytest.mark.parametrize("event", ["merge_group", "workflow_dispatch", "schedule"])
def test_the_queue_the_dispatch_and_the_schedule_run_every_lane(event):
    from tests.test_ci_routing import selected_lanes

    assert selected_lanes({"force_all"}, event) == LANES
