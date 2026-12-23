"""`task complexity` judges the live tree: a new function above 15 fails, one at 15 passes.

The CI `hygiene` job and the local task run one shared helper at one pinned release, with the
excludes the routing tests keep equal. These tests run the repository's own Taskfile on throwaway
git trees ("twins"), one clean and one mutated, so a Taskfile that stops enforcing, or a baseline
that stops being read, turns them red. They fetch the pinned helper through `uvx`, as the task does.
"""

from __future__ import annotations

import json
import shutil
import subprocess
from pathlib import Path

import pytest

ROOT = Path(__file__).resolve().parent.parent
pytest_plugins = ["task_bin"]

LIMIT = 15


def nested_ifs_py(name: str, depth: int) -> str:
    """A function whose cognitive complexity is depth * (depth + 1) / 2: 15 at depth 5, 21 at 6."""
    body = "".join(f"{'    ' * (i + 1)}if a > {i}:\n" for i in range(depth))
    return f"def {name}(a):\n{body}{'    ' * (depth + 1)}return 1\n    return 0\n"


def nested_ifs_rs(name: str, depth: int) -> str:
    body = "".join(f"{'    ' * (i + 1)}if a > {i} {{\n" for i in range(depth))
    close = "}\n" * depth
    return f"fn {name}(a: i32) -> i32 {{\n{body}return 1;\n{close}0\n}}\n"


def write_baseline(root: Path, functions: dict[str, int]) -> None:
    (root / ".ciwf").mkdir(exist_ok=True)
    (root / ".ciwf" / "complexity-baseline.json").write_text(
        json.dumps({"limit": LIMIT, "functions": functions, "grown": []}), "utf-8"
    )


def make_twin(root: Path, baseline: dict[str, int] | None = None) -> Path:
    """A git tree with the repository's Taskfile, a Python and a Rust file, and a baseline."""
    shutil.copy(ROOT / "Taskfile.yml", root / "Taskfile.yml")
    (root / "packages").mkdir()
    (root / "src").mkdir()
    (root / "Cargo.toml").write_text(
        '[package]\nname = "twin"\nversion = "0.1.0"\nedition = "2021"\n', "utf-8"
    )
    (root / "packages" / "mod.py").write_text(nested_ifs_py("at_limit", 5), "utf-8")
    (root / "src" / "lib.rs").write_text(nested_ifs_rs("at_limit", 5), "utf-8")
    write_baseline(root, baseline or {})
    return root


def gate(task: str, root: Path, *args: str) -> subprocess.CompletedProcess[str]:
    subprocess.run(["git", "init", "-q", str(root)], check=True)
    subprocess.run(["git", "-C", str(root), "add", "-A"], check=True)
    return subprocess.run(
        [task, "-d", str(root), "complexity", *args],
        capture_output=True,
        text=True,
        check=False,
        timeout=300,
    )


def test_a_clean_twin_with_functions_at_the_limit_passes(
    task_bin: str, tmp_path: Path
) -> None:
    # Strict mode, as CI runs it: a function exactly at the limit must not be rejected.
    result = gate(task_bin, make_twin(tmp_path), "ENFORCE=complexity")
    assert result.returncode == 0, result.stdout + result.stderr


@pytest.mark.parametrize(
    ("path", "make", "ext"),
    [("packages/mod.py", nested_ifs_py, "py"), ("src/lib.rs", nested_ifs_rs, "rs")],
)
def test_a_new_function_above_the_limit_fails_with_its_name_and_score(
    task_bin: str, tmp_path: Path, path: str, make, ext: str
) -> None:
    root = make_twin(tmp_path)
    with (root / path).open("a", encoding="utf-8") as f:
        f.write("\n" + make("over_limit", 6))
    result = gate(task_bin, root, "ENFORCE=complexity")
    out = result.stdout + result.stderr
    assert result.returncode != 0, out
    assert (
        "over_limit has cognitive complexity 21 (limit 15): not in the baseline" in out
    ), out
    assert "at_limit" not in out, out


def test_a_listed_function_raised_above_its_recorded_score_fails(
    task_bin: str, tmp_path: Path
) -> None:
    root = make_twin(tmp_path, {"packages/mod.py::listed": 18})
    (root / "packages" / "mod.py").write_text(nested_ifs_py("listed", 6), "utf-8")
    result = gate(task_bin, root, "ENFORCE=complexity")
    out = result.stdout + result.stderr
    assert result.returncode != 0, out
    assert "listed" in out and "18" in out, out


def test_a_listed_function_at_its_recorded_score_passes(
    task_bin: str, tmp_path: Path
) -> None:
    root = make_twin(tmp_path, {"packages/mod.py::listed": 21})
    (root / "packages" / "mod.py").write_text(nested_ifs_py("listed", 6), "utf-8")
    # Strict mode, as CI runs it: a listed function at its recorded score must pass.
    result = gate(task_bin, root, "ENFORCE=complexity")
    assert result.returncode == 0, result.stdout + result.stderr


def test_the_default_run_reports_a_new_function_and_does_not_fail(
    task_bin: str, tmp_path: Path
) -> None:
    # A local or prek run warns; only `ENFORCE=complexity` and `task hygiene:ci` fail.
    root = make_twin(tmp_path)
    with (root / "packages/mod.py").open("a", encoding="utf-8") as f:
        f.write("\n" + nested_ifs_py("over_limit", 6))
    result = gate(task_bin, root)
    out = result.stdout + result.stderr
    assert result.returncode == 0, out
    assert "over_limit has cognitive complexity 21" in out, out
