"""The Rust test selection: which tests a pull request's `rust` shards run.

`scripts/ci/rust_test_filter.py` narrows a pull request to the crates whose sources or
manifests changed, and their dependents, as a nextest filterset. Any other path runs every
test, because no list can bound which tests read a file by path. These tests feed it
structured input, with the crate map and the dependency graph read once from
tests/fixtures/ci-workspace.json
(scripts/generated.py regenerates it and fails on drift), and read the selection back.
"""

from __future__ import annotations

import importlib.util
import json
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

WORKSPACE = json.loads((ROOT / "tests" / "fixtures" / "ci-workspace.json").read_text())
CRATES = WORKSPACE["crates"]
GRAPH = WORKSPACE["dependencies"]
ALL = ("all", "")
LEAF = "crates/slopvac-update/src/lock.rs"


def pick(paths, event="pull_request", force_all=False, gate=True, crates=CRATES, graph=GRAPH):
    selection = rust_test_filter.select(event, force_all, gate, paths, crates, graph)
    return selection.mode, selection.filterset


@pytest.mark.parametrize(
    ("paths", "expected"),
    [
        # A crate's sources select the crate and every crate that depends on it.
        ([LEAF], ("filtered", "rdeps(=slopvac-update)")),
        (["crates/slopvac-engine/src/discover/tests.rs"], ("filtered", "rdeps(=slopvac-engine)")),
        # A rename lists both sides, so it selects both crates.
        (
            ["crates/slopvac-update/src/a.rs", "crates/slopvac-office/src/a.rs"],
            ("filtered", "rdeps(=slopvac-office) | rdeps(=slopvac-update)"),
        ),
    ],
)
def test_a_change_to_crate_sources_selects_those_crates(paths, expected):
    assert pick(paths) == expected


@pytest.mark.parametrize(
    "manifest",
    [
        # Adding `features = ["preserve_order"]` to serde_json here unifies the feature into
        # every crate's build, so slopvac-plugins' reporter reorders its JSON keys and its
        # raw-frame golden fails (crates/slopvac-plugins/tests/it/host_wire.rs), yet
        # rdeps(=slopvac-schemas) leaves slopvac-plugins out.
        "crates/slopvac-schemas/Cargo.toml",
        "crates/slopvac-update/Cargo.toml",
    ],
)
def test_a_crate_manifest_change_selects_everything(manifest):
    assert pick([manifest]) == ALL
    assert pick(["crates/slopvac-schemas/src/lib.rs", manifest]) == ALL


# Every kind of path outside `crates/<crate>/src/`. A test
# can read any of them by a path that no scan can find (a `join` chain, `concat!`, a
# generated name), so each one runs every test, alone or beside a source change.
OUTSIDE_SOURCES = [
    # The crate's own tests, fixtures, benches, examples, data and build script.
    "crates/slopvac-agents/tests/it/review.rs",
    "crates/slopvac-engine/tests/fixtures/x.json",
    "crates/slopvac-engine/benches/lint.rs",
    "crates/slopvac-engine/examples/tag_density.rs",
    "crates/slopvac-engine/data/x.json",
    "crates/slopvac-engine/proptest-regressions/x.txt",
    "crates/slopvac-update/README.md",
    "crates/slopvac-report/build.rs",
    # A build script can live under src/, named in its manifest.
    "crates/slopvac-report/src/build.rs",
    # Names that only look like a crate's sources.
    "crates/slopvac-update/srcx/lib.rs",
    "crates/slopvac-updates/src/lib.rs",
    "crates/README.md",
    # Documentation, including the contract that slopvac-agents' tests read.
    "docs/contract/lint-report.md",
    "docs/guide/start.md",
    "docs/reference/cli.md",
    "README.md",
    # Schemas, scripts, Python packages and repository tests.
    "schemas/v3/config.json",
    "scripts/ci/ci_plan.py",
    "packages/slopvac-plugin/src/slopvac_plugin/__init__.py",
    "tests/test_ci_routing.py",
    "fuzz/Cargo.toml",
    "evals/manifest.toml",
    # Root configs, lockfiles and workflows.
    "Cargo.toml",
    "Cargo.lock",
    "mise.toml",
    "mise.lock",
    "rust-toolchain.toml",
    "deny.toml",
    ".config/nextest.toml",
    ".cargo/config.toml",
    ".github/workflows/test.yml",
    ".github/pull_request_template.md",
    # A fixture that integration targets include, outside every crate.
    "test-support/child_writer.rs",
    # A crates.io crate's vendored copy, selected by [patch.crates-io]: no workspace crate's
    # sources, though every binary builds it.
    "vendor/markdown/src/to_mdast.rs",
    "vendor/pcre2-sys/upstream/src/pcre2_compile.c",
    # Anything unknown.
    "new-root-file.toml",
]


@pytest.mark.parametrize("path", OUTSIDE_SOURCES)
def test_every_path_outside_the_crate_sources_selects_everything(path):
    assert pick([path]) == ALL
    assert pick([LEAF, path]) == ALL


def test_a_schema_source_change_beside_the_contract_it_documents_selects_everything():
    # slopvac-agents' tests read docs/contract/lint-report.md and check its keys
    # (crates/slopvac-agents/tests/it/review.rs), an edge cargo's graph does not show.
    paths = ["crates/slopvac-schemas/src/lib.rs", "docs/contract/lint-report.md"]
    assert pick(paths) == ALL


def test_a_path_under_a_nested_crate_is_not_the_outer_crates_sources():
    crates = {"a": "crates/a", "b": "crates/a/src/inner", "c": "crates/a/nested"}
    assert pick(["crates/a/src/inner/tests/t.rs"], crates=crates) == ALL
    assert pick(["crates/a/src/inner/src/lib.rs"], crates=crates) == ALL
    assert pick(["crates/a/nested/src/lib.rs"], crates=crates) == ALL
    assert pick(["crates/a/src/lib.rs"], crates=crates) == ("filtered", "rdeps(=a)")


def test_a_closed_rust_gate_runs_no_rust_test():
    # The `rust` path class is the gate. Closed, a pull request skips Rust, as before.
    assert pick(["docs/guide/start.md"], gate=False) == ("none", "")
    # A forced run opens it whatever the paths.
    assert pick(["docs/guide/start.md"], force_all=True, gate=False) == ALL


@pytest.mark.parametrize(
    ("event", "force_all", "gate"),
    [
        ("merge_group", True, True),
        ("merge_group", False, True),
        ("merge_group", False, False),
        ("push", True, True),
        ("schedule", True, False),
        ("workflow_dispatch", True, False),
        ("pull_request", True, True),
    ],
)
def test_the_queue_main_and_a_forced_run_select_everything(event, force_all, gate):
    assert pick([LEAF], event=event, force_all=force_all, gate=gate) == ALL


def test_an_unreadable_or_empty_diff_or_no_crate_map_selects_everything():
    assert pick(None) == ALL
    assert pick([]) == ALL
    assert pick([LEAF], crates=None) == ALL
    assert pick([LEAF], graph=None) == ALL


# a <- b (normal) <- c (dev); d uses nothing; e reaches a through c only.
SMALL = {"crates": {n: f"crates/{n}" for n in "abcde"}}
SMALL_GRAPH = {"a": [], "b": ["a"], "c": ["b"], "d": [], "e": ["c"]}


def small(paths, graph=SMALL_GRAPH):
    return rust_test_filter.select("pull_request", False, True, paths, SMALL["crates"], graph)


def test_a_filtered_selection_builds_the_crates_and_every_transitive_dependent():
    selection = small(["crates/a/src/lib.rs"])
    assert selection.filterset == "rdeps(=a)"
    assert selection.packages == ("a", "b", "c", "e")
    assert selection.cargo_packages == "-p a -p b -p c -p e"
    assert small(["crates/d/src/lib.rs"]).cargo_packages == "-p d"


def test_a_package_name_that_is_not_plain_selects_everything():
    graph = {**SMALL_GRAPH, "x;rm": ["a"]}
    assert small(["crates/a/src/lib.rs"], graph).mode == "all"


def test_an_unnarrowed_selection_builds_no_named_package():
    assert small(["Cargo.toml"]).cargo_packages == ""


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


def test_the_dependency_graph_keeps_every_kind_and_only_workspace_crates():
    def dep(name, kind=None):
        return {"name": name, "kind": kind}

    metadata = {
        "workspace_members": ["a 1", "b 1", "c 1"],
        "packages": [
            {"id": "a 1", "name": "a", "dependencies": [dep("serde")]},
            {"id": "b 1", "name": "b", "dependencies": [dep("a", "dev"), dep("b")]},
            {"id": "c 1", "name": "c", "dependencies": [dep("b", "build"), dep("x")]},
            {"id": "x 1", "name": "x", "dependencies": [dep("a")]},
        ],
    }
    assert rust_test_filter.dependency_graph(metadata) == {"a": [], "b": ["a"], "c": ["b"]}
