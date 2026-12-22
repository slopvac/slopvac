#!/usr/bin/env python3
"""Pick the Rust tests a pull request can affect, as a nextest filterset.

The `rust` shards in test.yml run their hash partition of one nextest archive, built from
the whole workspace on every event so that the pull request and the merge queue share one
build cache. On a pull request this script narrows what the shards run; every other event
runs the whole suite. The rules:

* A change to a root config, a lockfile or a workflow selects everything: ROOT_FILES,
  ROOT_PREFIXES and any `build.rs`.
* A path under a workspace crate's directory selects that crate and every crate that depends
  on it (nextest's `rdeps()`), plus the crates that read that crate's files (SHARED_READERS).
* A documentation file that the `rust` path class does not match is skipped.
* Any other path is unknown and selects everything.

A deletion and both sides of a rename are changed paths, so a rename selects both crates.
Any doubt (an unreadable diff, no crate map, no `rust` class list) selects everything.

Inputs, from the environment:
  EVENT_NAME   the GitHub event; only `pull_request` is ever narrowed
  FORCE_ALL    anything but `false` selects everything
  BASE_REF     the pull request's base branch; its `origin/` ref must be fetched
  RUST_FILES   the changed files of the `rust` class in .github/ci-paths.yml, as the JSON list
               dorny/paths-filter writes (`list-files: json`)
  GITHUB_OUTPUT  file that receives the outputs

Outputs:
  rust_tests_mode    `all`, `filtered` or `none`
  rust_tests_filter  the nextest filterset when the mode is `filtered`, else empty

`--write-fixture PATH` writes the crate map that the tests read
(tests/fixtures/ci-workspace.json); scripts/generated.py checks it for drift.
"""

from __future__ import annotations

import json
import os
import subprocess
import sys
from collections.abc import Iterable, Mapping, Sequence
from dataclasses import dataclass
from pathlib import Path

# Root configs and lockfiles whose change selects everything.
ROOT_FILES = frozenset(
    {
        "Cargo.toml",
        "Cargo.lock",
        ".config/nextest.toml",
        "rust-toolchain.toml",
        "mise.toml",
        "mise.lock",
        "deny.toml",
    }
)
ROOT_PREFIXES = (".cargo/", ".github/")
# Suffixes of a documentation file. One the `rust` class does not match is skipped.
DOC_SUFFIXES = (".md", ".markdown", ".mdx", ".rst", ".txt")
# Crates whose tests read another crate's files, by the crate that owns the files. A test
# names them with a relative path such as `../slopvac-agents/tests/fixtures/...`, so cargo's
# dependency graph does not see the edge. tests/test_rust_test_filter.py derives the edges
# from the sources and fails on one missing here.
SHARED_READERS: Mapping[str, tuple[str, ...]] = {
    "slopvac-agents": ("slopvac", "slopvac-schemas"),
    "slopvac-diagrams": ("slopvac", "slopvac-engine", "slopvac-plugins"),
    "slopvac-engine": ("slopvac",),
    "slopvac-migrate": ("slopvac",),
    "slopvac-office": ("slopvac",),
    "slopvac-plugin-loader": (
        "slopvac",
        "slopvac-context",
        "slopvac-engine",
        "slopvac-rules",
        "slopvac-text",
    ),
    "slopvac-plugins": ("slopvac",),
    "slopvac-report": ("slopvac",),
    "slopvac-styles": ("slopvac-plugin-loader",),
}


@dataclass(frozen=True)
class Selection:
    """`all`, `filtered` (the `crates` and `readers`) or `none`, with the reason."""

    mode: str
    reason: str
    crates: tuple[str, ...] = ()
    readers: tuple[str, ...] = ()

    @property
    def filterset(self) -> str:
        if self.mode != "filtered":
            return ""
        terms = [f"rdeps(={c})" for c in self.crates]
        terms += [f"package(={r})" for r in self.readers]
        return " | ".join(terms)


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


def owner(path: str, crates: Mapping[str, str]) -> str | None:
    """The crate whose directory holds `path`; the deepest one when they nest."""
    best = None
    for name, directory in crates.items():
        if path.startswith(directory + "/") and (
            best is None or len(directory) > len(crates[best])
        ):
            best = name
    return best


def select(
    event: str,
    force_all: bool,
    changed: Iterable[str] | None,
    rust_files: Iterable[str] | None,
    crates: Mapping[str, str] | None,
) -> Selection:
    """The tests to run for the changed paths (None when the diff is unknown)."""
    if event != "pull_request":
        return everything(f"{event or 'unknown'} runs the whole suite")
    if force_all:
        return everything("routing edits and a Rust-free run select the whole suite")
    if changed is None:
        return everything("the diff could not be read")
    if crates is None:
        return everything("cargo metadata gave no crate map")
    rust_class = None if rust_files is None else set(rust_files)
    hit: set[str] = set()
    for path in sorted(set(changed)):
        if path in ROOT_FILES or path.startswith(ROOT_PREFIXES):
            return everything(f"{path} is a root config, lockfile or workflow")
        if path == "build.rs" or path.endswith("/build.rs"):
            return everything(f"{path} is a build script")
        crate = owner(path, crates)
        if crate is not None:
            hit.add(crate)
            continue
        if rust_class is None:
            return everything("the rust class's changed files are unknown")
        if path.lower().endswith(DOC_SUFFIXES) and path not in rust_class:
            continue
        return everything(f"{path} is under no crate")
    if not hit:
        return Selection("none", "no change reaches a Rust test")
    readers = {r for c in hit for r in SHARED_READERS.get(c, ())} - hit
    return Selection(
        "filtered", "changed crates and their dependents", tuple(sorted(hit)), tuple(sorted(readers))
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


def live_crates() -> dict[str, str] | None:
    try:
        out = subprocess.run(
            ["cargo", "metadata", "--no-deps", "--format-version", "1", "--locked"],
            check=True,
            capture_output=True,
        ).stdout
        return crate_map(json.loads(out))
    except (subprocess.CalledProcessError, OSError, ValueError, KeyError):
        return None


def parse_files(raw: str | None) -> list[str] | None:
    if raw is None:
        return None
    try:
        files = json.loads(raw)
    except ValueError:
        return None
    if not isinstance(files, list) or not all(isinstance(f, str) for f in files):
        return None
    return files


def main(argv: Sequence[str]) -> int:
    if len(argv) == 2 and argv[0] == "--write-fixture":
        crates = live_crates()
        if crates is None:
            print("cargo metadata failed", file=sys.stderr)
            return 1
        Path(argv[1]).write_text(json.dumps({"crates": crates}, indent=2) + "\n", encoding="utf-8")
        return 0
    if argv:
        print("usage: rust_test_filter.py [--write-fixture PATH]", file=sys.stderr)
        return 2
    env = os.environ
    event = env.get("EVENT_NAME", "")
    force_all = env.get("FORCE_ALL") != "false"
    narrow = event == "pull_request" and not force_all
    selection = select(
        event,
        force_all,
        changed_paths(env.get("BASE_REF", "")) if narrow else None,
        parse_files(env.get("RUST_FILES")),
        live_crates() if narrow else None,
    )
    print(f"Rust tests: {selection.mode} ({selection.reason})")
    if selection.mode == "filtered":
        print(f"  filterset: {selection.filterset}")
    target = env.get("GITHUB_OUTPUT")
    if target:
        with open(target, "a", encoding="utf-8") as handle:
            handle.write(f"rust_tests_mode={selection.mode}\n")
            handle.write(f"rust_tests_filter={selection.filterset}\n")
    summary = env.get("GITHUB_STEP_SUMMARY")
    if summary:
        with open(summary, "a", encoding="utf-8") as handle:
            handle.write(f"\n## Rust test selection\n\n{selection.mode}: {selection.reason}\n")
            if selection.filterset:
                handle.write(f"\n`{selection.filterset}`\n")
    return 0


if __name__ == "__main__":
    sys.exit(main(sys.argv[1:]))
