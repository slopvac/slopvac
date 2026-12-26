#!/usr/bin/env python3
"""Pick the one heavy leg of a failed Nightly first attempt that GitHub never started.

GitHub sometimes never acquires a hosted runner for a heavy leg and cancels the job
after about 16 minutes with no step started (bead slopvac-8l4.14.115, Nightly run
51037264752). Such a job is a `heavy / Rust (...)` matrix leg of attempt 1, cancelled,
with an empty `steps` array and no runner: `runner_id` 0 and `runner_name` empty. Any
other job, or a missing or null field, may have started, so it is never re-run.

Exactly one such leg is re-run. With two or more, none is: one job re-run starts attempt
2, and GitHub refuses a second request while that attempt runs, so a partial recovery
would still fail the heavy gate. Re-run those by hand.

Reads the jobs of attempt 1 as JSON lines (`gh api --paginate --jq '.jobs[]'`) on stdin,
and takes the run conclusion and attempt on the command line. Prints `job=<id>` or
`job=none` and exits 0. Exit 2 when stdin is not valid JSON lines.
"""

from __future__ import annotations

import argparse
import json
import sys
from collections.abc import Iterable

# The display names of the heavy.yml `rust` matrix as Nightly's `heavy` job calls it.
# tests/test_nightly_rerun.py checks this set against the matrix.
HEAVY_LEGS = frozenset(
    f"heavy / Rust ({leg})"
    for leg in (
        "linux-x64 1/2",
        "linux-x64 2/2",
        "linux-arm64",
        "linux-x64-musl",
        "linux-arm64-musl",
        "macos-arm64",
    )
)


def is_zero(value: object) -> bool:
    """An integer 0, not `False` or `None`."""
    return type(value) is int and value == 0


def never_started(job: dict) -> bool:
    """A heavy leg of attempt 1 that GitHub cancelled before it assigned a runner."""
    return (
        job.get("name") in HEAVY_LEGS
        and job.get("conclusion") == "cancelled"
        and type(job.get("run_attempt")) is int
        and job.get("run_attempt") == 1
        and job.get("steps") == []
        and is_zero(job.get("runner_id"))
        and job.get("runner_name") == ""
    )


def rerun_job(jobs: Iterable[dict], conclusion: str, attempt: int) -> int | None:
    """The id of the one leg to re-run, or None.

    A run the person cancelled has conclusion `cancelled`, not `failure`, so it is
    left alone.
    """
    if attempt != 1 or conclusion != "failure":
        return None
    candidates = [job for job in jobs if never_started(job)]
    if len(candidates) != 1 or type(candidates[0].get("id")) is not int:
        if len(candidates) > 1:
            print(f"{len(candidates)} legs never started; re-run them by hand", file=sys.stderr)
        return None
    return candidates[0]["id"]


def main(argv: list[str]) -> int:
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("--conclusion", required=True)
    parser.add_argument("--attempt", required=True, type=int)
    args = parser.parse_args(argv)
    try:
        jobs = [json.loads(line) for line in sys.stdin if line.strip()]
    except json.JSONDecodeError as err:
        print(f"jobs are not JSON lines: {err.msg}", file=sys.stderr)
        return 2
    if not all(isinstance(job, dict) for job in jobs):
        print("jobs are not JSON objects", file=sys.stderr)
        return 2
    job = rerun_job(jobs, args.conclusion, args.attempt)
    print(f"job={'none' if job is None else job}")
    return 0


if __name__ == "__main__":
    sys.exit(main(sys.argv[1:]))
