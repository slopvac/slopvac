"""Arguments reach the commands of a task whole, and stdin reaches the one that reads it."""

from __future__ import annotations

import pytest
from task_bin import run_task

pytest_plugins = ["task_bin"]

APOSTROPHE = "it's a 'quoted' path"


def test_lint_hands_its_piped_bytes_to_cargo_and_keeps_exit_two(task_bin, tmp_path):
    document = b"# Title\n\nA line with an \xc3\xa9 and no final newline"
    done, calls = run_task(
        task_bin,
        tmp_path,
        ["lint", "--", "--stdin", "--language", "markdown"],
        tools=("cargo",),
        stdin=document,
        read_stdin=True,
        exit_code=2,
    )
    assert done.returncode == 2, done.stderr
    assert [(c["tool"], c["argv"]) for c in calls] == [
        ("cargo", ["run", "--locked", "-q", "-p", "slopvac", "--", "lint",
                   "--stdin", "--language", "markdown"])
    ]  # fmt: skip
    assert calls[0]["stdin"].encode("latin-1") == document


def test_lint_keeps_an_argument_with_an_apostrophe_whole(task_bin, tmp_path):
    done, calls = run_task(
        task_bin, tmp_path, ["lint", "--", f"{APOSTROPHE}.md"], tools=("cargo",)
    )
    assert done.returncode == 0, done.stderr
    assert calls[0]["argv"][-2:] == ["lint", f"{APOSTROPHE}.md"]


def test_eval_run_keeps_apostrophes_in_engine_and_out(task_bin, tmp_path):
    done, calls = run_task(
        task_bin,
        tmp_path,
        ["eval-run", f"ENGINE={APOSTROPHE}", f"OUT=/tmp/{APOSTROPHE}.json"],
        tools=("uv",),
    )
    assert done.returncode == 0, done.stderr
    assert calls[0]["argv"] == [
        "run", "python", "-m", "evals", "run",
        "--engine", APOSTROPHE, "--out", f"/tmp/{APOSTROPHE}.json",
    ]  # fmt: skip


def test_fuzz_keeps_an_apostrophe_in_the_target_and_the_seconds(task_bin, tmp_path):
    done, calls = run_task(
        task_bin,
        tmp_path,
        ["fuzz", f"TARGET={APOSTROPHE}", "SECONDS=7'1"],
        tools=("cargo",),
    )
    assert done.returncode == 0, done.stderr
    assert calls[0]["argv"] == [
        "+nightly", "fuzz", "run", APOSTROPHE, "--",
        "-max_total_time=7'1", "-rss_limit_mb=4096",
    ]  # fmt: skip


def test_perf_bench_keeps_an_apostrophe_in_the_scenario(task_bin, tmp_path):
    done, calls = run_task(
        task_bin, tmp_path, ["perf-bench", f"SCENARIO={APOSTROPHE}"], tools=("uv",)
    )
    assert done.returncode == 0, done.stderr
    bench = [c for c in calls if "bench" in c["argv"]]  # the other call is wait-idle
    assert [c["scenario"] for c in bench] == [APOSTROPHE]


@pytest.mark.parametrize("name", ["eval-score", "eval-ab"])
def test_eval_tasks_keep_apostrophes_in_required_arguments(task_bin, tmp_path, name):
    args = {"eval-score": ["RESULTS=a'b.json"], "eval-ab": ["A=a'1.json", "B=b'2.json"]}[
        name
    ]
    done, calls = run_task(task_bin, tmp_path, [name, *args], tools=("uv",))
    assert done.returncode == 0, done.stderr
    assert [a for a in calls[0]["argv"] if "'" in a] == [a.split("=")[1] for a in args]


PERF_TASKS = [
    "perf-bench", "perf-import", "perf-cpu", "perf-scalene", "perf-timeline",
    "perf-mem", "perf-spy", "perf", "perf-check",
]  # fmt: skip


@pytest.mark.parametrize("name", PERF_TASKS)
def test_perf_tasks_run_with_no_options(task_bin, tmp_path, name):
    done, calls = run_task(task_bin, tmp_path, [name], tools=("uv",))
    assert done.returncode == 0, done.stderr
    assert {c["scenario"] for c in calls if "wait-idle" not in c["argv"]} == {""}


def test_perf_lines_runs_with_only_its_required_functions(task_bin, tmp_path):
    done, _ = run_task(task_bin, tmp_path, ["perf-lines", "FUNCS=a.b:c"], tools=("uv",))
    assert done.returncode == 0, done.stderr


@pytest.mark.parametrize(
    "args",
    [
        ["mutants"],
        ["fuzz", "TARGET=t"],
        ["eval-run"],
        ["eval-score", "RESULTS=r.json"],
        ["eval-ab", "A=a.json", "B=b.json"],
        ["eval-ratchet"],
    ],
)
def test_tasks_with_optional_values_run_without_them(task_bin, tmp_path, args):
    done, _ = run_task(task_bin, tmp_path, args, tools=("uv", "cargo"))
    assert done.returncode == 0, done.stderr
