#!/usr/bin/env python3
"""Measure an installed slopvac binary: peak RSS, output size, binary size, and time.

Stdlib only, plus a C compiler (`cc`) on Linux, where each timed run goes through
the small shim in maxrss.c so peak RSS excludes this interpreter. One more run per
scenario sends the command's stdout and stderr to a file and counts their bytes. The
budgets cover peak RSS, output bytes and binary size; the times are reported and never
budgeted. It does not gate unless --enforce is passed with a budgets file. Run
`binary_bench.py run --binary PATH`, then compare two JSON results with
`binary_bench.py compare BASE HEAD`.
"""

from __future__ import annotations

import argparse
import json
import math
import os
import platform
import re
import select
import shutil
import signal
import stat
import statistics
import subprocess
import sys
import tempfile
import time
import tomllib
from pathlib import Path
from typing import Any

ROOT = Path(__file__).resolve().parents[2]
SCENARIOS = ROOT / "scripts/perf/binary-scenarios.toml"
LAUNCHER_SOURCE = ROOT / "scripts/perf/maxrss.c"
# The shim's one stdout line: elapsed nanoseconds, wait status, raw ru_maxrss.
RECORD = re.compile(rb"(\d+) (\d+) (\d+)\n")
SCHEMA = 1
WARMUP = 3
RUNS = 20


def percentile(values: list[float], fraction: float) -> float:
    """Nearest-rank percentile of a non-empty list."""
    ordered = sorted(values)
    rank = max(1, math.ceil(fraction * len(ordered)))
    return ordered[rank - 1]


def rss_kb(raw: int) -> int:
    """ru_maxrss is bytes on macOS and kilobytes elsewhere."""
    return raw // 1024 if sys.platform == "darwin" else raw


def summarize(times_ms: list[float], rss: list[int]) -> dict[str, Any]:
    return {
        "median_ms": round(statistics.median(times_ms), 3),
        "p95_ms": round(percentile(times_ms, 0.95), 3),
        "min_ms": round(min(times_ms), 3),
        "max_ms": round(max(times_ms), 3),
        "peak_rss_kb": max(rss),
        "runs": len(times_ms),
    }


def load_scenarios(path: Path = SCENARIOS) -> list[dict[str, Any]]:
    with path.open("rb") as handle:
        scenarios = tomllib.load(handle).get("scenario", [])
    names = [s["name"] for s in scenarios]
    if len(names) != len(set(names)):
        raise ValueError("duplicate scenario names")
    return scenarios


# Exit status for a measuring tool that is missing or broken (no `cc`, a shim
# that does not build or start). Status 2 stays for a bad target or bad usage,
# so a caller can report the tool as incomplete and still fail a broken target.
EXIT_TOOLING = 3
LAUNCH_CHECK_TIMEOUT_S = 5
# The hang guard: every measured or setup command gets this long, counted from before its
# launch. The CI job timeout stays the outer bound; the guard turns one hung command into a
# named failure early. A command killed at the deadline gets REAP_GRACE_S to leave the kernel.
HANG_DEADLINE_S = 120.0
REAP_GRACE_S = 5.0


class LauncherError(RuntimeError):
    """The Linux measuring shim could not be built or did not report."""


class ToolingError(LauncherError):
    """The measuring tool itself is missing or unusable, not the target."""


class HangError(LauncherError):
    """A command outlived its deadline and was killed: a failure of the target."""


def _await_exit(pid: int, deadline: float) -> bool:
    """Block until the unreaped child `pid` has exited (True) or the monotonic `deadline`
    passes (False). Reaps nothing: the child stays a zombie, so its pid and group id stay
    ours. Without os.pidfd_open (not Linux) it cannot watch the child without reaping it, so
    it returns True at once and the caller's blocking wait4 is unguarded; the CI job timeout
    bounds that case.
    """
    open_pidfd = getattr(os, "pidfd_open", None)
    if open_pidfd is None:
        return True
    try:
        descriptor = open_pidfd(pid)
    except OSError:
        return True
    try:
        poller = select.poll()
        poller.register(descriptor, select.POLLIN)
        while (remaining := deadline - time.monotonic()) > 0:
            if poller.poll(math.ceil(remaining * 1000)):
                return True
        return False
    finally:
        os.close(descriptor)


def _reap_supervised(
    process: subprocess.Popen[bytes], deadline: float
) -> tuple[int, Any]:
    """Reap `process` once it exits; past the deadline kill its group first.

    The leader is reaped only here, and only after the last signal to its group: while it
    is unreaped (running or a zombie) its pid is not reusable, and it is the group id, so
    the SIGKILL below can never reach an unrelated group. The group is killed once, then
    the leader gets REAP_GRACE_S to exit; a leader that does not (a kernel stall) stays
    unreaped and the guard reports it rather than block.
    """
    pid = process.pid
    if not _await_exit(pid, deadline):
        os.killpg(pid, signal.SIGKILL)
        gone = _await_exit(pid, time.monotonic() + REAP_GRACE_S)
        if gone:
            os.wait4(pid, 0)
        raise HangError(
            f"{process.args!r} outlived its {HANG_DEADLINE_S:.0f} s deadline and was killed"
            + ("" if gone else "; it did not exit after SIGKILL")
        )
    _, status, usage = os.wait4(pid, 0)
    process.returncode = os.waitstatus_to_exitcode(status)
    return status, usage


def run_supervised(
    command: list[str],
    env: dict[str, str],
    cwd: Path | None,
    stdout: Any,
    stderr: Any,
) -> tuple[int, Any]:
    """Run `command` in a group of its own under the hang deadline; return its wait status
    and resource usage. The deadline starts before the launch."""
    deadline = time.monotonic() + HANG_DEADLINE_S
    # The command is built from the scenario file, not from untrusted input.
    process = subprocess.Popen(
        command,
        stdout=stdout,
        stderr=stderr,
        env=env,
        cwd=cwd,
        start_new_session=True,
    )
    return _reap_supervised(process, deadline)


def build_launcher(directory: Path) -> Path | None:
    """Compile the measuring shim into directory on Linux; None elsewhere.

    A Linux child's ru_maxrss keeps the RSS high-water mark of the process
    that forked it, so a child forked by this interpreter reads as at least
    the interpreter's size. The shim is a small C parent that forks, execs
    and wait4s the command. macOS does not carry the parent's RSS, so it
    keeps the direct path.
    """
    if sys.platform != "linux":
        return None
    launcher = directory / "maxrss"
    try:
        subprocess.run(
            ["cc", "-O2", "-o", str(launcher), str(LAUNCHER_SOURCE)],
            capture_output=True,
            text=True,
            check=True,
        )
    except OSError as error:
        raise ToolingError(
            f"cannot run cc to build {LAUNCHER_SOURCE}: {error}"
        ) from error
    except subprocess.CalledProcessError as error:
        raise ToolingError(
            f"cc failed to build {LAUNCHER_SOURCE}: {error.stderr.strip()}"
        ) from error
    return launcher


def run_once(
    command: list[str],
    env: dict[str, str],
    launcher: Path | None = None,
    cwd: Path | None = None,
) -> tuple[float, int, int]:
    """Run once; return wall milliseconds, exit code and peak RSS in KB."""
    if launcher is not None:
        return run_launched(launcher, command, env, cwd)
    start = time.perf_counter()
    status, usage = run_supervised(
        command, env, cwd, subprocess.DEVNULL, subprocess.DEVNULL
    )
    elapsed = (time.perf_counter() - start) * 1000
    return elapsed, os.waitstatus_to_exitcode(status), rss_kb(usage.ru_maxrss)


def run_launched(
    launcher: Path, command: list[str], env: dict[str, str], cwd: Path | None = None
) -> tuple[float, int, int]:
    """Run once through the shim, which times the command from fork to wait4."""
    with tempfile.TemporaryFile() as record_file, tempfile.TemporaryFile() as error_file:
        try:
            status, _ = run_supervised(
                [str(launcher), *command], env, cwd, record_file, error_file
            )
        except OSError as error:
            raise ToolingError(f"cannot start the measuring shim: {error}") from error
        shim_code = os.waitstatus_to_exitcode(status)
        record_file.seek(0)
        stdout = record_file.read()
        error_file.seek(0)
        stderr = error_file.read()
    record = RECORD.fullmatch(stdout)
    if shim_code != 0 or record is None:
        # The shim's stderr can echo a path that is not valid UTF-8.
        diagnostic = stderr.decode("utf-8", errors="replace").strip()
        raise LauncherError(f"measuring shim exited {shim_code}: {diagnostic}")
    elapsed_ns, status, raw = (int(field) for field in record.groups())
    return elapsed_ns / 1_000_000, os.waitstatus_to_exitcode(status), rss_kb(raw)


# The only variables of the bench's own environment that a measured command gets. Any
# other can change what the binary prints: SLOPVAC_LOG adds log records, COLUMNS the
# line width, GITHUB_ACTIONS the escape of stderr, and LD_DEBUG makes the loader print
# to stderr before slopvac starts.
PASSED_ENV = ("PATH", "TMPDIR")


def measured_env(scratch: Path) -> dict[str, str]:
    """The environment of every measured command: PASSED_ENV, per-user directories in
    scratch, the C locale, no colour and no update check.

    The trust record that a setup step writes then lives in scratch, and no trust,
    cache or plugin state of the user leaks in. SLOPVAC_OFFLINE stays unset: `review`
    refuses to run offline, and each setup step passes --offline itself.
    """
    home = scratch / "home"
    env = {name: os.environ[name] for name in PASSED_ENV if name in os.environ}
    env.update(
        HOME=str(home),
        XDG_CACHE_HOME=str(home / "cache"),
        XDG_CONFIG_HOME=str(home / "config"),
        XDG_DATA_HOME=str(home / "data"),
        XDG_STATE_HOME=str(home / "state"),
        LANG="C",
        NO_COLOR="1",
        SLOPVAC_NO_UPDATE_CHECK="1",
    )
    return env


def run_setup(
    binary: Path, steps: list[list[str]], env: dict[str, str], cwd: Path
) -> int:
    """Run each setup step once, unmeasured; return the first nonzero exit code, else 0."""
    for step in steps:
        status, _ = run_supervised(
            [str(binary), *step], env, cwd, subprocess.DEVNULL, subprocess.DEVNULL
        )
        code = os.waitstatus_to_exitcode(status)
        if code != 0:
            return code
    return 0


def count_output(
    command: list[str], env: dict[str, str], cwd: Path | None = None
) -> tuple[int, int]:
    """Run once without the shim; return the exit code and the bytes of stdout and stderr.

    Both streams go to one unnamed temporary file, so the count is what the command
    printed, however busy the machine is, and the bench holds none of the bytes.
    """
    with tempfile.TemporaryFile() as sink:
        status, _ = run_supervised(command, env, cwd, sink, subprocess.STDOUT)
        code = os.waitstatus_to_exitcode(status)
        return code, os.fstat(sink.fileno()).st_size


def measure(
    binary: Path, scenario: dict[str, Any], runs: int, warmup: int
) -> dict[str, Any]:
    """Measure one scenario.

    A scenario runs in the environment of `measured_env`. A scenario with `project`
    runs in a copy of that directory (relative to the repository root). Its `setup`
    steps run once, unmeasured, before the warm-up runs. A setup step that
    exits nonzero records the scenario as an error with that exit code. Any other
    scenario runs in the repository root: slopvac prints a path relative to the
    working directory, so the output bytes do not depend on where the bench runs.

    One run after the timed ones counts the output bytes (`count_output`); a cold
    scenario gives it a fresh cache too.
    """
    accepted = set(scenario.get("accept_exits", [0]))
    args = [str(a).replace("{root}", str(ROOT)) for a in scenario.get("args", [])]
    command = [str(binary), *args]
    times: list[float] = []
    rss: list[int] = []
    with tempfile.TemporaryDirectory(prefix="slopvac-bench-") as scratch:
        launcher = build_launcher(Path(scratch))
        cwd = ROOT
        base_env = measured_env(Path(scratch))
        if "project" in scenario:
            cwd = Path(scratch) / "project"
            shutil.copytree(ROOT / scenario["project"], cwd, symlinks=True)
            code = run_setup(binary, scenario.get("setup", []), base_env, cwd)
            if code != 0:
                return {"name": scenario["name"], "status": "error", "exit_code": code}

        def run_env(index: int) -> dict[str, str]:
            env = dict(base_env)
            if scenario.get("cold"):
                cache = Path(scratch) / f"cache-{index}"
                env["XDG_CACHE_HOME"] = str(cache)
                env["SLOPVAC_CACHE_DIR"] = str(cache)
            return env

        for index in range(warmup + runs):
            elapsed, code, peak = run_once(command, run_env(index), launcher, cwd)
            if code not in accepted:
                return {"name": scenario["name"], "status": "error", "exit_code": code}
            if index >= warmup:
                times.append(elapsed)
                rss.append(peak)
        code, output_bytes = count_output(command, run_env(warmup + runs), cwd)
        if code not in accepted:
            return {"name": scenario["name"], "status": "error", "exit_code": code}
    return {
        "name": scenario["name"],
        "status": "ok",
        "output_bytes": output_bytes,
        **summarize(times, rss),
    }


def version_of(binary: Path) -> str:
    try:
        out = subprocess.run(
            [str(binary), "--version"],
            capture_output=True,
            text=True,
            timeout=30,
            check=False,
        )
    except OSError:
        return "unknown"
    return out.stdout.strip() or "unknown"


# Budgeted values: a size or a peak that the machine's load does not move. Every scenario
# budgets peak RSS; an output budget is optional. No time is a budget key, so a
# `median_ms` or `p95_ms` entry is an unknown key: a wall-clock ceiling on a shared
# runner fails on a busy neighbour. The times are reported only (`timing_report`).
BUDGET_KEYS = ("peak_rss_kb",)
OPTIONAL_BUDGET_KEYS = ("output_bytes",)
BUDGET_FILE_KEYS = ("binary_size_bytes", "scenario")


def _limit_error(label: str, value: Any) -> str | None:
    """An error when `value` is not a finite number above zero; a bool is not a number."""
    if isinstance(value, bool) or not isinstance(value, int | float):
        return f"{label} {value!r} is not a positive finite number"
    # An int is finite however large; math.isfinite would overflow converting it to a float.
    if isinstance(value, float) and not math.isfinite(value):
        return f"{label} {value!r} is not a positive finite number"
    if value <= 0:
        return f"{label} {value!r} is not a positive finite number"
    return None


def budget_errors(budgets: dict[str, Any]) -> list[str]:
    """Return one line per schema error of a budget file.

    The file holds `binary_size_bytes` and a `scenario` table, and nothing else. Each
    scenario entry holds every key of BUDGET_KEYS, and may hold the keys of
    OPTIONAL_BUDGET_KEYS. Every limit is a finite number above zero. A missing
    `binary_size_bytes` is not a schema error: `check_budgets` reports it as a missing
    budget.
    """
    errors = [f"unknown key {key}" for key in budgets if key not in BUDGET_FILE_KEYS]
    if "binary_size_bytes" in budgets:
        error = _limit_error("binary_size_bytes", budgets["binary_size_bytes"])
        if error:
            errors.append(error)
    scenarios = budgets.get("scenario", {})
    if not isinstance(scenarios, dict):
        return [*errors, "scenario is not a table"]
    for name, limits in scenarios.items():
        errors.extend(_scenario_budget_errors(name, limits))
    return errors


def _scenario_budget_errors(name: str, limits: Any) -> list[str]:
    """The schema errors of the budget entry of one scenario."""
    if not isinstance(limits, dict):
        return [f"{name}: budget is not a table"]
    errors = [
        f"{name}: unknown budget key {key}"
        for key in limits
        if key not in (*BUDGET_KEYS, *OPTIONAL_BUDGET_KEYS)
    ]
    errors.extend(f"{name}: {key} has no budget" for key in BUDGET_KEYS if key not in limits)
    for key in (*BUDGET_KEYS, *OPTIONAL_BUDGET_KEYS):
        error = _limit_error(f"{name}: {key}", limits[key]) if key in limits else None
        if error:
            errors.append(error)
    return errors


def check_budgets(
    result: dict[str, Any], budgets: dict[str, Any], *, full_run: bool = True
) -> list[str]:
    """Return one line per budget violation; budgets are upper bounds.

    A budget file that breaks the schema (`budget_errors`) is reported and nothing is
    compared. Otherwise the check walks the scenarios that the run measured, so nothing it
    measured or failed to measure goes unchecked. A scenario with no budget entry, a
    scenario that was not measured, and a budgeted value that the result lacks are each a
    violation. So is a missing binary size budget. A full run (`full_run`, every scenario of
    the scenario file) must measure at least one scenario and every budgeted one. Only a run
    of chosen scenarios (`--scenario`) skips the budgets it did not choose.
    """
    errors = budget_errors(budgets)
    if errors:
        return [f"budgets: {error}" for error in errors]
    over: list[str] = []
    size_limit = budgets.get("binary_size_bytes")
    if size_limit is None:
        over.append("binary size: no budget entry")
    elif result["binary_size_bytes"] > size_limit:
        over.append(f"binary size {result['binary_size_bytes']} > {size_limit} bytes")
    limits_by_name = budgets.get("scenario", {})
    if full_run and not result["scenarios"]:
        over.append("no scenario measured")
    for found in result["scenarios"]:
        over.extend(_scenario_violations(found, limits_by_name.get(found["name"])))
    if full_run:
        measured = {found["name"] for found in result["scenarios"]}
        over.extend(
            f"{name}: budgeted but not measured"
            for name in limits_by_name
            if name not in measured
        )
    return over


def _scenario_violations(
    found: dict[str, Any], limits: dict[str, Any] | None
) -> list[str]:
    """The violations of one measured scenario against its schema-checked `limits`."""
    name = found["name"]
    over = [] if limits is not None else [f"{name}: no budget entry"]
    if found.get("status") != "ok":
        return [*over, f"{name}: no measurement (exit {found.get('exit_code')})"]
    if limits is None:
        return over
    for key in (*BUDGET_KEYS, *OPTIONAL_BUDGET_KEYS):
        if key not in limits:
            continue
        value = found.get(key)
        if value is None:
            over.append(f"{name}: {key} not measured")
        elif value > limits[key]:
            over.append(f"{name}: {key} {value} > {limits[key]}")
    return over


def timing_report(result: dict[str, Any]) -> str:
    """A Markdown table of every measured value, times included; it never fails a run."""
    lines = [
        "### Installed binary measurements",
        "",
        "Budgeted: output bytes, peak RSS and binary size. "
        "The times are a report only: no budget reads them.",
        "",
        "| Scenario | Output bytes | Peak RSS KB | Median ms | p95 ms |",
        "|---|---:|---:|---:|---:|",
    ]
    for found in result["scenarios"]:
        if found.get("status") != "ok":
            lines.append(f"| {found['name']} | exit {found.get('exit_code')} | | | |")
            continue
        keys = ("output_bytes", "peak_rss_kb", "median_ms", "p95_ms")
        cells = [str(found.get(key, "n/a")) for key in keys]
        lines.append(f"| {found['name']} | " + " | ".join(cells) + " |")
    lines.append(f"\nBinary size: {result['binary_size_bytes']} bytes")
    return "\n".join(lines) + "\n"


def write_report(result: dict[str, Any]) -> None:
    """Print the report on stderr, and add it to the job summary in GitHub Actions.

    The job summary is a courtesy. The bench opens the path without blocking and writes
    only to a regular file; a path that it cannot open, or that is no regular file (a
    FIFO with no reader, a directory, a device), gets a note on stderr and does not
    change the exit code.
    """
    report = timing_report(result)
    sys.stderr.write(report)
    summary = os.environ.get("GITHUB_STEP_SUMMARY")
    if not summary:
        return
    flags = os.O_WRONLY | os.O_APPEND | os.O_NONBLOCK | os.O_CLOEXEC
    try:
        descriptor = os.open(summary, flags)
    except OSError as error:
        print(
            f"note: cannot add the report to the job summary {summary}: {error}",
            file=sys.stderr,
        )
        return
    try:
        if not stat.S_ISREG(os.fstat(descriptor).st_mode):
            print(
                f"note: cannot add the report to the job summary {summary}:"
                " not a regular file",
                file=sys.stderr,
            )
            return
        with os.fdopen(descriptor, "a", encoding="utf-8", closefd=False) as handle:
            handle.write(report)
    except OSError as error:
        print(
            f"note: cannot add the report to the job summary {summary}: {error}",
            file=sys.stderr,
        )
    finally:
        os.close(descriptor)


def regressed(base: float, head: float, max_ratio: float, min_delta: float) -> bool:
    """Slower by more than the ratio AND by more than the absolute floor."""
    return head > base * max_ratio and head - base > min_delta


def compare_table(
    base: dict[str, Any], head: dict[str, Any], ratio: float, delta_ms: float
) -> tuple[str, bool]:
    lines = [
        "| Scenario | Base median ms | Head median ms | Change | Peak RSS KB |",
        "|---|---:|---:|---:|---:|",
    ]
    any_regressed = False
    base_by_name = {s["name"]: s for s in base["scenarios"]}
    for scenario in head["scenarios"]:
        before = base_by_name.get(scenario["name"])
        if scenario["status"] != "ok" or before is None or before["status"] != "ok":
            lines.append(f"| {scenario['name']} | n/a | n/a | not comparable | n/a |")
            continue
        bad = regressed(before["median_ms"], scenario["median_ms"], ratio, delta_ms)
        any_regressed |= bad
        change = (
            scenario["median_ms"] / before["median_ms"] - 1
            if before["median_ms"]
            else 0.0
        )
        flag = " REGRESSION" if bad else ""
        lines.append(
            f"| {scenario['name']} | {before['median_ms']} | {scenario['median_ms']} | {change:+.1%}{flag} | {scenario['peak_rss_kb']} |"
        )
    size_change = (
        head["binary_size_bytes"] / base["binary_size_bytes"] - 1
        if base["binary_size_bytes"]
        else 0.0
    )
    lines.append(
        f"\nBinary size: {base['binary_size_bytes']} -> {head['binary_size_bytes']} bytes ({size_change:+.1%})"
    )
    return "\n".join(lines), any_regressed


def _target_starts(binary: Path) -> bool:
    """Run `<binary> --version` once: a target that cannot start, or exits non-zero, is a
    failure, not missing tooling."""
    try:
        done = subprocess.run(
            [str(binary), "--version"],
            capture_output=True,
            timeout=LAUNCH_CHECK_TIMEOUT_S,
            check=False,
        )
    except (OSError, subprocess.TimeoutExpired) as error:
        print(f"binary cannot start: {binary}: {error}", file=sys.stderr)
        return False
    if done.returncode != 0:
        print(f"binary --version exited {done.returncode}: {binary}", file=sys.stderr)
        return False
    return True


def _measure_binary(
    binary: Path, scenarios: list[dict[str, Any]], args: argparse.Namespace
) -> dict[str, Any] | int:
    """Measure every scenario; return the result, or the exit code of a run that failed."""
    try:
        measured = [measure(binary, s, args.runs, args.warmup) for s in scenarios]
    except ToolingError as error:
        print(f"cannot measure: {error}", file=sys.stderr)
        if not _target_starts(binary):
            return 2
        return EXIT_TOOLING
    except LauncherError as error:
        print(f"cannot measure: {error}", file=sys.stderr)
        return 2
    return {
        "schema": SCHEMA,
        "binary": str(binary),
        "version": version_of(binary),
        "binary_size_bytes": binary.stat().st_size,
        "platform": f"{platform.system().lower()}-{platform.machine().lower()}",
        "cpu_count": os.cpu_count(),
        "scenarios": measured,
    }


def load_budgets(path: Path) -> dict[str, Any] | None:
    """Read and schema-check a budget file; None, with each error on stderr, when it is bad.

    A run checks the file before it measures, with or without --enforce.
    """
    try:
        with path.open("rb") as handle:
            budgets = tomllib.load(handle)
    except (OSError, tomllib.TOMLDecodeError) as error:
        print(f"invalid budgets {path}: {error}", file=sys.stderr)
        return None
    errors = budget_errors(budgets)
    for error in errors:
        print(f"invalid budgets {path}: {error}", file=sys.stderr)
    return None if errors else budgets


def cmd_run(args: argparse.Namespace) -> int:
    binary = Path(args.binary).resolve()
    if not binary.is_file():
        print(f"binary not found: {binary}", file=sys.stderr)
        return 2
    if not os.access(binary, os.X_OK):
        print(f"binary is not executable: {binary}", file=sys.stderr)
        return 2
    budgets = None
    if args.budgets:
        budgets = load_budgets(Path(args.budgets))
        if budgets is None:
            return 2
    scenarios = load_scenarios(Path(args.scenarios))
    if args.scenario:
        scenarios = [s for s in scenarios if s["name"] == args.scenario]
        if not scenarios:
            print(f"unknown scenario: {args.scenario}", file=sys.stderr)
            return 2
    result = _measure_binary(binary, scenarios, args)
    if isinstance(result, int):
        return result
    text = json.dumps(result, indent=2) + "\n"
    if args.output:
        Path(args.output).write_text(text, encoding="utf-8")
    else:
        sys.stdout.write(text)
    write_report(result)
    for scenario in result["scenarios"]:
        if scenario["status"] != "ok":
            print(
                f"note: {scenario['name']} exited {scenario['exit_code']}; not measured",
                file=sys.stderr,
            )
    if budgets is not None:
        over = check_budgets(result, budgets, full_run=not args.scenario)
        for line in over:
            print(f"over budget: {line}", file=sys.stderr)
        if over and args.enforce:
            return 1
    return 0


def cmd_compare(args: argparse.Namespace) -> int:
    base = json.loads(Path(args.base).read_text(encoding="utf-8"))
    head = json.loads(Path(args.head).read_text(encoding="utf-8"))
    table, bad = compare_table(base, head, args.max_ratio, args.min_delta_ms)
    print(table)
    return 1 if bad and args.fail_on_regression else 0


def build_parser() -> argparse.ArgumentParser:
    parser = argparse.ArgumentParser(description=__doc__)
    sub = parser.add_subparsers(dest="command", required=True)
    run = sub.add_parser("run", help="measure a binary")
    run.add_argument("--binary", required=True)
    run.add_argument("--scenarios", default=str(SCENARIOS))
    run.add_argument("--scenario")
    run.add_argument("--runs", type=int, default=RUNS)
    run.add_argument("--warmup", type=int, default=WARMUP)
    run.add_argument("--output")
    run.add_argument("--budgets")
    run.add_argument("--enforce", action="store_true")
    run.set_defaults(func=cmd_run)
    compare = sub.add_parser("compare", help="compare two result files")
    compare.add_argument("base")
    compare.add_argument("head")
    compare.add_argument("--max-ratio", type=float, default=1.25)
    compare.add_argument("--min-delta-ms", type=float, default=5.0)
    compare.add_argument("--fail-on-regression", action="store_true")
    compare.set_defaults(func=cmd_compare)
    return parser


def main(argv: list[str] | None = None) -> int:
    args = build_parser().parse_args(argv)
    return args.func(args)


if __name__ == "__main__":
    sys.exit(main())
