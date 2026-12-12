#!/usr/bin/env python3
"""Run libFuzzer workers side by side on one corpus and fail on any worker's failure.

The Rust fuzzing workflow runs this script instead of libFuzzer's `-fork` mode. Fork mode
can report success when a worker fails while the parent shuts down at its time budget.
Here every worker is its own process, and the script checks each one.

Each worker runs `COMMAND... -artifact_prefix=<artifacts>/w<N>/ -max_total_time=<seconds>`
and writes its output to `<logs>/w<N>.log`. COMMAND must therefore end in libFuzzer
arguments, such as `cargo fuzz run T CORPUS -- -timeout=10`. The workers share the corpus
directory that COMMAND names.

The run fails, with exit code 1 and a `::error::` line that names the worker's log, when:
  - a worker exits non-zero;
  - a `crash-`, `timeout-`, `oom-` or `leak-` file exists under any worker's prefix;
  - a worker still runs at the deadline, `seconds` plus `grace`. The script kills it.

Usage: fuzz_workers.py --workers N --seconds S --grace G --artifacts DIR --logs DIR
       -- COMMAND...
"""

from __future__ import annotations

import argparse
import os
import signal
import subprocess
import sys
import time
from dataclasses import dataclass
from pathlib import Path

MAX_WORKERS = 4
MAX_GRACE = 900
FINDINGS = ("crash-", "timeout-", "oom-", "leak-")
# Seconds a worker gets to exit after SIGTERM before SIGKILL.
TERM_WAIT = 10
TAIL_LINES = 40


class UsageError(ValueError):
    """An argument is not valid."""


def ascii_count(value: str, name: str, low: int, high: int) -> int:
    """`value` as an integer from `low` to `high`; it must be ASCII digits only."""
    if not value or not value.isascii() or not value.isdigit():
        raise UsageError(f"{name} must be ASCII digits, got {value!r}")
    number = int(value)
    if not low <= number <= high:
        raise UsageError(f"{name} must be from {low} to {high}, got {number}")
    return number


@dataclass
class Worker:
    """One libFuzzer process."""

    number: int
    prefix: Path
    log: Path
    process: subprocess.Popen[bytes]
    overran: bool = False


def start(
    command: list[str], number: int, seconds: int, artifacts: Path, logs: Path
) -> Worker:
    prefix = artifacts / f"w{number}"
    prefix.mkdir(parents=True, exist_ok=True)
    log = logs / f"w{number}.log"
    args = [*command, f"-artifact_prefix={prefix}/", f"-max_total_time={seconds}"]
    with log.open("wb") as out:
        # A session of its own, so a kill at the deadline reaches the whole process group.
        process = subprocess.Popen(
            args, stdout=out, stderr=subprocess.STDOUT, start_new_session=True
        )
    return Worker(number, prefix, log, process)


def stop(worker: Worker) -> None:
    """Kill a worker's process group: SIGTERM, then SIGKILL."""
    for sig in (signal.SIGTERM, signal.SIGKILL):
        try:
            os.killpg(worker.process.pid, sig)
        except ProcessLookupError:
            return
        try:
            worker.process.wait(timeout=TERM_WAIT)
            return
        except subprocess.TimeoutExpired:
            continue


def wait_all(workers: list[Worker], deadline: float) -> None:
    """Wait for every worker; kill those still running at `deadline`."""
    for worker in workers:
        remaining = max(0.0, deadline - time.monotonic())
        try:
            worker.process.wait(timeout=remaining)
        except subprocess.TimeoutExpired:
            worker.overran = True
            stop(worker)


def findings(worker: Worker) -> list[Path]:
    return sorted(
        p for p in worker.prefix.rglob("*") if p.is_file() and p.name.startswith(FINDINGS)
    )


def tail(log: Path) -> str:
    lines = log.read_text(encoding="utf-8", errors="replace").splitlines()
    return "\n".join(lines[-TAIL_LINES:])


def failures(workers: list[Worker], seconds: int, grace: int) -> list[str]:
    """One message for each failed worker."""
    messages = []
    for worker in workers:
        name = f"worker {worker.number} (log {worker.log})"
        if worker.overran:
            messages.append(
                f"{name} still ran {grace} s past -max_total_time={seconds} and was killed"
            )
        elif worker.process.returncode != 0:
            messages.append(f"{name} exited {worker.process.returncode}")
        found = findings(worker)
        if found:
            messages.append(f"{name} wrote {', '.join(str(p) for p in found)}")
    return messages


def main(argv: list[str] | None = None) -> int:
    parser = argparse.ArgumentParser(description="Run libFuzzer workers side by side.")
    parser.add_argument("--workers", required=True)
    parser.add_argument("--seconds", required=True)
    parser.add_argument("--grace", required=True)
    parser.add_argument("--artifacts", type=Path, required=True)
    parser.add_argument("--logs", type=Path, required=True)
    parser.add_argument("command", nargs=argparse.REMAINDER)
    args = parser.parse_args(argv)
    command = args.command[1:] if args.command[:1] == ["--"] else args.command
    try:
        count = ascii_count(args.workers, "workers", 1, MAX_WORKERS)
        seconds = ascii_count(args.seconds, "seconds", 1, 2**31 - 1)
        grace = ascii_count(args.grace, "grace", 1, MAX_GRACE)
        if not command:
            raise UsageError("no worker command after --")
    except UsageError as err:
        print(f"::error::fuzz_workers: {err}", file=sys.stderr)
        return 2
    args.logs.mkdir(parents=True, exist_ok=True)
    deadline = time.monotonic() + seconds + grace
    workers = [
        start(command, n, seconds, args.artifacts, args.logs) for n in range(1, count + 1)
    ]
    try:
        wait_all(workers, deadline)
    finally:
        for worker in workers:
            if worker.process.poll() is None:
                stop(worker)
    messages = failures(workers, seconds, grace)
    for message in messages:
        print(f"::error::fuzz_workers: {message}", file=sys.stderr)
    for worker in workers:
        if any(m.startswith(f"worker {worker.number} ") for m in messages):
            print(
                f"::group::{worker.log}\n{tail(worker.log)}\n::endgroup::",
                file=sys.stderr,
            )
    if messages:
        return 1
    print(f"{count} workers ran {seconds} s each with no finding.")
    return 0


if __name__ == "__main__":
    sys.exit(main())
