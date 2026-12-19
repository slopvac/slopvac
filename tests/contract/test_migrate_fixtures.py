"""Fail when slopvac-migrate's 2.x mapping data drifts from the contract.

`crates/slopvac-migrate` bundles the rename table, the `core:legacy-<profile>` styles,
the 2.x rule catalogue, the 2.x review checklist, the `--preserve-behavior` vectors and
the 2.x levels of the migration end-to-end fixture repositories. Each is generated from
`docs/contract/compat/profiles/`, the 2.x ruleset and CLI, the rule converter,
`tests/contract/preserve_expansion.py` and
`crates/slopvac/tests/fixtures/migration_e2e/`. This test fails until the files are
regenerated with `crates/slopvac-migrate/tests/fixtures/generate.py`.

The other tests run the generator on a copy of the generated files (`--out`), so they
never touch the crate.
"""

from __future__ import annotations

import shutil
import subprocess
import sys
from pathlib import Path

import pytest

CRATE = Path(__file__).resolve().parents[2] / "crates/slopvac-migrate"
SCRIPT = CRATE / "tests/fixtures/generate.py"
# Every file the generator writes, relative to the crate.
OUTPUTS = (
    "data/renames.toml",
    "data/legacy/catalogue.toml",
    "data/legacy/legacy-strict.toml",
    "data/legacy/legacy-normal.toml",
    "data/legacy/legacy-relaxed.toml",
    "tests/fixtures/preserve/migration-e2e.json",
    "tests/fixtures/preserve/refused-blocklist.json",
    "tests/fixtures/preserve/vectors.json",
    "tests/fixtures/preserve/layouts.json",
    "tests/fixtures/preserve/checklist-2x.json",
)


def _generate(*args: str) -> subprocess.CompletedProcess[str]:
    return subprocess.run(
        [sys.executable, str(SCRIPT), *args],
        capture_output=True,
        text=True,
        check=False,
    )


def _snapshot(root: Path) -> dict[str, bytes]:
    return {
        p.relative_to(root).as_posix(): p.read_bytes()
        for p in sorted(root.rglob("*"))
        if p.is_file()
    }


@pytest.fixture
def copy(tmp_path: Path) -> Path:
    """The committed outputs, copied into a scratch crate layout."""
    for name in OUTPUTS:
        dest = tmp_path / name
        dest.parent.mkdir(parents=True, exist_ok=True)
        shutil.copyfile(CRATE / name, dest)
    return tmp_path


def test_migrate_mapping_data_is_current() -> None:
    result = _generate("--check")
    assert result.returncode == 0, result.stderr or result.stdout


def _make_stale(root: Path) -> None:
    path = root / "data/renames.toml"
    path.write_text(path.read_text(encoding="utf-8") + "# edited\n", encoding="utf-8")


def _make_missing(root: Path) -> None:
    (root / "data/legacy/catalogue.toml").unlink()


CHECKLIST = "tests/fixtures/preserve/checklist-2x.json"


def _make_checklist_stale(root: Path) -> None:
    path = root / CHECKLIST
    path.write_text(path.read_text(encoding="utf-8") + "\n", encoding="utf-8")


def _make_checklist_missing(root: Path) -> None:
    (root / CHECKLIST).unlink()


E2E = "tests/fixtures/preserve/migration-e2e.json"


def _make_e2e_stale(root: Path) -> None:
    path = root / E2E
    path.write_text(path.read_text(encoding="utf-8") + "\n", encoding="utf-8")


def _make_e2e_missing(root: Path) -> None:
    (root / E2E).unlink()


@pytest.mark.parametrize(
    ("damage", "name"),
    [
        (_make_stale, "data/renames.toml"),
        (_make_missing, "data/legacy/catalogue.toml"),
        (_make_checklist_stale, CHECKLIST),
        (_make_checklist_missing, CHECKLIST),
        (_make_e2e_stale, E2E),
        (_make_e2e_missing, E2E),
    ],
    ids=[
        "stale",
        "missing",
        "checklist-stale",
        "checklist-missing",
        "e2e-stale",
        "e2e-missing",
    ],
)
def test_check_names_the_file_and_changes_nothing(
    copy: Path, damage, name: str
) -> None:
    damage(copy)
    before = _snapshot(copy)
    result = _generate("--check", "--out", str(copy))
    assert result.returncode == 1, result.stderr or result.stdout
    assert name in result.stderr
    others = [o for o in OUTPUTS if o != name]
    assert not any(o in result.stderr for o in others), result.stderr
    assert _snapshot(copy) == before


@pytest.mark.parametrize(
    "damage",
    [
        _make_stale,
        _make_missing,
        _make_checklist_stale,
        _make_checklist_missing,
        _make_e2e_stale,
        _make_e2e_missing,
    ],
    ids=[
        "stale",
        "missing",
        "checklist-stale",
        "checklist-missing",
        "e2e-stale",
        "e2e-missing",
    ],
)
def test_regenerating_makes_check_pass(copy: Path, damage) -> None:
    damage(copy)
    assert _generate("--out", str(copy)).returncode == 0
    result = _generate("--check", "--out", str(copy))
    assert result.returncode == 0, result.stderr or result.stdout
    assert _snapshot(copy) == {name: (CRATE / name).read_bytes() for name in OUTPUTS}
