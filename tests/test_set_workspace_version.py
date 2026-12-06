from __future__ import annotations

import importlib.util
import sys
from pathlib import Path

import pytest

SCRIPT = Path(__file__).resolve().parents[1] / "scripts" / "set_workspace_version.py"
SPEC = importlib.util.spec_from_file_location("set_workspace_version", SCRIPT)
assert SPEC is not None and SPEC.loader is not None
swv = importlib.util.module_from_spec(SPEC)
sys.modules[SPEC.name] = swv
SPEC.loader.exec_module(swv)

MANIFEST = """\
[workspace]
members = ["crates/*"]

[workspace.package]
version = "0.0.0"
edition = "2024"

[workspace.dependencies]
other = { version = "1.0.0" }

[profile.release]
version = "untouched"
"""


def test_only_the_workspace_package_version_changes():
    updated = swv.set_workspace_version(MANIFEST, "3.0.0-rc.1")
    assert updated == MANIFEST.replace('version = "0.0.0"', 'version = "3.0.0-rc.1"')


@pytest.mark.parametrize("version", ["3.0", "v3.0.0", "3.0.0rc1", ""])
def test_non_semver_versions_are_rejected(version):
    with pytest.raises(ValueError, match="not a SemVer version"):
        swv.set_workspace_version(MANIFEST, version)


def test_manifest_without_workspace_package_is_rejected():
    with pytest.raises(ValueError, match="no \\[workspace.package\\]"):
        swv.set_workspace_version('[package]\nversion = "1.0.0"\n', "3.0.0")


def test_locked_packages_are_fetched_before_the_manifest_changes(tmp_path, monkeypatch):
    # A fresh runner has no registry cache, so the offline update needs every
    # locked package fetched first, while Cargo.toml still matches Cargo.lock.
    (tmp_path / "Cargo.toml").write_text(MANIFEST, encoding="utf-8")
    monkeypatch.chdir(tmp_path)
    calls = []

    def fake_run(cmd, check):
        manifest = (tmp_path / "Cargo.toml").read_text(encoding="utf-8")
        calls.append((cmd, '"3.0.0-rc.1"' in manifest))
        return swv.subprocess.CompletedProcess(cmd, 0)

    monkeypatch.setattr(swv.subprocess, "run", fake_run)
    assert swv.main(["set_workspace_version.py", "3.0.0-rc.1"]) == 0
    assert calls == [
        (["cargo", "fetch", "--locked"], False),
        (["cargo", "update", "--workspace", "--offline"], True),
    ]


def test_a_failed_fetch_leaves_the_manifest_alone(tmp_path, monkeypatch):
    (tmp_path / "Cargo.toml").write_text(MANIFEST, encoding="utf-8")
    monkeypatch.chdir(tmp_path)
    monkeypatch.setattr(
        swv.subprocess,
        "run",
        lambda cmd, check: swv.subprocess.CompletedProcess(cmd, 101),
    )
    assert swv.main(["set_workspace_version.py", "3.0.0-rc.1"]) == 101
    assert (tmp_path / "Cargo.toml").read_text(encoding="utf-8") == MANIFEST
