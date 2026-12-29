"""The release-version guards: what each accepts and refuses."""

from __future__ import annotations

import importlib.util
import json
import sys
from pathlib import Path

import pytest

ROOT = Path(__file__).resolve().parents[1]
_spec = importlib.util.spec_from_file_location(
    "check_release_guards", ROOT / "scripts" / "ci" / "check_release_guards.py"
)
assert _spec and _spec.loader
guards = importlib.util.module_from_spec(_spec)
sys.modules[_spec.name] = guards
_spec.loader.exec_module(guards)

PACKAGES = [".", "packages/slopvac-plugin", "plugins/terms"]


@pytest.mark.parametrize(
    ("base", "head", "ok"),
    [
        ("3.0.0-rc.13", "3.0.0-rc.14", True),
        ("3.0.0-rc.13", "3.0.0", True),
        ("3.0.0-rc.13", "3.0.0-rc.13", True),
        ("3.0.0-rc.13", "0.1.1", False),
        ("3.0.0-rc.13", "3.0.0-rc.15", False),
        ("3.0.0-rc.13", "3.0.1-rc.14", False),
        ("3.0.0", "3.0.1", False),
    ],
)
def test_release_version(base: str, head: str, ok: bool) -> None:
    assert (guards.check_release_version({".": base}, {".": head}) == []) is ok


def test_release_version_needs_a_root_entry() -> None:
    assert guards.check_release_version({}, {".": "3.0.0-rc.1"})


@pytest.mark.parametrize(
    ("body", "files", "ok"),
    [
        ("Release-As: 0.1.1", ["plugins/terms/a.md", ".slopvac/plugins.lock"], False),
        ("Release-As: 0.1.1", ["plugins/terms/a.md", "plugins/terms/b.md"], True),
        ("fix\n\nRelease-As: 0.1.1\n", ["docs/a.md", "crates/x.rs"], True),
        ("Release-As: 0.1.1", ["plugins/terms/a.md", "packages/slopvac-plugin/x.py"], False),
        ("no footer", ["plugins/terms/a.md", "docs/a.md"], True),
        ("Release-As: 0.1.1", ["plugins/terms-extra/a.md", "plugins/terms/b.md"], False),
    ],
)
def test_release_as_stays_in_one_package(body: str, files: list[str], ok: bool) -> None:
    assert (guards.check_release_as(body, files, PACKAGES) == []) is ok


def test_main_reads_files_and_sets_the_exit_code(tmp_path: Path) -> None:
    (tmp_path / "base.json").write_text(json.dumps({".": "3.0.0-rc.13"}))
    (tmp_path / "head.json").write_text(json.dumps({".": "0.1.1"}))
    (tmp_path / "config.json").write_text(json.dumps({"packages": dict.fromkeys(PACKAGES, {})}))
    (tmp_path / "body.md").write_text("")
    (tmp_path / "files.txt").write_text("docs/a.md\n")
    argv = [
        f"--{name}={tmp_path / file}"
        for name, file in [
            ("base-manifest", "base.json"),
            ("head-manifest", "head.json"),
            ("config", "config.json"),
            ("body-file", "body.md"),
            ("files-file", "files.txt"),
        ]
    ]
    assert guards.main([*argv, "--head-ref=release-please--branches--main"]) == 1
    assert guards.main([*argv, "--head-ref=feat/x"]) == 0
