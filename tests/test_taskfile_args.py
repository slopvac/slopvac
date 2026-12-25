"""Arguments reach the commands of a task whole, and stdin reaches the one that reads it."""

from __future__ import annotations

import shlex

import pytest
import yaml
from task_bin import ROOT, run_task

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


@pytest.mark.parametrize("name", ["eval-score", "eval-ab"])
def test_eval_tasks_keep_apostrophes_in_required_arguments(task_bin, tmp_path, name):
    args = {"eval-score": ["RESULTS=a'b.json"], "eval-ab": ["A=a'1.json", "B=b'2.json"]}[
        name
    ]
    done, calls = run_task(task_bin, tmp_path, [name, *args], tools=("uv",))
    assert done.returncode == 0, done.stderr
    assert [a for a in calls[0]["argv"] if "'" in a] == [a.split("=")[1] for a in args]


def _engines(calls):
    """The `--engine` value of each `python -m evals run` call, in call order."""
    runs = [c["argv"] for c in calls if c["argv"][:5] == ["run", "python", "-m", "evals", "run"]]
    return [argv[argv.index("--engine") + 1] if "--engine" in argv else None for argv in runs]


@pytest.mark.parametrize("name", ["eval-run", "eval-ratchet"])
def test_a_live_eval_task_names_the_3x_engine_by_default(task_bin, tmp_path, name):
    """The Python 2.x engine is retired, so a task that starts an engine names slopvac."""
    done, calls = run_task(task_bin, tmp_path, [name], tools=("uv",))
    assert done.returncode == 0, done.stderr
    assert _engines(calls) == ["slopvac"]


def test_no_task_writes_the_recorded_2x_baseline():
    """`evals/baselines/python.json` is the recorded 2.x oracle; no task may rewrite it."""
    tasks = yaml.safe_load((ROOT / "Taskfile.yml").read_text("utf-8"))["tasks"]
    writers = {
        name
        for name, task in tasks.items()
        for cmd in task.get("cmds", [])
        if isinstance(cmd, str)
        for line in cmd.splitlines()
        if "-m evals baseline" in line
        for words in [shlex.split(line, comments=True)]
        if "--out" in words and words[words.index("--out") + 1] == "evals/baselines/python.json"
    }
    assert writers == set()
    assert "eval-baseline" not in tasks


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
