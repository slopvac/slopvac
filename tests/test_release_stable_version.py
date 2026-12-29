"""A stable tag publishes only a tree that carries the tag's version."""

from __future__ import annotations

import importlib.util
import os
import subprocess
from pathlib import Path

import pytest
import yaml

ROOT = Path(__file__).resolve().parents[1]
SCRIPT = ROOT / "scripts" / "release" / "stable_version.py"
SPEC = importlib.util.spec_from_file_location("stable_version", SCRIPT)
assert SPEC is not None and SPEC.loader is not None
stable_version = importlib.util.module_from_spec(SPEC)
SPEC.loader.exec_module(stable_version)

WORKFLOW = ROOT / ".github" / "workflows" / "publish-pypi.yml"
JOBS = yaml.safe_load(WORKFLOW.read_text())["jobs"]
STEP = "Require a stable tree to carry the tag's version"


def manifest(version: str) -> str:
    return (
        '[workspace]\nmembers = ["crates/*"]\n\n'
        f'[workspace.package]\nversion = "{version}"\nedition = "2024"\n\n'
        '[workspace.dependencies]\nserde = "1"\n'
    )


def test_a_stable_tree_with_the_tag_version_passes():
    assert stable_version.problem("v3.0.0", manifest("3.0.0").encode()) is None


@pytest.mark.parametrize("version", ["3.0.0-rc.14", "3.0.1", "3.0.0+build", ""])
def test_a_stable_tag_on_a_tree_with_another_version_is_refused(version):
    found = stable_version.problem("v3.0.0", manifest(version).encode())
    assert found is not None
    assert f'"{version}"' in found
    assert "v3.0.0" in found


@pytest.mark.parametrize(
    "text",
    [
        b"",
        b"workspace = 3\n",
        b"[workspace]\npackage = 3\n",        b'[package]\nversion = "3.0.0"\n',
        b"[workspace.package]\nedition = '2024'\n",
        b'[workspace.package]\nversion = 3\n',
        b"[workspace.package\n",
        b'[workspace.package]\nversion = "3.0.0"\r',
        b'[workspace.package]\nversion = "3.0.0\xff"\n',
    ],
)
def test_a_manifest_without_a_readable_workspace_version_is_refused(text):
    assert stable_version.problem("v3.0.0", text) is not None


@pytest.mark.parametrize("tag", ["rc/v3.0.0-rc.14", "v3.0.0-rc.14", "3.0.0", "v3.0"])
def test_only_a_stable_tag_is_checked(tag):
    assert stable_version.problem(tag, manifest("3.0.0").encode()) is not None


def run_step(cwd: Path, tag: str):
    found = next(s for s in JOBS["validate"]["steps"] if s.get("name") == STEP)
    return subprocess.run(
        ["bash", "-c", found["run"]],
        cwd=cwd,
        env={"PATH": os.environ["PATH"], "TAG": tag},
        capture_output=True,
        text=True,
        check=False,
    )


@pytest.mark.parametrize(("version", "code"), [("3.0.0", 0), ("3.0.0-rc.14", 1)])
def test_the_validate_step_runs_the_check_on_the_tagged_tree(tmp_path, version, code):
    (tmp_path / "scripts" / "release").mkdir(parents=True)
    (tmp_path / "scripts" / "release" / SCRIPT.name).symlink_to(SCRIPT)
    (tmp_path / "Cargo.toml").write_text(manifest(version), encoding="utf-8")
    result = run_step(tmp_path, "v3.0.0")
    assert result.returncode == code, result.stderr


def test_the_check_runs_on_every_publishing_stable_run_before_any_build():
    found = next(s for s in JOBS["validate"]["steps"] if s.get("name") == STEP)
    assert found["if"] == (
        "${{ steps.mode.outputs.publish == 'true' && "
        "steps.parse.outputs.active == 'true' && "
        "steps.parse.outputs.stable == 'true' }}"
    )
    assert found["env"]["TAG"] == "${{ inputs.tag || github.ref_name }}"
    # Every other job needs `validate`, the PyPI upload included, so a refused tree
    # stops the upload.
    assert "validate" in JOBS["publish"]["needs"]
