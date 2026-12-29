#!/usr/bin/env python3
"""Judge the heavy tier from the jobs of the current run attempt.

A hosted runner is sometimes never assigned: GitHub cancels or abandons the leg after
about 15 minutes with no step started and no runner (nightly run 52425930534, bead
slopvac-8l4.23.177.102). That is a capacity failure, not a failure of the code, so the
gate reports such a leg as "no runner" and fails only for a leg that failed. At least one
leg must have succeeded, so a tier in which no leg ran never passes. A leg that is not
there fails the gate too. `--strict` fails on a leg with no runner as well; the release
candidate uses it. Nothing here re-runs a leg.

Reads the jobs as JSON lines (`gh api --paginate --jq '.jobs[]'`) on stdin. Exit 0 when
the tier passes, 1 when it does not, 2 when stdin is not JSON lines. Writes a Markdown
summary to stdout.
"""

from __future__ import annotations

import argparse
import json
import sys
from collections.abc import Iterable, Mapping

# The display names of heavy.yml's `rust` matrix legs, as each caller's `heavy` job shows them.
LEG_PREFIX = "heavy / Rust ("
NO_RUNNER_CONCLUSIONS = frozenset({"cancelled", "abandoned"})


def is_leg(job: Mapping[str, object]) -> bool:
    name = job.get("name")
    return isinstance(name, str) and name.startswith(LEG_PREFIX)


def has_no_runner(job: Mapping[str, object]) -> bool:
    """A leg that GitHub cancelled or abandoned before it assigned a runner.

    A missing or null field may mean the job started, so only an empty `steps` array and
    an empty runner name count.
    """
    return (
        job.get("conclusion") in NO_RUNNER_CONCLUSIONS
        and job.get("steps") == []
        and job.get("runner_name") == ""
    )


def judge(jobs: Iterable[Mapping[str, object]], *, strict: bool) -> tuple[bool, str]:
    legs = [job for job in jobs if is_leg(job)]
    passed = [job for job in legs if job.get("conclusion") == "success"]
    no_runner = [job for job in legs if has_no_runner(job)]
    failed = [job for job in legs if job not in passed and job not in no_runner]
    if strict:
        failed += no_runner
        no_runner = []
    lines = [f"### heavy gate: {len(passed)} of {len(legs)} legs succeeded"]
    lines += [f"- failed: {job.get('name')} ({job.get('conclusion')})" for job in failed]
    lines += [f"- no runner: {job.get('name')} ({job.get('conclusion')})" for job in no_runner]
    ok = bool(passed) and not failed
    if not legs:
        lines.append("- no heavy leg found in this run")
    elif not passed and not failed:
        lines.append("- no leg ran to success")
    return ok, "\n".join(lines) + "\n"


def main(argv: list[str]) -> int:
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("--strict", action="store_true")
    args = parser.parse_args(argv)
    try:
        jobs = [json.loads(line) for line in sys.stdin if line.strip()]
    except json.JSONDecodeError as err:
        print(f"jobs are not JSON lines: {err.msg}", file=sys.stderr)
        return 2
    if not all(isinstance(job, dict) for job in jobs):
        print("jobs are not JSON objects", file=sys.stderr)
        return 2
    ok, summary = judge(jobs, strict=args.strict)
    sys.stdout.write(summary)
    return 0 if ok else 1


if __name__ == "__main__":
    sys.exit(main(sys.argv[1:]))
