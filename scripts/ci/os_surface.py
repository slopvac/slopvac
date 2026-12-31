#!/usr/bin/env python3
"""The OS surface: the Rust tests each extra platform leg runs, and when a change runs it.

linux-x64 runs the whole suite on every pull request (narrowed by rust_test_filter.py), in
the merge queue and nightly. Every other leg runs only the code that behaves differently on
that platform: the units below. docs/testing-rust.md#os-surface explains each unit; this
file is the one copy of the list that CI reads.

Subcommands:

  plan        For test.yml's `changes` job. Reads EVENT_NAME, CHANGED_FILES (the JSON
              array of ci-workflows' actions/changed-files), BASE_SHA and ENTRY_BASE_SHA,
              the two bases that diff_base.py resolved. The diff from BASE_SHA, the list's
              base, adds the deleted paths the list leaves out; the diff from
              ENTRY_BASE_SHA adds every path the queue entry's own diff changes. It writes
              `os_legs`, the matrix
              rows of the `rust-os` job, to GITHUB_OUTPUT. A pull request runs the Linux legs
              whose surface it touches, except linux-arm64-musl. A merge group runs every
              Linux leg whose surface it touches. macOS never runs in either: its clippy runs
              in `rust-build-checks` (a cross-check with zig) and its tests in heavy.yml. Any
              other event runs none here: nightly.yml and release-build.yml run every leg
              through heavy.yml. A root config file, a lockfile, a workflow, a shared CI
              input, an unclassified path, an unreadable file list or an unknown diff base
              runs every leg the event allows.
  args LEG    Print the cargo nextest arguments of the leg's test set, one per line.
  run LEG -- ARGS
              Run `cargo nextest run` on the leg's test set, with ARGS after the selection.
  list LEG -- ARGS
              The same with `cargo nextest list`.
  clippy LEG -- ARGS
              Run `cargo clippy` over the targets the leg tests, with ARGS after.

A unit is a package, with all its test targets or only some of them (`lib` is the unit
tests), and optionally a nextest filterset that narrows its tests. The run builds only the
targets the units name: cargo's `--lib` and `--test NAME` flags apply to every selected
package, so the filterset (`-E`) keeps the run to exactly the units' tests.
"""

from __future__ import annotations

import json
import os
import subprocess
import sys
from collections.abc import Iterable, Mapping, Sequence
from dataclasses import dataclass
from pathlib import Path

ROOT = Path(__file__).resolve().parents[2]


@dataclass(frozen=True)
class Unit:
    """One package's share of a leg's test set."""

    package: str
    # Empty: every target of the package. Otherwise test targets, `lib` for the unit tests.
    targets: tuple[str, ...] = ()
    # A nextest filterset over this unit's tests, combined (and) with the unit's binaries.
    tests: str = ""


@dataclass(frozen=True)
class Leg:
    """A platform leg: where it runs and the units it tests."""

    name: str
    runner: str
    units: tuple[Unit, ...]
    target: str = ""
    # Whether a pull request may run the leg. macOS never does (owner rule), and
    # linux-arm64-musl, the union of two other legs, runs in the merge queue only.
    on_pull_request: bool = True
    # Whether the merge queue may run the leg. macOS does not: hosted macOS runners made it
    # the queue's last job, and its clippy runs in rust-build-checks, its tests in heavy.yml
    # (nightly and every release candidate).
    in_queue: bool = True

    @property
    def musl(self) -> bool:
        return self.target.endswith("-musl")


# Units that behave differently on macOS than on Linux.
MACOS = (
    # Process control (pidfd, /proc, subreaper, rlimits), the run copy (copy_file_range,
    # reflinks) and extraction differ by target_os; most OS-only CI failures were here.
    Unit("slopvac-plugins"),
    # ACLs: macOS reads the extended ACL, Linux the POSIX ACL xattrs.
    Unit("slopvac-fs"),
    # The atomic commit checks ACLs per OS; fix_file and the FIFO refusal of the diagram
    # example failed on macOS only.
    Unit("slopvac-engine", ("lib", "fix_file", "diagram_eval_example", "private_dir")),
    # The update lock (flock, /proc/locks on Linux) and the release target it picks.
    Unit("slopvac-update"),
    # The vendored C library and its JIT, which maps memory differently on Apple silicon.
    Unit("slopvac-pcre2"),
    # macOS has its own path limit and resolves symlinks differently: the deep projects with a
    # short root (setup_safety.rs), an outside peer and a looping peer, which the
    # Linux run cannot prove.
    Unit(
        "slopvac-agents",
        ("setup_safety",),
        "test(a_deep_project_with_a_short_root_)",
    ),
    # A case-insensitive file system: an extends spelled in another case.
    Unit("slopvac-migrate", ("extends_bounds",)),
    # The CLI: the opener (`open` or `xdg-open`) and the umask probe of `plugins new`.
    Unit("slopvac", ("lib", "open", "format_shorthands", "plugins_author")),
)

# The engine's regular expressions on the JIT and the interpreter, end to end.
REGEX_PARITY = (
    Unit("slopvac", ("golden",)),
    Unit("slopvac-rules", ("core_rules",)),
    Unit("slopvac", ("lib",), "test(/^engine::jit_parity_tests::/)"),
)

# Units that behave differently on Linux aarch64 than on x86_64: C code and generated code.
ARM64 = (
    # PCRE2's JIT has its own aarch64 code generator.
    Unit("slopvac-pcre2"),
    # The tree-sitter grammars are C, and C's `char` is unsigned on aarch64 Linux.
    Unit("slopvac-comments"),
    *REGEX_PARITY,
)

# Units that behave differently on musl than on glibc.
MUSL = (
    # Process spawning and descriptor limits go through musl's libc; the launcher and
    # binary_extract tests failed on musl only.
    Unit("slopvac-plugins"),
    # The vendored PCRE2 builds without its JIT on musl, so the engine runs the interpreter.
    Unit("slopvac-pcre2"),
    *REGEX_PARITY,
    # The release target of a static build is the musl archive.
    Unit("slopvac-update"),
)

LEGS = {
    leg.name: leg
    for leg in (
        Leg("linux-arm64", "ubuntu-24.04-arm", ARM64),
        Leg("linux-x64-musl", "ubuntu-latest", MUSL, target="x86_64-unknown-linux-musl"),
        Leg(
            "linux-arm64-musl",
            "ubuntu-24.04-arm",
            (*ARM64, *MUSL),
            target="aarch64-unknown-linux-musl",
            on_pull_request=False,
        ),
        Leg(
            "macos-arm64",
            "macos-latest",
            MACOS,
            on_pull_request=False,
            in_queue=False,
        ),
    )
}

# Crates whose sources name a target OS, libc or architecture but that no leg tests, and why.
# tests/test_ci_os_surface.py fails on such a crate that is in no leg and not listed here.
NOT_OS_SURFACE = {
    # Only a Linux-gated unit test (non-UTF-8 file names, which macOS does not allow).
    "slopvac-lsp": "a Linux-only test of non-UTF-8 names; the code is the same on every unix",
}

# Paths that run every leg: the root config files and lockfiles (any file at the root that
# is not Markdown), the workflows and CI routing, and the inputs every Rust test reads.
EVERY_LEG = (
    ".github/workflows/",
    ".github/ci-paths.yml",
    ".github/cargo-delta.toml",
    ".cargo/",
    ".config/",
    "test-support/",
    "scripts/ci/os_surface.py",
    "scripts/ci/install-rust-toolchain.sh",
    "scripts/ci/build-examples.sh",
    "scripts/ci/build-plugin-py-env.sh",
    # build-plugin-py-env.sh installs the Python SDK for the plugin host's tests.
    "packages/slopvac-plugin/",
)

# Known inputs of the selected tests that live outside their crates: a path prefix and the
# packages whose tests read it. Only a leg that tests one of those packages runs.
INPUTS = {
    # core_rules reads the core rule pack (crates/slopvac-rules/tests/it/core_rules.rs).
    "docs/contract/compat/removed-rules.toml": ("slopvac-rules",),
    "tests/fixtures/rules-2x": ("slopvac-rules",),
    # The regex parity units run the engine end to end through these packages; the engine has
    # no unit of its own on a Linux leg.
    "crates/slopvac-engine/": ("slopvac", "slopvac-rules"),
    # The SDK tests of slopvac-plugins run the Python setup step (.config/nextest.toml), which
    # builds this crate (packages/slopvac-plugin/pyproject.toml).
    "crates/slopvac-plugin-py/": ("slopvac-plugins",),
}

# Workspace crates that no leg tests and whose changes need no leg: the Linux suite covers
# them. tests/test_ci_os_surface.py fails when a workspace crate is in neither a leg nor here,
# and a crate directory that is in neither runs every leg.
OTHER_CRATES = (
    "frontmatter-spans",
    "slopvac-config",
    "slopvac-context",
    "slopvac-diagrams",
    "slopvac-extract",
    "slopvac-lsp",
    "slopvac-messages",
    "slopvac-messages-derive",
    "slopvac-model",
    "slopvac-office",
    "slopvac-parse",
    "slopvac-plugin",
    "slopvac-plugin-loader",
    "slopvac-plugin-node",
    "slopvac-plugin-py",
    "slopvac-pos",
    "slopvac-report",
    "slopvac-sanitize",
    "slopvac-schemas",
    "slopvac-styles",
    "slopvac-terms",
    "slopvac-text",
)

# Other paths that are not OS surface: Markdown anywhere, the other crates, and trees no
# test reads. A path in none of these, in no input, in no leg's units and not at the root is
# unclassified and runs every leg the event allows.
NOT_SURFACE = (
    *(f"crates/{name}/" for name in OTHER_CRATES),
    ".agents/",
    ".beads/",
    ".codex/",
    ".pi/",
    "fuzz/",
    "integrations/",
    "site/",
    "tests/test_",
)


TESTED_CRATES = tuple(
    dict.fromkeys(unit.package for leg in LEGS.values() for unit in leg.units)
)


def packages(leg: Leg) -> list[str]:
    """The leg's packages, in first-seen order."""
    return list(dict.fromkeys(unit.package for unit in leg.units))


def surface_dirs(leg: Leg) -> list[str]:
    return [f"crates/{name}/" for name in packages(leg)]


def is_root_config(path: str) -> bool:
    return "/" not in path and not path.lower().endswith(".md")


def touches(leg: Leg, path: str) -> bool:
    """Whether a change to `path` can change what the leg tests."""
    if is_root_config(path) or path.startswith(EVERY_LEG):
        return True
    if path.startswith(tuple(surface_dirs(leg))):
        return True
    for prefix, owners in INPUTS.items():
        if path.startswith(prefix):
            return bool(set(owners) & set(packages(leg)))
    # A crate another leg tests, or a classified exclusion, is not this leg's surface.
    other_legs = tuple(f"crates/{n}/" for n in TESTED_CRATES)
    return not (
        path.lower().endswith(".md") or path.startswith((*NOT_SURFACE, *other_legs))
    )


def legs_for(event: str, files: Sequence[str] | None) -> list[Leg]:
    """The legs test.yml's `rust-os` job runs. `files` None means the list is unknown."""
    if event not in ("pull_request", "merge_group"):
        return []
    allowed = [
        leg
        for leg in LEGS.values()
        if (leg.in_queue if event == "merge_group" else leg.on_pull_request)
    ]
    if files is None:
        return allowed
    return [leg for leg in allowed if any(touches(leg, path) for path in files)]


def matrix_row(leg: Leg) -> dict[str, str]:
    row = {"name": leg.name, "os": leg.runner}
    if leg.target:
        row["target"] = leg.target
    return row


def changed_files(environ: Mapping[str, str]) -> list[str] | None:
    """CHANGED_FILES as a list of paths, or None when it is missing or not a JSON list."""
    try:
        files = json.loads(environ.get("CHANGED_FILES", ""))
    except json.JSONDecodeError:
        return None
    if not isinstance(files, list) or not all(isinstance(f, str) for f in files):
        return None
    return files


def workspace_targets() -> dict[str, list[str]]:
    """The test targets of every workspace package, from cargo metadata."""
    meta = json.loads(
        subprocess.run(
            ["cargo", "metadata", "--no-deps", "--format-version", "1", "--locked"],
            cwd=ROOT,
            check=True,
            capture_output=True,
            text=True,
        ).stdout
    )
    return {
        pkg["name"]: [t["name"] for t in pkg["targets"] if "test" in t["kind"]]
        for pkg in meta["packages"]
    }


# Crates whose integration tests are one binary, `it`, with a module per former test file
# (`tests/it/<file>.rs`). A unit may still name the former file; its binary is `it` and its
# tests sit under the file's module. A real cargo target of the crate, such as the harness-free
# `launcher_installed` of slopvac-plugins, keeps its own name.
CONSOLIDATED = frozenset(
    {
        "slopvac",
        "slopvac-agents",
        "slopvac-comments",
        "slopvac-config",
        "slopvac-context",
        "slopvac-diagrams",
        "slopvac-engine",
        "slopvac-migrate",
        "slopvac-model",
        "slopvac-office",
        "slopvac-parse",
        "slopvac-plugin-loader",
        "slopvac-plugins",
        "slopvac-report",
        "slopvac-rules",
        "slopvac-styles",
    }
)


def cargo_target(package: str, target: str, real: Iterable[str] = ()) -> str:
    """The cargo target that holds a unit's named `target`.

    `real` is the package's test targets from cargo metadata. Only a name that is not one of
    them, in a consolidated crate, is a former file and maps to `it`.
    """
    if target == "lib" or target in real or package not in CONSOLIDATED:
        return target
    return "it"


def binary_id(package: str, target: str, real: Iterable[str] = ()) -> str:
    if target == "lib":
        return f"binary_id({package})"
    if cargo_target(package, target, real) != target:
        return f"(binary_id({package}::it) & test(/^{target}::/))"
    return f"binary_id({package}::{target})"


def selection(leg: Leg, tests_of: Mapping[str, Iterable[str]]) -> list[str]:
    """The cargo nextest arguments that build and run exactly the leg's units.

    A unit with no targets builds every test target cargo metadata lists, unchanged. Only a
    target a unit names can be a former file of a consolidated crate.
    """
    args: list[str] = []
    for name in packages(leg):
        args += ["-p", name]
    targets: dict[str, None] = {}
    terms: list[str] = []
    for unit in leg.units:
        if unit.targets:
            real = list(tests_of.get(unit.package, ()))
            names = [cargo_target(unit.package, t, real) for t in unit.targets]
            term = " | ".join(binary_id(unit.package, t, real) for t in unit.targets)
        else:
            names = ["lib", *tests_of[unit.package]]
            term = f"package({unit.package})"
        if unit.tests:
            term = f"({term}) & {unit.tests}"
        terms.append(f"({term})")
        targets.update(dict.fromkeys(names))
    for name in targets:
        args += ["--lib"] if name == "lib" else ["--test", name]
    args += ["-E", " | ".join(terms)]
    return args


def deleted_files(base: str) -> list[str] | None:
    """The paths deleted since `base`, a rename's old path included; None when git fails.

    actions/changed-files leaves deleted files out, and deleting a unit's file changes what
    the leg builds.
    """
    return _diff_names(base, "--diff-filter=D")


def entry_files(entry_base: str) -> list[str] | None:
    """Every path changed since `entry_base`, deleted or not; None when git fails."""
    return _diff_names(entry_base)


def added_files(base: str, entry_base: str) -> list[str] | None:
    """The paths git adds to the list: the files deleted since `base` and every path the
    entry's own diff from `entry_base` changes. None when either base is unknown or git fails.

    The group diff from `base` misses a file the entry ahead adds and this entry deletes.
    """
    if not base or not entry_base:
        return None
    deleted = deleted_files(base)
    own = [] if entry_base == base else entry_files(entry_base)
    if deleted is None or own is None:
        return None
    return [*deleted, *own]


def _diff_names(base: str, *filters: str) -> list[str] | None:
    proc = subprocess.run(
        ["git", "diff", "--name-only", "--no-renames", *filters, "-z", base, "HEAD"],
        cwd=ROOT,
        capture_output=True,
        text=True,
        check=False,
    )
    if proc.returncode != 0:
        return None
    return [path for path in proc.stdout.split("\0") if path]


def plan(environ: Mapping[str, str]) -> int:
    files = changed_files(environ)
    added = added_files(environ.get("BASE_SHA", ""), environ.get("ENTRY_BASE_SHA", ""))
    files = None if files is None or added is None else [*files, *added]
    legs = legs_for(environ.get("EVENT_NAME", ""), files)
    rows = json.dumps([matrix_row(leg) for leg in legs], separators=(",", ":"))
    if files is None:
        print("The changed-file list or a diff base is unknown: every leg the event allows runs.")
    print(f"os_legs={rows}")
    output = environ.get("GITHUB_OUTPUT")
    if output:
        with open(output, "a", encoding="utf-8") as out:
            out.write(f"os_legs={rows}\n")
    return 0


def main(argv: Sequence[str]) -> int:
    if len(argv) >= 1 and argv[0] == "plan":
        return plan(os.environ)
    if (
        len(argv) >= 2
        and argv[0] in ("args", "run", "list", "clippy")
        and argv[1] in LEGS
    ):
        leg = LEGS[argv[1]]
        extra = list(argv[2:])
        if extra[:1] == ["--"]:
            extra = extra[1:]
        if argv[0] == "clippy":
            # The leg's targets, without the filterset: clippy lints what the leg tests.
            args = selection(leg, workspace_targets())[:-2]
            cmd = ["cargo", "clippy", *args, *extra]
            print("+ " + " ".join(cmd), flush=True)
            return subprocess.run(cmd, cwd=ROOT, check=False).returncode
        args = selection(leg, workspace_targets())
        if argv[0] == "args":
            print("\n".join(args))
            return 0
        cmd = ["cargo", "nextest", argv[0], *args, *extra]
        print("+ " + " ".join(cmd), flush=True)
        return subprocess.run(cmd, cwd=ROOT, check=False).returncode
    print(__doc__, file=sys.stderr)
    return 2


if __name__ == "__main__":
    sys.exit(main(sys.argv[1:]))
