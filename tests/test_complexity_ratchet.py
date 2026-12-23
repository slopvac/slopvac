"""`task complexity` fails on a new function above the limit, in Python and in Rust.

The gate runs the repository's own Taskfile and `[tool.complexipy]` config against a throwaway
tree with empty baselines, so removing the task or breaking its config turns these red. This test
does not cover a rise in a listed function's score or a baseline that grows; those gaps close when
the shared ci-workflows complexity baseline replaces `whitelizard.txt` (slopvac-8l4.23.177.31).
"""

from __future__ import annotations

import shutil
import subprocess
from pathlib import Path

ROOT = Path(__file__).resolve().parent.parent
pytest_plugins = ["task_bin"]

SCAN_ROOTS = (
    "packages",
    "tests",
    "scripts",
    "evals",
    "crates",
    "examples",
    "tests/golden",
)
# Six nested ifs score 21 for complexipy and 16 for lizard, above the limit of 15.
DEPTH = 6
PY_BRANCHY = (
    "def branchy(a, b, c):\n"
    + "".join(f"{'    ' * (i + 1)}if a > {i}:\n" for i in range(DEPTH))
    + f"{'    ' * (DEPTH + 1)}return b\n    return c\n"
)
RS_BRANCHY = (
    "fn branchy(a: i32) -> i32 {\n"
    + "".join(f"{'    ' * (i + 1)}if a > {i} {{\n" for i in range(DEPTH))
    + "return 1;\n"
    + "}\n" * DEPTH
    + "0\n}\n"
)


def make_tree(root: Path) -> Path:
    for name in ("Taskfile.yml", "pyproject.toml"):
        shutil.copy(ROOT / name, root / name)
    (root / "complexipy-snapshot.json").write_text("[]\n", "utf-8")
    (root / "whitelizard.txt").write_text("# empty\n", "utf-8")
    for scan in SCAN_ROOTS:
        (root / scan).mkdir(parents=True, exist_ok=True)
    return root


def gate(task: str, root: Path) -> subprocess.CompletedProcess[str]:
    return subprocess.run(
        [task, "-d", str(root), "complexity"],
        capture_output=True,
        text=True,
        check=False,
        timeout=120,
    )


def test_a_tree_without_branchy_functions_passes(task_bin: str, tmp_path: Path) -> None:
    root = make_tree(tmp_path)
    (root / "packages" / "ok.py").write_text("def ok(x):\n    return x\n", "utf-8")
    result = gate(task_bin, root)
    assert result.returncode == 0, result.stdout + result.stderr


def test_a_new_python_function_above_the_limit_fails_with_its_name_and_score(
    task_bin: str, tmp_path: Path
) -> None:
    root = make_tree(tmp_path)
    (root / "packages" / "mod.py").write_text(PY_BRANCHY, "utf-8")
    result = gate(task_bin, root)
    out = result.stdout + result.stderr
    assert result.returncode != 0, out
    assert "branchy 21" in out, out
    assert "exceeds 15 but was not part of the snapshot" in out, out


def test_a_new_rust_function_above_the_limit_fails_with_its_name(
    task_bin: str, tmp_path: Path
) -> None:
    root = make_tree(tmp_path)
    (root / "crates" / "mod.rs").write_text(RS_BRANCHY, "utf-8")
    result = gate(task_bin, root)
    out = result.stdout + result.stderr
    assert result.returncode != 0, out
    assert "crates/mod.rs:1: warning: branchy has" in out, out
