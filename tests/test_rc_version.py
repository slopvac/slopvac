from __future__ import annotations

import importlib.util
import json
import shutil
from pathlib import Path

import pytest

SCRIPT = Path(__file__).resolve().parents[1] / "scripts" / "rc_version.py"
SPEC = importlib.util.spec_from_file_location("rc_version", SCRIPT)
assert SPEC is not None and SPEC.loader is not None
rc_version = importlib.util.module_from_spec(SPEC)
SPEC.loader.exec_module(rc_version)


@pytest.fixture
def release_map() -> dict[str, list[dict[str, object]]]:
    return {
        "2.16.2": [{"filename": "slopvac-2.16.2.whl", "yanked": False}],
    }


def test_first_rc(release_map):
    assert rc_version.next_rc_version("2.17.0", release_map) == "2.17.0rc1"


def test_next_rc_after_existing_rc1_and_rc2(release_map):
    release_map["2.17.0rc1"] = [{"yanked": False}]
    release_map["2.17.0rc2"] = [{"yanked": False}]

    assert rc_version.next_rc_version("2.17.0", release_map) == "2.17.0rc3"


def test_yanked_rc_still_counts(release_map):
    release_map["2.17.0rc1"] = [{"yanked": True}]

    assert rc_version.next_rc_version("2.17.0", release_map) == "2.17.0rc2"


def test_final_version_already_on_pypi_is_an_error(release_map):
    release_map["2.17.0"] = [{"yanked": True}]

    with pytest.raises(ValueError, match="final version 2.17.0 already exists"):
        rc_version.next_rc_version("2.17.0", release_map)


def test_pending_version_not_newer_than_pypi_max_is_an_error(release_map):
    with pytest.raises(ValueError, match="not newer than the highest PyPI version"):
        rc_version.next_rc_version("2.16.1", release_map)


def test_rewrites_every_configured_version_file(tmp_path):
    config = {
        "packages": {
            ".": {
                "extra-files": [
                    "packages/slopvac-lint/pyproject.toml",
                    "packages/slopvac-lint/src/slopvac/__init__.py",
                    ".pre-commit-hooks.yaml",
                    "README.md",
                ]
            }
        }
    }
    (tmp_path / "release-please-config.json").write_text(
        json.dumps(config), encoding="utf-8"
    )
    files = {
        "packages/slopvac-lint/pyproject.toml": (
            'version = "2.17.0" # x-release-please-version\n'
        ),
        "packages/slopvac-lint/src/slopvac/__init__.py": (
            '__version__ = "2.17.0"  # x-release-please-version\n'
        ),
        ".pre-commit-hooks.yaml": (
            'additional_dependencies: ["slopvac==2.17.0"] # x-release-please-version\n'
        ),
        "README.md": (
            "rev: v2.17.0 # x-release-please-version\n"
            "uses: slopvac/slopvac@v2.17.0 # x-release-please-version\n"
        ),
    }
    for relative, text in files.items():
        path = tmp_path / relative
        path.parent.mkdir(parents=True, exist_ok=True)
        path.write_text(text, encoding="utf-8")

    rc_version.rewrite_version_files(tmp_path, "2.17.0rc1")

    for relative in files:
        text = (tmp_path / relative).read_text(encoding="utf-8")
        assert "2.17.0rc1" in text
        assert "2.17.0" not in text.replace("2.17.0rc1", "")


def test_rewrite_leaves_unmarked_lines_alone():
    text = (
        'requires = ["slopvac>=2.17.0"]\n'
        'version = "2.17.0" # x-release-please-version\n'
    )
    rewritten = rc_version.rewrite_marked_versions(text, "2.17.0rc1")
    assert rewritten.splitlines()[0] == 'requires = ["slopvac>=2.17.0"]'
    assert (
        rewritten.splitlines()[1] == 'version = "2.17.0rc1" # x-release-please-version'
    )


def test_extra_file_outside_the_workspace_is_rejected(tmp_path):
    config = {"packages": {".": {"extra-files": ["../outside.toml"]}}}
    (tmp_path / "release-please-config.json").write_text(
        json.dumps(config), encoding="utf-8"
    )
    with pytest.raises(ValueError, match="escapes workspace"):
        rc_version.release_version_files(tmp_path)


def test_updater_objects_in_extra_files_are_not_marker_files(tmp_path):
    updater = {"type": "toml", "path": "Cargo.toml", "jsonpath": "$.a.b"}
    config = {"packages": {".": {"extra-files": ["README.md", updater]}}}
    (tmp_path / "release-please-config.json").write_text(
        json.dumps(config), encoding="utf-8"
    )
    names = {p.name for p in rc_version.release_version_files(tmp_path)}
    assert names == {"pyproject.toml", "README.md"}


def test_a_later_alpha_makes_the_pending_version_stale(release_map):
    release_map["2.18.0a1"] = [{"yanked": False}]
    with pytest.raises(ValueError, match="not newer"):
        rc_version.next_rc_version("2.17.0", release_map)


def test_rewrite_changes_every_configured_release_file(tmp_path):
    """A configured file that the rewrite cannot change would abort an RC build."""
    root = Path(__file__).resolve().parents[1]
    shutil.copy(root / "release-please-config.json", tmp_path)
    configured = rc_version.release_version_files(root)
    assert configured
    for path in configured:
        copy = tmp_path / path.relative_to(root)
        copy.parent.mkdir(parents=True, exist_ok=True)
        shutil.copy(path, copy)

    rc_version.rewrite_version_files(tmp_path, "9.8.7rc1")

    for path in configured:
        before = path.read_text(encoding="utf-8")
        after = (tmp_path / path.relative_to(root)).read_text(encoding="utf-8")
        assert after != before, path
        assert "9.8.7rc1" in after, path


def _write_package(root: Path, version: str) -> Path:
    pyproject = root / "packages" / "slopvac-lint" / "pyproject.toml"
    pyproject.parent.mkdir(parents=True)
    pyproject.write_text(
        f'[project]\nname = "slopvac"\nversion = "{version}" # x-release-please-version\n',
        encoding="utf-8",
    )
    return pyproject


def test_a_prerelease_mode_version_is_pending_its_stable_base(tmp_path):
    # In prerelease mode release-please writes X.Y.Z-rc.N into the package.
    _write_package(tmp_path, "3.0.0-rc.4")
    assert rc_version.pending_version(tmp_path) == "3.0.0"


@pytest.mark.parametrize("version", ["3.0.0-rc", "3.0.0-rc.0", "3.0.0-beta.1", "3.0.0rc4"])
def test_other_suffixed_versions_are_not_pending(tmp_path, version):
    _write_package(tmp_path, version)
    with pytest.raises(ValueError, match="pending"):
        rc_version.pending_version(tmp_path)


def test_rewrite_replaces_a_prerelease_mode_version_whole():
    line = 'version = "3.0.0-rc.4" # x-release-please-version\n'
    assert rc_version.rewrite_marked_versions(line, "3.0.0rc5") == (
        'version = "3.0.0rc5" # x-release-please-version\n'
    )
