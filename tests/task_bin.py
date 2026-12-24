"""The `task_bin` fixture and a recording harness for the Taskfile tests.

Not a ``conftest.py``, for the reason ``real_binary.py`` gives. A test module loads it with
``pytest_plugins = ["task_bin"]``. A developer machine without Task skips those tests. With
``SLOPVAC_REQUIRE_TASK=1`` (set in the tooling lane) a missing Task, or one that is not the
version `mise.toml` pins, fails the run, so the tests cannot skip there unnoticed.
"""

from __future__ import annotations

import json
import os
import re
import shutil
import stat
import subprocess
from pathlib import Path

import pytest

ROOT = Path(__file__).resolve().parents[1]

# Records its tool name, argv, the selected environment and, on request, the bytes on stdin.
FAKE = """#!/usr/bin/env python3
import json, os, sys
record = {"tool": os.path.basename(sys.argv[0]), "argv": sys.argv[1:],
          "scenario": os.environ.get("PERF_SCENARIO")}
if os.environ.get("FAKE_READ_STDIN"):
    record["stdin"] = sys.stdin.buffer.read().decode("latin-1")
with open(os.environ["FAKE_LOG"], "a") as log:
    log.write(json.dumps(record) + "\\n")
if record["tool"] == "gh":
    print("https://example.test/run/1")
sys.exit(int(os.environ.get("FAKE_EXIT", "0")))
"""


# A wrapper in place of `task`: it runs the Taskfile of its directory without the remote `includes:`
# block (the shared ci-workflows tasks), so these tests need no network and no trust prompt.
WRAPPER = """#!/usr/bin/env python3
import os, re, subprocess, sys, tempfile
real = os.environ["SLOPVAC_REAL_TASK"]
args = sys.argv[1:]
root = os.getcwd()
for i, a in enumerate(args):
    if a in ("-d", "--dir") and i + 1 < len(args):
        root = args[i + 1]
    elif a.startswith("--dir="):
        root = a.split("=", 1)[1]
text = open(os.path.join(root, "Taskfile.yml"), encoding="utf-8").read()
text = re.sub(r"(?ms)^includes:\\n.*?(?=^\\S)", "", text)
with tempfile.TemporaryDirectory() as tmp:
    path = os.path.join(tmp, "Taskfile.yml")
    open(path, "w", encoding="utf-8").write(text)
    sys.exit(subprocess.run([real, "-t", path, "-d", root, *args]).returncode)
"""


def pinned_version() -> str:
    match = re.search(r'^task = "([^"]+)"', (ROOT / "mise.toml").read_text("utf-8"), re.M)
    assert match, "mise.toml pins no task version"
    return match.group(1)


@pytest.fixture(scope="session")
def task_bin(tmp_path_factory: pytest.TempPathFactory) -> str:
    found = shutil.which("task")
    required = os.environ.get("SLOPVAC_REQUIRE_TASK") == "1"
    if found is None:
        if required:
            pytest.fail("task is not on PATH and SLOPVAC_REQUIRE_TASK is set")
        pytest.skip("task is not installed (CI sets SLOPVAC_REQUIRE_TASK)")
    if required:
        out = subprocess.run(
            [found, "--version"], capture_output=True, text=True, check=True
        ).stdout
        assert pinned_version() in out, f"{out!r} is not the pinned task {pinned_version()}"
    wrapper = tmp_path_factory.mktemp("task-wrapper") / "task"
    wrapper.write_text(WRAPPER, "utf-8")
    wrapper.chmod(wrapper.stat().st_mode | stat.S_IEXEC)
    os.environ["SLOPVAC_REAL_TASK"] = found
    return str(wrapper)


def run_task(
    task: str,
    tmp_path: Path,
    args: list[str],
    *,
    tools: tuple[str, ...],
    env: dict[str, str] | None = None,
    stdin: bytes | None = None,
    read_stdin: bool = False,
    exit_code: int = 0,
):
    """Run `task -x ARGS` with each of `tools` replaced by a recorder; return (done, records)."""
    bin_dir = tmp_path / "bin"
    bin_dir.mkdir()
    for name in tools:
        tool = bin_dir / name
        tool.write_text(FAKE)
        tool.chmod(tool.stat().st_mode | stat.S_IEXEC)
    log = tmp_path / "calls.jsonl"
    base = {k: v for k, v in os.environ.items() if k != "VERSION"}
    base.update(
        PATH=f"{bin_dir}{os.pathsep}{os.environ['PATH']}",
        FAKE_LOG=str(log),
        FAKE_EXIT=str(exit_code),
    )
    if read_stdin:
        base["FAKE_READ_STDIN"] = "1"
    base.update(env or {})
    done = subprocess.run(
        [task, "-x", *args],
        cwd=ROOT,
        env=base,
        input=stdin if stdin is not None else b"",
        capture_output=True,
        check=False,
    )
    records = [json.loads(x) for x in log.read_text().splitlines()] if log.exists() else []
    return done, records
