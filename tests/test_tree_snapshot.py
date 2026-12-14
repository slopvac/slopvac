"""scripts/ci/tree_snapshot.py records a tree and names every change between two records.

The cli-args job of rust-fuzz.yml records the checkout and the runner's home before and
after the cli_args proptest and fails on any difference. The spec is
docs/design/0003-release-validation.md, part 3, "Properties and differential checks".
Each change test below fails when the check it names is removed from the script.
"""

from __future__ import annotations

import importlib.util
import json
import os
import stat
import subprocess
import sys
from pathlib import Path

import pytest

ROOT = Path(__file__).resolve().parents[1]
SCRIPT = ROOT / "scripts" / "ci" / "tree_snapshot.py"
_SPEC = importlib.util.spec_from_file_location("tree_snapshot", SCRIPT)
assert _SPEC is not None and _SPEC.loader is not None
tree_snapshot = importlib.util.module_from_spec(_SPEC)
_SPEC.loader.exec_module(tree_snapshot)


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


def test_a_fifo_is_recorded_by_its_kind_without_opening_it(tmp_path, tree):
    os.mkfifo(tree / "pipe")
    result = run("snapshot", tmp_path / "s.json", tree)
    assert result.returncode == 0
    assert '"kind": "fifo"' in (tmp_path / "s.json").read_text()


def test_a_fifo_replaced_by_an_empty_file_fails_on_the_kind(tmp_path, tree):
    os.mkfifo(tree / "pipe", 0o644)

    def replace(t: Path) -> None:
        (t / "pipe").unlink()
        (t / "pipe").write_text("")
        (t / "pipe").chmod(0o644)

    code, stderr = changes(tmp_path, tree, replace)
    assert code == 1
    assert "changed pipe (kind, sha256)" in stderr


@pytest.mark.parametrize(
    ("mode", "kind"),
    [
        (stat.S_IFIFO, "fifo"),
        (stat.S_IFSOCK, "socket"),
        (stat.S_IFCHR, "char-device"),
        (stat.S_IFBLK, "block-device"),
        (stat.S_IFLNK, "symlink"),
    ],
)
def test_a_special_file_is_recorded_by_its_type(mode, kind):
    assert tree_snapshot.kind_of(mode | 0o644) == kind


def test_a_device_is_recorded_without_reading_it():
    record = tree_snapshot.entry(Path("/dev/null"))
    assert record["kind"] == "char-device"
    assert "sha256" not in record


def test_a_symlink_is_recorded_by_its_target(tmp_path, tree):
    record = tree_snapshot.entry(tree / "link")
    assert (record["kind"], record["link"]) == ("symlink", "target-1")
    os.symlink(tree / "dir", tree / "dir-link")
    assert tree_snapshot.entry(tree / "dir-link")["kind"] == "symlink"
    entries = tree_snapshot.snapshot(tree, [])
    assert "dir-link/b.txt" not in entries


@pytest.mark.parametrize(
    ("record", "error"),
    [
        ({"kind": "unreadable", "error": "Permission denied"}, "Permission denied"),
        ({"kind": "file", "size": 1, "mode": 0, "error": "Permission denied"}, None),
        ({"kind": "dir", "size": 0, "mode": 0, "error": "Permission denied"}, None),
    ],
)
def test_an_unreadable_entry_makes_equal_records_incomplete(tmp_path, record, error):
    entries = {".": {"kind": "dir", "size": 0, "mode": 0o755}, "secret": record}
    gaps = tree_snapshot.unreadable(entries, entries)
    assert gaps[0].startswith("coverage incomplete: secret could not be read before")
    assert gaps[1].startswith("coverage incomplete: secret could not be read after")
    assert tree_snapshot.compare(entries, entries) == []
    path = tmp_path / "record.json"
    path.write_text(json.dumps({"entries": entries}))
    result = run("compare", path, path)
    assert result.returncode == 2
    assert "::error::tree_snapshot: coverage incomplete: secret" in result.stderr


def test_an_unreadable_entry_and_a_change_together_exit_2_and_name_both(tmp_path):
    before = {
        ".": {"kind": "dir", "size": 0, "mode": 0o755},
        "a.txt": {"kind": "file", "size": 1, "mode": 0o644, "sha256": "aa"},
        "secret": {"kind": "unreadable", "error": "Permission denied"},
    }
    after = {**before, "a.txt": {**before["a.txt"], "sha256": "bb"}}
    paths = []
    for name, entries in (("before", before), ("after", after)):
        paths.append(tmp_path / f"{name}.json")
        paths[-1].write_text(json.dumps({"entries": entries}))
    result = run("compare", *paths)
    assert result.returncode == 2
    assert "a.txt" in result.stderr
    assert "coverage incomplete: secret could not be read before" in result.stderr


@pytest.mark.skipif(os.geteuid() == 0, reason="root reads a file with no permission bits")
@pytest.mark.parametrize("name", ["a.txt", "dir"])
def test_an_entry_the_walk_cannot_read_fails_the_compare(tmp_path, tree, name):
    (tree / name).chmod(0)
    try:
        code, stderr = changes(tmp_path, tree, lambda _: None)
    finally:
        (tree / name).chmod(0o755)
    assert code == 2
    assert f"coverage incomplete: {name} could not be read before the run" in stderr


def test_a_nested_exclusion_leaves_out_only_that_subtree(tmp_path, tree):
    (tree / "runners" / "2.330.0" / "_diag").mkdir(parents=True)
    (tree / "runners" / "2.330.0" / "bin").mkdir()

    def runner_logs(t: Path) -> None:
        (t / "runners" / "2.330.0" / "_diag" / "Worker.log").write_text("x")

    assert changes(tmp_path, tree, runner_logs, "runners/*/_diag")[0] == 0

    def stray(t: Path) -> None:
        (t / "runners" / "2.330.0" / "bin" / "stray").write_text("x")

    code, stderr = changes(tmp_path, tree, stray, "runners/*/_diag")
    assert code == 1
    assert "added runners/2.330.0/bin/stray" in stderr


@pytest.mark.parametrize(
    ("rel", "left_out"),
    [
        ("runners/2.330.0/_diag", True),
        ("runners/2.330.0/_diag/pages/x.log", False),
        ("runners/2.330.0", False),
        ("runners/a/b/_diag", False),
        ("work", True),
        ("dir/work", False),
    ],
)
def test_a_pattern_part_matches_one_path_part(rel, left_out):
    patterns = [["runners", "*", "_diag"], ["work"]]
    assert tree_snapshot.excluded(rel, patterns) is left_out


def test_an_unreadable_record_is_incomplete(tmp_path):
    (tmp_path / "bad.json").write_text("{")
    assert run("compare", tmp_path / "bad.json", tmp_path / "bad.json").returncode == 2


def test_a_missing_root_is_incomplete(tmp_path):
    assert run("snapshot", tmp_path / "s.json", tmp_path / "missing").returncode == 2
