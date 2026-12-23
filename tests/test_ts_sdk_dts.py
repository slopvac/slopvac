"""The TypeScript SDK's declaration files come from a clean emit, so a stale one is drift."""

from __future__ import annotations

import filecmp
import importlib.util
import os
import shutil
import subprocess
import sys
from pathlib import Path
from typing import Any

import pytest

ROOT = Path(__file__).resolve().parents[1]
PACKAGE = ROOT / "packages" / "slopvac-plugin-ts"
TSC = PACKAGE / "node_modules" / "typescript" / "bin" / "tsc"

spec = importlib.util.spec_from_file_location("generated", ROOT / "scripts" / "generated.py")
assert spec and spec.loader
generated = importlib.util.module_from_spec(spec)
sys.modules["generated"] = generated
spec.loader.exec_module(generated)


def _entry() -> Any:
    return next(e for e in generated.ENTRIES if e.name == "ts-sdk-dts")


def test_the_entry_runs_the_clean_emit_and_reads_every_typescript_input() -> None:
    entry = _entry()
    assert entry.command == ("node", "packages/slopvac-plugin-ts/scripts/gen-dts.mjs")
    assert entry.outputs == ("packages/slopvac-plugin-ts/api",)
    for name in ("src", "tsconfig.json", "tsconfig.dts.json", "package.json", "package-lock.json"):
        assert f"packages/slopvac-plugin-ts/{name}" in entry.inputs


def test_a_declaration_without_a_source_is_removed_by_the_emit(tmp_path: Path) -> None:
    ready = TSC.exists() and shutil.which("node") is not None
    if not ready:
        # The generated job installs the pinned compiler first and sets the variable, so a
        # missing compiler there fails the check instead of hiding the regression.
        if os.environ.get("SLOPVAC_REQUIRE_TSC"):
            pytest.fail("SLOPVAC_REQUIRE_TSC is set, but node or the pinned tsc is missing: npm ci did not run")
        pytest.skip("npm ci has not run")
    package = tmp_path / "pkg"
    package.mkdir()
    for name in ("src", "scripts", "tsconfig.json", "tsconfig.dts.json", "package.json"):
        source = PACKAGE / name
        if source.is_dir():
            shutil.copytree(source, package / name)
        else:
            shutil.copy2(source, package / name)
    (package / "node_modules").symlink_to(PACKAGE / "node_modules", target_is_directory=True)
    (package / "api").mkdir()
    stale = package / "api" / "deleted_source.d.ts"
    stale.write_text("export declare const gone: number;\n")

    done = subprocess.run(
        ["node", "scripts/gen-dts.mjs"], cwd=package, capture_output=True, text=True, check=False
    )

    assert done.returncode == 0, done.stdout + done.stderr
    assert not stale.exists()
    committed = sorted(p.name for p in (PACKAGE / "api").iterdir())
    assert sorted(p.name for p in (package / "api").iterdir()) == committed
    match, mismatch, errors = filecmp.cmpfiles(PACKAGE / "api", package / "api", committed, shallow=False)
    assert (mismatch, errors) == ([], [])
    assert match == committed
