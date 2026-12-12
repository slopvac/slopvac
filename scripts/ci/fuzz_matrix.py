#!/usr/bin/env python3
"""Turn fuzz/budgets.toml into the matrix of the Rust fuzzing workflow.

Each entry of budgets.toml names a cargo-fuzz target, its fuzz directory and the seconds it
runs under each profile. A target whose binary is not yet declared in the `[[bin]]` list of
its directory's Cargo.toml is left out of the matrix and listed as missing. The
`campaign` job of rust-fuzz.yml fails a `round` or `final` run with a missing target, so
such a run concludes success only when every campaign target ran.

A `round` or `final` run always takes the committed seconds of budgets.toml and 4 workers
(scripts/ci/fuzz_workers.py). It refuses a `seconds` or `workers` override, so a campaign
run cannot spend less than its budget. A `nightly` run, the schedule or a manual run of the
old form, accepts both overrides.

Inputs, from the environment. An empty value is not set, because a workflow_dispatch input
left blank arrives as an empty string. A value that is set must be ASCII digits.
  FUZZ_PROFILE  `nightly`, `round` or `final`; empty means `nightly`
  FUZZ_SECONDS  `nightly` only: seconds for every target, from 60 to MAX_SECONDS
  FUZZ_WORKERS  `nightly` only: worker processes for each target, from 1 to 4; default 1
  GITHUB_OUTPUT        file that receives the outputs
  GITHUB_STEP_SUMMARY  file that receives the summary table, when set

MAX_SECONDS is the job limit of 360 minutes less BUILD_SECONDS for checkout, toolchains and
the build, and less GRACE_SECONDS, the time fuzz_workers.py lets a worker run past its
budget: 21,600 - 3,600 - 600 = 17,400 seconds. Every budget in budgets.toml must fit it.

Outputs:
  matrix   JSON `{"include": [...]}`, one entry for each target that exists: `id`, `dir`,
           `bin`, `seconds`, `timeout`, `workers`, `grace`, every number as an integer
  missing  space-separated ids of the targets whose binary does not exist
  profile  the profile that was used

Usage: fuzz_matrix.py [--root DIR]
"""

from __future__ import annotations

import argparse
import json
import os
import re
import sys
import tomllib
from dataclasses import dataclass
from pathlib import Path

PROFILES = ("nightly", "round", "final")
CAMPAIGN_PROFILES = ("round", "final")
DEFAULT_TIMEOUT = 10
CAMPAIGN_WORKERS = 4
MAX_WORKERS = 4
JOB_SECONDS = 360 * 60
BUILD_SECONDS = 3600
GRACE_SECONDS = 600
MIN_SECONDS = 60
MAX_SECONDS = JOB_SECONDS - BUILD_SECONDS - GRACE_SECONDS
ID = re.compile(r"^[a-z][a-z0-9_]*$")
DIR = re.compile(r"^[a-z0-9][a-z0-9_./-]*$")


class BudgetError(ValueError):
    """budgets.toml, the profile or an override is not valid."""


@dataclass(frozen=True)
class Target:
    """One campaign target from budgets.toml."""

    id: str
    dir: str
    bin: str
    seconds: dict[str, int]
    timeout: int


def _positive_int(value: object, what: str) -> int:
    if isinstance(value, bool) or not isinstance(value, int) or value <= 0:
        raise BudgetError(f"{what} must be a positive integer, got {value!r}")
    return value


def load_targets(path: Path) -> list[Target]:
    """Read and check every target of budgets.toml, in file order."""
    data = tomllib.loads(path.read_text(encoding="utf-8"))
    table = data.get("targets")
    if not isinstance(table, dict) or not table:
        raise BudgetError(f"{path}: no [targets] table")
    targets = []
    for target_id, entry in table.items():
        if not ID.match(target_id):
            raise BudgetError(f"{path}: target id {target_id!r} is not snake_case")
        if not isinstance(entry, dict):
            raise BudgetError(f"{path}: targets.{target_id} is not a table")
        unknown = set(entry) - {"dir", "bin", "timeout", *PROFILES}
        if unknown:
            raise BudgetError(
                f"{path}: targets.{target_id} has unknown keys {sorted(unknown)}"
            )
        fuzz_dir = entry.get("dir")
        if not isinstance(fuzz_dir, str) or not DIR.match(fuzz_dir) or ".." in fuzz_dir:
            raise BudgetError(f"{path}: targets.{target_id}.dir is not a relative path")
        binary = entry.get("bin", target_id)
        if not isinstance(binary, str) or not ID.match(binary):
            raise BudgetError(f"{path}: targets.{target_id}.bin is not snake_case")
        seconds = {
            profile: _positive_int(entry.get(profile), f"targets.{target_id}.{profile}")
            for profile in PROFILES
        }
        for profile, value in seconds.items():
            if not MIN_SECONDS <= value <= MAX_SECONDS:
                raise BudgetError(
                    f"{path}: targets.{target_id}.{profile} must be from {MIN_SECONDS}"
                    f" to {MAX_SECONDS} seconds, got {value}"
                )
        timeout = _positive_int(
            entry.get("timeout", DEFAULT_TIMEOUT), f"targets.{target_id}.timeout"
        )
        targets.append(Target(target_id, fuzz_dir, binary, seconds, timeout))
    return targets


def declared_bins(root: Path, fuzz_dir: str) -> set[str]:
    """The `[[bin]]` names of the fuzz crate in `fuzz_dir`; empty when it has no manifest."""
    manifest = root / fuzz_dir / "Cargo.toml"
    if not manifest.is_file():
        return set()
    data = tomllib.loads(manifest.read_text(encoding="utf-8"))
    return {b["name"] for b in data.get("bin", []) if isinstance(b.get("name"), str)}


def ascii_count(value: str, name: str, low: int, high: int) -> int:
    """`value` as an integer from `low` to `high`; it must be ASCII digits only.

    `str.isdigit` alone accepts other scripts' digits, such as `\u0664`, which libFuzzer's
    ASCII parser would read as 0. The caller emits the returned integer, never `value`.
    """
    if not value or not value.isascii() or not value.isdigit():
        raise BudgetError(f"{name} must be ASCII digits, got {value!r}")
    number = int(value)
    if not low <= number <= high:
        raise BudgetError(f"{name} must be from {low} to {high}, got {number}")
    return number


def plan(
    root: Path, profile: str, seconds: str, workers: str
) -> tuple[list[dict[str, object]], list[str]]:
    """The matrix entries and the ids of the missing targets.

    `seconds` and `workers` are the raw inputs; an empty string is not set.
    """
    profile = profile or "nightly"
    if profile not in PROFILES:
        raise BudgetError(
            f"profile must be one of {', '.join(PROFILES)}, got {profile!r}"
        )
    if profile in CAMPAIGN_PROFILES and (seconds or workers):
        raise BudgetError(
            f"a {profile} run takes the seconds of budgets.toml and {CAMPAIGN_WORKERS}"
            " workers; leave the seconds and workers inputs empty"
        )
    override = (
        ascii_count(seconds, "seconds", MIN_SECONDS, MAX_SECONDS) if seconds else None
    )
    if profile in CAMPAIGN_PROFILES:
        count = CAMPAIGN_WORKERS
    else:
        count = ascii_count(workers, "workers", 1, MAX_WORKERS) if workers else 1
    include: list[dict[str, object]] = []
    missing: list[str] = []
    bins: dict[str, set[str]] = {}
    for target in load_targets(root / "fuzz" / "budgets.toml"):
        if target.dir not in bins:
            bins[target.dir] = declared_bins(root, target.dir)
        if target.bin not in bins[target.dir]:
            missing.append(target.id)
            continue
        include.append(
            {
                "id": target.id,
                "dir": target.dir,
                "bin": target.bin,
                "seconds": override or target.seconds[profile],
                "timeout": target.timeout,
                "workers": count,
                "grace": GRACE_SECONDS,
            }
        )
    return include, missing


def summary(profile: str, include: list[dict[str, object]], missing: list[str]) -> str:
    """A Markdown summary of the plan for the job summary."""
    lines = [
        f"### Fuzz plan: profile `{profile}`",
        "",
        "| Target | Directory | Seconds | Workers |",
        "| --- | --- | --- | --- |",
    ]
    lines += [
        f"| `{e['id']}` | `{e['dir']}` | {e['seconds']} | {e['workers']} |"
        for e in include
    ]
    if missing:
        lines += [
            "",
            "Skipped, because the binary does not exist yet: "
            + ", ".join(f"`{m}`" for m in missing)
            + ".",
        ]
        if profile != "nightly":
            lines.append("The `campaign` job fails this run, so it cannot pass a round.")
    return "\n".join(lines) + "\n"


def main(argv: list[str] | None = None) -> int:
    parser = argparse.ArgumentParser(description="Plan the Rust fuzzing matrix.")
    parser.add_argument("--root", type=Path, default=Path(__file__).resolve().parents[2])
    args = parser.parse_args(argv)
    profile = os.environ.get("FUZZ_PROFILE", "") or "nightly"
    try:
        include, missing = plan(
            args.root,
            profile,
            os.environ.get("FUZZ_SECONDS", ""),
            os.environ.get("FUZZ_WORKERS", ""),
        )
    except (BudgetError, tomllib.TOMLDecodeError, OSError) as err:
        print(f"::error::fuzz_matrix: {err}", file=sys.stderr)
        return 1
    if not include:
        print("::error::fuzz_matrix: no target of budgets.toml exists", file=sys.stderr)
        return 1
    outputs = {
        "matrix": json.dumps({"include": include}, separators=(",", ":")),
        "missing": " ".join(missing),
        "profile": profile,
    }
    output = os.environ.get("GITHUB_OUTPUT")
    if output:
        with open(output, "a", encoding="utf-8") as handle:
            for key, value in outputs.items():
                handle.write(f"{key}={value}\n")
    else:
        print(json.dumps(outputs, indent=2))
    step_summary = os.environ.get("GITHUB_STEP_SUMMARY")
    if step_summary:
        with open(step_summary, "a", encoding="utf-8") as handle:
            handle.write(summary(profile, include, missing))
    for target_id in missing:
        print(
            f"::notice::fuzz target {target_id} does not exist yet; skipped",
            file=sys.stderr,
        )
    return 0


if __name__ == "__main__":
    sys.exit(main())
