#!/usr/bin/env python3
"""Decide whether a finished Nightly run needs one re-run of its failed jobs.

GitHub sometimes never acquires a hosted runner for a heavy leg and cancels the job
after about 16 minutes with no step started (bead slopvac-8l4.14.115). A real failure
has started steps, so it is never re-run. Only the first attempt is re-run: attempt 2
goes through `heavy-gate` and fails closed.

Reads the run's jobs as JSON lines (`gh api --paginate --jq '.jobs[]'`) on stdin, and
takes the run conclusion and attempt on the command line. Prints `rerun=true` or
`rerun=false` and exits 0. Exit 2 when stdin is not valid JSON lines.
"""

from __future__ import annotations

import argparse
import json
import sys
from collections.abc import Iterable


def never_started(job: dict) -> bool:
    """A job GitHub cancelled before any step ran."""
    return job.get("conclusion") == "cancelled" and not job.get("steps")


def should_rerun(jobs: Iterable[dict], conclusion: str, attempt: int) -> bool:
    """True for a failed first attempt that holds a cancelled job with no steps.

    A run the person cancelled has conclusion `cancelled`, not `failure`, so it is
    left alone.
    """
    if attempt != 1 or conclusion != "failure":
        return False
    return any(never_started(job) for job in jobs)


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
    print(f"rerun={str(should_rerun(jobs, args.conclusion, args.attempt)).lower()}")
    return 0


if __name__ == "__main__":
    sys.exit(main(sys.argv[1:]))
