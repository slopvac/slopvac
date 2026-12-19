from __future__ import annotations

import json
import os
import shutil
import sys
import tomllib
from pathlib import Path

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


def result(median, size=1000, status="ok"):
    scenario: dict[str, object] = {"name": "s", "status": status}
    if status == "ok":
        scenario.update(median_ms=median, p95_ms=median, peak_rss_kb=900)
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


def test_budget_lists_only_exceeded_limits():
    budgets = {
        "binary_size_bytes": 500,
        "scenario": {"s": {"median_ms": 50.0, "p95_ms": 500.0, "peak_rss_kb": 1000}},
    }
    over = bb.check_budgets(result(60.0), budgets)
    assert over == ["binary size 1000 > 500 bytes", "s: median_ms 60.0 > 50.0"]


FULL_LIMITS = {"median_ms": 500.0, "p95_ms": 500.0, "peak_rss_kb": 5000}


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
    del partial["scenarios"][0]["p95_ms"]
    over = bb.check_budgets(
        partial, {"binary_size_bytes": 5000, "scenario": {"s": FULL_LIMITS}}
    )
    assert over == ["s: p95_ms not measured"]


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
            {"median_ms": 500.0, "p95_ms": 500.0},
            "s: peak_rss_kb has no budget",
        ),
        (
            {**FULL_LIMITS, "p95_ms": float("nan")},
            "s: p95_ms nan is not a positive finite number",
        ),
        (
            {**FULL_LIMITS, "p95_ms": float("inf")},
            "s: p95_ms inf is not a positive finite number",
        ),
        ({**FULL_LIMITS, "p95_ms": 0}, "s: p95_ms 0 is not a positive finite number"),
        (
            {**FULL_LIMITS, "p95_ms": -1.0},
            "s: p95_ms -1.0 is not a positive finite number",
        ),
        (
            {**FULL_LIMITS, "p95_ms": True},
            "s: p95_ms True is not a positive finite number",
        ),
        (
            {**FULL_LIMITS, "p95_ms": "500"},
            "s: p95_ms '500' is not a positive finite number",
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
    assert bad == {"name": "bad", "status": "error", "exit_code": 2}
    assert "bad exited 2" in capsys.readouterr().err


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
        "median_ms = 100000\np95_ms = 100000\npeak_rss_kb = 100000000\n"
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
    limits = "median_ms = 100000\np95_ms = 100000\npeak_rss_kb = 100000000\n"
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
BUDGET_KEYS = {"median_ms", "p95_ms", "peak_rss_kb"}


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
        "scenario": {"s": {**FULL_LIMITS, "p95_ms": -HUGE}},
    }
    assert bb.budget_errors(budgets) == [f"s: p95_ms {-HUGE!r} is not a positive finite number"]


def test_a_huge_positive_integer_limit_is_a_valid_limit_not_a_traceback():
    budgets = {
        "binary_size_bytes": HUGE,
        "scenario": {"s": {**FULL_LIMITS, "p95_ms": HUGE}},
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
