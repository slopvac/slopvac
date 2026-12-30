"""The nextest setup script turns the update check off for test processes.

`SLOPVAC_NO_UPDATE_CHECK` is a documented user setting (docs/contract/policies.md), so a value
that the shell already set wins.
"""

from __future__ import annotations

import os
import shlex
import subprocess
import tomllib
from pathlib import Path

import pytest

ROOT = Path(__file__).resolve().parents[1]
NEXTEST = tomllib.loads((ROOT / ".config" / "nextest.toml").read_text(encoding="utf-8"))
SCRIPT = "offline-update-check"
VAR = "SLOPVAC_NO_UPDATE_CHECK"


def _run_script(tmp_path: Path, env: dict[str, str]) -> str:
    command = NEXTEST["scripts"]["setup"][SCRIPT]["command"]
    argv = shlex.split(command) if isinstance(command, str) else list(command)
    out = tmp_path / "nextest-env"
    out.write_text("", encoding="utf-8")
    base = {k: v for k, v in os.environ.items() if k != VAR}
    done = subprocess.run(
        argv,
        cwd=ROOT,
        env={**base, **env, "NEXTEST_ENV": str(out)},
        capture_output=True,
        text=True,
        check=False,
    )
    assert (done.returncode, done.stderr) == (0, "")
    return out.read_text(encoding="utf-8")


@pytest.mark.parametrize(
    ("shell", "written"),
    [({}, f"{VAR}=1\n"), ({VAR: "0"}, ""), ({VAR: ""}, "")],
    ids=["unset", "shell-value-wins", "empty-shell-value-wins"],
)
def test_the_script_turns_the_check_off_unless_the_shell_set_it(
    tmp_path: Path, shell: dict[str, str], written: str
) -> None:
    assert _run_script(tmp_path, shell) == written
