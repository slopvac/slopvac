#!/usr/bin/env python3
"""Pick the Rust tests a pull request can affect, as a nextest filterset.

Each `rust` shard in test.yml restores the warm rust-cache that main saves, builds the test
binaries it runs and runs its hash partition. This script decides whether the shards run and
what they build and run: the plan and the `rust` job both read its mode. The rules:

* Every event but a pull request, and a forced pull request, runs every test.
* A pull request that the `rust` path class in .github/ci-paths.yml does not match runs no
  Rust test, as before this script (`none`). The class is the gate, unchanged.
* Once the gate is open, a pull request narrows only when every changed path is a crate's
  sources (`crates/<crate>/src/**`). It then selects those crates and every crate that
  depends on them (nextest's `rdeps()`). The shards build only those packages, because a
  filterset narrows what nextest runs and not what cargo builds; the packages are the
  workspace crates that reach a selected crate through any dependency kind, so they hold
  every binary the filterset can match.
* Any other path runs every test: any Cargo.toml, a crate's tests, fixtures, benches, data
  or build script, docs, schemas, root files, a vendored crate under vendor/ and anything
  unknown. A manifest can change the features cargo unifies across the workspace build, and
  so the behaviour of a crate that does not depend on it. A test can read any file by a path
  that cargo's dependency graph does not show, and no scan of the sources can bound those
  readers, so the script does not try.

A deletion and both sides of a rename are changed paths, so a rename selects both crates.
Any doubt (an unreadable or empty diff, no crate map or dependency graph, a package name
that is not plain) selects everything.

Inputs, from the environment:
  EVENT_NAME   the GitHub event; only `pull_request` is ever narrowed
  FORCE_ALL    anything but `false` selects everything
  RUST_GATE    `true` when the `rust` path class matched the pull request
  BASE_REF     the pull request's base branch; its `origin/` ref must be fetched
  GITHUB_OUTPUT  file that receives the outputs

Outputs:
  rust_tests_mode    `all`, `filtered` or `none`
  rust_tests_filter  the nextest filterset when the mode is `filtered`, else empty
  rust_tests_packages  the `-p NAME` pairs to build when the mode is `filtered`, else empty

`--write-fixture PATH` writes the crate map and the dependency graph that the tests read
(tests/fixtures/ci-workspace.json); scripts/generated.py checks it for drift.
"""

from __future__ import annotations

import json
import os
import re
import subprocess
import sys
from collections.abc import Iterable, Mapping, Sequence
from dataclasses import dataclass
from pathlib import Path

# The directory that holds the workspace crates. A crate elsewhere never narrows.
CRATES_DIR = "crates/"
# Any file of this name is a build script, wherever its manifest points.
BUILD_SCRIPT = "build.rs"
# Cargo package names. Anything else is refused before it reaches a shell word split.
NAME = re.compile(r"[A-Za-z0-9][A-Za-z0-9_-]*\Z")


@dataclass(frozen=True)
class Selection:
    """`all`, `filtered` (the `crates`, built as `packages`) or `none`, with the reason."""

    mode: str
    reason: str
    crates: tuple[str, ...] = ()
    packages: tuple[str, ...] = ()

    @property
    def filterset(self) -> str:
        if self.mode != "filtered":
            return ""
        return " | ".join(f"rdeps(={c})" for c in self.crates)

    @property
    def cargo_packages(self) -> str:
        """The `-p NAME` pairs that build every binary the filterset can match."""
        return " ".join(f"-p {p}" for p in self.packages)


def everything(reason: str) -> Selection:
    return Selection("all", reason)


def crate_map(metadata: Mapping) -> dict[str, str]:
    """Workspace crate name -> its directory, relative to the workspace root."""
    root = Path(metadata["workspace_root"])
    members = set(metadata["workspace_members"])
    crates: dict[str, str] = {}
    for package in metadata["packages"]:
        if package["id"] not in members:
            continue
        crates[package["name"]] = Path(package["manifest_path"]).parent.relative_to(root).as_posix()
    return dict(sorted(crates.items()))


def dependency_graph(metadata: Mapping) -> dict[str, list[str]]:
    """Workspace crate name -> the workspace crates it depends on, of any dependency kind."""
    members = set(metadata["workspace_members"])
    names = {p["name"] for p in metadata["packages"] if p["id"] in members}
    graph: dict[str, list[str]] = {}
    for package in metadata["packages"]:
        if package["id"] not in members:
            continue
        uses = {d["name"] for d in package["dependencies"]} & names
        graph[package["name"]] = sorted(uses - {package["name"]})
    return dict(sorted(graph.items()))


def dependents(crates: Iterable[str], graph: Mapping[str, Iterable[str]]) -> tuple[str, ...]:
    """`crates` and every workspace crate that reaches one of them through `graph`."""
    reached = set(crates)
    changed = True
    while changed:
        changed = False
        for name, uses in graph.items():
            if name not in reached and reached.intersection(uses):
                reached.add(name)
                changed = True
    return tuple(sorted(reached))


def owner(path: str, crates: Mapping[str, str]) -> str | None:
    """The crate whose directory holds `path`; the deepest one when they nest."""
    best = None
    for name, directory in crates.items():
        if path.startswith(directory + "/") and (
            best is None or len(directory) > len(crates[best])
        ):
            best = name
    return best


def source_crate(path: str, crates: Mapping[str, str]) -> str | None:
    """The crate whose sources `path` is, or None for any other path.

    A manifest is never a crate's sources: cargo unifies a dependency's features across
    the workspace build, so a feature added in one crate's Cargo.toml can change how
    another crate's tests behave, a crate `rdeps()` does not reach.
    """
    crate = owner(path, crates)
    if crate is None:
        return None
    directory = crates[crate]
    if not directory.startswith(CRATES_DIR) or "/" in directory[len(CRATES_DIR) :]:
        return None
    if Path(path).name == BUILD_SCRIPT:
        return None
    if path.startswith(f"{directory}/src/"):
        return crate
    return None


def select(
    event: str,
    force_all: bool,
    rust_gate: bool,
    changed: Iterable[str] | None,
    crates: Mapping[str, str] | None,
    graph: Mapping[str, Iterable[str]] | None,
) -> Selection:
    """The tests to run for the changed paths (None when the diff is unknown)."""
    if event != "pull_request":
        return everything(f"{event or 'unknown'} runs the whole suite")
    if force_all:
        return everything("routing edits select the whole suite")
    if not rust_gate:
        return Selection("none", "the rust path class did not match")
    if changed is None:
        return everything("the diff could not be read")
    if crates is None:
        return everything("cargo metadata gave no crate map")
    if graph is None:
        return everything("cargo metadata gave no dependency graph")
    paths = sorted(set(changed))
    if not paths:
        return everything("the diff lists no path")
    hit: set[str] = set()
    for path in paths:
        crate = source_crate(path, crates)
        if crate is None:
            return everything(f"{path} is not a crate's sources")
        hit.add(crate)
    packages = dependents(hit, graph)
    if not all(NAME.match(name) for name in packages):
        return everything("a selected package name is not a plain cargo name")
    return Selection(
        "filtered", "changed crates and their dependents", tuple(sorted(hit)), packages
    )


def changed_paths(base_ref: str) -> list[str] | None:
    """Every path that differs from the merge base with `origin/base_ref`, or None.

    `--no-renames` lists a rename as the deletion of its source and the addition of its
    target, so both sides show.
    """
    if not base_ref:
        return None
    try:
        out = subprocess.run(
            ["git", "diff", "--name-only", "-z", "--no-renames", f"origin/{base_ref}...HEAD"],
            check=True,
            capture_output=True,
        ).stdout.decode()
    except (subprocess.CalledProcessError, OSError, UnicodeDecodeError):
        return None
    return [p for p in out.split("\0") if p]


def live_workspace() -> tuple[dict[str, str], dict[str, list[str]]] | None:
    """The crate map and the dependency graph from cargo metadata, or None."""
    try:
        out = subprocess.run(
            ["cargo", "metadata", "--no-deps", "--format-version", "1", "--locked"],
            check=True,
            capture_output=True,
        ).stdout
        metadata = json.loads(out)
        return crate_map(metadata), dependency_graph(metadata)
    except (subprocess.CalledProcessError, OSError, ValueError, KeyError, TypeError):
        return None


def main(argv: Sequence[str]) -> int:
    if len(argv) == 2 and argv[0] == "--write-fixture":
        workspace = live_workspace()
        if workspace is None:
            print("cargo metadata failed", file=sys.stderr)
            return 1
        crates, graph = workspace
        fixture = {"crates": crates, "dependencies": graph}
        Path(argv[1]).write_text(json.dumps(fixture, indent=2) + "\n", encoding="utf-8")
        return 0
    if argv:
        print("usage: rust_test_filter.py [--write-fixture PATH]", file=sys.stderr)
        return 2
    env = os.environ
    event = env.get("EVENT_NAME", "")
    force_all = env.get("FORCE_ALL") != "false"
    narrow = event == "pull_request" and not force_all
    rust_gate = env.get("RUST_GATE") == "true"
    narrow = narrow and rust_gate
    workspace = live_workspace() if narrow else None
    selection = select(
        event,
        force_all,
        rust_gate,
        changed_paths(env.get("BASE_REF", "")) if narrow else None,
        workspace[0] if workspace else None,
        workspace[1] if workspace else None,
    )
    print(f"Rust tests: {selection.mode} ({selection.reason})")
    if selection.mode == "filtered":
        print(f"  filterset: {selection.filterset}")
        print(f"  packages: {selection.cargo_packages}")
    target = env.get("GITHUB_OUTPUT")
    if target:
        with open(target, "a", encoding="utf-8") as handle:
            handle.write(f"rust_tests_mode={selection.mode}\n")
            handle.write(f"rust_tests_filter={selection.filterset}\n")
            handle.write(f"rust_tests_packages={selection.cargo_packages}\n")
    summary = env.get("GITHUB_STEP_SUMMARY")
    if summary:
        with open(summary, "a", encoding="utf-8") as handle:
            handle.write(f"\n## Rust test selection\n\n{selection.mode}: {selection.reason}\n")
            if selection.filterset:
                handle.write(f"\n`{selection.filterset}`\n")
                handle.write(f"\nBuilt: `{selection.cargo_packages}`\n")
    return 0


if __name__ == "__main__":
    sys.exit(main(sys.argv[1:]))
