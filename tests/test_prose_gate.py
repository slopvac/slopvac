"""The repository's prose gate: the exit handling of its step in the `fast-checks` job.

test.yml runs the 3.x binary on the repository's own docs. One property keeps that
gate honest:

* The gate step ends with the binary's own exit code, so exit 1 (a gate failed) and exit 2
  (the run was incomplete or the invocation was invalid) both fail the step. Exit 2 is
  never a pass. The step scripts run here against a stub binary, so no build is needed.

Expected values come from the exit-code contract (0 pass, 1 gate failed, 2 incomplete),
not from the binary's current output.
"""

from __future__ import annotations

import copy
import os
import re
import subprocess
from pathlib import Path

import pytest
import yaml
from real_binary import ROOT

WORKFLOW = ROOT / ".github" / "workflows" / "test.yml"
GATE = "prose: gate this repo's own docs"
FILE_SET = (
    "README.md",
    "CONTRIBUTING.md",
    "SECURITY.md",
    "THREAT_MODEL.md",
    "AGENTS.md",
    "SUPPORT.md",
    "docs",
)


def _prose_job() -> dict:
    return yaml.safe_load(WORKFLOW.read_text(encoding="utf-8"))["jobs"]["fast-checks"]


def _step(job: dict, name: str) -> dict:
    (step,) = [s for s in job["steps"] if s.get("name") == name]
    return step


# ---- the gate step -----------------------------------------------------------------


def _gate_problems(job: dict) -> list[str]:
    """Return the Actions settings and script text that can let a failing status through.

    The shell behaviour itself, including the final exit statement, is owned by the
    subprocess test below, which runs the step's real `run:` text.
    """
    step = _step(job, GATE)
    script = step["run"]
    problems = []
    # The key itself is the problem, whatever its value: an expression can turn it on.
    if "continue-on-error" in step or "continue-on-error" in job:
        problems.append("continue-on-error is present")
    if re.search(r"\|\|\s*(true|:)(\s|$)", script) or re.search(r"\bset\s+\+e\b", script):
        problems.append("the script swallows the status")
    piped = re.search(r"(?<!\|)\|(?!\|)", script) is not None
    if piped and not re.search(
        r"set\s+-\w*o\s+pipefail|set\s+-\w*\s*-o\s+pipefail", script
    ):
        problems.append("a pipe runs without pipefail")
    return problems


def _mutated(mutate) -> dict:
    job = copy.deepcopy(_prose_job())
    mutate(job, _step(job, GATE))
    return job


def _swallow(job, step):
    step["run"] = step["run"].replace("|| status=$?", "|| true")


def _continue_on(where: str, value):
    def mutate(job, step):
        {"step": step, "job": job}[where]["continue-on-error"] = value

    return mutate


def _no_exit(job, step):
    step["run"] = step["run"].replace('exit "$status"', "")


def _set_plus_e(job, step):
    step["run"] = "set +e\n" + step["run"]


def _pipe_without_pipefail(job, step):
    run = step["run"].replace("set -uo pipefail", "set -u")
    step["run"] = run.replace("\n", " | cat\n", 1)


@pytest.mark.parametrize(
    "mutate",
    [
        pytest.param(_swallow, id="or-true"),
        pytest.param(_set_plus_e, id="set-plus-e"),
        pytest.param(_pipe_without_pipefail, id="pipe-without-pipefail"),
    ],
)
def test_a_gate_that_swallows_the_exit_code_is_reported(mutate) -> None:
    assert _gate_problems(_mutated(mutate)) != []


@pytest.mark.parametrize("where", ["step", "job"])
@pytest.mark.parametrize(
    "value",
    [True, "true", "${{ true }}", "${{ inputs.anything }}", False],
    ids=["true", "string-true", "expression-true", "expression-input", "false"],
)
def test_any_continue_on_error_key_is_reported(where, value) -> None:
    assert _gate_problems(_mutated(_continue_on(where, value))) != []


def test_the_gate_step_keeps_the_exit_code() -> None:
    assert _gate_problems(_prose_job()) == []


def _seed_pin(tmp_path: Path) -> None:
    """The gate reads its trust pin through the repository's reader, so give the stub run one.

    Without a pin the step exits 2 before it lints, which would read as the stub's exit 2.
    """
    (tmp_path / "scripts").symlink_to(Path(__file__).resolve().parents[1] / "scripts")
    (tmp_path / ".slopvac").mkdir()
    # The committed pin: the reader accepts only the trust hash that the binary computes.
    pin = (Path(__file__).resolve().parents[1] / ".slopvac" / "ci-trust.txt").read_text(encoding="utf-8")
    (tmp_path / ".slopvac" / "ci-trust.txt").write_text(pin, encoding="utf-8")


def _run_gate(script: str, tmp_path: Path, code: int) -> int:
    _seed_pin(tmp_path)
    stub = tmp_path / "target" / "debug" / "slopvac"
    stub.parent.mkdir(parents=True)
    stub.write_text(f"#!/bin/sh\nexit {code}\n", encoding="utf-8")
    stub.chmod(0o755)
    return subprocess.run(
        ["bash", "-c", script],
        cwd=tmp_path,
        env={**os.environ, "SLOPVAC_BIN": str(stub)},
        check=False,
        capture_output=True,
    ).returncode


@pytest.mark.parametrize("code", [0, 1, 2], ids=["pass", "gate-failed", "incomplete"])
def test_the_gate_step_exits_with_the_binary_exit_code(tmp_path, code) -> None:
    script = _step(_prose_job(), GATE)["run"]
    assert _run_gate(script, tmp_path, code) == code


@pytest.mark.parametrize(
    "mutate",
    [
        pytest.param(_swallow, id="or-true"),
        pytest.param(_no_exit, id="exit-removed"),
    ],
)
def test_a_swallowing_script_lets_exit_2_pass(tmp_path, mutate) -> None:
    script = _step(_mutated(mutate), GATE)["run"]
    assert _run_gate(script, tmp_path, 2) != 2


def _run_two(script: str, tmp_path: Path, docs: int, config: int) -> int:
    """Run a step against a stub that exits `config` in code-comments mode, else `docs`."""
    _seed_pin(tmp_path)
    stub = tmp_path / "target" / "debug" / "slopvac"
    stub.parent.mkdir(parents=True)
    stub.write_text(
        "#!/bin/sh\n"
        'for arg in "$@"; do printf "%s\\0" "$arg" >> calls.log; done\n'
        'printf "==\\0" >> calls.log\n'
        'for arg in "$@"; do\n'
        '  if [ "$arg" = "--mode" ]; then exit ' + str(config) + "; fi\n"
        "done\n"
        f"exit {docs}\n",
        encoding="utf-8",
    )
    stub.chmod(0o755)
    return subprocess.run(
        ["bash", "-c", script],
        cwd=tmp_path,
        env={**os.environ, "SLOPVAC_BIN": str(stub)},
        check=False,
        capture_output=True,
    ).returncode


@pytest.mark.parametrize(
    ("docs", "config", "expected"),
    [
        pytest.param(0, 0, 0, id="both-pass"),
        pytest.param(0, 1, 1, id="config-failed"),
        pytest.param(1, 0, 1, id="docs-failed"),
        pytest.param(0, 2, 2, id="config-incomplete"),
        pytest.param(2, 0, 2, id="docs-incomplete"),
        pytest.param(1, 2, 2, id="docs-failed-config-incomplete"),
        pytest.param(2, 1, 2, id="docs-incomplete-config-failed"),
    ],
)
def test_the_gate_step_exits_with_the_higher_of_the_two_runs(
    tmp_path, docs, config, expected
) -> None:
    script = _step(_prose_job(), GATE)["run"]
    assert _run_two(script, tmp_path, docs, config) == expected


def _recorded_calls(tmp_path: Path) -> list[list[str]]:
    """Read the stub's log: NUL after each argument, a lone `==` word ends a call.

    An argument may hold a newline, so the log is split on NUL and never on lines.
    """
    calls: list[list[str]] = [[]]
    log = (tmp_path / "calls.log").read_bytes().decode("utf-8")
    for word in log.split("\0")[:-1]:
        if word == "==":
            calls.append([])
        else:
            calls[-1].append(word)
    assert calls.pop() == []
    return calls


def test_the_gate_step_lints_the_docs_and_the_starter_config(tmp_path) -> None:
    script = _step(_prose_job(), GATE)["run"]
    assert _run_two(script, tmp_path, 0, 0) == 0
    calls = _recorded_calls(tmp_path)
    assert len(calls) == 2
    assert sorted(calls) == sorted(
        [
            ["lint", *FILE_SET],
            ["lint", "--mode", "code-comments", "crates/slopvac/templates/slopvac.toml"],
        ]
    )
