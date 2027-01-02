"""Which pytest lanes a change runs.

The routing outcomes come from the plan that scripts/ci/ci_plan.py writes for a class of changed
paths.
"""

from __future__ import annotations

import importlib.util
import re

import pytest
import yaml

from tests.test_ci_routing import LANES, ROOT, classes_of, lanes_for
from tests.workflow_files import load

SPEC = importlib.util.spec_from_file_location(
    "pytest_lanes", ROOT / "scripts/ci/pytest_lanes.py"
)
assert SPEC is not None and SPEC.loader is not None
pytest_lanes = importlib.util.module_from_spec(SPEC)
SPEC.loader.exec_module(pytest_lanes)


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


# The prek hooks that only run pytest selections the required `test-tools` lane also runs. The
# queue runs that lane on every entry (force_all), and a pull request selects it for each of
# these hooks' trigger paths, so `fast-checks` skips them instead of running the tests twice.
SKIPPED_PYTEST_HOOKS = (
    "ci-gate-routing",
    "os-surface-routing",
    "fuzz-campaign-roster",
    "release-trust-pin",
    "ci-tier-contracts",
    "codspeed-routing",
    "homebrew-smoke",
    "stable-publish-gate",
)
# A trigger path of each skipped hook that no other class sends to the tools lane.
HOOK_TRIGGER_PATHS = {
    "ci-gate-routing": "test-support/child_writer.rs",
    "codspeed-routing": "codspeed.yml",
    "homebrew-smoke": "docs/release/distribution.md",
    "stable-publish-gate": "release-please-config.json",
}


def _hooks() -> dict[str, dict[str, object]]:
    config = yaml.safe_load((ROOT / ".pre-commit-config.yaml").read_text())
    return {h["id"]: h for r in config["repos"] for h in r.get("hooks", [])}


def _prek_skip() -> list[str]:
    (prek,) = [s for s in load("test.yml")["jobs"]["fast-checks"]["steps"] if s.get("name") == "hooks: prek"]
    return prek["env"]["SKIP"].split(",")


def test_fast_checks_skips_the_pytest_hooks_the_tools_lane_runs():
    assert [hook for hook in SKIPPED_PYTEST_HOOKS if hook not in _prek_skip()] == []
    # A SKIP id that names no hook would hide a rename.
    assert [hook for hook in _prek_skip() if hook not in _hooks()] == []


@pytest.mark.parametrize("hook", SKIPPED_PYTEST_HOOKS)
def test_a_skipped_pytest_hook_selects_only_files_the_tools_lane_collects(hook):
    argv = str(_hooks()[hook]["entry"]).split()
    files = [a.split("::")[0] for a in argv[argv.index("pytest", 3) + 1 :] if a.startswith("tests/")]
    assert files, argv
    ignored = [a.removeprefix("--ignore=") for a in pytest_lanes.lane_args("tools") if a.startswith("--ignore=")]
    assert pytest_lanes.lane_args("tools")[-1] == "tests"
    assert [f for f in files if any(f == i or f.startswith(i + "/") for i in ignored)] == []


@pytest.mark.parametrize(("hook", "path"), sorted(HOOK_TRIGGER_PATHS.items()))
def test_a_skipped_hooks_trigger_path_selects_the_tools_lane_on_a_pull_request(hook, path):
    assert re.search(str(_hooks()[hook]["files"]), path), (hook, path)
    assert "test-tools" in lanes_for([path]), classes_of([path])
