"""Arguments reach the commands of a task whole, and stdin reaches the one that reads it."""

from __future__ import annotations

import json
import os
import shlex
import stat
import tomllib
from pathlib import Path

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
        ("cargo", ["run", "--locked", "-q", "-p", "slopvac", "--target-dir", "target/prose",
                   "--", "lint", "--stdin", "--language", "markdown"])
    ]  # fmt: skip
    assert calls[0]["stdin"].encode("latin-1") == document


def test_lint_without_arguments_builds_both_runs_away_from_the_test_binary(task_bin, tmp_path):
    done, calls = run_task(task_bin, tmp_path, ["lint"], tools=("cargo",))
    assert done.returncode == 0, done.stderr
    cargo = ["run", "--locked", "-q", "-p", "slopvac", "--target-dir", "target/prose", "--", "lint"]
    assert [(c["tool"], c["argv"]) for c in calls] == [
        ("cargo", [*cargo, "README.md", "CONTRIBUTING.md", "SECURITY.md", "THREAT_MODEL.md",
                   "AGENTS.md", "SUPPORT.md", "docs"]),
        ("cargo", [*cargo, "--mode", "code-comments", "crates/slopvac/templates/slopvac.toml"]),
    ]  # fmt: skip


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


def test_eval_run_names_the_3x_engine_by_default(task_bin, tmp_path):
    """The Python 2.x engine is retired, so `eval-run` names slopvac unless told otherwise."""
    done, calls = run_task(task_bin, tmp_path, ["eval-run"], tools=("uv",))
    assert done.returncode == 0, done.stderr
    assert _engines(calls) == ["slopvac"]


def _workspace_version() -> str:
    cargo = tomllib.loads((ROOT / "Cargo.toml").read_text("utf-8"))
    return cargo["workspace"]["package"]["version"]


def _candidate(path: Path, banner: str) -> Path:
    """An executable that records its argv as JSON lines next to itself and prints `banner`."""
    path.parent.mkdir(parents=True, exist_ok=True)
    log = path.parent / f"{path.name}.calls"
    path.write_text(
        "#!/usr/bin/env python3\nimport json, sys\n"
        f"open({str(log)!r}, 'a').write(json.dumps(sys.argv[1:]) + '\\n')\n"
        f"print({banner!r})\n"
    )
    path.chmod(path.stat().st_mode | stat.S_IEXEC)
    return path


def _calls_of(candidate: Path) -> list[list[str]]:
    log = candidate.parent / f"{candidate.name}.calls"
    return [json.loads(x) for x in log.read_text().splitlines()] if log.exists() else []


def _ratchet(task_bin, tmp_path, *, built: str, extra=()):
    """Run `eval-ratchet` with an older `slopvac` first on PATH; return what each binary saw."""
    target = tmp_path / "target"
    checkout = _candidate(target / "debug" / "slopvac", built)
    stale = _candidate(tmp_path / "stale" / "slopvac", "slopvac 2.9.9")
    path = os.pathsep.join([str(tmp_path / "bin"), str(stale.parent), os.environ["PATH"]])
    done, calls = run_task(
        task_bin, tmp_path, ["eval-ratchet", *extra], tools=("uv", "cargo"),
        env={"CARGO_TARGET_DIR": str(target), "PATH": path},
    )  # fmt: skip
    return done, calls, checkout, stale


def test_the_ratchet_runs_the_checkout_binary_not_the_one_on_path(task_bin, tmp_path):
    version = _workspace_version()
    done, calls, checkout, stale = _ratchet(task_bin, tmp_path, built=f"slopvac {version}")
    assert done.returncode == 0, done.stderr
    assert _engines(calls) == [str(checkout)]
    assert [c["argv"] for c in calls if c["tool"] == "cargo"] == [
        ["build", "--locked", "-p", "slopvac"]
    ]
    assert _calls_of(checkout) == [["--version"]]
    assert _calls_of(stale) == []


def test_the_ratchet_takes_an_explicit_engine_and_checks_its_version(task_bin, tmp_path):
    version = _workspace_version()
    other = _candidate(tmp_path / "chosen" / "slopvac", f"slopvac {version}")
    done, calls, _, stale = _ratchet(
        task_bin, tmp_path, built="slopvac 0.0.0", extra=[f"ENGINE={other}"]
    )
    assert done.returncode == 0, done.stderr
    assert _engines(calls) == [str(other)]
    assert _calls_of(other) == [["--version"]]
    assert _calls_of(stale) == []


def test_the_ratchet_refuses_a_binary_of_another_version(task_bin, tmp_path):
    done, calls, checkout, _ = _ratchet(task_bin, tmp_path, built="slopvac 2.9.9")
    assert done.returncode != 0
    assert _engines(calls) == []
    assert _calls_of(checkout) == [["--version"]]
    assert "slopvac 2.9.9" in done.stderr.decode()


def test_the_ratchet_refuses_a_missing_binary(task_bin, tmp_path):
    done, calls = run_task(
        task_bin, tmp_path, ["eval-ratchet"], tools=("uv", "cargo"),
        env={"CARGO_TARGET_DIR": str(tmp_path / "empty")},
    )  # fmt: skip
    assert done.returncode != 0
    assert _engines(calls) == []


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
    ],
)
def test_tasks_with_optional_values_run_without_them(task_bin, tmp_path, args):
    done, _ = run_task(task_bin, tmp_path, args, tools=("uv", "cargo"))
    assert done.returncode == 0, done.stderr
