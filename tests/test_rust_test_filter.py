"""The Rust test selection: which tests a pull request's `rust` shards run.

`scripts/ci/rust_test_filter.py` maps the changed paths to workspace crates and writes a
nextest filterset. These tests feed it structured input, with the crate map read once from
tests/fixtures/ci-workspace.json (scripts/generated.py regenerates it and fails on drift),
and read the structured selection back.
"""

from __future__ import annotations

import importlib.util
import json
import re
import subprocess
import sys
from pathlib import Path

import pytest

ROOT = Path(__file__).resolve().parents[1]
_spec = importlib.util.spec_from_file_location(
    "rust_test_filter", ROOT / "scripts" / "ci" / "rust_test_filter.py"
)
assert _spec and _spec.loader
rust_test_filter = importlib.util.module_from_spec(_spec)
# A dataclass looks its module up in sys.modules.
sys.modules[_spec.name] = rust_test_filter
_spec.loader.exec_module(rust_test_filter)

CRATES = json.loads((ROOT / "tests" / "fixtures" / "ci-workspace.json").read_text())["crates"]
ALL = ("all",)


def pick(paths, rust_files=(), event="pull_request", force_all=False):
    selection = rust_test_filter.select(event, force_all, paths, rust_files, CRATES)
    if selection.mode == "all":
        return ALL
    return selection.mode, selection.filterset


@pytest.mark.parametrize(
    ("paths", "rust_files", "expected"),
    [
        # A crate nothing reads selects itself and its dependents.
        (
            ["crates/slopvac-update/src/lock.rs"],
            None,
            ("filtered", "rdeps(=slopvac-update)"),
        ),
        # A core crate selects everything that depends on it, and the crate that reads its
        # data directory by path.
        (
            ["crates/slopvac-engine/src/lib.rs"],
            None,
            ("filtered", "rdeps(=slopvac-engine) | package(=slopvac)"),
        ),
        # A data file belongs to its crate like a source file.
        (
            ["crates/slopvac-plugin-loader/core/categories/x.json"],
            None,
            (
                "filtered",
                "rdeps(=slopvac-plugin-loader) | package(=slopvac) | package(=slopvac-context)"
                " | package(=slopvac-engine) | package(=slopvac-rules) | package(=slopvac-text)",
            ),
        ),
        # A rename lists both sides, so it selects both crates.
        (
            ["crates/slopvac-update/src/a.rs", "crates/slopvac-office/src/a.rs"],
            None,
            ("filtered", "rdeps(=slopvac-office) | rdeps(=slopvac-update) | package(=slopvac)"),
        ),
        # Root configs, lockfiles, workflows and build scripts select everything.
        (["Cargo.lock"], None, ALL),
        (["Cargo.toml"], None, ALL),
        (["crates/slopvac-update/src/lock.rs", ".config/nextest.toml"], None, ALL),
        ([".github/workflows/test.yml"], None, ALL),
        ([".cargo/config.toml"], None, ALL),
        (["rust-toolchain.toml"], None, ALL),
        (["mise.lock"], None, ALL),
        (["deny.toml"], None, ALL),
        (["crates/slopvac-report/build.rs"], None, ALL),
        # A document under .github is a workflow input, not documentation.
        ([".github/pull_request_template.md"], [], ALL),
        # A path under no crate is unknown, even beside a crate change.
        (["crates/slopvac-update/src/lock.rs", "schemas/v3/config.json"], [], ALL),
        (["new-root-file.toml"], [], ALL),
        (["crates/README.md"], ["crates/README.md"], ALL),
        # Documentation the rust class does not match is skipped.
        (["docs/guide/start.md"], [], ("none", "")),
        (
            ["docs/guide/start.md", "crates/slopvac-update/src/lock.rs"],
            ["crates/slopvac-update/src/lock.rs"],
            ("filtered", "rdeps(=slopvac-update)"),
        ),
        # Documentation the crates read is in the rust class, so it selects everything.
        (["docs/reference/cli.md"], ["docs/reference/cli.md"], ALL),
        # Without the rust class's file list a document cannot be told apart: everything.
        (["docs/guide/start.md"], None, ALL),
    ],
)
def test_the_changed_paths_select_the_tests(paths, rust_files, expected):
    assert pick(paths, rust_files) == expected


@pytest.mark.parametrize(
    ("event", "force_all"),
    [
        ("merge_group", True),
        ("merge_group", False),
        ("push", True),
        ("schedule", True),
        ("workflow_dispatch", True),
        ("pull_request", True),
    ],
)
def test_the_queue_main_and_a_forced_run_select_everything(event, force_all):
    leaf = ["crates/slopvac-update/src/lock.rs"]
    assert pick(leaf, event=event, force_all=force_all) == ALL


def test_an_unreadable_diff_or_crate_map_selects_everything():
    assert rust_test_filter.select("pull_request", False, None, [], CRATES).mode == "all"
    leaf = ["crates/slopvac-update/src/lock.rs"]
    assert rust_test_filter.select("pull_request", False, leaf, [], None).mode == "all"


def git(cwd: Path, *args: str) -> None:
    subprocess.run(
        ["git", "-c", "user.email=t@t", "-c", "user.name=t", *args],
        cwd=cwd,
        check=True,
        capture_output=True,
    )


def test_the_diff_lists_a_deletion_and_both_sides_of_a_rename(tmp_path, monkeypatch):
    for name in ("a/moved.rs", "a/gone.rs"):
        (tmp_path / name).parent.mkdir(exist_ok=True)
        (tmp_path / name).write_text(f"// {name}, long enough to be detected as a rename\n")
    git(tmp_path, "init", "-q", "-b", "main")
    git(tmp_path, "commit", "-qam", "base", "--allow-empty")
    git(tmp_path, "add", ".")
    git(tmp_path, "commit", "-qm", "files")
    git(tmp_path, "update-ref", "refs/remotes/origin/main", "HEAD")
    (tmp_path / "b").mkdir()
    git(tmp_path, "mv", "a/moved.rs", "b/moved.rs")
    git(tmp_path, "rm", "-q", "a/gone.rs")
    git(tmp_path, "commit", "-qm", "change")
    monkeypatch.chdir(tmp_path)
    changed = rust_test_filter.changed_paths("main")
    assert sorted(changed) == ["a/gone.rs", "a/moved.rs", "b/moved.rs"]


# A relative path from one crate's sources into another crate's directory.
CROSS_REFERENCE = re.compile(r'"(?:(?:\.\./)+|[^"]*crates/)([\w-]+)/')


def test_every_crate_that_reads_another_crates_files_is_listed():
    # cargo's dependency graph misses a test that opens another crate's file by path, so
    # SHARED_READERS must name every such reader. Derived from the sources, so a new one
    # cannot escape.
    directories = {Path(d).name: name for name, d in CRATES.items()}
    out = subprocess.run(
        ["git", "grep", "-nP", CROSS_REFERENCE.pattern, "--", "crates/**/*.rs"],
        cwd=ROOT,
        check=True,
        capture_output=True,
        text=True,
    ).stdout
    missing = set()
    for line in out.splitlines():
        path, _, text = line.split(":", 2)
        reader = rust_test_filter.owner(path, CRATES)
        for found in CROSS_REFERENCE.finditer(text):
            target = directories.get(found.group(1))
            if target and reader and target != reader:
                if reader not in rust_test_filter.SHARED_READERS.get(target, ()):
                    missing.add((target, reader))
    assert missing == set()


def test_the_crate_map_matches_cargo_metadata():
    metadata = {
        "workspace_root": "/w",
        "workspace_members": ["a 1", "b 1"],
        "packages": [
            {"id": "a 1", "name": "a", "manifest_path": "/w/crates/a/Cargo.toml"},
            {"id": "b 1", "name": "b", "manifest_path": "/w/crates/a/nested/Cargo.toml"},
            {"id": "x 1", "name": "x", "manifest_path": "/w/fuzz/Cargo.toml"},
        ],
    }
    crates = rust_test_filter.crate_map(metadata)
    assert crates == {"a": "crates/a", "b": "crates/a/nested"}
    # The deepest crate directory owns a path.
    assert rust_test_filter.owner("crates/a/nested/src/lib.rs", crates) == "b"
    assert rust_test_filter.owner("crates/a/src/lib.rs", crates) == "a"
    assert rust_test_filter.owner("crates/ab/src/lib.rs", crates) is None
