"""scripts/ci/tree_snapshot.py records a tree and names every change between two records.

The cli-args job of rust-fuzz.yml records the checkout and the runner's home before and
after the cli_args proptest and fails on any difference. The spec is
docs/design/0003-release-validation.md, part 3, "Properties and differential checks".
Each change test below fails when the check it names is removed from the script.
"""

from __future__ import annotations

import os
import subprocess
import sys
from pathlib import Path

import pytest

ROOT = Path(__file__).resolve().parents[1]
SCRIPT = ROOT / "scripts" / "ci" / "tree_snapshot.py"


def run(*args: str | Path) -> subprocess.CompletedProcess[str]:
    return subprocess.run(
        [sys.executable, str(SCRIPT), *map(str, args)],
        capture_output=True,
        text=True,
        check=False,
    )


@pytest.fixture
def tree(tmp_path: Path) -> Path:
    """A tree with a file, a directory with a file, a symlink and an excluded directory."""
    root = tmp_path / "tree"
    (root / "dir").mkdir(parents=True)
    (root / "a.txt").write_text("alpha\n")
    (root / "dir" / "b.txt").write_text("bravo\n")
    os.symlink("target-1", root / "link")
    (root / "target" / "debug").mkdir(parents=True)
    (root / "target" / "debug" / "x").write_text("x")
    return root


def changes(tmp_path: Path, tree: Path, change, *exclude: str) -> tuple[int, str]:
    """Record `tree`, apply `change`, record again and compare."""
    flags = [arg for e in exclude for arg in ("--exclude", e)]
    before, after = tmp_path / "before.json", tmp_path / "after.json"
    assert run("snapshot", before, tree, *flags).returncode == 0
    change(tree)
    assert run("snapshot", after, tree, *flags).returncode == 0
    result = run("compare", before, after)
    return result.returncode, result.stderr


def test_an_untouched_tree_compares_clean(tmp_path, tree):
    code, stderr = changes(tmp_path, tree, lambda _: None)
    assert (code, stderr) == (0, "")


def test_an_added_entry_fails(tmp_path, tree):
    code, stderr = changes(tmp_path, tree, lambda t: (t / "dir" / "new").write_text(""))
    assert code == 1
    assert stderr.strip() == "::error::tree_snapshot: added dir/new"


def test_a_removed_entry_fails(tmp_path, tree):
    code, stderr = changes(tmp_path, tree, lambda t: (t / "dir" / "b.txt").unlink())
    assert code == 1
    assert stderr.strip() == "::error::tree_snapshot: removed dir/b.txt"


def test_a_same_size_content_change_fails_on_the_hash(tmp_path, tree):
    code, stderr = changes(tmp_path, tree, lambda t: (t / "a.txt").write_text("omega\n"))
    assert code == 1
    assert stderr.strip() == "::error::tree_snapshot: changed a.txt (sha256)"


def test_a_mode_change_fails(tmp_path, tree):
    code, stderr = changes(tmp_path, tree, lambda t: (t / "a.txt").chmod(0o600))
    assert code == 1
    assert stderr.strip() == "::error::tree_snapshot: changed a.txt (mode)"


def test_a_retargeted_symlink_fails(tmp_path, tree):
    def retarget(t: Path) -> None:
        (t / "link").unlink()
        os.symlink("target-2", t / "link")

    code, stderr = changes(tmp_path, tree, retarget)
    assert code == 1
    assert stderr.strip() == "::error::tree_snapshot: changed link (link)"


def test_a_change_under_an_excluded_path_is_ignored(tmp_path, tree):
    code, _ = changes(
        tmp_path, tree, lambda t: (t / "target" / "debug" / "y").write_text(""), "target"
    )
    assert code == 0


def test_an_exclusion_names_a_root_relative_path_only(tmp_path, tree):
    # `target` at the root is left out; `dir/target` is still recorded.
    code, stderr = changes(
        tmp_path, tree, lambda t: (t / "dir" / "target").write_text(""), "target"
    )
    assert code == 1
    assert "added dir/target" in stderr


def test_a_symlink_is_not_followed(tmp_path, tree):
    outside = tmp_path / "outside"
    outside.mkdir()
    os.symlink(outside, tree / "out-link")
    code, _ = changes(tmp_path, tree, lambda _: (outside / "new").write_text(""))
    assert code == 0


def test_a_fifo_is_recorded_without_opening_it(tmp_path, tree):
    os.mkfifo(tree / "pipe")
    result = run("snapshot", tmp_path / "s.json", tree)
    assert result.returncode == 0
    assert '"kind": "other"' in (tmp_path / "s.json").read_text()


def test_an_unreadable_record_is_incomplete(tmp_path):
    (tmp_path / "bad.json").write_text("{")
    assert run("compare", tmp_path / "bad.json", tmp_path / "bad.json").returncode == 2


def test_a_missing_root_is_incomplete(tmp_path):
    assert run("snapshot", tmp_path / "s.json", tmp_path / "missing").returncode == 2
