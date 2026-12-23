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
import tomllib
from pathlib import Path

import pytest
import yaml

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
def workflow(name: str) -> dict:
    return yaml.safe_load((WORKFLOWS / name).read_text())


def planned(event: str, files: list[str] | str) -> list[str]:
    """The leg names the `plan` step writes for `event` and the changed `files`."""
    text = files if isinstance(files, str) else json.dumps(files)
    with tempfile.TemporaryDirectory() as where:
        out = Path(where) / "github-output"
        out.write_text("")
        environ = {"EVENT_NAME": event, "CHANGED_FILES": text, "GITHUB_OUTPUT": str(out)}
        assert SURFACE.plan(environ) == 0
        (line,) = out.read_text().splitlines()
    key, value = line.split("=", 1)
    assert key == "os_legs"
    return [row["name"] for row in json.loads(value)]


LINUX = ["linux-arm64", "linux-x64-musl"]
QUEUE = [*LINUX, "macos-arm64"]


@pytest.mark.parametrize(
    ("files", "legs"),
    [
        (["docs/testing-rust.md", "README.md"], []),
        (["crates/slopvac-text/src/lib.rs"], []),
        (["crates/slopvac-plugins/src/launch.rs"], ["linux-x64-musl"]),
        (["crates/slopvac-comments/src/lib.rs"], ["linux-arm64"]),
        (["crates/slopvac-pcre2/src/lib.rs"], LINUX),
        # macOS-only units run nothing on a pull request.
        (["crates/slopvac-fs/src/acl.rs"], []),
        (["Cargo.lock"], LINUX),
        (["rust-toolchain.toml"], LINUX),
        ([".github/workflows/heavy.yml"], LINUX),
        (["scripts/ci/os_surface.py"], LINUX),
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
        (["crates/slopvac-plugins/src/launch.rs"], ["linux-x64-musl", "macos-arm64"]),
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


def test_a_release_candidate_runs_the_whole_suite_on_every_leg():
    heavy = workflow("publish-pypi.yml")["jobs"]["heavy"]
    assert heavy["with"]["scope"] == "full"
    assert "with" not in workflow("nightly.yml")["jobs"]["heavy"]


def test_the_macos_leg_never_runs_on_a_pull_request_and_its_job_has_a_limit():
    assert not SURFACE.LEGS["macos-arm64"].on_pull_request
    assert workflow("test.yml")["jobs"]["rust-os"]["timeout-minutes"] == 25


def manifests() -> dict[str, tuple[Path, dict]]:
    found = {}
    for path in sorted((ROOT / "crates").glob("*/Cargo.toml")):
        data = tomllib.loads(path.read_text())
        if "package" in data:
            found[data["package"]["name"]] = (path.parent, data)
    return found


MANIFESTS = manifests()


def targets_of(directory: Path, data: dict) -> set[str]:
    names = {t["name"] for t in data.get("test", [])}
    tests = directory / "tests"
    names |= {p.stem for p in tests.glob("*.rs")}
    names |= {p.parent.name for p in tests.glob("*/main.rs")}
    return names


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
    directory, data = MANIFESTS[package]
    if target == "lib":
        assert (directory / "src" / "lib.rs").is_file() or "lib" in data
    else:
        assert target in targets_of(directory, data)


def test_every_unit_is_a_workspace_crate_in_its_own_directory():
    for leg in SURFACE.LEGS.values():
        for name in SURFACE.packages(leg):
            directory, _ = MANIFESTS[name]
            assert f"crates/{directory.name}/" in SURFACE.surface_dirs(leg)


TARGET_CFG = re.compile(r"target_(?:os|env|arch|vendor)\s*=")


def test_every_crate_with_target_specific_code_is_in_a_leg_or_listed_as_not_surface():
    tested = {name for leg in SURFACE.LEGS.values() for name in SURFACE.packages(leg)}
    specific = {
        name
        for name, (directory, _) in MANIFESTS.items()
        if any(
            TARGET_CFG.search(p.read_text()) for p in (directory / "src").rglob("*.rs")
        )
    }
    assert specific - tested == set(SURFACE.NOT_OS_SURFACE)


def test_a_leg_selects_exactly_its_units_tests():
    leg = SURFACE.LEGS["linux-arm64"]
    tests_of = {"slopvac-pcre2": ["jit"], "slopvac-comments": ["scanners"]}
    args = SURFACE.selection(leg, tests_of)
    flags = [args[i + 1] for i, a in enumerate(args) if a == "--test"]
    assert set(flags) == {"jit", "scanners", "golden", "core_rules"}
    assert "--lib" in args
    filterset = args[args.index("-E") + 1]
    assert "package(slopvac-pcre2)" in filterset
    assert "binary_id(slopvac-engine::golden)" in filterset
    assert "(binary_id(slopvac)) & test(/^engine::jit_parity_tests::/)" in filterset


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
    with tempfile.TemporaryDirectory() as where:
        out = Path(where) / "github-output"
        out.write_text("")
        environ = {
            "EVENT_NAME": event,
            "CHANGED_FILES": "[]",
            "BASE_SHA": base,
            "GITHUB_OUTPUT": str(out),
        }
        assert SURFACE.plan(environ) == 0
        value = out.read_text().split("=", 1)[1]
    return [row["name"] for row in json.loads(value)]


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
