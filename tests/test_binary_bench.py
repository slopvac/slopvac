from __future__ import annotations

import errno
import json
import os
import shutil
import subprocess
import sys
import tomllib
import tracemalloc
from pathlib import Path
from typing import Any

import pytest

from scripts.perf import binary_bench as bb


@pytest.mark.parametrize(
    ("values", "fraction", "expected"),
    [
        ([5.0], 0.95, 5.0),
        ([1.0, 2.0, 3.0, 4.0], 0.5, 2.0),
        ([float(n) for n in range(1, 21)], 0.95, 19.0),
        ([3.0, 1.0, 2.0], 1.0, 3.0),
    ],
)
def test_percentile_is_nearest_rank(values, fraction, expected):
    assert bb.percentile(values, fraction) == expected


@pytest.mark.parametrize(
    ("base", "head", "regressed"),
    [
        (100.0, 130.0, True),
        (100.0, 120.0, False),  # under the 1.25 ratio
        (2.0, 4.0, False),  # doubles, but only 2 ms: below the floor
        (100.0, 80.0, False),
    ],
)
def test_regression_needs_ratio_and_floor(base, head, regressed):
    assert bb.regressed(base, head, 1.25, 5.0) is regressed


def result(median, size=1000, status="ok", output_bytes=400):
    scenario: dict[str, object] = {"name": "s", "status": status}
    if status == "ok":
        scenario.update(
            median_ms=median, p95_ms=median, peak_rss_kb=900, output_bytes=output_bytes
        )
    return {"binary_size_bytes": size, "scenarios": [scenario]}


def test_compare_flags_regression_and_reports_size():
    table, bad = bb.compare_table(result(100.0), result(200.0, size=1100), 1.25, 5.0)
    assert bad
    assert "+100.0% REGRESSION" in table
    assert "1000 -> 1100 bytes (+10.0%)" in table


def test_compare_skips_unmeasured_scenarios():
    table, bad = bb.compare_table(result(100.0), result(0, status="error"), 1.25, 5.0)
    assert not bad
    assert "not comparable" in table


FULL_LIMITS = {"peak_rss_kb": 5000, "output_bytes": 500}


def test_budget_lists_only_exceeded_limits():
    budgets = {
        "binary_size_bytes": 500,
        "scenario": {"s": {**FULL_LIMITS, "peak_rss_kb": 800}},
    }
    over = bb.check_budgets(result(60.0), budgets)
    assert over == ["binary size 1000 > 500 bytes", "s: peak_rss_kb 900 > 800"]


@pytest.mark.parametrize("key", ["median_ms", "p95_ms"])
def test_a_time_budget_is_an_unknown_key(key):
    budgets = {"binary_size_bytes": 5000, "scenario": {"s": {**FULL_LIMITS, key: 1.0}}}
    assert bb.check_budgets(result(60.0), budgets) == [
        f"budgets: s: unknown budget key {key}"
    ]


def test_output_over_its_budget_is_a_violation():
    budgets = {"binary_size_bytes": 5000, "scenario": {"s": FULL_LIMITS}}
    assert bb.check_budgets(result(60.0, output_bytes=500), budgets) == []
    assert bb.check_budgets(result(60.0, output_bytes=501), budgets) == [
        "s: output_bytes 501 > 500"
    ]


def test_a_scenario_without_an_output_budget_checks_only_its_peak_rss():
    budgets = {"binary_size_bytes": 5000, "scenario": {"s": {"peak_rss_kb": 5000}}}
    assert bb.check_budgets(result(60.0, output_bytes=10**9), budgets) == []


def test_a_measured_scenario_without_a_budget_entry_is_a_violation():
    over = bb.check_budgets(result(60.0), {"binary_size_bytes": 5000, "scenario": {}})
    assert over == ["s: no budget entry"]


def test_an_unbudgeted_scenario_that_failed_is_a_violation():
    failed = result(0, status="error")
    failed["scenarios"][0]["exit_code"] = 3
    over = bb.check_budgets(failed, {"binary_size_bytes": 5000})
    assert over == ["s: no budget entry", "s: no measurement (exit 3)"]


def test_a_budgeted_scenario_that_failed_is_a_violation():
    failed = result(0, status="error")
    failed["scenarios"][0]["exit_code"] = 3
    over = bb.check_budgets(
        failed, {"binary_size_bytes": 5000, "scenario": {"s": FULL_LIMITS}}
    )
    assert over == ["s: no measurement (exit 3)"]


def test_a_missing_measurement_value_is_a_violation():
    partial = result(60.0)
    del partial["scenarios"][0]["output_bytes"]
    over = bb.check_budgets(
        partial, {"binary_size_bytes": 5000, "scenario": {"s": FULL_LIMITS}}
    )
    assert over == ["s: output_bytes not measured"]


def test_a_budget_for_a_scenario_that_was_not_selected_is_not_checked():
    budgets = {
        "binary_size_bytes": 5000,
        "scenario": {"s": FULL_LIMITS, "other": FULL_LIMITS},
    }
    assert bb.check_budgets(result(60.0), budgets, full_run=False) == []


def test_a_full_run_that_misses_a_budgeted_scenario_is_a_violation():
    budgets = {
        "binary_size_bytes": 5000,
        "scenario": {"s": FULL_LIMITS, "other": FULL_LIMITS},
    }
    assert bb.check_budgets(result(60.0), budgets) == [
        "other: budgeted but not measured"
    ]


def test_a_full_run_with_no_scenarios_is_a_violation():
    empty = {"binary_size_bytes": 1000, "scenarios": []}
    budgets = {"binary_size_bytes": 5000, "scenario": {"s": FULL_LIMITS}}
    assert bb.check_budgets(empty, budgets) == [
        "no scenario measured",
        "s: budgeted but not measured",
    ]


def test_a_full_run_with_no_scenarios_and_no_budgets_is_a_violation():
    empty = {"binary_size_bytes": 1000, "scenarios": []}
    assert bb.check_budgets(empty, {"binary_size_bytes": 5000}) == [
        "no scenario measured"
    ]


@pytest.mark.parametrize(
    ("limits", "error"),
    [
        ({**FULL_LIMITS, "mean_ms": 1.0}, "s: unknown budget key mean_ms"),
        (
            {"output_bytes": 500},
            "s: peak_rss_kb has no budget",
        ),
        (
            {**FULL_LIMITS, "output_bytes": float("nan")},
            "s: output_bytes nan is not a positive finite number",
        ),
        (
            {**FULL_LIMITS, "output_bytes": float("inf")},
            "s: output_bytes inf is not a positive finite number",
        ),
        (
            {**FULL_LIMITS, "output_bytes": 0},
            "s: output_bytes 0 is not a positive finite number",
        ),
        (
            {**FULL_LIMITS, "peak_rss_kb": -1.0},
            "s: peak_rss_kb -1.0 is not a positive finite number",
        ),
        (
            {**FULL_LIMITS, "output_bytes": True},
            "s: output_bytes True is not a positive finite number",
        ),
        (
            {**FULL_LIMITS, "output_bytes": "500"},
            "s: output_bytes '500' is not a positive finite number",
        ),
    ],
)
def test_a_malformed_scenario_budget_is_an_error_and_nothing_is_compared(limits, error):
    budgets = {"binary_size_bytes": 1, "scenario": {"s": limits}}
    # The size budget of 1 byte would be exceeded, but no comparison runs on a bad schema.
    assert bb.check_budgets(result(60.0), budgets) == [f"budgets: {error}"]


@pytest.mark.parametrize(
    ("budgets", "error"),
    [
        (
            {
                "binary_size_bytes": 5000,
                "scenarios": {},
                "scenario": {"s": FULL_LIMITS},
            },
            "unknown key scenarios",
        ),
        (
            {"binary_size_bytes": float("nan"), "scenario": {"s": FULL_LIMITS}},
            "binary_size_bytes nan is not a positive finite number",
        ),
        (
            {"binary_size_bytes": 0, "scenario": {"s": FULL_LIMITS}},
            "binary_size_bytes 0 is not a positive finite number",
        ),
        (
            {"binary_size_bytes": 5000, "scenario": {"s": 5}},
            "s: budget is not a table",
        ),
        (
            {"binary_size_bytes": 5000, "scenario": [FULL_LIMITS]},
            "scenario is not a table",
        ),
    ],
)
def test_a_malformed_budget_file_is_an_error(budgets, error):
    assert bb.check_budgets(result(60.0), budgets) == [f"budgets: {error}"]


def test_a_missing_binary_size_budget_is_a_violation():
    assert bb.check_budgets(result(60.0), {"scenario": {"s": FULL_LIMITS}}) == [
        "binary size: no budget entry"
    ]


def test_run_measures_a_real_command_and_records_failures(tmp_path, capsys):
    scenarios = tmp_path / "scenarios.toml"
    scenarios.write_text(
        '[[scenario]]\nname = "ok"\nargs = ["-c", "pass"]\n'
        '[[scenario]]\nname = "bad"\nargs = ["-c", "raise SystemExit(2)"]\n'
    )
    out = tmp_path / "out.json"
    code = bb.main(
        [
            "run",
            "--binary",
            sys.executable,
            "--scenarios",
            str(scenarios),
            "--runs",
            "3",
            "--warmup",
            "1",
            "--output",
            str(out),
        ]
    )
    data = json.loads(out.read_text())
    ok, bad = data["scenarios"]
    assert code == 0
    assert ok["status"] == "ok" and ok["runs"] == 3 and ok["peak_rss_kb"] > 0
    assert ok["output_bytes"] == 0
    assert bad == {"name": "bad", "status": "error", "exit_code": 2}
    assert "bad exited 2" in capsys.readouterr().err


def test_measure_counts_the_bytes_of_the_commands_stdout_and_stderr():
    code = "import sys; sys.stdout.write('1234567'); sys.stderr.write('abcde')"
    scenario = {"name": "output", "args": ["-c", code]}
    found = bb.measure(Path(sys.executable), scenario, runs=1, warmup=0)
    assert found["status"] == "ok"
    assert found["output_bytes"] == 12


# Times far over any time limit the budgets file used to hold for a scenario.
SLOW = {
    "name": "slow",
    "status": "ok",
    "median_ms": 10_000.0,
    "p95_ms": 12_000.0,
    "min_ms": 9_000.0,
    "max_ms": 12_000.0,
    "peak_rss_kb": 900,
    "runs": 1,
    "output_bytes": 40,
}


def enforced_run_of_slow(tmp_path, monkeypatch, peak_rss_limit_kb):
    """Run `slow`, whose measurement is SLOW, against a budget; return the exit code.

    The measurement is injected, so the test waits for no clock.
    """
    monkeypatch.setattr(bb, "measure", lambda *args: dict(SLOW))
    budgets = tmp_path / "b.toml"
    budgets.write_text(
        "binary_size_bytes = 1000000000\n"
        f'[scenario."slow"]\npeak_rss_kb = {peak_rss_limit_kb}\noutput_bytes = 100\n'
    )
    scenarios = tmp_path / "s.toml"
    scenarios.write_text('[[scenario]]\nname = "slow"\nargs = []\n')
    argv = [
        "run",
        "--binary",
        sys.executable,
        "--scenarios",
        str(scenarios),
        "--output",
        str(tmp_path / "o.json"),
        "--budgets",
        str(budgets),
        "--enforce",
    ]
    return bb.main(argv)


SLOW_ROW = "| slow | 40 | 900 | 10000.0 | 12000.0 | n/a | n/a |"


def test_times_are_reported_and_never_fail_an_enforced_run(
    tmp_path, monkeypatch, capsys
):
    summary = tmp_path / "summary.md"
    # GitHub Actions creates the summary file before the step runs.
    summary.touch()
    monkeypatch.setenv("GITHUB_STEP_SUMMARY", str(summary))
    assert enforced_run_of_slow(tmp_path, monkeypatch, 100000000) == 0
    found = json.loads((tmp_path / "o.json").read_text())["scenarios"][0]
    assert (found["median_ms"], found["p95_ms"]) == (10_000.0, 12_000.0)
    err = capsys.readouterr().err
    assert SLOW_ROW in err.splitlines()
    assert "over budget" not in err
    assert SLOW_ROW in summary.read_text().splitlines()


def directory_summary(tmp_path: Path) -> tuple[Path, str]:
    return tmp_path, f"[Errno 21] Is a directory: '{tmp_path}'"


def missing_summary(tmp_path: Path) -> tuple[Path, str]:
    path = tmp_path / "absent.md"
    return path, f"[Errno 2] No such file or directory: '{path}'"


def device_summary(tmp_path: Path) -> tuple[Path, str]:
    return Path(os.devnull), "not a regular file"


@pytest.mark.parametrize(
    "summary_path",
    [
        pytest.param(directory_summary, id="directory"),
        pytest.param(missing_summary, id="missing"),
        pytest.param(device_summary, id="character device"),
    ],
)
@pytest.mark.parametrize(
    ("peak_rss_limit_kb", "exit_code", "violations"),
    [
        pytest.param(100000000, 0, [], id="in budget"),
        pytest.param(
            899, 1, ["over budget: slow: peak_rss_kb 900 > 899"], id="over budget"
        ),
    ],
)
def test_a_job_summary_that_is_not_a_writable_regular_file_keeps_the_verdict(
    tmp_path, monkeypatch, capsys, summary_path, peak_rss_limit_kb, exit_code, violations
):
    summary, reason = summary_path(tmp_path)
    monkeypatch.setenv("GITHUB_STEP_SUMMARY", str(summary))
    assert enforced_run_of_slow(tmp_path, monkeypatch, peak_rss_limit_kb) == exit_code
    err = capsys.readouterr().err.splitlines()
    assert [line for line in err if line.startswith("over budget")] == violations
    assert [line for line in err if line.startswith("note: cannot add")] == [
        f"note: cannot add the report to the job summary {summary}: {reason}"
    ]


# Bounds a bench that blocks on the summary path, so that defect fails the test instead
# of hanging the suite. A passing run never waits on it.
HANG_GUARD_S = 60.0


@pytest.mark.skipif(not hasattr(os, "mkfifo"), reason="needs os.mkfifo")
def test_a_job_summary_fifo_without_a_reader_keeps_the_verdict_and_does_not_block(
    tmp_path,
):
    summary = tmp_path / "summary"
    os.mkfifo(summary)
    budgets = tmp_path / "b.toml"
    budgets.write_text(
        "binary_size_bytes = 1\n"
        '[scenario."ok"]\npeak_rss_kb = 100000000\noutput_bytes = 100000000\n'
    )
    scenarios = tmp_path / "s.toml"
    scenarios.write_text('[[scenario]]\nname = "ok"\nargs = ["-c", "pass"]\n')
    binary = Path(sys.executable).resolve()
    argv = [
        sys.executable,
        str(bb.ROOT / "scripts/perf/binary_bench.py"),
        "run",
        "--binary",
        str(binary),
        "--scenarios",
        str(scenarios),
        "--runs",
        "1",
        "--warmup",
        "0",
        "--output",
        str(tmp_path / "o.json"),
        "--budgets",
        str(budgets),
        "--enforce",
    ]
    env = {**os.environ, "GITHUB_STEP_SUMMARY": str(summary)}
    done = subprocess.run(
        argv,
        cwd=bb.ROOT,
        env=env,
        capture_output=True,
        text=True,
        timeout=HANG_GUARD_S,
        check=False,
    )
    err = done.stderr.splitlines()
    assert done.returncode == 1, done.stderr
    assert [line for line in err if line.startswith("over budget")] == [
        f"over budget: binary size {binary.stat().st_size} > 1 bytes"
    ]
    assert [line for line in err if line.startswith("note: cannot add")] == [
        f"note: cannot add the report to the job summary {summary}: "
        f"[Errno {errno.ENXIO}] {os.strerror(errno.ENXIO)}: '{summary}'"
    ]


TRUE = Path("/bin/true")
PYTHON_PARENT_FLOOR_KB = 8192


@pytest.mark.skipif(
    sys.platform != "linux",
    reason="only Linux carries the forking parent's RSS into the child's ru_maxrss",
)
def test_peak_rss_excludes_the_python_parent():
    # /bin/true needs about 1 MB; the harness's own Python process needs over 16 MB.
    result = bb.measure(TRUE, {"name": "true", "args": []}, runs=3, warmup=0)
    assert result["status"] == "ok"
    assert result["peak_rss_kb"] < PYTHON_PARENT_FLOOR_KB


CHILD_ALLOCATION_KB = 64 * 1024


def test_peak_rss_counts_the_child_allocation():
    scenario = {
        "name": "allocate",
        "args": ["-c", f"block = b'\\x01' * ({CHILD_ALLOCATION_KB} * 1024)"],
    }
    result = bb.measure(Path(sys.executable), scenario, runs=1, warmup=0)
    assert result["status"] == "ok"
    assert result["peak_rss_kb"] >= CHILD_ALLOCATION_KB


linux_only = pytest.mark.skipif(
    sys.platform != "linux", reason="the measuring shim runs on Linux only"
)


def no_compiler(monkeypatch, tmp_path):
    monkeypatch.setenv("PATH", "")


def broken_shim_source(monkeypatch, tmp_path):
    source = tmp_path / "broken.c"
    source.write_text("int main(void) { return }\n")
    monkeypatch.setattr(bb, "LAUNCHER_SOURCE", source)


def unexecutable_shim(monkeypatch, tmp_path):
    # Stands in for a scratch directory on a noexec mount.
    build = bb.build_launcher

    def build_without_exec_bit(directory):
        launcher = build(directory)
        assert launcher is not None
        launcher.chmod(0o600)
        return launcher

    monkeypatch.setattr(bb, "build_launcher", build_without_exec_bit)


@linux_only
@pytest.mark.parametrize(
    "break_shim",
    [
        pytest.param(no_compiler, id="no cc on PATH"),
        pytest.param(broken_shim_source, id="shim does not compile"),
        pytest.param(unexecutable_shim, id="shim cannot start"),
    ],
)
def test_run_exits_3_and_writes_nothing_without_a_working_shim(
    tmp_path, monkeypatch, capsys, break_shim
):
    break_shim(monkeypatch, tmp_path)
    scenarios = tmp_path / "s.toml"
    scenarios.write_text('[[scenario]]\nname = "ok"\nargs = ["-c", "pass"]\n')
    out = tmp_path / "out.json"
    code = bb.main(
        [
            "run",
            "--binary",
            sys.executable,
            "--scenarios",
            str(scenarios),
            "--runs",
            "1",
            "--warmup",
            "0",
            "--output",
            str(out),
        ]
    )
    assert code == bb.EXIT_TOOLING == 3
    assert "cannot measure:" in capsys.readouterr().err
    assert not out.exists()


def test_run_exits_2_for_a_missing_binary(tmp_path, capsys):
    code = bb.main(["run", "--binary", str(tmp_path / "absent")])
    assert code == 2
    assert "binary not found" in capsys.readouterr().err


@linux_only
@pytest.mark.parametrize(
    ("contents", "mode"),
    [
        pytest.param(None, None, id="missing"),
        pytest.param("#!/bin/sh\nexit 0\n", 0o644, id="not executable"),
        # execvp would hand this to /bin/sh; the shim must not.
        pytest.param("exit 0\n", 0o755, id="no interpreter line"),
    ],
)
def test_a_target_the_shim_cannot_start_is_a_launcher_error(tmp_path, contents, mode):
    target = tmp_path / "target"
    if contents is not None:
        target.write_text(contents)
        target.chmod(mode)
    with pytest.raises(bb.LauncherError, match="cannot start"):
        bb.measure(target, {"name": "t", "args": []}, runs=1, warmup=0)


@linux_only
def test_a_target_path_that_is_not_utf8_is_a_launcher_error(tmp_path):
    # The shim echoes the path in its diagnostic, as raw bytes.
    target = Path(os.fsdecode(os.fsencode(tmp_path) + b"/missing-\xff"))
    with pytest.raises(bb.LauncherError, match="cannot start"):
        bb.measure(target, {"name": "t", "args": []}, runs=1, warmup=0)


def test_a_target_that_exits_127_is_recorded_as_exit_127():
    sh = shutil.which("sh")
    assert sh is not None
    shell = Path(sh)
    scenario = {"name": "exit 127", "args": ["-c", "exit 127"]}
    result = bb.measure(shell, scenario, runs=1, warmup=0)
    assert result == {"name": "exit 127", "status": "error", "exit_code": 127}


@linux_only
def test_a_shim_record_without_its_final_newline_is_a_launcher_error(
    tmp_path, monkeypatch
):
    """The shim writes the record itself, so a record without its final newline was cut off."""
    shim = tmp_path / "maxrss"
    shim.write_text("#!/bin/sh\nprintf '123 0 4567'\n")
    shim.chmod(0o755)
    monkeypatch.setattr(bb, "build_launcher", lambda directory: shim)
    with pytest.raises(bb.LauncherError):
        bb.measure(TRUE, {"name": "true", "args": []}, runs=1, warmup=0)


def test_enforce_fails_when_over_budget(tmp_path):
    budgets = tmp_path / "b.toml"
    budgets.write_text("binary_size_bytes = 1\n")
    scenarios = tmp_path / "s.toml"
    scenarios.write_text('[[scenario]]\nname = "ok"\nargs = ["-c", "pass"]\n')
    argv = [
        "run",
        "--binary",
        sys.executable,
        "--scenarios",
        str(scenarios),
        "--runs",
        "1",
        "--warmup",
        "0",
        "--output",
        str(tmp_path / "o.json"),
        "--budgets",
        str(budgets),
    ]
    assert bb.main(argv) == 0
    assert bb.main([*argv, "--enforce"]) == 1


def test_enforce_fails_on_a_scenario_with_no_budget_entry(tmp_path, capsys):
    budgets = tmp_path / "b.toml"
    budgets.write_text(
        "binary_size_bytes = 1000000000\n"
        '[scenario."budgeted"]\n'
        "peak_rss_kb = 100000000\noutput_bytes = 100000000\n"
    )
    scenarios = tmp_path / "s.toml"
    scenarios.write_text(
        '[[scenario]]\nname = "budgeted"\nargs = ["-c", "pass"]\n'
        '[[scenario]]\nname = "unbudgeted"\nargs = ["-c", "pass"]\n'
    )
    argv = [
        "run",
        "--binary",
        sys.executable,
        "--scenarios",
        str(scenarios),
        "--runs",
        "1",
        "--warmup",
        "0",
        "--output",
        str(tmp_path / "o.json"),
        "--budgets",
        str(budgets),
        "--enforce",
    ]
    assert bb.main(argv) == 1
    assert "over budget: unbudgeted: no budget entry" in capsys.readouterr().err


def test_only_an_explicit_scenario_run_skips_the_budgets_it_did_not_select(
    tmp_path, capsys
):
    limits = "peak_rss_kb = 100000000\noutput_bytes = 100000000\n"
    budgets = tmp_path / "b.toml"
    budgets.write_text(
        "binary_size_bytes = 1000000000\n"
        f'[scenario."chosen"]\n{limits}'
        f'[scenario."gone"]\n{limits}'
    )
    scenarios = tmp_path / "s.toml"
    scenarios.write_text('[[scenario]]\nname = "chosen"\nargs = ["-c", "pass"]\n')
    argv = [
        "run",
        "--binary",
        sys.executable,
        "--scenarios",
        str(scenarios),
        "--runs",
        "1",
        "--warmup",
        "0",
        "--output",
        str(tmp_path / "o.json"),
        "--budgets",
        str(budgets),
        "--enforce",
    ]
    assert bb.main([*argv, "--scenario", "chosen"]) == 0
    assert bb.main(argv) == 1
    assert "over budget: gone: budgeted but not measured" in capsys.readouterr().err


def test_shipped_scenarios_load_with_unique_names():
    assert len(bb.load_scenarios()) >= 5


BUDGETS = bb.ROOT / "scripts/perf/binary-budgets.toml"
BUDGET_KEYS = {"peak_rss_kb", "output_bytes"}


def test_shipped_scenarios_do_not_accept_usage_errors():
    for scenario in bb.load_scenarios():
        assert 2 not in scenario.get("accept_exits", [0]), scenario["name"]


def test_every_shipped_scenario_has_a_complete_budget():
    with BUDGETS.open("rb") as handle:
        budgets = tomllib.load(handle)
    names = {s["name"] for s in bb.load_scenarios()}
    assert set(budgets["scenario"]) == names
    assert budgets["binary_size_bytes"] > 0
    for name, limits in budgets["scenario"].items():
        assert set(limits) == BUDGET_KEYS, name
        assert all(value > 0 for value in limits.values()), name
    assert bb.budget_errors(budgets) == []


def built_binary() -> Path | None:
    candidates = [os.environ.get("SLOPVAC_BIN", "")]
    candidates += [str(bb.ROOT / f"target/{p}/slopvac") for p in ("release", "debug")]
    return next((Path(c) for c in candidates if c and Path(c).is_file()), None)


# The engine has no comment-mode parser yet (STUB(slopvac-8l4.12.28) in
# crates/slopvac/src/engine.rs), so this scenario exits 2 for a reason that
# has nothing to do with config. Drop the entry when that bead lands.
UNWIRED_SCENARIOS = {"lint comments source"}


@pytest.mark.skipif(built_binary() is None, reason="no built slopvac binary")
def test_real_binary_accepts_every_shipped_scenario():
    binary = built_binary()
    assert binary is not None
    failures = []
    for scenario in bb.load_scenarios():
        if scenario["name"] in UNWIRED_SCENARIOS:
            continue
        result = bb.measure(binary, scenario, runs=1, warmup=0)
        if result["status"] != "ok":
            failures.append(f"{scenario['name']}: exit {result['exit_code']}")
    assert failures == []


# The peak RSS and binary size limits of the budgets file before the output budgets.
# Adding a budget does not raise these; raising one needs the rule in "Installed binary
# budgets" in docs/release/readiness-gate.md.
SHIPPED_BINARY_SIZE_BYTES = 30408704
SHIPPED_PEAK_RSS_KB = {
    "startup --version": 12288,
    "startup rules json": 27648,
    "startup rules judgement json": 25600,
    "startup explain": 24576,
    "lint fixture warm": 31744,
    "lint fixture cold": 31744,
    "lint README warm": 31744,
    "lint README cold": 31744,
    "lint comments source": 31744,
    "startup review plugin": 24576,
}


def shipped_budgets() -> dict[str, Any]:
    with BUDGETS.open("rb") as handle:
        return tomllib.load(handle)


def at_the_limits(budgets: dict[str, Any], over: int) -> dict[str, Any]:
    """A result `over` above each peak RSS and size limit, and at each output limit."""
    scenarios = [
        {
            "name": name,
            "status": "ok",
            "peak_rss_kb": limits["peak_rss_kb"] + over,
            "output_bytes": limits["output_bytes"],
        }
        for name, limits in budgets["scenario"].items()
    ]
    return {"binary_size_bytes": budgets["binary_size_bytes"] + over, "scenarios": scenarios}


def test_the_shipped_peak_rss_and_size_limits_are_unchanged_and_enforced():
    budgets = shipped_budgets()
    assert budgets["binary_size_bytes"] == SHIPPED_BINARY_SIZE_BYTES
    assert {
        name: limits["peak_rss_kb"] for name, limits in budgets["scenario"].items()
    } == SHIPPED_PEAK_RSS_KB
    assert bb.check_budgets(at_the_limits(budgets, 0), budgets) == []
    assert bb.check_budgets(at_the_limits(budgets, 1), budgets) == [
        f"binary size {SHIPPED_BINARY_SIZE_BYTES + 1} > {SHIPPED_BINARY_SIZE_BYTES} bytes",
        *(
            f"{name}: peak_rss_kb {limit + 1} > {limit}"
            for name, limit in SHIPPED_PEAK_RSS_KB.items()
        ),
    ]


@pytest.mark.parametrize("enforce", [[], ["--enforce"]], ids=["report only", "enforced"])
def test_a_budget_file_that_breaks_the_schema_stops_the_run_before_it_measures(
    tmp_path, capsys, enforce
):
    marker = tmp_path / "ran"
    budgets = tmp_path / "b.toml"
    budgets.write_text(
        'binary_size_bytes = 1000000000\n[scenario."s"]\npeak_rss_kb = 1\nmedian_ms = 1\n'
    )
    scenarios = tmp_path / "s.toml"
    scenarios.write_text(
        f'[[scenario]]\nname = "s"\nargs = ["-c", "open({str(marker)!r}, \'w\')"]\n'
    )
    argv = ["run", "--binary", sys.executable, "--scenarios", str(scenarios)]
    assert bb.main([*argv, "--budgets", str(budgets), *enforce]) == 2
    assert capsys.readouterr().err.splitlines() == [
        f"invalid budgets {budgets}: s: unknown budget key median_ms"
    ]
    assert not marker.exists()


# Variables that change what slopvac or the loader prints, or what a process sees:
# loader diagnostics, log records, colour, the line width, the GitHub Actions escape of
# stderr, the locale and the user's own slopvac state.
NOISY_ENV = {
    "LD_DEBUG": "libs",
    "SLOPVAC_LOG": "info",
    "NO_COLOR": "",
    "FORCE_COLOR": "1",
    "CLICOLOR_FORCE": "1",
    "COLUMNS": "40",
    "TERM": "xterm-256color",
    "GITHUB_ACTIONS": "true",
    "CI": "true",
    "SLOPVAC_STDERR_RELAYED": "1",
    "SLOPVAC_TRUST": "sha256:" + "0" * 64,
    "SLOPVAC_CACHE_DIR": "/nonexistent",
    "SLOPVAC_OFFLINE": "1",
    "LANG": "de_DE.UTF-8",
    "LC_ALL": "de_DE.UTF-8",
}
MEASURED_ENV_NAMES = {
    "PATH",
    "HOME",
    "XDG_CACHE_HOME",
    "XDG_CONFIG_HOME",
    "XDG_DATA_HOME",
    "XDG_STATE_HOME",
    "LANG",
    "NO_COLOR",
    "SLOPVAC_NO_UPDATE_CHECK",
}
ENV = shutil.which("env")


def set_noisy_env(monkeypatch) -> None:
    for variable, value in NOISY_ENV.items():
        monkeypatch.setenv(variable, value)


@pytest.mark.skipif(ENV is None, reason="needs env(1)")
def test_a_measured_command_sees_only_the_bench_environment(tmp_path, monkeypatch):
    assert ENV is not None
    monkeypatch.delenv("TMPDIR", raising=False)
    for variable in NOISY_ENV:
        monkeypatch.delenv(variable, raising=False)
    # env(1) prints its environment; the loader would add its diagnostics on stderr.
    scenario = {"name": "env", "args": []}
    clean = bb.measure(Path(ENV), scenario, runs=1, warmup=0)
    set_noisy_env(monkeypatch)
    noisy = bb.measure(Path(ENV), scenario, runs=1, warmup=0)
    assert clean["status"] == noisy["status"] == "ok"
    assert noisy["output_bytes"] == clean["output_bytes"]
    env = bb.measured_env(tmp_path)
    assert set(env) == MEASURED_ENV_NAMES
    assert env["HOME"] == str(tmp_path / "home")
    assert (env["LANG"], env["NO_COLOR"]) == ("C", "1")


@pytest.mark.skipif(built_binary() is None, reason="no built slopvac binary")
@pytest.mark.parametrize(
    "name",
    [s["name"] for s in bb.load_scenarios() if s["name"] not in UNWIRED_SCENARIOS],
)
def test_a_noisy_environment_or_another_directory_does_not_change_the_output_bytes(
    tmp_path, monkeypatch, name
):
    binary = built_binary()
    assert binary is not None
    scenario = next(s for s in bb.load_scenarios() if s["name"] == name)
    for variable in NOISY_ENV:
        monkeypatch.delenv(variable, raising=False)
    monkeypatch.chdir(bb.ROOT)
    clean = bb.measure(binary, scenario, runs=1, warmup=0)
    set_noisy_env(monkeypatch)
    monkeypatch.chdir(tmp_path)
    noisy = bb.measure(binary, scenario, runs=1, warmup=0)
    # Two failed runs match too, and measure nothing.
    assert (clean["status"], noisy["status"]) == ("ok", "ok"), (clean, noisy)
    assert isinstance(clean["output_bytes"], int)
    assert noisy["output_bytes"] == clean["output_bytes"]


# Large enough that holding the stream would show in the bench's own memory.
RUNAWAY_OUTPUT_BYTES = 4 * 1024 * 1024


def test_the_output_count_reads_a_large_stream_without_holding_it():
    printer = f"import sys; sys.stdout.buffer.write(b'x' * {RUNAWAY_OUTPUT_BYTES})"
    tracemalloc.start()
    try:
        code, count = bb.count_output([sys.executable, "-c", printer], dict(os.environ))
        _, peak = tracemalloc.get_traced_memory()
    finally:
        tracemalloc.stop()
    assert (code, count) == (0, RUNAWAY_OUTPUT_BYTES)
    # Holding the stream would take its full size; reading it in chunks takes one chunk.
    assert peak < RUNAWAY_OUTPUT_BYTES // 4


FIXTURES = bb.ROOT / "scripts/perf/fixtures"
FIXTURE_CONFIG = FIXTURES / "slopvac.toml"


def test_fixture_config_is_a_3_0_config():
    with FIXTURE_CONFIG.open("rb") as handle:
        assert tomllib.load(handle)["schema_version"] == 3


def test_every_config_reading_scenario_uses_the_fixture_config_and_inputs():
    reading = [
        s
        for s in bb.load_scenarios()
        if s["args"] != ["--version"] and "project" not in s
    ]
    assert reading
    for scenario in reading:
        args = [a.replace("{root}", str(bb.ROOT)) for a in scenario["args"]]
        assert args[args.index("--config") + 1] == str(FIXTURE_CONFIG), scenario["name"]
        if args[0] == "lint":
            target = Path(args[-1])
            assert target.is_relative_to(FIXTURES), scenario["name"]


HUGE = 10**309


def test_a_huge_negative_integer_limit_is_a_budget_error_not_a_traceback():
    budgets = {
        "binary_size_bytes": 1,
        "scenario": {"s": {**FULL_LIMITS, "output_bytes": -HUGE}},
    }
    assert bb.budget_errors(budgets) == [
        f"s: output_bytes {-HUGE!r} is not a positive finite number"
    ]


def test_a_huge_positive_integer_limit_is_a_valid_limit_not_a_traceback():
    budgets = {
        "binary_size_bytes": HUGE,
        "scenario": {"s": {**FULL_LIMITS, "output_bytes": HUGE}},
    }
    assert bb.budget_errors(budgets) == []


def test_a_project_scenario_runs_its_setup_once_in_a_copy_with_its_own_home(
    tmp_path, monkeypatch
):
    monkeypatch.setenv("SLOPVAC_TRUST", "sha256:" + "0" * 64)
    project = tmp_path / "project"
    project.mkdir()
    check = (
        "import os, sys\n"
        "ok = open('setup').read() == 'x'\n"
        "ok = ok and os.environ['HOME'].endswith('home')\n"
        "ok = ok and 'SLOPVAC_TRUST' not in os.environ\n"
        "sys.exit(0 if ok else 5)\n"
    )
    scenario = {
        "name": "p",
        "project": str(project),
        "setup": [["-c", "open('setup', 'a').write('x')"]],
        "args": ["-c", check],
    }
    result = bb.measure(Path(sys.executable), scenario, runs=2, warmup=1)
    assert result["status"] == "ok", result
    assert list(project.iterdir()) == []


def test_a_failed_setup_step_records_the_scenario_as_an_error(tmp_path):
    project = tmp_path / "project"
    project.mkdir()
    scenario = {
        "name": "p",
        "project": str(project),
        "setup": [["-c", "raise SystemExit(4)"]],
        "args": ["-c", "open('ran', 'w')"],
    }
    result = bb.measure(Path(sys.executable), scenario, runs=1, warmup=0)
    assert result == {"name": "p", "status": "error", "exit_code": 4}


def test_every_project_scenario_reads_a_3_0_config_in_its_fixture():
    projects = [s for s in bb.load_scenarios() if "project" in s]
    assert projects
    for scenario in projects:
        project = bb.ROOT / scenario["project"]
        assert project.is_relative_to(FIXTURES), scenario["name"]
        assert "--config" not in scenario["args"], scenario["name"]
        with (project / "slopvac.toml").open("rb") as handle:
            assert tomllib.load(handle)["schema_version"] == 3, scenario["name"]


# --- the I/O report: Linux only, no ptrace, never budgeted ------------------------------

# Reads the file argv[1] to its end and writes argv[2] bytes to stdout, with read and
# write only, so its counts are exact.
IO_FIXTURE = r"""
#include <fcntl.h>
#include <stdlib.h>
#include <unistd.h>
int main(int argc, char **argv) {
    char buf[4096] = {0};
    int fd = open(argv[1], O_RDONLY);
    if (fd < 0) return 3;
    while (read(fd, buf, sizeof buf) > 0) {}
    long left = strtol(argv[2], NULL, 10);
    while (left > 0) {
        ssize_t n = write(1, buf, left < (long)sizeof buf ? (size_t)left : sizeof buf);
        if (n <= 0) return 4;
        left -= n;
    }
    return argc > 3 ? atoi(argv[3]) : 0;
}
"""


@pytest.fixture(scope="module")
def io_tools(tmp_path_factory):
    """One compiled shim and one compiled fixture program for the I/O tests."""
    directory = tmp_path_factory.mktemp("io-tools")
    launcher = bb.build_launcher(directory)
    assert launcher is not None
    source = directory / "io_fixture.c"
    source.write_text(IO_FIXTURE)
    program = directory / "io_fixture"
    subprocess.run(["cc", "-O2", "-o", str(program), str(source)], check=True)
    return launcher, program


@linux_only
def test_the_io_report_counts_exactly_the_bytes_a_command_reads_and_writes(io_tools, tmp_path):
    launcher, program = io_tools
    empty = tmp_path / "empty"
    empty.touch()
    data = tmp_path / "data"
    data.write_bytes(b"y" * 30000)
    _, read_nothing, _ = bb.count_io(launcher, [str(program), str(empty), "0"], {})
    code, read, written = bb.count_io(launcher, [str(program), str(data), "200000"], {})
    assert code == 0
    assert written == 200000
    # The loader's reads are the same in both runs; the file's 30000 bytes are the change.
    assert read - read_nothing == 30000


# The shim's read_io and print_io over two crafted /proc/self/io snapshots of unequal size.
# The second one counts what the first cost to read, plus 30000 bytes read and 200000 written.
IO_ACCOUNTING_HARNESS = r"""
#include <fcntl.h>
#include <stdio.h>
#include <string.h>
#include <unistd.h>
static char snapshots[2][128];
static int opened;
static int open_snapshot(void) {
    int fds[2];
    if (pipe(fds) < 0) return -1;
    const char *text = snapshots[opened++];
    if (write(fds[1], text, strlen(text)) < 0) return -1;
    close(fds[1]);
    return fds[0];
}
#define open(path, flags) open_snapshot()
#define main shim_main
#include "LAUNCHER_SOURCE"
#undef main
int main(void) {
    snprintf(snapshots[0], sizeof snapshots[0], "rchar: 7\nwchar: 3\n");
    snprintf(snapshots[1], sizeof snapshots[1], "rchar: %zu\nwchar: 200003\n",
             7 + strlen(snapshots[0]) + 30000);
    long long base[3];
    if (read_io(&base[0], &base[1], &base[2]) < 0) return 3;
    return print_io(base) < 0 ? 4 : 0;
}
"""


@linux_only
def test_the_io_report_takes_off_what_its_first_snapshot_cost(tmp_path):
    source = tmp_path / "harness.c"
    source.write_text(
        IO_ACCOUNTING_HARNESS.replace("LAUNCHER_SOURCE", str(bb.LAUNCHER_SOURCE))
    )
    program = tmp_path / "harness"
    subprocess.run(["cc", "-O2", "-o", str(program), str(source)], check=True)
    out = subprocess.run([str(program)], capture_output=True, check=True)
    assert out.stdout == b"io 30000 200000\n"


@linux_only
def test_the_io_report_keeps_the_exit_code_of_the_command(io_tools, tmp_path):
    launcher, program = io_tools
    empty = tmp_path / "empty"
    empty.touch()
    code, _, _ = bb.count_io(launcher, [str(program), str(empty), "0", "7"], {})
    assert code == 7


def _msan_cc(tmp_path: Path) -> str | None:
    """A clang that builds and runs a MemorySanitizer program here, or None."""
    clang = shutil.which("clang")
    if clang is None or sys.platform != "linux":
        return None
    source = tmp_path / "probe.c"
    source.write_text("int main(void) { return 0; }\n")
    probe = tmp_path / "probe"
    built = subprocess.run(
        [clang, "-fsanitize=memory", "-o", str(probe), str(source)],
        capture_output=True,
        check=False,
    )
    if built.returncode != 0 or subprocess.run([str(probe)], check=False).returncode != 0:
        return None
    return clang


def test_the_shim_reads_no_uninitialized_value_when_the_exec_succeeds(tmp_path):
    clang = _msan_cc(tmp_path)
    if clang is None:
        pytest.skip("needs a clang with MemorySanitizer on Linux")
        return
    shim = tmp_path / "maxrss"
    # The parameter check reports an uninitialized value passed to a function, not only one
    # that a branch reads.
    flags = ["-fsanitize=memory", "-fsanitize-memory-param-retval", "-O0", "-g"]
    subprocess.run([clang, *flags, "-o", str(shim), str(bb.LAUNCHER_SOURCE)], check=True)
    for args in ([], ["--io"]):
        out = subprocess.run(
            [str(shim), *args, "/bin/true"], capture_output=True, check=False
        )
        assert out.returncode == 0, out.stderr
        assert b"MemorySanitizer" not in out.stderr
        assert bb.RECORD.match(out.stdout)


@linux_only
def test_measure_reports_the_io_counts():
    scenario = {"name": "echo", "args": ["-c", "print('hi')"]}
    found = bb.measure(Path(sys.executable), scenario, runs=1, warmup=0)
    assert found["status"] == "ok"
    assert found["io_read_bytes"] > 0
    assert found["io_write_bytes"] > 0
    assert "io_unavailable" not in found


def _io_shim_unreadable(*args):
    raise bb.LauncherError("the shim gave no I/O record: exit 2, cannot read /proc/self/io")


def _io_shim_cannot_start(*args):
    raise bb.ToolingError("cannot start the measuring shim: [Errno 26] Text file busy")


def _io_run_exits_7(*args):
    return 7, 0, 0


def enforced_quiet_run_without_io_counts(tmp_path, capsys) -> str:
    """Run `--enforce` on an under-budget scenario whose I/O run fails; return the reason.

    The run passes, keeps the budgeted measurements, reports `n/a` and notes the reason.
    """
    budgets = tmp_path / "b.toml"
    budgets.write_text(
        "binary_size_bytes = 1000000000\n"
        '[scenario."quiet"]\npeak_rss_kb = 100000000\noutput_bytes = 100\n'
    )
    scenarios = tmp_path / "s.toml"
    scenarios.write_text('[[scenario]]\nname = "quiet"\nargs = ["-c", "pass"]\n')
    out = tmp_path / "o.json"
    argv = [
        "run",
        "--binary",
        sys.executable,
        "--scenarios",
        str(scenarios),
        "--runs",
        "1",
        "--warmup",
        "0",
        "--output",
        str(out),
        "--budgets",
        str(budgets),
        "--enforce",
    ]
    assert bb.main(argv) == 0
    (found,) = json.loads(out.read_text())["scenarios"]
    assert found["status"] == "ok"
    assert found["peak_rss_kb"] > 0 and found["output_bytes"] == 0
    assert "io_read_bytes" not in found and "io_write_bytes" not in found
    err = capsys.readouterr().err
    (row,) = [line for line in err.splitlines() if line.startswith("| quiet |")]
    assert row.endswith("| n/a | n/a |")
    assert f"note: quiet: no I/O counts: {found['io_unavailable']}" in err
    assert "over budget" not in err
    return found["io_unavailable"]


@linux_only
@pytest.mark.parametrize(
    ("count_io", "reason"),
    [
        (_io_shim_unreadable, "cannot read /proc/self/io"),
        (_io_shim_cannot_start, "Text file busy"),
        (_io_run_exits_7, "the I/O run exited 7"),
    ],
)
def test_a_failed_io_run_reports_na_and_never_fails_an_enforced_run(
    io_tools, tmp_path, monkeypatch, capsys, count_io, reason
):
    monkeypatch.setattr(bb, "build_launcher", lambda directory: io_tools[0])
    monkeypatch.setattr(bb, "count_io", count_io)
    assert reason in enforced_quiet_run_without_io_counts(tmp_path, capsys)


# A launcher that is the real shim except on --io. There it starts a child that says it
# started, waits for a line on COMMAND, and says it is alive; then it waits for that child.
# The child holds no pipe of the bench, as a command under the real shim holds none.
HANGING_IO_LAUNCHER = """#!/bin/sh
[ "$1" = --io ] || exec "SHIM" "$@"
sh -c 'echo started; read line < "COMMAND"; echo alive' > "REPORT" 2> /dev/null &
wait
"""


@linux_only
def test_an_io_run_that_hangs_is_killed_with_its_child_and_never_fails_an_enforced_run(
    io_tools, tmp_path, monkeypatch, capsys
):
    report, command = tmp_path / "report", tmp_path / "command"
    os.mkfifo(report)
    os.mkfifo(command)
    launcher = tmp_path / "launcher"
    launcher.write_text(
        HANGING_IO_LAUNCHER.replace("SHIM", str(io_tools[0]))
        .replace("COMMAND", str(command))
        .replace("REPORT", str(report))
    )
    launcher.chmod(0o755)
    monkeypatch.setattr(bb, "build_launcher", lambda directory: launcher)
    monkeypatch.setattr(bb, "IO_TIMEOUT_S", 2)
    reports = os.open(report, os.O_RDONLY | os.O_NONBLOCK)
    commands = os.open(command, os.O_RDWR)
    try:
        reason = enforced_quiet_run_without_io_counts(tmp_path, capsys)
        assert reason == "the I/O run timed out after 2 s"
        # A child that outlived the run takes this line and says so before it exits. The
        # read ends only when the child is gone.
        os.write(commands, b"go\n")
        os.set_blocking(reports, True)
        with open(reports, "rb", closefd=False) as stream:
            assert stream.read() == b"started\n"
    finally:
        os.close(reports)
        os.close(commands)


# The hang guard. Each fake command opens the FIFO `ready` for writing, says `ready` on it
# and then holds it open: the read below ends only when every holder is gone, so a
# process that outlived the guard shows up as a missing EOF, not as a slow test. The
# deadlines are tiny; nothing here measures how long a run took.
STUBBORN = "exec 3> '{fifo}'; echo ready >&3; trap '' TERM; exec sleep 1000"
# The leader exits at once; its grandchild keeps the leader's stdout pipe open.
GRANDCHILD = "(exec 3> '{fifo}'; echo ready >&3; exec sleep 1000) & exit 0"
# Bounds a read of the FIFO, so a surviving holder fails the test instead of hanging it.
HOLDER_GUARD_S = 30.0


@pytest.fixture
def ready_fifo(tmp_path):
    """The FIFO path and a nonblocking read end, opened before any writer exists."""
    fifo = tmp_path / "ready"
    os.mkfifo(fifo)
    reader = os.open(fifo, os.O_RDONLY | os.O_NONBLOCK)
    yield fifo, reader
    os.close(reader)


def read_until_holders_are_gone(reader: int) -> bytes:
    """All the FIFO got, read until its last writer closed it."""
    import select

    data = b""
    while True:
        readable, _, _ = select.select([reader], [], [], HOLDER_GUARD_S)
        assert readable, f"a process still holds the FIFO after {HOLDER_GUARD_S} s"
        try:
            chunk = os.read(reader, 4096)
        except BlockingIOError:
            continue
        if not chunk:
            return data
        data += chunk


def wait_for_ready(reader: int) -> None:
    """Block until a fake command said `ready`, so the guard acts on a started command."""
    import select

    readable, _, _ = select.select([reader], [], [], HOLDER_GUARD_S)
    assert readable, "the fake command never started"


def sh_script(tmp_path: Path, body: str) -> Path:
    script = tmp_path / "fake"
    script.write_text(f"#!/bin/sh\n{body}\n")
    script.chmod(0o755)
    return script


def ready_then(monkeypatch, reader: int, then) -> None:
    """Make Popen.communicate wait for `ready`, then run `then(original, self, kwargs)`."""
    original = subprocess.Popen.communicate

    def communicate(self, *args, **kwargs):
        wait_for_ready(reader)
        return then(original, self, args, kwargs)

    monkeypatch.setattr(subprocess.Popen, "communicate", communicate)


@pytest.mark.skipif(not hasattr(os, "mkfifo"), reason="needs os.mkfifo")
def test_a_setup_step_that_ignores_sigterm_is_killed_at_the_deadline(
    tmp_path, monkeypatch, ready_fifo
):
    fifo, reader = ready_fifo
    binary = sh_script(tmp_path, STUBBORN.format(fifo=fifo))
    monkeypatch.setattr(bb, "RUN_TIMEOUT_S", 0.01)
    ready_then(monkeypatch, reader, lambda run, self, a, k: run(self, *a, **k))
    with pytest.raises(bb.RunTimeout):
        bb.run_setup(binary, [[]], {"PATH": os.environ["PATH"]}, tmp_path)
    assert read_until_holders_are_gone(reader) == b"ready\n"


@pytest.mark.skipif(not hasattr(os, "mkfifo"), reason="needs os.mkfifo")
def test_a_grandchild_that_keeps_the_pipe_open_is_killed_at_the_deadline(
    tmp_path, monkeypatch, ready_fifo
):
    fifo, reader = ready_fifo
    launcher = sh_script(tmp_path, GRANDCHILD.format(fifo=fifo))
    monkeypatch.setattr(bb, "RUN_TIMEOUT_S", 0.01)
    ready_then(monkeypatch, reader, lambda run, self, a, k: run(self, *a, **k))
    with pytest.raises(bb.RunTimeout):
        bb.run_launched(launcher, ["unused"], {"PATH": os.environ["PATH"]})
    assert read_until_holders_are_gone(reader) == b"ready\n"


@pytest.mark.skipif(not hasattr(os, "mkfifo"), reason="needs os.mkfifo")
def test_the_direct_run_is_killed_at_the_deadline(tmp_path, monkeypatch, ready_fifo):
    fifo, reader = ready_fifo
    binary = sh_script(tmp_path, STUBBORN.format(fifo=fifo))
    monkeypatch.setattr(bb, "RUN_TIMEOUT_S", 0.01)
    wait4 = os.wait4

    def wait4_once_ready(pid, options):
        wait_for_ready(reader)
        return wait4(pid, options)

    monkeypatch.setattr(bb.os, "wait4", wait4_once_ready)
    with pytest.raises(bb.RunTimeout):
        bb.run_once([str(binary)], {"PATH": os.environ["PATH"]}, None, tmp_path)
    assert read_until_holders_are_gone(reader) == b"ready\n"


@pytest.mark.skipif(not hasattr(os, "mkfifo"), reason="needs os.mkfifo")
def test_an_interrupt_kills_the_command_and_its_grandchild(
    tmp_path, monkeypatch, ready_fifo
):
    fifo, reader = ready_fifo
    binary = sh_script(tmp_path, GRANDCHILD.format(fifo=fifo))

    def interrupt(run, self, args, kwargs):
        raise KeyboardInterrupt

    ready_then(monkeypatch, reader, interrupt)
    with pytest.raises(KeyboardInterrupt):
        bb.count_output([str(binary)], {"PATH": os.environ["PATH"]}, tmp_path)
    assert read_until_holders_are_gone(reader) == b"ready\n"


def test_a_command_that_cannot_be_reaped_fails_the_run(tmp_path, monkeypatch):
    binary = sh_script(tmp_path, "exec sleep 1000")

    waits: list[float | None] = []

    def deadline_passes(self, *_args, **_kwargs):
        raise subprocess.TimeoutExpired(self.args, 0)

    def never_ends(self, timeout=None):
        waits.append(timeout)
        raise subprocess.TimeoutExpired(self.args, timeout or 0)

    monkeypatch.setattr(subprocess.Popen, "communicate", deadline_passes)
    monkeypatch.setattr(subprocess.Popen, "wait", never_ends)
    with pytest.raises(bb.HangError) as caught:
        bb.run_setup(binary, [[]], {"PATH": os.environ["PATH"]}, tmp_path)
    monkeypatch.undo()
    assert waits == [bb.REAP_TIMEOUT_S]
    # The group got SIGKILL; reap the leader the fake wait left behind.
    _, status = os.waitpid(caught.value.pid, 0)
    assert os.WIFSIGNALED(status)


def test_a_hang_error_fails_the_bench_with_status_2(monkeypatch, capsys, tmp_path):
    def hang(*args):
        raise bb.HangError(4242, 10)

    monkeypatch.setattr(bb, "measure", hang)
    args = bb.build_parser().parse_args(["run", "--binary", sys.executable])
    assert bb._measure_binary(Path(sys.executable), [{"name": "s"}], args) == 2
    assert "4242" in capsys.readouterr().err


def test_a_version_probe_that_times_out_fails_the_run(monkeypatch, capsys):
    def timeout(command, *args, **kwargs):
        raise bb.RunTimeout("--version timed out")

    monkeypatch.setattr(bb, "measure", lambda *args: {"name": "s", "status": "ok"})
    monkeypatch.setattr(bb, "run_guarded", timeout)
    args = bb.build_parser().parse_args(["run", "--binary", sys.executable])
    assert bb._measure_binary(Path(sys.executable), [{"name": "s"}], args) == 2
    assert "--version timed out" in capsys.readouterr().err


def test_an_unreapable_launch_probe_fails_with_status_2(monkeypatch, capsys):
    def no_tool(*args):
        raise bb.ToolingError("no cc")

    def hang(command, *args, **kwargs):
        raise bb.HangError(4242, 10)

    monkeypatch.setattr(bb, "measure", no_tool)
    monkeypatch.setattr(bb, "run_guarded", hang)
    args = bb.build_parser().parse_args(["run", "--binary", sys.executable])
    assert bb._measure_binary(Path(sys.executable), [{"name": "s"}], args) == 2
    assert "4242" in capsys.readouterr().err
