"""The fuzz lock check fails when a fuzz lock resolves a shared crate to another version."""

from __future__ import annotations

import subprocess
import sys
from pathlib import Path

import pytest

ROOT = Path(__file__).resolve().parents[1]
SCRIPT = ROOT / "scripts" / "ci" / "check_fuzz_locks.py"
FUZZ_LOCKS = (
    "fuzz/Cargo.lock",
    "crates/slopvac-comments/fuzz/Cargo.lock",
    "crates/frontmatter-spans/fuzz/Cargo.lock",
)

WORKSPACE = """\
version = 4

[[package]]
name = "toml"
version = "1.2.1+spec-1.1.0"

[[package]]
name = "toml_parser"
version = "1.1.5+spec-1.1.0"

[[package]]
name = "getrandom"
version = "0.2.17"

[[package]]
name = "getrandom"
version = "0.4.3"
"""

# Same shared versions as WORKSPACE, plus a crate only the fuzz lock holds.
IN_SYNC = """\
version = 4

[[package]]
name = "toml_parser"
version = "1.1.5+spec-1.1.0"

[[package]]
name = "getrandom"
version = "0.4.3"

[[package]]
name = "libfuzzer-sys"
version = "0.4.13"
"""

DRIFTED = IN_SYNC.replace("1.1.5", "1.1.7")


def run_check(root: Path) -> subprocess.CompletedProcess[str]:
    return subprocess.run(
        [sys.executable, str(SCRIPT), str(root)],
        capture_output=True,
        text=True,
        check=False,
    )


def write_locks(root: Path, fuzz: dict[str, str]) -> Path:
    (root / "Cargo.lock").write_text(WORKSPACE)
    for relative in FUZZ_LOCKS:
        lock = root / relative
        lock.parent.mkdir(parents=True, exist_ok=True)
        lock.write_text(fuzz.get(relative, IN_SYNC))
    return root


def test_locks_with_equal_shared_versions_pass(tmp_path: Path) -> None:
    result = run_check(write_locks(tmp_path, {}))
    assert result.returncode == 0, result.stderr
    assert result.stderr == ""


@pytest.mark.parametrize("relative", FUZZ_LOCKS)
def test_a_drifted_version_fails_and_names_the_package(
    tmp_path: Path, relative: str
) -> None:
    result = run_check(write_locks(tmp_path, {relative: DRIFTED}))
    assert result.returncode == 1
    assert result.stderr == (
        f"{relative}: toml_parser: fuzz lock has 1.1.7+spec-1.1.0, "
        "workspace lock has 1.1.5+spec-1.1.0\n"
    )


def test_a_missing_fuzz_lock_fails(tmp_path: Path) -> None:
    root = write_locks(tmp_path, {})
    (root / FUZZ_LOCKS[2]).unlink()
    result = run_check(root)
    assert result.returncode == 1
    assert f"{FUZZ_LOCKS[2]}: the lock file is missing" in result.stderr


def test_a_version_the_workspace_lacks_fails_even_when_another_matches(
    tmp_path: Path,
) -> None:
    fuzz = IN_SYNC + '\n[[package]]\nname = "getrandom"\nversion = "0.3.9"\n'
    result = run_check(write_locks(tmp_path, {FUZZ_LOCKS[0]: fuzz}))
    assert result.returncode == 1
    assert (
        "getrandom: fuzz lock has 0.3.9, workspace lock has 0.2.17, 0.4.3"
        in result.stderr
    )


def test_the_committed_locks_are_in_sync() -> None:
    result = run_check(ROOT)
    assert result.returncode == 0, result.stderr
