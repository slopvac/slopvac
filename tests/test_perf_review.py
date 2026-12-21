"""Exercise the benchmark comparison: separate projects, paired order, enforced exits."""

import json
import subprocess
import sys
from pathlib import Path

import pytest

from scripts.perf import perf


@pytest.fixture
def benchmark(monkeypatch, tmp_path):
    log = tmp_path / "calls.jsonl"
    counter = iter(range(100))

    def scratch(python, parent):
        path = parent / f"scratch-{next(counter)}"
        path.mkdir()
        return path

    monkeypatch.setattr(perf, "_prepare_scratch", scratch)
    monkeypatch.setattr(perf, "hyperfine_command", lambda: ["fake-hyperfine"])
    monkeypatch.setattr(
        perf,
        "_scenario_command",
        lambda scenario, python, scratch, *rest: [
            sys.executable,
            "-c",
            (
                "import os,json; from pathlib import Path; "
                f"p=Path({str(log)!r}); "
                f"p.open('a').write(json.dumps([{python!r},os.getcwd()])+'\\n'); "
                f"raise SystemExit({scenario.get('exit', 0)})"
            ),
        ],
    )
    real_run = subprocess.run

    def hyperfine(command, **kwargs):
        if command[0] != "fake-hyperfine":
            return real_run(command, **kwargs)
        import shlex

        results = []
        for index, arg in enumerate(command):
            if arg == "--command-name":
                real_run(shlex.split(command[index + 2]), check=True)
                results.append(
                    {
                        "name": command[index + 1],
                        "summary": {
                            "time_wall_clock": {"mean": 1.0},
                            "memory_peak_resident": {"mean": 100.0},
                        },
                    }
                )
        Path(command[command.index("--export-json") + 1]).write_text(
            json.dumps({"results": results})
        )
        return subprocess.CompletedProcess(command, 0)

    monkeypatch.setattr(perf.subprocess, "run", hyperfine)
    directory = tmp_path / "results"
    directory.mkdir()
    return directory, log


def test_comparison_alternates_revisions_in_separate_projects(benchmark):
    directory, log = benchmark
    results = perf._run_hyperfine(
        [{"name": "setup", "kind": "init"}],
        directory,
        runs=3,
        base_python="base",
        head_python="head",
    )
    calls = [json.loads(line) for line in log.read_text().splitlines()]
    assert [label for label, _ in calls] == [
        "base",
        "head",
        "head",
        "base",
        "base",
        "head",
    ]
    assert len({cwd for _, cwd in calls}) == 2
    assert len(results) == 2
    assert all(item["summary"]["time_wall_clock"]["mean"] == 1 for item in results)


@pytest.mark.parametrize(
    "kind,code,accepted",
    [
        ("cli", 1, False),
        ("init", 1, False),
        ("lint", 1, True),
        ("lint", 2, False),
    ],
)
def test_hyperfine_wrapper_enforces_scenario_exits(benchmark, kind, code, accepted):
    directory, _ = benchmark
    args = ([{"name": "test", "kind": kind, "exit": code}], directory)
    if accepted:
        perf._run_hyperfine(*args, runs=1, base_python="base")
    else:
        with pytest.raises(subprocess.CalledProcessError):
            perf._run_hyperfine(*args, runs=1, base_python="base")
