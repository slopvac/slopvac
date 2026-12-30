#!/usr/bin/env python3
"""Measure an installed slopvac binary: peak RSS, output size, binary size, and time.

Stdlib only, plus a C compiler (`cc`) on Linux, where each timed run goes through
the small shim in maxrss.c so peak RSS excludes this interpreter. One more run per
scenario sends the command's stdout and stderr to a file and counts their bytes. Every
measured value is a report only: no number fails a run. The budgets file holds a peak RSS
reference for each scenario, and a run notes a scenario over it. On Linux, one more run per
scenario reports the bytes the command read and wrote (the shim's own /proc/self/io, with
the children it waited for): no ptrace, and a failed or timed-out I/O run only marks those
counts unavailable. --enforce with a budgets file fails the run when a scenario has no
measurement, or when a full run measured no scenario. Run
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
# The I/O run is report-only, so it has a deadline of its own: a hang there must not hold
# the release gate until its job times out.
IO_TIMEOUT_S = 60
# Every other subprocess of the bench has this deadline, so a hung command fails the bench
# instead of holding the job until its own timeout, which stays the outer bound.
RUN_TIMEOUT_S = 120
# After SIGKILL the group's leader is reaped within this bound, or the bench fails.
REAP_TIMEOUT_S = 10
VERSION_TIMEOUT_S = 30


class LauncherError(RuntimeError):
    """The Linux measuring shim could not be built or did not report."""


class ToolingError(LauncherError):
    """The measuring tool itself is missing or unusable, not the target."""


class RunTimeout(LauncherError):
    """A command ran past its deadline; its process group was killed and reaped."""


class HangError(RuntimeError):
    """A killed command's leader was not reaped within REAP_TIMEOUT_S.

    Not a LauncherError: no caller may treat it as a report-only failure, because the
    process may still run.
    """

    def __init__(self, pid: int, timeout: float) -> None:
        super().__init__(
            f"process {pid} was not reaped {timeout} s after SIGKILL to its group"
        )
        self.pid = pid


def _kill_group(process: subprocess.Popen[Any]) -> None:
    """SIGKILL the process group that `process` leads, then reap the leader once.

    On a passed deadline the leader is still unreaped here, so its pid, which is the
    group id, cannot be reused. An interrupt can land after Popen reaped the leader;
    the group id then stays reserved while any member of the group lives, as Linux and
    the BSDs keep a pid that is in use as a group id, and an empty group takes no
    signal. A leader that is not reaped within REAP_TIMEOUT_S raises HangError.
    """
    try:
        os.killpg(process.pid, signal.SIGKILL)
    except ProcessLookupError:
        pass
    try:
        process.wait(timeout=REAP_TIMEOUT_S)
    except subprocess.TimeoutExpired:
        raise HangError(process.pid, REAP_TIMEOUT_S) from None
    finally:
        for stream in (process.stdin, process.stdout, process.stderr):
            if stream is not None:
                stream.close()


def run_guarded(
    command: list[str], timeout: float | None = None, **kwargs: Any
) -> subprocess.CompletedProcess[Any]:
    """subprocess.run in a process group of its own, with a deadline.

    The deadline is `timeout`, else RUN_TIMEOUT_S. When it passes, or the bench is
    interrupted, the whole group gets SIGKILL before the leader is reaped, so a child
    that ignores SIGTERM or a grandchild that holds a pipe open cannot hang the bench.
    A passed deadline raises RunTimeout.
    """
    limit = RUN_TIMEOUT_S if timeout is None else timeout
    # The command is built from the scenario file, not from untrusted input.
    process = subprocess.Popen(command, start_new_session=True, **kwargs)
    try:
        stdout, stderr = process.communicate(timeout=limit)
    except subprocess.TimeoutExpired:
        _kill_group(process)
        raise RunTimeout(f"{command[0]} timed out after {limit} s") from None
    except BaseException:
        _kill_group(process)
        raise
    return subprocess.CompletedProcess(command, process.returncode, stdout, stderr)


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
        built = run_guarded(
            ["cc", "-O2", "-o", str(launcher), str(LAUNCHER_SOURCE)],
            stdout=subprocess.PIPE,
            stderr=subprocess.PIPE,
        )
    except RunTimeout as error:
        raise ToolingError(f"cc did not build {LAUNCHER_SOURCE}: {error}") from error
    except OSError as error:
        raise ToolingError(
            f"cannot run cc to build {LAUNCHER_SOURCE}: {error}"
        ) from error
    if built.returncode != 0:
        diagnostic = built.stderr.decode("utf-8", errors="replace").strip()
        raise ToolingError(f"cc failed to build {LAUNCHER_SOURCE}: {diagnostic}")
    return launcher


def run_once(
    command: list[str],
    env: dict[str, str],
    launcher: Path | None = None,
    cwd: Path | None = None,
) -> tuple[float, int, int]:
    """Run once; return wall milliseconds, exit code and peak RSS in KB.

    The direct path polls wait4, which keeps the rusage that Popen.wait drops, until
    RUN_TIMEOUT_S; then it kills the group as run_guarded does.
    """
    if launcher is not None:
        return run_launched(launcher, command, env, cwd)
    start = time.perf_counter()
    deadline = time.monotonic() + RUN_TIMEOUT_S
    # The command is built from the scenario file, not from untrusted input.
    process = subprocess.Popen(
        command,
        stdout=subprocess.DEVNULL,
        stderr=subprocess.DEVNULL,
        env=env,
        cwd=cwd,
        start_new_session=True,
    )
    try:
        while True:
            reaped = os.wait4(process.pid, os.WNOHANG)
            if reaped[0] or time.monotonic() >= deadline:
                break
            time.sleep(0.001)
    except BaseException:
        _kill_group(process)
        raise
    pid, status, usage = reaped
    if not pid:
        _kill_group(process)
        raise RunTimeout(f"{command[0]} timed out after {RUN_TIMEOUT_S} s")
    elapsed = (time.perf_counter() - start) * 1000
    process.returncode = os.waitstatus_to_exitcode(status)
    return elapsed, process.returncode, rss_kb(usage.ru_maxrss)


def run_launched(
    launcher: Path, command: list[str], env: dict[str, str], cwd: Path | None = None
) -> tuple[float, int, int]:
    """Run once through the shim, which times the command from fork to wait4."""
    try:
        out = run_guarded(
            [str(launcher), *command],
            stdout=subprocess.PIPE,
            stderr=subprocess.PIPE,
            env=env,
            cwd=cwd,
        )
    except OSError as error:
        raise ToolingError(f"cannot start the measuring shim: {error}") from error
    record = RECORD.fullmatch(out.stdout)
    if out.returncode != 0 or record is None:
        # The shim's stderr can echo a path that is not valid UTF-8.
        diagnostic = out.stderr.decode("utf-8", errors="replace").strip()
        raise LauncherError(f"measuring shim exited {out.returncode}: {diagnostic}")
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
        code = run_guarded(
            [str(binary), *step],
            stdout=subprocess.DEVNULL,
            stderr=subprocess.DEVNULL,
            env=env,
            cwd=cwd,
        ).returncode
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
        code = run_guarded(
            command,
            stdout=sink,
            stderr=subprocess.STDOUT,
            env=env,
            cwd=cwd,
        ).returncode
        return code, os.fstat(sink.fileno()).st_size


IO_RECORD = re.compile(rb"^io (-?\d+) (-?\d+)\n", re.MULTILINE)


def count_io(
    launcher: Path, command: list[str], env: dict[str, str], cwd: Path | None = None
) -> tuple[int, int, int]:
    """Run once through `maxrss --io`; return the exit code and the bytes read and written.

    The counts cover the command and the children it waited for, as read and write calls
    saw them (page cache included), so they do not move with the disk or the neighbours.

    The run has IO_TIMEOUT_S to end. The shim leads a process group of its own, and the
    group is killed when the deadline passes or the bench is interrupted (`run_guarded`).
    """
    try:
        done = run_guarded(
            [str(launcher), "--io", *command],
            timeout=IO_TIMEOUT_S,
            stdout=subprocess.PIPE,
            stderr=subprocess.PIPE,
            env=env,
            cwd=cwd,
        )
    except RunTimeout as error:
        raise LauncherError(f"the I/O run timed out after {IO_TIMEOUT_S} s") from error
    except OSError as error:
        raise ToolingError(f"cannot start the measuring shim: {error}") from error
    stdout, stderr = done.stdout, done.stderr
    record = RECORD.match(stdout)
    io = IO_RECORD.search(stdout)
    if done.returncode != 0 or record is None or io is None:
        raise LauncherError(
            f"the shim gave no I/O record: exit {done.returncode}, {stderr[:200]!r}"
        )
    code = os.waitstatus_to_exitcode(int(record.group(2)))
    return code, int(io.group(1)), int(io.group(2))


def measure_io(
    command: list[str],
    accepted: set[int],
    launcher: Path | None,
    env: dict[str, str],
    cwd: Path,
) -> dict[str, Any]:
    """The I/O report of one scenario; empty off Linux.

    The I/O counts have no reference, so a failed I/O run fails nothing: it returns only
    `io_unavailable`, the reason, and the other measurements stand.
    """
    if launcher is None:
        return {}
    try:
        code, read, written = count_io(launcher, command, env, cwd)
    except LauncherError as error:
        return {"io_unavailable": str(error)}
    if code not in accepted:
        return {"io_unavailable": f"the I/O run exited {code}"}
    return {"io_read_bytes": read, "io_write_bytes": written}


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
    scenario gives it a fresh cache too. On Linux one more run reports the bytes read and
    written (`measure_io`).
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
        work = measure_io(command, accepted, launcher, run_env(warmup + runs + 1), cwd)
    return {
        "name": scenario["name"],
        "status": "ok",
        "output_bytes": output_bytes,
        **work,
        **summarize(times, rss),
    }


def version_of(binary: Path) -> str:
    """The binary's `--version` line, or "unknown" when it cannot start.

    A probe past VERSION_TIMEOUT_S raises RunTimeout: the run then fails.
    """
    try:
        out = run_guarded(
            [str(binary), "--version"],
            timeout=VERSION_TIMEOUT_S,
            stdout=subprocess.PIPE,
            stderr=subprocess.PIPE,
        )
    except OSError:
        return "unknown"
    return out.stdout.decode("utf-8", errors="replace").strip() or "unknown"


# The keys of one scenario's budget entry. Each is a report-only reference: a measured
# value over it gets a note and never fails a run. Peak RSS is the only one; the output
# bytes and the times have no reference and are reported only (`timing_report`).
BUDGET_KEYS = ("peak_rss_kb",)
BUDGET_FILE_KEYS = ("scenario",)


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

    The file holds a `scenario` table and nothing else. Each scenario entry holds the
    keys of BUDGET_KEYS and no other key. Every limit is a finite number above zero.
    """
    errors = [f"unknown key {key}" for key in budgets if key not in BUDGET_FILE_KEYS]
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
        if key not in BUDGET_KEYS
    ]
    errors.extend(f"{name}: {key} has no budget" for key in BUDGET_KEYS if key not in limits)
    for key in BUDGET_KEYS:
        error = _limit_error(f"{name}: {key}", limits[key]) if key in limits else None
        if error:
            errors.append(error)
    return errors


def check_budgets(
    result: dict[str, Any], budgets: dict[str, Any], *, full_run: bool = True
) -> list[str]:
    """Return one line per difference between a run and the budget file; none fails a run.

    A budget file that breaks the schema (`budget_errors`) is reported and nothing is
    compared. Otherwise the check walks the scenarios that the run measured. A measured
    value over its reference, a scenario with no budget entry and a referenced value that
    the result lacks each give a line. A full run (`full_run`, every scenario of the
    scenario file) also gives a line for each entry it did not measure. A run of chosen
    scenarios (`--scenario`) skips the entries it did not choose. A scenario that was not
    measured is a run failure (`run_failures`).
    """
    errors = budget_errors(budgets)
    if errors:
        return [f"budgets: {error}" for error in errors]
    notes: list[str] = []
    limits_by_name = budgets.get("scenario", {})
    for found in result["scenarios"]:
        notes.extend(_scenario_notes(found, limits_by_name.get(found["name"])))
    if full_run:
        measured = {found["name"] for found in result["scenarios"]}
        notes.extend(
            f"{name}: budgeted but not measured"
            for name in limits_by_name
            if name not in measured
        )
    return notes


def _scenario_notes(found: dict[str, Any], limits: dict[str, Any] | None) -> list[str]:
    """The lines of one scenario against its schema-checked `limits`."""
    name = found["name"]
    if limits is None:
        return [f"{name}: no budget entry"]
    if found.get("status") != "ok":
        return []
    notes: list[str] = []
    for key in BUDGET_KEYS:
        value = found.get(key)
        if value is None:
            notes.append(f"{name}: {key} not measured")
        elif value > limits[key]:
            notes.append(
                f"over the peak RSS reference: {name}: {key} {value} > {limits[key]}"
            )
    return notes


def run_failures(result: dict[str, Any], full_run: bool) -> list[str]:
    """Return one line per failure that `--enforce` fails on; no measured number is one.

    A scenario with no measurement is a failure, and so is a full run that measured no
    scenario.
    """
    failures = []
    if full_run and not result["scenarios"]:
        failures.append("no scenario measured")
    failures.extend(
        f"{found['name']}: no measurement (exit {found.get('exit_code')})"
        for found in result["scenarios"]
        if found.get("status") != "ok"
    )
    return failures


def timing_report(result: dict[str, Any]) -> str:
    """A Markdown table of every measured value, times included; it never fails a run."""
    lines = [
        "### Installed binary measurements",
        "",
        "Every value is a report only: no number fails a run. "
        "A peak RSS over its reference in the budgets file gets a note. "
        "The bytes read and written are Linux only, and n/a elsewhere or when the I/O run failed.",
        "",
        "| Scenario | Output bytes | Peak RSS KB | Median ms | p95 ms | Read bytes | Written bytes |",
        "|---|---:|---:|---:|---:|---:|---:|",
    ]
    for found in result["scenarios"]:
        if found.get("status") != "ok":
            lines.append(f"| {found['name']} | exit {found.get('exit_code')} | | | | | |")
            continue
        keys = (
            "output_bytes",
            "peak_rss_kb",
            "median_ms",
            "p95_ms",
            "io_read_bytes",
            "io_write_bytes",
        )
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
        done = run_guarded(
            [str(binary), "--version"],
            timeout=LAUNCH_CHECK_TIMEOUT_S,
            stdout=subprocess.PIPE,
            stderr=subprocess.PIPE,
        )
    except (OSError, RunTimeout, HangError) as error:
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
    except HangError as error:
        print(f"cannot measure: {error}", file=sys.stderr)
        return 2
    try:
        version = version_of(binary)
    except (RunTimeout, HangError) as error:
        print(f"cannot read the version: {error}", file=sys.stderr)
        return 2
    return {
        "schema": SCHEMA,
        "binary": str(binary),
        "version": version,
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


def print_notes(result: dict[str, Any]) -> None:
    """A note on stderr for each scenario that was not measured or has no I/O counts."""
    for scenario in result["scenarios"]:
        if scenario["status"] != "ok":
            print(
                f"note: {scenario['name']} exited {scenario['exit_code']}; not measured",
                file=sys.stderr,
            )
        elif "io_unavailable" in scenario:
            print(
                f"note: {scenario['name']}: no I/O counts: {scenario['io_unavailable']}",
                file=sys.stderr,
            )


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
    print_notes(result)
    if budgets is not None:
        return _report_budgets(result, budgets, args)
    return 0


def _report_budgets(
    result: dict[str, Any], budgets: dict[str, Any], args: argparse.Namespace
) -> int:
    """Print the peak RSS notes and the run failures; 1 when --enforce meets a failure."""
    full_run = not args.scenario
    for line in check_budgets(result, budgets, full_run=full_run):
        print(f"note: {line}", file=sys.stderr)
    failures = run_failures(result, full_run)
    for line in failures:
        print(f"run failed: {line}", file=sys.stderr)
    return 1 if failures and args.enforce else 0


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
