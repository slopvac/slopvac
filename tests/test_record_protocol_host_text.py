"""scripts/record_protocol_host_text.sh stages the `it` harness in the layout of the base host.

The recorder checks out a base that predates the crate's one `it` test binary. These tests run
only its two file steps, staging and collecting, against scratch trees; neither runs cargo.
"""

from __future__ import annotations

import subprocess
from pathlib import Path

import pytest

ROOT = Path(__file__).resolve().parents[1]
SCRIPT = ROOT / "scripts" / "record_protocol_host_text.sh"
TESTS = "crates/slopvac-plugins/tests"


def run(*args: str) -> subprocess.CompletedProcess[str]:
    return subprocess.run(
        ["bash", str(SCRIPT), *args], cwd=ROOT, capture_output=True, text=True, check=False
    )


def test_stage_reads_the_it_harness_and_writes_the_historical_layout(tmp_path: Path) -> None:
    proc = run("--stage", str(tmp_path))
    assert proc.returncode == 0, proc.stderr
    staged = tmp_path / TESTS
    source = (ROOT / TESTS / "it" / "protocol_host_text.rs").read_text(encoding="utf-8")
    target = (staged / "protocol_host_text.rs").read_text(encoding="utf-8")
    # The target declares its own modules, as a test target of its own did.
    assert target == source.replace("use crate::acceptance;\n", "mod common;\n\nmod acceptance;\n")
    assert "use crate::acceptance;" not in target
    for module in sorted((ROOT / TESTS / "it" / "acceptance").rglob("*")):
        rel = module.relative_to(ROOT / TESTS / "it")
        if module.is_file():
            assert (staged / rel).read_bytes() == module.read_bytes(), rel
    assert (staged / "fixtures" / "protocol-acceptance-plugin.py").is_file()
    assert (staged / "fixtures" / "protocol-acceptance").is_dir()
    assert not (staged / "it").exists()


def _source_checkout(tmp_path: Path) -> Path:
    """A disposable git checkout holding the recorder and the files it stages from."""
    copy = tmp_path / "copy"
    files = {
        "scripts/record_protocol_host_text.sh": SCRIPT.read_text(encoding="utf-8"),
        f"{TESTS}/fixtures/protocol-acceptance/case.json": "{}\n",
        f"{TESTS}/fixtures/protocol-acceptance-plugin.py": "plugin\n",
        f"{TESTS}/acceptance/stale.rs": "stale\n",
        f"{TESTS}/it/acceptance/mod.rs": "mod\n",
        f"{TESTS}/it/protocol_host_text.rs": "use crate::acceptance;\n",
    }
    for rel, text in files.items():
        (copy / rel).parent.mkdir(parents=True, exist_ok=True)
        (copy / rel).write_text(text, encoding="utf-8")
    subprocess.run(["git", "init", "-q", str(copy)], check=True)
    return copy


def _contents(tree: Path) -> dict[str, bytes]:
    return {
        p.relative_to(tree).as_posix(): p.read_bytes()
        for p in tree.rglob("*")
        if p.is_file() and ".git" not in p.relative_to(tree).parts
    }


@pytest.mark.parametrize("alias", ["dot", "absolute", "symlink", "tests-symlink"])
def test_stage_refuses_the_source_checkout_and_leaves_it_unchanged(tmp_path: Path, alias: str) -> None:
    copy = _source_checkout(tmp_path)
    target = {"dot": ".", "absolute": str(copy)}.get(alias)
    if alias == "symlink":
        (tmp_path / "link").symlink_to(copy)
        target = str(tmp_path / "link")
    elif alias == "tests-symlink":
        (tmp_path / "other" / "crates").mkdir(parents=True)
        (tmp_path / "other" / "crates" / "slopvac-plugins").symlink_to(copy / "crates" / "slopvac-plugins")
        target = str(tmp_path / "other")
    assert target is not None
    before = _contents(copy)
    proc = subprocess.run(
        ["bash", "scripts/record_protocol_host_text.sh", "--stage", target],
        cwd=copy,
        capture_output=True,
        text=True,
        check=False,
    )
    assert (proc.returncode, proc.stderr.splitlines()[-1:]) == (
        1,
        [f"error: --stage needs a tree other than the current checkout {copy.resolve()}"],
    )
    assert _contents(copy) == before


def test_collect_writes_the_snapshot_the_it_binary_reads(tmp_path: Path) -> None:
    tree, dest = tmp_path / "tree", tmp_path / "dest"
    recorded = tree / TESTS / "snapshots" / "protocol_host_text__host_text.snap"
    recorded.parent.mkdir(parents=True)
    recorded.write_text("recorded\n", encoding="utf-8")
    proc = run("--collect", str(tree), str(dest))
    assert proc.returncode == 0, proc.stderr
    written = dest / TESTS / "it" / "snapshots" / "it__protocol_host_text__host_text.snap"
    assert written.read_text(encoding="utf-8") == "recorded\n"
    # The it binary reads this name; the recorder writes no other file.
    assert (ROOT / TESTS / "it" / "snapshots" / written.name).is_file()
    assert [p for p in dest.rglob("*") if p.is_file()] == [written]
