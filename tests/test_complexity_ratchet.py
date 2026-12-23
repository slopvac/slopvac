"""The complexity snapshot can only shrink: a new function above the limit fails the gate.

Runs on PRs because the snapshot is the repository's only guard on function complexity and a
PR that adds a branchy function must fail before merge. It uses a throwaway project.
"""

from __future__ import annotations

import subprocess
from pathlib import Path

COMPLEXIPY = "complexipy==9.0.0"
SIMPLE = "def ok(x):\n    return x\n"
BRANCHY = (
    "def branchy(a, b, c):\n"
    + "".join(f"{'    ' * (i + 1)}if a > {i}:\n" for i in range(6))
    + "                    return b\n    return c\n"
)


def run(project: Path, *flags: str) -> int:
    cmd = ["uvx", COMPLEXIPY, "--max-complexity-allowed", "15", "--isolated", *flags]
    return subprocess.run(
        cmd, cwd=project, capture_output=True, check=False, timeout=120
    ).returncode  # fmt: skip


def test_a_function_above_the_limit_that_is_not_in_the_snapshot_fails(
    tmp_path: Path,
) -> None:
    (tmp_path / "mod.py").write_text(SIMPLE, "utf-8")
    assert run(tmp_path, "--snapshot-create", "mod.py") == 0
    assert run(tmp_path, "mod.py") == 0
    (tmp_path / "mod.py").write_text(SIMPLE + BRANCHY, "utf-8")
    assert run(tmp_path, "mod.py") != 0
