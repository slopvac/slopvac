"""The test-support check fails when a non-dev dependency edge enables the feature."""

from __future__ import annotations

import json
import shutil
import subprocess
import sys
from pathlib import Path

import pytest

ROOT = Path(__file__).resolve().parents[1]
SCRIPT = ROOT / "scripts" / "ci" / "check_test_support_edges.py"


def run_check(stdin: str) -> subprocess.CompletedProcess[str]:
    return subprocess.run(
        [sys.executable, str(SCRIPT), "-"],
        input=stdin,
        capture_output=True,
        text=True,
        check=False,
    )


def metadata(kind: str | None, features: list[str]) -> str:
    dep = {"name": "slopvac-text", "kind": kind, "features": features}
    return json.dumps({"packages": [{"name": "slopvac-rules", "dependencies": [dep]}]})


@pytest.mark.parametrize("kind", [None, "build"])
def test_non_dev_edge_enabling_test_support_fails(kind: str | None) -> None:
    result = run_check(metadata(kind, ["test-support"]))
    assert result.returncode == 1
    assert "::error::" in result.stdout
    assert "slopvac-rules -> slopvac-text" in result.stdout


@pytest.mark.parametrize(
    ("kind", "features"),
    [("dev", ["test-support"]), (None, []), (None, ["other"])],
)
def test_other_edges_pass(kind: str | None, features: list[str]) -> None:
    result = run_check(metadata(kind, features))
    assert result.returncode == 0, result.stdout


@pytest.mark.parametrize(
    "entry", ["test-support", "slopvac-text/test-support", "slopvac-text?/test-support"]
)
def test_a_default_feature_turning_test_support_on_fails(entry: str) -> None:
    pkg = {"name": "slopvac-text", "dependencies": [], "features": {"default": [entry]}}
    result = run_check(json.dumps({"packages": [pkg]}))
    assert result.returncode == 1
    assert "slopvac-text: its default feature" in result.stdout


@pytest.mark.skipif(shutil.which("cargo") is None, reason="cargo is absent")
def test_real_workspace_passes() -> None:
    meta = subprocess.run(
        ["cargo", "metadata", "--format-version", "1", "--no-deps", "--locked"],
        cwd=ROOT,
        capture_output=True,
        text=True,
        check=True,
    )
    result = run_check(meta.stdout)
    assert result.returncode == 0, result.stdout
