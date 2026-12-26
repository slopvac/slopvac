"""Tests run with the update check off, and `cargo run` keeps the user's default.

`SLOPVAC_NO_UPDATE_CHECK` is a documented user setting (docs/contract/policies.md), so it is set
for nextest's test processes only, by a setup script, and not in Cargo's `[env]`, which also
reaches `cargo run -p slopvac -- doctor`.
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


def test_cargo_env_leaves_the_update_check_alone() -> None:
    cargo = tomllib.loads((ROOT / ".cargo" / "config.toml").read_text(encoding="utf-8"))
    assert VAR not in cargo.get("env", {})


def test_every_test_of_the_default_profile_gets_the_setup_script() -> None:
    rules = [r for r in NEXTEST["profile"]["default"]["scripts"] if r["setup"] == SCRIPT]
    assert [r["filter"] for r in rules] == ["all()"]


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
