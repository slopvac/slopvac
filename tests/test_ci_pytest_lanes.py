"""Which pytest lanes a change runs.

The routing outcomes come from the plan that scripts/ci/ci_plan.py writes for a class of changed
paths.
"""

from __future__ import annotations

import importlib.util
import subprocess

import pytest

from tests.test_ci_routing import LANES, ROOT, classes_of

SPEC = importlib.util.spec_from_file_location(
    "pytest_lanes", ROOT / "scripts/ci/pytest_lanes.py"
)
assert SPEC is not None and SPEC.loader is not None
pytest_lanes = importlib.util.module_from_spec(SPEC)
SPEC.loader.exec_module(pytest_lanes)

def tracked(*patterns: str) -> list[str]:
    out = subprocess.run(
        ["git", "ls-files", "-z", "--", *patterns],
        cwd=ROOT,
        capture_output=True,
        text=True,
        check=True,
    ).stdout
    return [path for path in out.split("\0") if path and (ROOT / path).exists()]


def collects(args: list[str], path: str) -> bool:
    """Whether pytest called with `args` collects the test file `path`."""
    roots = [a for a in args if not a.startswith("--")]
    ignored = [a.removeprefix("--ignore=") for a in args if a.startswith("--ignore=")]

    def under(base: str) -> bool:
        return path == base or path.startswith(base + "/")

    return any(under(r) for r in roots) and not any(under(i) for i in ignored)


TEST_FILES = [
    path
    for path in tracked(
        ":(glob)tests/**/test_*.py", ":(glob)packages/slopvac-plugin/tests/**/test_*.py"
    )
    if not path.startswith("tests/docs/")
]


# --- routing outcomes ---------------------------------------------------------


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


def test_the_workflow_roots_of_the_full_run_are_the_union_of_the_lanes():
    for path in TEST_FILES:
        assert collects(pytest_lanes.lane_args("full"), path)
    assert classes_of(["tests/contract/x.py"]) >= {"py-contracts"}
