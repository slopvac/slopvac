from __future__ import annotations

import json
from collections.abc import Sequence
from pathlib import Path

import pytest

from scripts import sync_release_please_crates as sync


def _lock_entry(name: str) -> dict:
    return {
        "type": "toml",
        "path": "Cargo.lock",
        "jsonpath": f"$.package[?(@.name.value=='{name}')].version",
    }


def _write_workspace(
    root: Path, crates: list[str], entries: list[str], exclude: Sequence[str] = ()
) -> None:
    excluded = ", ".join(f'"crates/{name}"' for name in exclude)
    (root / "Cargo.toml").write_text(
        f'[workspace]\nmembers = ["crates/*"]\nexclude = [{excluded}]\n'
    )
    for name in crates:
        crate = root / "crates" / name
        crate.mkdir(parents=True)
        (crate / "Cargo.toml").write_text(f'[package]\nname = "{name}"\n')
    config = {
        "packages": {
            ".": {
                "extra-files": [
                    "README.md",
                    *map(_lock_entry, entries),
                    {"type": "toml", "path": "Cargo.toml", "jsonpath": "$.v"},
                ]
            }
        }
    }
    (root / sync.CONFIG).write_text(json.dumps(config, indent=2) + "\n")


def _lock_names(root: Path) -> list[str]:
    config = json.loads((root / sync.CONFIG).read_text())
    return [
        e["jsonpath"].split("'")[1]
        for e in config["packages"]["."]["extra-files"]
        if isinstance(e, dict) and e["path"] == "Cargo.lock"
    ]


def test_in_sync_workspace_passes(tmp_path: Path, capsys) -> None:
    _write_workspace(tmp_path, ["a", "b"], ["a", "b"])
    assert sync.main(["--check", "--root", str(tmp_path)]) == 0
    assert capsys.readouterr().out == ""


def test_new_crate_without_entry_fails_with_regeneration_command(
    tmp_path: Path, capsys
) -> None:
    _write_workspace(tmp_path, ["a", "b", "c"], ["a", "b"])
    assert sync.main(["--check", "--root", str(tmp_path)]) == 1
    out = capsys.readouterr().out
    assert "name.value=='c'" in out
    assert f"Regenerate with: {sync.COMMAND}" in out


def test_regenerate_adds_entry_in_place_and_check_then_passes(tmp_path: Path) -> None:
    _write_workspace(tmp_path, ["a", "b", "c"], ["a", "c"])
    assert sync.main(["--root", str(tmp_path)]) == 0
    assert _lock_names(tmp_path) == ["a", "b", "c"]
    config = json.loads((tmp_path / sync.CONFIG).read_text())
    extra = config["packages"]["."]["extra-files"]
    assert extra[0] == "README.md"
    assert extra[-1]["path"] == "Cargo.toml"
    assert sync.main(["--check", "--root", str(tmp_path)]) == 0


def test_regenerate_drops_entry_for_removed_crate(tmp_path: Path) -> None:
    _write_workspace(tmp_path, ["a"], ["a", "gone"])
    assert sync.main(["--root", str(tmp_path)]) == 0
    assert _lock_names(tmp_path) == ["a"]


def test_repository_config_is_in_sync() -> None:
    assert sync.main(["--check"]) == 0


def _write_fuzz_lock(root: Path, path: str, names: list[str]) -> None:
    lock = root / path
    lock.parent.mkdir(parents=True, exist_ok=True)
    lock.write_text(
        "".join(f'[[package]]\nname = "{n}"\nversion = "0.0.0"\n\n' for n in names)
    )


def _entries_for(root: Path, path: str) -> list[str]:
    config = json.loads((root / sync.CONFIG).read_text())
    return [
        e["jsonpath"].split("'")[1]
        for e in config["packages"]["."]["extra-files"]
        if isinstance(e, dict) and e["path"] == path
    ]


def test_fuzz_lockfiles_get_entries_for_the_workspace_crates_they_pin(
    tmp_path: Path, capsys
) -> None:
    _write_workspace(tmp_path, ["a", "b"], ["a", "b"])
    _write_fuzz_lock(tmp_path, "fuzz/Cargo.lock", ["a", "libfuzzer-sys", "a-fuzz"])
    _write_fuzz_lock(tmp_path, "crates/b/fuzz/Cargo.lock", ["b", "b-fuzz"])
    assert sync.main(["--check", "--root", str(tmp_path)]) == 1
    assert "fuzz/Cargo.lock" in capsys.readouterr().out
    assert sync.main(["--root", str(tmp_path)]) == 0
    assert _entries_for(tmp_path, "Cargo.lock") == ["a", "b"]
    assert _entries_for(tmp_path, "fuzz/Cargo.lock") == ["a"]
    assert _entries_for(tmp_path, "crates/b/fuzz/Cargo.lock") == ["b"]
    assert sync.main(["--check", "--root", str(tmp_path)]) == 0


def test_fuzz_lock_entry_follows_a_renamed_crate(tmp_path: Path) -> None:
    _write_workspace(tmp_path, ["new"], ["new"])
    _write_fuzz_lock(tmp_path, "fuzz/Cargo.lock", ["new"])
    config = json.loads((tmp_path / sync.CONFIG).read_text())
    config["packages"]["."]["extra-files"].append(
        {
            "type": "toml",
            "path": "fuzz/Cargo.lock",
            "jsonpath": "$.package[?(@.name.value=='old')].version",
        }
    )
    (tmp_path / sync.CONFIG).write_text(json.dumps(config, indent=2) + "\n")
    assert sync.main(["--root", str(tmp_path)]) == 0
    assert _entries_for(tmp_path, "fuzz/Cargo.lock") == ["new"]


@pytest.mark.parametrize(
    "path", ["tools/tool/Cargo.lock", "crates/tools/inner/fuzz/Cargo.lock"]
)
def test_an_unrelated_nested_lock_entry_is_kept(tmp_path: Path, path: str) -> None:
    _write_workspace(tmp_path, ["a"], ["a"])
    other = {
        "type": "toml",
        "path": path,
        "jsonpath": "$.package[?(@.name.value=='tool')].version",
    }
    config = json.loads((tmp_path / sync.CONFIG).read_text())
    config["packages"]["."]["extra-files"].append(other)
    (tmp_path / sync.CONFIG).write_text(json.dumps(config, indent=2) + "\n")
    assert sync.main(["--root", str(tmp_path)]) == 0
    config = json.loads((tmp_path / sync.CONFIG).read_text())
    assert other in config["packages"]["."]["extra-files"]


def test_repository_fuzz_lockfiles_are_covered() -> None:
    root = Path(sync.__file__).resolve().parents[1]
    locks = sync.fuzz_lock_crates(root, sync.workspace_crate_names(root))
    assert "fuzz/Cargo.lock" in locks
    assert "crates/slopvac-comments/fuzz/Cargo.lock" in locks
    for path, names in locks.items():
        assert _entries_for(root, path) == names


def test_excluded_crate_matched_by_member_glob_gets_no_entry(tmp_path: Path) -> None:
    _write_workspace(tmp_path, ["a", "skipped"], [], exclude=["skipped"])
    assert sync.main(["--root", str(tmp_path)]) == 0
    assert _lock_names(tmp_path) == ["a"]


def test_generated_entry_has_the_shape_release_please_expects(tmp_path: Path) -> None:
    _write_workspace(tmp_path, ["frontmatter-spans"], [])
    assert sync.main(["--root", str(tmp_path)]) == 0
    config = json.loads((tmp_path / sync.CONFIG).read_text())
    extra = config["packages"]["."]["extra-files"]
    (entry,) = [e for e in extra if isinstance(e, dict) and e["path"] == "Cargo.lock"]
    assert entry == {
        "type": "toml",
        "path": "Cargo.lock",
        "jsonpath": "$.package[?(@.name.value=='frontmatter-spans')].version",
    }


def _write_plugin(
    root: Path, name: str, version: str, plugin_id: str | None = None
) -> None:
    plugin = root / sync.PLUGINS_DIR / name
    plugin.mkdir(parents=True)
    (plugin / sync.PLUGIN_MANIFEST).write_text(
        f'schema_version = 3\nid = "{plugin_id or name}"\nversion = "{version}"\n'
    )


def _config(root: Path) -> dict:
    return json.loads((root / sync.CONFIG).read_text())


def _manifest(root: Path) -> dict:
    return json.loads((root / sync.MANIFEST).read_text())


def test_without_plugins_root_package_and_single_pr_stay_as_they_are(
    tmp_path: Path,
) -> None:
    _write_workspace(tmp_path, ["a"], ["a"])
    assert sync.main(["--root", str(tmp_path)]) == 0
    config = _config(tmp_path)
    assert list(config["packages"]) == ["."]
    assert "exclude-paths" not in config["packages"]["."]
    assert "separate-pull-requests" not in config


def test_each_plugin_becomes_its_own_package_with_a_component_tag(
    tmp_path: Path,
) -> None:
    _write_workspace(tmp_path, ["a"], ["a"])
    _write_plugin(tmp_path, "terms", "1.0.0")
    _write_plugin(tmp_path, "vendor-terms", "0.3.1")
    assert sync.main(["--root", str(tmp_path)]) == 0
    config = _config(tmp_path)
    assert config["separate-pull-requests"] is True
    assert list(config["packages"]) == [".", "plugins/terms", "plugins/vendor-terms"]
    assert config["packages"]["plugins/vendor-terms"] == {
        "initial-version": "0.3.1",
        "release-type": "simple",
        "component": "plugin-vendor-terms",
        "include-component-in-tag": True,
        "changelog-path": "CHANGELOG.md",
        "draft": True,
        "force-tag-creation": True,
        "pull-request-title-pattern": "chore: release ${component} ${version}",
        "extra-files": [
            {"type": "toml", "path": "slopvac-plugin.toml", "jsonpath": "$.version"}
        ],
    }
    assert config["packages"]["."]["exclude-paths"] == [
        "plugins/terms",
        "plugins/vendor-terms",
    ]
    assert config["packages"]["plugins/terms"]["initial-version"] == "1.0.0"
    assert not (tmp_path / sync.MANIFEST).exists()
    assert sync.main(["--check", "--root", str(tmp_path)]) == 0


def test_new_plugin_without_package_fails_check(tmp_path: Path, capsys) -> None:
    _write_workspace(tmp_path, ["a"], ["a"])
    (tmp_path / sync.MANIFEST).write_text('{\n  ".": "3.0.0"\n}\n')
    assert sync.main(["--check", "--root", str(tmp_path)]) == 0
    _write_plugin(tmp_path, "terms", "1.0.0")
    assert sync.main(["--check", "--root", str(tmp_path)]) == 1
    out = capsys.readouterr().out
    assert '"component": "plugin-terms"' in out
    assert '"initial-version": "1.0.0"' in out
    assert f"Regenerate with: {sync.COMMAND}" in out


def test_new_plugin_gets_no_manifest_entry(tmp_path: Path) -> None:
    # An entry would read as a released version, so the first release PR would
    # propose the next version instead of the plugin's own.
    _write_workspace(tmp_path, ["a"], ["a"])
    (tmp_path / sync.MANIFEST).write_text('{\n  ".": "3.0.0"\n}\n')
    _write_plugin(tmp_path, "terms", "1.0.0")
    assert sync.main(["--root", str(tmp_path)]) == 0
    assert _manifest(tmp_path) == {".": "3.0.0"}


def _bump_plugin_version(root: Path, old: str, new: str) -> None:
    manifest = root / sync.PLUGINS_DIR / "terms" / sync.PLUGIN_MANIFEST
    manifest.write_text(manifest.read_text().replace(f'"{old}"', f'"{new}"'))


def test_unreleased_plugin_initial_version_follows_its_manifest_version(
    tmp_path: Path,
) -> None:
    # No manifest entry yet, so the first release PR must propose the plugin's
    # current version, not the one it had when the package was created.
    _write_workspace(tmp_path, ["a"], ["a"])
    (tmp_path / sync.MANIFEST).write_text('{\n  ".": "3.0.0"\n}\n')
    _write_plugin(tmp_path, "terms", "0.1.0")
    assert sync.main(["--root", str(tmp_path)]) == 0
    _bump_plugin_version(tmp_path, "0.1.0", "0.2.0")
    assert sync.main(["--check", "--root", str(tmp_path)]) == 1
    assert sync.main(["--root", str(tmp_path)]) == 0
    assert _config(tmp_path)["packages"]["plugins/terms"]["initial-version"] == "0.2.0"
    assert sync.main(["--check", "--root", str(tmp_path)]) == 0


def test_released_plugin_version_bump_keeps_its_initial_version(tmp_path: Path) -> None:
    _write_workspace(tmp_path, ["a"], ["a"])
    (tmp_path / sync.MANIFEST).write_text('{\n  ".": "3.0.0"\n}\n')
    _write_plugin(tmp_path, "terms", "0.1.0")
    assert sync.main(["--root", str(tmp_path)]) == 0
    # release-please records the release in the manifest.
    (tmp_path / sync.MANIFEST).write_text(
        json.dumps({".": "3.0.0", "plugins/terms": "0.1.0"}, indent=2) + "\n"
    )
    _bump_plugin_version(tmp_path, "0.1.0", "0.2.0")
    assert sync.main(["--check", "--root", str(tmp_path)]) == 0
    assert sync.main(["--root", str(tmp_path)]) == 0
    assert _config(tmp_path)["packages"]["plugins/terms"]["initial-version"] == "0.1.0"


def test_released_plugin_version_belongs_to_release_please(tmp_path: Path) -> None:
    _write_workspace(tmp_path, ["a"], ["a"])
    _write_plugin(tmp_path, "terms", "1.0.0")
    (tmp_path / sync.MANIFEST).write_text(
        json.dumps({".": "3.0.0", "plugins/terms": "1.2.0", "plugins/gone": "2.0.0"})
    )
    assert sync.main(["--root", str(tmp_path)]) == 0
    assert _manifest(tmp_path) == {".": "3.0.0", "plugins/terms": "1.2.0"}


def test_removed_plugin_loses_its_package_and_exclude(tmp_path: Path) -> None:
    _write_workspace(tmp_path, ["a"], ["a"])
    config = _config(tmp_path)
    config["packages"]["."]["exclude-paths"] = ["docs/drafts", "plugins/gone"]
    config["packages"]["plugins/gone"] = sync.plugin_package("gone", "1.0.0", None)
    config["packages"]["packages/other"] = {"release-type": "python"}
    (tmp_path / sync.CONFIG).write_text(json.dumps(config))
    assert sync.main(["--root", str(tmp_path)]) == 0
    config = _config(tmp_path)
    assert list(config["packages"]) == [".", "packages/other"]
    assert config["packages"]["."]["exclude-paths"] == ["docs/drafts"]


def test_plugin_whose_id_differs_from_its_directory_is_refused(
    tmp_path: Path, capsys
) -> None:
    _write_workspace(tmp_path, ["a"], ["a"])
    _write_plugin(tmp_path, "terms", "1.0.0", plugin_id="other")
    assert sync.main(["--check", "--root", str(tmp_path)]) == 1
    assert "does not match the directory name 'terms'" in capsys.readouterr().err


@pytest.mark.parametrize("name", ["Terms", "terms_x", "-terms"])
def test_plugin_name_outside_the_tag_rule_is_refused(
    tmp_path: Path, capsys, name: str
) -> None:
    _write_workspace(tmp_path, ["a"], ["a"])
    _write_plugin(tmp_path, name, "1.0.0")
    assert sync.main(["--root", str(tmp_path)]) == 1
    assert "the name must match" in capsys.readouterr().err


def test_directory_without_a_manifest_is_not_a_plugin(tmp_path: Path) -> None:
    _write_workspace(tmp_path, ["a"], ["a"])
    (tmp_path / sync.PLUGINS_DIR / "notes").mkdir(parents=True)
    assert sync.main(["--root", str(tmp_path)]) == 0
    assert list(_config(tmp_path)["packages"]) == ["."]


@pytest.mark.parametrize(
    "version", ["next", "1.0", "v1.0.0", "01.0.0", "1.0.0-", "1.0.0+", " 1.0.0", ""]
)
def test_plugin_version_that_is_not_semver_is_refused(
    tmp_path: Path, capsys, version: str
) -> None:
    # The version becomes the package's initial-version, which release-please parses
    # as SemVer; one manifest entry it cannot parse stops every package.
    _write_workspace(tmp_path, ["a"], ["a"])
    _write_plugin(tmp_path, "terms", version)
    before = (tmp_path / sync.CONFIG).read_text()
    assert sync.main(["--check", "--root", str(tmp_path)]) == 1
    assert "is not a SemVer version" in capsys.readouterr().err
    assert sync.main(["--root", str(tmp_path)]) == 1
    assert (tmp_path / sync.CONFIG).read_text() == before
    assert not (tmp_path / sync.MANIFEST).exists()


@pytest.mark.parametrize(
    "version", ["0.1.0", "1.0.0-rc.1", "2.3.4+build.5", "10.20.30"]
)
def test_plugin_semver_versions_are_accepted(tmp_path: Path, version: str) -> None:
    _write_workspace(tmp_path, ["a"], ["a"])
    _write_plugin(tmp_path, "terms", version)
    assert sync.main(["--root", str(tmp_path)]) == 0
    assert _config(tmp_path)["packages"]["plugins/terms"]["initial-version"] == version
