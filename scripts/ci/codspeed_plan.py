#!/usr/bin/env python3
"""Choose the CodSpeed benchmarks that a run builds and runs.

`.github/workflows/codspeed.yml` calls this in its `plan` job. Push to main, the nightly run,
a release candidate and a manual run keep the complete baselines: every divan benchmark and
every `exec` entry. CodSpeed fills a partial pull request run from that baseline, so a pull
request builds and runs only the families its diff can move, on small cases:

  engine   `lint_markdown` on `clean.md`, the small lint fixture (crates/slopvac-engine)
  claims   the 50-sentence cases of `repeated_sentences` and `near_repeated_sentences`
           (crates/slopvac-agents)
  exec     the `exec` entries of ./codspeed.yml that the diff can move, each a CLI start-up
           or one small fixture

A pull request measures simulation only; the baseline runs add Memory.

The run filter is a regex on the CodSpeed URI of a case, `file::function[argument]` (codspeed-rust
v6.2.0, crates/divan_compat/src/compat/uri.rs), for example
`crates/slopvac-agents/benches/claims.rs::repeated_sentences[50]`. A divan name such as
`claims::repeated_sentences::50` never matches it.

A family or entry is affected when the diff touches its crate, a workspace crate that it depends
on (read from the Cargo.toml files, dev-dependencies included), a fixture or data file that it
reads, a file that a crate embeds from outside its directory (`EMBEDDED_INPUTS`), or a global input: the lockfile, the toolchain, the workflow or this script. The diff
lists both sides of a deletion or rename. A diff that cannot be read, a path under `crates/`
that no workspace crate owns, or an unknown event selects everything: this script never runs
less than it can prove safe. Every `exec` entry runs the `slopvac` binary, so a change to any
crate that binary builds on selects all of them; only a change to a fixture narrows the choice.

Two kinds of file in a crate directory reach no benchmark build of another crate: `tests/`
compiles only under `cargo test`, and `benches/` only into the benchmark binary of that crate.
A change there selects nothing, or only the family that owns the benchmark file.

Inputs, from the environment:
  EVENT_NAME   the GitHub event; only `pull_request` is ever narrowed
  BASE_REV     the pull request's base: `HEAD^1`, the first parent of the merge commit

Subcommands:
  plan         write the outputs to GITHUB_OUTPUT (or print them as JSON)
  exec-config  rewrite ./codspeed.yml to the entries that `plan` chose, for the exec build
"""

from __future__ import annotations

import argparse
import json
import os
import re
import sys
import tomllib
from collections.abc import Iterable, Mapping, Sequence
from dataclasses import dataclass
from pathlib import Path

sys.path.insert(0, str(Path(__file__).resolve().parent))
from docs_scope import changed_paths

ROOT = Path(__file__).resolve().parents[2]

# Inputs that move every benchmark.
GLOBAL_PATHS = (
    "Cargo.lock",
    "Cargo.toml",
    "rust-toolchain.toml",
    ".cargo/",
    ".github/workflows/codspeed.yml",
    "scripts/ci/codspeed_plan.py",
)
# What the benchmarks read besides crate sources.
CORE_RULES = "crates/slopvac-plugin-loader/core/"
FIXTURES = "scripts/perf/fixtures/"
EXEC_CONFIG = "codspeed.yml"
# Files outside any crate directory that a crate embeds at compile time (`include_str!`), so
# a change moves every binary that builds on that crate.
EMBEDDED_INPUTS = {"slopvac-config": ("schemas/v3/",)}


@dataclass(frozen=True)
class Family:
    """A divan benchmark binary: its crate, and the case a pull request runs."""

    name: str
    crate: str
    # Paths, outside the crate closure, that the benchmark reads.
    reads: tuple[str, ...]
    # A regex on the CodSpeed URI, `file::function[argument]`, that matches the small cases.
    small: str


FAMILIES = (
    Family(
        "engine",
        "slopvac-engine",
        (CORE_RULES, FIXTURES + "clean.md", FIXTURES + "readme.md", "evals/"),
        r"lint_markdown\[clean\.md\]$",
    ),
    # Unanchored on the left, so it also takes `near_repeated_sentences[50]`.
    Family("claims", "slopvac-agents", (), r"repeated_sentences\[50\]$"),
)


@dataclass(frozen=True)
class ExecEntry:
    """An `exec` entry of ./codspeed.yml and the fixture files it reads."""

    name: str
    reads: tuple[str, ...]


# Every entry runs the `codspeed` build of `slopvac`, so each one moves with the binary and
# every crate it builds on; the entries differ only in the fixtures they read.
EXEC_BINARY = "slopvac"
EXEC_ENTRIES = (
    ExecEntry("startup --version", ()),
    ExecEntry("startup rules json", (CORE_RULES, FIXTURES + "slopvac.toml")),
    ExecEntry("startup explain", (CORE_RULES, FIXTURES + "slopvac.toml")),
    ExecEntry(
        "lint fixture warm",
        (CORE_RULES, FIXTURES + "clean.md", FIXTURES + "slopvac.toml"),
    ),
)

BUILD = "cargo codspeed build -m simulation -m memory --locked --features codspeed"
PR_BUILD = "cargo codspeed build -m simulation --locked --features codspeed"
RUN = "cargo codspeed run"
EXEC_BUILD = "cargo build --profile codspeed --locked -p slopvac"


def workspace_graph(root: Path = ROOT) -> tuple[dict[str, set[str]], dict[str, str]]:
    """The dependency edges between workspace crates, and each crate's directory."""
    manifests = {}
    for path in sorted((root / "crates").glob("*/Cargo.toml")):
        manifest = tomllib.loads(path.read_text(encoding="utf-8"))
        manifests[manifest["package"]["name"]] = (path.parent.relative_to(root).as_posix() + "/", manifest)
    graph: dict[str, set[str]] = {}
    for name, (_, manifest) in manifests.items():
        tables = [manifest.get(k, {}) for k in ("dependencies", "dev-dependencies", "build-dependencies")]
        for target in manifest.get("target", {}).values():
            tables += [target.get(k, {}) for k in ("dependencies", "dev-dependencies", "build-dependencies")]
        graph[name] = {dep for table in tables for dep in table if dep in manifests and dep != name}
    return graph, {name: directory for name, (directory, _) in manifests.items()}


def closure(crate: str, graph: Mapping[str, set[str]]) -> set[str]:
    seen: set[str] = set()
    todo = [crate]
    while todo:
        current = todo.pop()
        if current not in seen:
            seen.add(current)
            todo.extend(graph.get(current, ()))
    return seen


def touches(paths: Iterable[str], prefixes: Iterable[str]) -> bool:
    wanted = tuple(prefixes)
    return any(p.startswith(wanted) for p in paths)


def affected(
    paths: Sequence[str] | None,
    crates: Iterable[str],
    reads: Iterable[str],
    graph: Mapping[str, set[str]],
    directories: Mapping[str, str],
    bench_crate: str | None = None,
) -> bool:
    """Whether a diff can move something that depends on `crates` and reads `reads`.

    A file under a crate's `tests/` compiles only under `cargo test`, and a file under its
    `benches/` only into that crate's own benchmark binary, named by `bench_crate`. Neither
    reaches the other builds, so they do not count for a crate that merely depends on the one
    that holds them.
    """
    if paths is None or touches(paths, GLOBAL_PATHS):
        return True
    # A path under `crates/` that no workspace crate owns, such as a deleted crate, has an
    # unknown reach.
    owned = tuple(directories.values())
    if any(p.startswith("crates/") and not p.startswith(owned) for p in paths):
        return True
    members = set().union(*(closure(c, graph) for c in crates))
    embedded = [p for m in sorted(members) for p in EMBEDDED_INPUTS.get(m, ())]
    unbuilt = [directories[m] + "tests/" for m in directories]
    unbuilt += [directories[m] + "benches/" for m in directories if m != bench_crate]
    built = [p for p in paths if not p.startswith(tuple(unbuilt))]
    return touches(built, [directories[m] for m in members]) or touches(paths, [*embedded, *reads])


def plan(event: str, paths: Sequence[str] | None, root: Path = ROOT) -> dict[str, object]:
    """The outputs of the `plan` job."""
    graph, directories = workspace_graph(root)
    if event != "pull_request":
        return {
            "benches": True,
            "build": f"{BUILD} " + " ".join(f"-p {f.crate}" for f in FAMILIES),
            "command": RUN + " " + " ".join(f"-p {f.crate}" for f in FAMILIES),
            "exec": True,
            "exec_entries": [e.name for e in EXEC_ENTRIES],
            "exec_build": EXEC_BUILD,
        }
    chosen = [
        f for f in FAMILIES if affected(paths, (f.crate,), f.reads, graph, directories, f.crate)
    ]
    entries = [
        e.name for e in EXEC_ENTRIES if affected(paths, (EXEC_BINARY,), e.reads, graph, directories)
    ]
    if touches(paths or (), (EXEC_CONFIG,)):
        entries = [e.name for e in EXEC_ENTRIES]
    packages = " ".join(f"-p {f.crate}" for f in chosen)
    # One filter reaches every selected binary, so the families' small cases are alternatives.
    small = "|".join(f.small for f in chosen)
    return {
        "benches": bool(chosen),
        "build": f"{PR_BUILD} {packages}" if chosen else "",
        "command": f"{RUN} {packages} '{small}'" if chosen else "",
        "exec": bool(entries),
        "exec_entries": entries,
        "exec_build": (
            f"{EXEC_BUILD} && python3 scripts/ci/codspeed_plan.py exec-config "
            + " ".join(f"--keep '{n}'" for n in entries)
            if entries
            else ""
        ),
    }


def filter_exec_config(text: str, keep: Sequence[str]) -> str:
    """`text` of ./codspeed.yml with only the `benchmarks` entries named in `keep`."""
    blocks = re.split(r"(?m)^(?=  - name: )", text)
    header, entries = blocks[0], blocks[1:]
    kept = [b for b in entries if b.splitlines()[0].removeprefix("  - name: ").strip() in keep]
    unknown = set(keep) - {b.splitlines()[0].removeprefix("  - name: ").strip() for b in entries}
    if unknown or not kept:
        raise SystemExit(f"codspeed.yml has no entry named {sorted(unknown) or keep}")
    return header + "".join(kept)


def main(argv: Sequence[str] | None = None) -> int:
    parser = argparse.ArgumentParser(description=__doc__)
    sub = parser.add_subparsers(dest="command", required=True)
    sub.add_parser("plan")
    config = sub.add_parser("exec-config")
    config.add_argument("--keep", action="append", required=True)
    args = parser.parse_args(argv)
    if args.command == "exec-config":
        target = ROOT / EXEC_CONFIG
        target.write_text(filter_exec_config(target.read_text(encoding="utf-8"), args.keep), encoding="utf-8")
        return 0
    event = os.environ.get("EVENT_NAME", "")
    paths = changed_paths(os.environ.get("BASE_REV", "")) if event == "pull_request" else None
    result = plan(event, paths)
    output = os.environ.get("GITHUB_OUTPUT")
    print(json.dumps(result, indent=2))
    if output:
        with open(output, "a", encoding="utf-8") as out:
            for key in ("benches", "exec"):
                out.write(f"{key}={'true' if result[key] else 'false'}\n")
            for key in ("build", "command", "exec_build"):
                out.write(f"{key}={result[key]}\n")
    return 0


if __name__ == "__main__":
    sys.exit(main())
