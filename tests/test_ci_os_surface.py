"""The OS-surface legs: what each platform leg tests and when a change runs it.

scripts/ci/os_surface.py holds the units and the routing; test.yml's `rust-os` job and
heavy.yml's surface rows read it. These tests run its `plan` step as the `changes` job
does and check the units against the workspace.
"""

from __future__ import annotations

import functools
import importlib.util
import json
import os
import re
import subprocess
import sys
import tempfile
from pathlib import Path
from typing import Any

import pytest
import yaml

from tests.ci_plan_runner import run_plan_outputs
from tests.workflow_expr import evaluate as evaluate_expr

ROOT = Path(__file__).resolve().parents[1]
SCRIPT = ROOT / "scripts" / "ci" / "os_surface.py"
WORKFLOWS = ROOT / ".github" / "workflows"


def load_script():
    spec = importlib.util.spec_from_file_location("os_surface", SCRIPT)
    assert spec is not None and spec.loader is not None
    module = importlib.util.module_from_spec(spec)
    sys.modules["os_surface"] = module
    spec.loader.exec_module(module)
    return module


SURFACE = load_script()


@functools.cache
def workflow(name: str) -> dict[str, Any]:
    return yaml.safe_load((WORKFLOWS / name).read_text())


def run_plan(environ: dict[str, str]) -> dict[str, str]:
    """The raw `name=value` lines the `plan` step writes, keys kept."""
    with tempfile.TemporaryDirectory() as where:
        out = Path(where) / "github-output"
        out.write_text("")
        assert SURFACE.plan({**environ, "GITHUB_OUTPUT": str(out)}) == 0
        pairs = [line.split("=", 1) for line in out.read_text().splitlines()]
    return {k: v for k, v in pairs}


def leg_names(raw: dict[str, str]) -> dict[str, list[str]]:
    return {k: [row["name"] for row in json.loads(v)] for k, v in raw.items()}


def plan_outputs(event: str, files: list[str] | str) -> dict[str, list[str]]:
    """The leg names under each output the `plan` step writes, keys kept apart."""
    text = files if isinstance(files, str) else json.dumps(files)
    return leg_names(run_plan({"EVENT_NAME": event, "CHANGED_FILES": text}))


def planned(event: str, files: list[str] | str) -> list[str]:
    """Every leg `plan` runs for `event` and `files`, blocking or not.

    Each leg must sit under the output of the job that runs it: macOS under the
    report-only output, every other leg under the blocking one.
    """
    out = plan_outputs(event, files)
    assert set(out) == {"os_legs", "os_legs_report_only"}
    assert all(n != "macos-arm64" for n in out["os_legs"])
    assert all(n == "macos-arm64" for n in out["os_legs_report_only"])
    return [*out["os_legs"], *out["os_legs_report_only"]]


LINUX = ["linux-arm64", "linux-x64-musl"]
QUEUE = [*LINUX, "linux-arm64-musl", "macos-arm64"]
MUSL_ARM = ["linux-arm64-musl"]


@pytest.mark.parametrize(
    ("files", "legs"),
    [
        (["docs/testing-rust.md", "README.md"], []),
        (["crates/slopvac-text/src/lib.rs"], []),
        (["crates/slopvac-plugins/src/launch.rs"], ["linux-x64-musl"]),
        (["crates/slopvac-comments/src/lib.rs"], ["linux-arm64"]),
        (["crates/slopvac-pcre2/src/lib.rs"], LINUX),
        # The regex parity units run the engine end to end through slopvac and slopvac-rules.
        (["crates/slopvac-engine/src/lib.rs"], LINUX),
        # linux-arm64-musl runs in the merge queue only.
        # macOS-only units run nothing on a pull request.
        (["crates/slopvac-fs/src/acl.rs"], []),
        (["Cargo.lock"], LINUX),
        (["rust-toolchain.toml"], LINUX),
        ([".github/workflows/heavy.yml"], LINUX),
        # A path no unit or exclusion classifies widens to every leg the event allows.
        (["crates/new-crate/src/lib.rs"], LINUX),
        # Known inputs of the selected tests, classified explicitly.
        (["docs/contract/compat/removed-rules.toml"], LINUX),
        (["tests/fixtures/rules-2x/x.yml"], LINUX),
        (["crates/slopvac-agents/src/lib.rs"], []),
        (["scripts/ci/os_surface.py"], LINUX),
        # The SDK tests of slopvac-plugins build this crate (the Python setup step).
        (["crates/slopvac-plugin-py/src/lib.rs"], ["linux-x64-musl"]),
        (["newtree/file.txt"], LINUX),
    ],
)
def test_a_pull_request_runs_the_linux_legs_whose_surface_it_touches(files, legs):
    assert planned("pull_request", files) == legs


@pytest.mark.parametrize(
    ("files", "legs"),
    [
        (["docs/testing-rust.md"], []),
        (["crates/slopvac-fs/src/acl.rs"], ["macos-arm64"]),
        (
            ["crates/slopvac-plugins/src/launch.rs"],
            ["linux-x64-musl", "linux-arm64-musl", "macos-arm64"],
        ),
        (["crates/slopvac-agents/src/setup.rs"], ["macos-arm64"]),
        (["crates/slopvac-comments/src/lib.rs"], ["linux-arm64", "linux-arm64-musl"]),
        (["crates/slopvac-pcre2/src/lib.rs"], QUEUE),
        (["crates/slopvac-engine/src/lib.rs"], QUEUE),
        (["docs/contract/compat/removed-rules.toml"], [*LINUX, *MUSL_ARM]),
        (["tests/fixtures/rules-2x/x.yml"], [*LINUX, *MUSL_ARM]),
        (
            ["crates/slopvac-plugin-py/src/lib.rs"],
            ["linux-x64-musl", "linux-arm64-musl", "macos-arm64"],
        ),
        (["crates/new-crate/src/lib.rs"], QUEUE),
        (["Cargo.lock"], QUEUE),
        (["newtree/file.txt"], QUEUE),
    ],
)
def test_a_merge_group_runs_every_leg_whose_surface_it_touches(files, legs):
    assert planned("merge_group", files) == legs


@pytest.mark.parametrize("files", ["", "not json", '{"a": 1}'])
def test_an_unreadable_file_list_runs_every_leg_the_event_allows(files):
    assert planned("pull_request", files) == LINUX
    assert planned("merge_group", files) == QUEUE


@pytest.mark.parametrize("event", ["push", "schedule", "workflow_dispatch"])
def test_the_other_events_run_no_leg_in_test_yml(event):
    # nightly.yml and publish-pypi.yml run every leg through heavy.yml.
    assert planned(event, ["Cargo.lock"]) == []


def test_the_rust_os_matrix_rows_are_the_legs_runners_and_targets():
    job = workflow("test.yml")["jobs"]["rust-os"]
    assert (
        job["strategy"]["matrix"]["include"]
        == "${{ fromJSON(needs.changes.outputs.os_legs) }}"
    )
    rows = [SURFACE.matrix_row(leg) for leg in SURFACE.LEGS.values()]
    assert {r["name"]: (r["os"], r.get("target")) for r in rows} == {
        "linux-arm64": ("ubuntu-24.04-arm", None),
        "linux-x64-musl": ("ubuntu-latest", "x86_64-unknown-linux-musl"),
        "linux-arm64-musl": ("ubuntu-24.04-arm", "aarch64-unknown-linux-musl"),
        "macos-arm64": ("macos-latest", None),
    }


def test_every_surface_leg_of_heavy_yml_is_a_leg_with_its_runner_and_target():
    rows = workflow("heavy.yml")["jobs"]["rust"]["strategy"]["matrix"]["include"]
    surface = {
        r["name"]: (r["os"], r.get("target", "")) for r in rows if r.get("surface")
    }
    assert surface == {
        leg.name: (leg.runner, leg.target) for leg in SURFACE.LEGS.values()
    }
    # The full linux-x64 suite stays on the nightly run.
    assert [r for r in rows if r["name"] == "linux-x64" and "surface" not in r]


# The native target of each heavy.yml row that names none.
NATIVE_TARGETS = {
    "linux-x64": "x86_64-unknown-linux-gnu",
    "linux-arm64": "aarch64-unknown-linux-gnu",
    "macos-arm64": "aarch64-apple-darwin",
}


def heavy_targets() -> set[str]:
    rows = workflow("heavy.yml")["jobs"]["rust"]["strategy"]["matrix"]["include"]
    return {r.get("target") or NATIVE_TARGETS[r["name"]] for r in rows}


def published_targets() -> set[str]:
    """Every target publish-pypi.yml archives or wheels.yml builds, from their matrices."""
    found = set()
    archive = workflow("publish-pypi.yml")["jobs"]["archives"]
    found |= {row["target"] for row in archive["strategy"]["matrix"]["include"]}
    text = (WORKFLOWS / "wheels.yml").read_text()
    found |= set(re.findall(r'"target":"([a-z0-9_-]+)"', text))
    return found


def test_a_release_candidate_runs_the_whole_suite_on_every_published_target():
    heavy = workflow("publish-pypi.yml")["jobs"]["heavy"]
    assert heavy["with"]["scope"] == "full"
    # The daily run keeps the surface; the Monday run and a `scope: full` dispatch run it all.
    assert workflow("nightly.yml")["jobs"]["heavy"]["with"] == {
        "scope": "${{ (github.event.schedule == '41 3 * * 1' || inputs.scope == 'full') && 'full' || 'surface' }}"
    }
    published = published_targets()
    assert published, "no publication matrix found"
    assert published - heavy_targets() == set()


def test_the_macos_leg_never_runs_on_a_pull_request():
    assert not SURFACE.LEGS["macos-arm64"].on_pull_request
    assert not SURFACE.LEGS["linux-arm64-musl"].on_pull_request


def test_the_rust_os_job_limit_is_stated_as_an_execution_limit_only():
    job = workflow("test.yml")["jobs"]["rust-os"]
    assert job["timeout-minutes"] == 25
    text = (WORKFLOWS / "test.yml").read_text()
    comment = text[text.index("  rust-os:") - 0 : text.index("timeout-minutes: 25")]
    assert "does not bound" in comment or "not count" in comment
    assert "14.36" in comment


# Functions, not module constants: the os-surface-routing pre-commit hook imports this module for
# its routing matrices and must run without cargo.
@functools.cache
def packages() -> dict[str, dict[str, Any]]:
    """The workspace packages of cargo metadata, by name."""
    proc = subprocess.run(
        ["cargo", "metadata", "--no-deps", "--format-version", "1", "--locked"],
        cwd=ROOT,
        check=True,
        capture_output=True,
        text=True,
    )
    return {pkg["name"]: pkg for pkg in json.loads(proc.stdout)["packages"]}


@functools.cache
def crate_dirs() -> dict[str, Path]:
    """The directory of each package under crates/, by name."""
    return {
        name: Path(pkg["manifest_path"]).parent
        for name, pkg in packages().items()
        if Path(pkg["manifest_path"]).parent.parent == ROOT / "crates"
    }


UNITS = sorted(
    {
        (unit.package, target)
        for leg in SURFACE.LEGS.values()
        for unit in leg.units
        for target in unit.targets
    }
)


@pytest.mark.parametrize(("package", "target"), UNITS)
def test_every_named_target_exists_in_its_package(package, target):
    kinds = {
        k for t in packages()[package]["targets"] if t["name"] == target for k in t["kind"]
    }
    if target == "lib":
        kinds = {k for t in packages()[package]["targets"] for k in t["kind"]}
        assert kinds & {"lib", "rlib", "cdylib"}
    elif package in SURFACE.CONSOLIDATED:
        # A consolidated crate holds the file as a module of its one `it` binary.
        tests = crate_dirs()[package] / "tests" / "it"
        assert (tests / f"{target}.rs").is_file() or (tests / target / "mod.rs").is_file()
    else:
        assert "test" in kinds


def test_every_unit_is_a_workspace_crate_in_its_own_directory():
    for leg in SURFACE.LEGS.values():
        for name in SURFACE.packages(leg):
            assert f"crates/{crate_dirs()[name].name}/" in SURFACE.surface_dirs(leg)


TARGET_CFG = re.compile(r"target_(?:os|env|arch|vendor)\s*=")


def test_every_crate_with_target_specific_code_is_in_a_leg_or_listed_as_not_surface():
    tested = {name for leg in SURFACE.LEGS.values() for name in SURFACE.packages(leg)}
    specific = {
        name
        for name, directory in crate_dirs().items()
        if any(
            TARGET_CFG.search(p.read_text()) for p in (directory / "src").rglob("*.rs")
        )
    }
    assert specific - tested == set(SURFACE.NOT_OS_SURFACE)


def test_every_workspace_crate_is_tested_by_a_leg_or_classified_as_other():
    tested = {name for leg in SURFACE.LEGS.values() for name in SURFACE.packages(leg)}
    assert set(crate_dirs()) - tested == set(SURFACE.OTHER_CRATES)


# What each leg tests, independently of the others: dropping one unit of one leg fails here
# even when another leg keeps the package.
EXPECTED_PACKAGES = {
    "linux-arm64": [
        "slopvac-pcre2",
        "slopvac-comments",
        "slopvac",
        "slopvac-rules",
    ],
    "linux-x64-musl": [
        "slopvac-plugins",
        "slopvac-pcre2",
        "slopvac",
        "slopvac-rules",
        "slopvac-update",
    ],
    "linux-arm64-musl": [
        "slopvac-pcre2",
        "slopvac-comments",
        "slopvac",
        "slopvac-rules",
        "slopvac-plugins",
        "slopvac-update",
    ],
    "macos-arm64": [
        "slopvac-plugins",
        "slopvac-fs",
        "slopvac-engine",
        "slopvac-update",
        "slopvac-pcre2",
        "slopvac-migrate",
        "slopvac",
        "slopvac-agents",
    ],
}


@pytest.mark.parametrize("name", sorted(EXPECTED_PACKAGES))
def test_each_leg_tests_exactly_its_expected_packages(name):
    assert sorted(SURFACE.packages(SURFACE.LEGS[name])) == sorted(EXPECTED_PACKAGES[name])


def test_the_macos_surface_has_the_deep_project_setup_safety_test():
    # Asserted on MACOS itself, not through LEGS: macOS has its own path limit and symlink
    # resolution (crates/slopvac-agents/tests/it/setup_safety.rs, in_deep_project).
    units = [u for u in SURFACE.MACOS if u.package == "slopvac-agents"]
    assert [u.targets for u in units] == [("setup_safety",)]
    prefix = "a_deep_project_with_a_short_root_"
    assert units[0].tests == f"test({prefix})"
    source = (ROOT / "crates/slopvac-agents/tests/it/setup_safety.rs").read_text()
    # The filter selects the outside-peer test and the looping-peer regression, and no other.
    assert sorted(re.findall(rf"fn ({prefix}\w+)\(", source)) == [
        "a_deep_project_with_a_short_root_removes_with_a_looping_peer",
        "a_deep_project_with_a_short_root_still_removes_with_an_outside_peer",
    ]


def parse_selection(args: list[str]) -> tuple[list[str], list[str], str]:
    """The `-p` packages, the build targets (`--lib`/`--test NAME`) and the filterset."""
    packages = [args[i + 1] for i, a in enumerate(args) if a == "-p"]
    built = [
        "lib" if a == "--lib" else args[i + 1]
        for i, a in enumerate(args)
        if a in ("--lib", "--test")
    ]
    assert args[-2] == "-E"
    return packages, built, args[-1]


def test_a_leg_builds_exactly_its_units_targets_and_filters_to_their_tests():
    leg = SURFACE.LEGS["linux-arm64"]
    tests_of = {"slopvac-pcre2": ["jit"], "slopvac-comments": ["it"]}
    packages, built, filterset = parse_selection(SURFACE.selection(leg, tests_of))
    assert packages == SURFACE.packages(leg)
    assert sorted(built) == sorted(["lib", "jit", "it"])
    terms = filterset.split(" | ")
    assert terms == [
        "(package(slopvac-pcre2))",
        "(package(slopvac-comments))",
        "((binary_id(slopvac::it) & test(/^golden::/)))",
        "((binary_id(slopvac-rules::it) & test(/^core_rules::/)))",
        "((binary_id(slopvac)) & test(/^engine::jit_parity_tests::/))",
    ]


def test_the_agents_unit_selects_only_the_deep_project_test_of_its_binary():
    _, built, filterset = parse_selection(
        SURFACE.selection(
            SURFACE.LEGS["macos-arm64"],
            {n: ["x"] for n in EXPECTED_PACKAGES["macos-arm64"]},
        )
    )
    assert "it" in built
    assert (
        "(((binary_id(slopvac-agents::it) & test(/^setup_safety::/))) & test(a_deep_project_with_a_short_root_))"
        in filterset.split(" | ")
    )


# cargo metadata's test targets of slopvac-plugins: the consolidated `it` binary and the
# harness-free `launcher_installed`, which brings its own `main` and lists two checks.
PLUGIN_TARGETS = ["it", "launcher_installed"]


@pytest.mark.parametrize("name", ["macos-arm64", "linux-x64-musl", "linux-arm64-musl"])
def test_a_whole_package_unit_builds_every_real_target_and_selects_the_launcher_checks(name):
    leg = SURFACE.LEGS[name]
    assert SURFACE.Unit("slopvac-plugins") in leg.units
    tests_of = {n: [] for n in EXPECTED_PACKAGES[name]} | {"slopvac-plugins": PLUGIN_TARGETS}
    _, built, filterset = parse_selection(SURFACE.selection(leg, tests_of))
    assert {"it", "launcher_installed"} <= set(built)
    # `package()` matches every binary of the package, the launcher's two checks included.
    assert "(package(slopvac-plugins))" in filterset.split(" | ")
    assert "launcher_installed::" not in filterset


def test_a_named_real_target_of_a_consolidated_crate_keeps_its_name():
    real = PLUGIN_TARGETS
    assert SURFACE.cargo_target("slopvac-plugins", "launcher_installed", real) == "launcher_installed"
    assert SURFACE.binary_id("slopvac-plugins", "launcher_installed", real) == (
        "binary_id(slopvac-plugins::launcher_installed)"
    )
    assert SURFACE.cargo_target("slopvac-plugins", "host", real) == "it"
    assert SURFACE.binary_id("slopvac-plugins", "host", real) == (
        "(binary_id(slopvac-plugins::it) & test(/^host::/))"
    )
    assert SURFACE.cargo_target("slopvac-agents", "setup_safety", ["setup_safety"]) == "setup_safety"


def git(repo: Path, *args: str) -> str:
    env = {
        "GIT_AUTHOR_NAME": "t",
        "GIT_AUTHOR_EMAIL": "t@example.invalid",
        "GIT_COMMITTER_NAME": "t",
        "GIT_COMMITTER_EMAIL": "t@example.invalid",
        "GIT_CONFIG_GLOBAL": os.devnull,
        "GIT_CONFIG_NOSYSTEM": "1",
        "PATH": os.environ["PATH"],
    }
    proc = subprocess.run(
        ["git", "-C", str(repo), *args],
        env=env,
        capture_output=True,
        text=True,
        check=True,
    )
    return proc.stdout.strip()


def plan_in(repo: Path, monkeypatch, event: str, base: str) -> list[str]:
    monkeypatch.setattr(SURFACE, "ROOT", repo)
    raw = run_plan({"EVENT_NAME": event, "CHANGED_FILES": "[]", "BASE_SHA": base})
    out = leg_names(raw)
    return [*out["os_legs"], *out["os_legs_report_only"]]


def test_a_deleted_surface_file_runs_its_leg_though_changed_files_omits_it(
    tmp_path, monkeypatch
):
    unit = tmp_path / "crates" / "slopvac-fs" / "src"
    unit.mkdir(parents=True)
    (unit / "acl.rs").write_text("")
    (tmp_path / "README.md").write_text("")
    git(tmp_path, "init", "-q")
    git(tmp_path, "add", ".")
    git(tmp_path, "commit", "-qm", "base")
    base = git(tmp_path, "rev-parse", "HEAD")
    git(tmp_path, "rm", "-q", "crates/slopvac-fs/src/acl.rs")
    git(tmp_path, "commit", "-qm", "delete")
    assert plan_in(tmp_path, monkeypatch, "merge_group", base) == ["macos-arm64"]
    # A base git cannot read runs every leg the event allows.
    assert plan_in(tmp_path, monkeypatch, "merge_group", "0" * 40) == QUEUE


def test_the_macos_leg_is_report_only_in_the_merge_queue_and_the_others_block():
    # Temporary (2026-12-23): ci-gate must not wait for a macOS runner. `os_legs` feeds the
    # gated `rust-os` job; `os_legs_report_only` feeds `rust-os-macos`, which the gate lacks.
    out = plan_outputs("merge_group", ["Cargo.lock"])
    assert out["os_legs"] == [*LINUX, "linux-arm64-musl"]
    assert out["os_legs_report_only"] == ["macos-arm64"]
    assert plan_outputs("merge_group", ["crates/slopvac-fs/src/acl.rs"]) == {
        "os_legs": [],
        "os_legs_report_only": ["macos-arm64"],
    }


def test_the_report_only_job_is_not_a_ci_gate_need():
    jobs = workflow("test.yml")["jobs"]
    assert "rust-os-macos" in jobs
    assert "rust-os-macos" not in jobs["ci-gate"]["needs"]
    assert "rust-os" in jobs["ci-gate"]["needs"]
    assert (
        jobs["rust-os-macos"]["strategy"]["matrix"]["include"]
        == "${{ fromJSON(needs.changes.outputs.os_legs_report_only) }}"
    )


def selected_jobs(event: str, files: list[str]) -> dict[str, bool]:
    """Which of `rust-os` and `rust-os-macos` run: their `if`, read against the real outputs.

    `os_legs` and `os_legs_report_only` come from `os_surface.py plan`; the `rust-os`
    output comes from ci_plan.py, fed `os_legs` as test.yml feeds it.
    """
    raw = run_plan({"EVENT_NAME": event, "CHANGED_FILES": json.dumps(files)})
    written, _ = run_plan_outputs({"EVENT_NAME": event, "OS_LEGS": raw["os_legs"]})
    assert written is not None
    context = {
        "github.event_name": event,
        "needs.changes.result": "success",
        "needs.changes.outputs.os_legs": raw["os_legs"],
        "needs.changes.outputs.os_legs_report_only": raw["os_legs_report_only"],
        "needs.changes.outputs.rust-os": written["rust-os"],
    }
    jobs = workflow("test.yml")["jobs"]
    return {
        name: evaluate_expr(
            re.sub(r"outputs\['([\w-]+)'\]", r"outputs.\1", jobs[name]["if"]), context
        )
        for name in ("rust-os", "rust-os-macos")
    }


@pytest.mark.parametrize(
    ("event", "files", "blocking", "report_only", "runs"),
    [
        (
            "merge_group",
            ["crates/slopvac-fs/src/acl.rs"],
            [],
            ["macos-arm64"],
            {"rust-os": False, "rust-os-macos": True},
        ),
        (
            "merge_group",
            ["crates/slopvac-comments/src/lib.rs"],
            ["linux-arm64", "linux-arm64-musl"],
            [],
            {"rust-os": True, "rust-os-macos": False},
        ),
        (
            "merge_group",
            ["Cargo.lock"],
            [*LINUX, "linux-arm64-musl"],
            ["macos-arm64"],
            {"rust-os": True, "rust-os-macos": True},
        ),
        (
            "pull_request",
            ["crates/slopvac-fs/src/acl.rs"],
            [],
            [],
            {"rust-os": False, "rust-os-macos": False},
        ),
        (
            "pull_request",
            ["Cargo.lock"],
            LINUX,
            [],
            {"rust-os": True, "rust-os-macos": False},
        ),
    ],
)
def test_the_jobs_the_planner_outputs_select(event, files, blocking, report_only, runs):
    out = plan_outputs(event, files)
    assert out == {"os_legs": blocking, "os_legs_report_only": report_only}
    assert selected_jobs(event, files) == runs
