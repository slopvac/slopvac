"""The pytest lanes cover every test file once, and each change reaches the lanes it needs.

The roots of each lane come from scripts/ci/pytest_lanes.py. The routing outcomes come from
the plan that scripts/ci/ci_plan.py writes for a class of changed paths.
"""

from __future__ import annotations

import importlib.util
import re
import subprocess

import pytest

from tests.test_ci_routing import LANES, ROOT, classes_of

SPEC = importlib.util.spec_from_file_location(
    "pytest_lanes", ROOT / "scripts/ci/pytest_lanes.py"
)
assert SPEC is not None and SPEC.loader is not None
pytest_lanes = importlib.util.module_from_spec(SPEC)
SPEC.loader.exec_module(pytest_lanes)

LANE_OF_JOB = {"test-sdk": "sdk", "test-tools": "tools", "test-contracts": "contracts"}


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


@pytest.mark.parametrize("path", TEST_FILES)
def test_every_test_file_is_in_exactly_one_lane(path):
    lanes = [
        lane
        for lane in LANE_OF_JOB.values()
        if collects(pytest_lanes.lane_args(lane), path)
    ]
    assert len(lanes) == 1, f"{path} is in lanes {lanes}"
    assert collects(pytest_lanes.lane_args("full"), path)


def test_the_listed_binary_backed_files_exist():
    assert all((ROOT / path).is_file() for path in pytest_lanes.CONTRACT_FILES)


def test_the_compat_action_tests_run_in_the_binary_lane():
    # They request the `slopvac_binary` fixture, which fails in the tools lane.
    path = "tests/test_compat_action.py"
    assert collects(pytest_lanes.lane_args("contracts"), path)
    assert not collects(pytest_lanes.lane_args("tools"), path)


def test_the_docs_tests_stay_with_the_docs_site_job():
    assert not any(
        collects(pytest_lanes.lane_args(lane), "tests/docs/test_x.py")
        for lane in pytest_lanes.LANES
    )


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


def test_the_file_list_sees_root_level_and_sdk_tests():
    assert "tests/test_ci_pytest_lanes.py" in TEST_FILES
    assert any(p.startswith("packages/slopvac-plugin/tests/") for p in TEST_FILES)
    # A root-level file listed in two lanes must be caught.
    both = [pytest_lanes.lane_args("tools"), pytest_lanes.lane_args("contracts")]
    assert sum(collects(a, "tests/contract/test_x.py") for a in both) == 1


def test_the_uv_workspace_and_lock_hold_no_2x_package():
    """The 2.x `slopvac` package is gone, so no lane's `uv sync` can install it."""
    import tomllib

    project = tomllib.loads((ROOT / "pyproject.toml").read_text(encoding="utf-8"))
    assert project["tool"]["uv"]["workspace"]["members"] == ["packages/slopvac-plugin"]
    lock = tomllib.loads((ROOT / "uv.lock").read_text(encoding="utf-8"))
    names = {package["name"] for package in lock["package"]}
    assert "slopvac" not in names
    dependencies = {
        dep["name"]
        for package in lock["package"]
        for key in ("dependencies", "dev-dependencies", "optional-dependencies")
        for group in (
            [package.get(key, [])]
            if key == "dependencies"
            else package.get(key, {}).values()
        )
        for dep in group
    }
    assert "slopvac" not in dependencies


def test_the_dev_extra_locks_the_regex_module_the_word_class_generator_imports():
    """`scripts/generated.py` runs generate_word_class.py, which imports `regex`.

    The 2.x package used to pull it in; without it in the dev extra, the generated check
    fails in a clean `uv sync --extra dev` environment.
    """
    import tomllib

    generator = ROOT / "crates/slopvac-text/tests/fixtures/generate_word_class.py"
    assert re.search(r"^import regex$", generator.read_text(encoding="utf-8"), re.MULTILINE)
    lock = tomllib.loads((ROOT / "uv.lock").read_text(encoding="utf-8"))
    packages = {package["name"]: package for package in lock["package"]}
    dev = {dep["name"] for dep in packages["slopvac-workspace"]["optional-dependencies"]["dev"]}
    assert "regex" in dev, sorted(dev)
