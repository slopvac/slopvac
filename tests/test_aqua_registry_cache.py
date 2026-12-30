"""check_aqua_registry_key.py, which holds the aqua registry cache key to the pinned registry.

pinact-action bootstraps aqua, which fetches its package registry from
raw.githubusercontent.com. The cache key in test.yml and aqua-registry-cache.yml names the
registry version by hand, so these tests cover how the check reads that ref and each field.
"""

from __future__ import annotations

import functools
import importlib.util

import pytest
import yaml

from tests.workflow_files import WORKFLOWS

REGISTRY_PATH = "~/.local/share/aquaproj-aqua/registries"
RESTORE = "actions/cache/restore@"


@functools.cache
def _check_module():
    path = WORKFLOWS.parent.parent / "scripts" / "ci" / "check_aqua_registry_key.py"
    spec = importlib.util.spec_from_file_location("check_aqua_registry_key", path)
    assert spec is not None and spec.loader is not None
    module = importlib.util.module_from_spec(spec)
    spec.loader.exec_module(module)
    return module


STANDARD = {"type": "standard", "ref": "v4.581.0"}


@pytest.mark.parametrize(
    ("registries", "ref"),
    [
        pytest.param([STANDARD], "v4.581.0", id="standard"),
        pytest.param([{"ref": "v4.581.0", "type": "standard"}], "v4.581.0", id="ref-first"),
        pytest.param([{**STANDARD, "ref": "v4.581.0-rc1"}], "v4.581.0-rc1", id="suffix"),
        pytest.param(
            [{"type": "github_content", "ref": "v1.0.0"}, STANDARD], "v4.581.0", id="second"
        ),
        pytest.param([{"type": "standard"}], None, id="no-ref"),
        pytest.param([], None, id="no-registry"),
    ],
)
def test_the_key_check_reads_the_whole_ref_of_the_standard_registry(registries, ref):
    aqua_yaml = yaml.safe_dump({"registries": registries, "packages": []}, sort_keys=False)
    assert _check_module().registry_ref(aqua_yaml) == ref


def _cache_step(name: str, **keys: str) -> dict:
    return {"name": name, "uses": RESTORE + "0" * 40, "with": {"path": REGISTRY_PATH, **keys}}


def test_the_key_check_reads_each_key_and_the_directory_probe_whole():
    probe = (
        "test -d ~/.local/share/aquaproj-aqua/registries/github_content/github.com/aquaproj/"
        "aqua-registry/v4.581.0"
    )
    steps = [
        _cache_step("Look up", key="aqua-registry-${{ runner.os }}-v4.581.0-rc1"),
        # A restore-keys prefix names no version.
        _cache_step(
            "Restore",
            key="aqua-registry-${{ runner.os }}-v4.581.0",
            **{"restore-keys": "aqua-registry-${{ runner.os }}-"},
        ),
        {"name": "Probe", "run": probe},
        {"name": "Other", "run": "echo aqua"},
    ]
    assert _check_module().registry_fields({"jobs": {"warm": {"steps": steps}}}) == [
        ("warm / Look up: key", "v4.581.0-rc1"),
        ("warm / Restore: key", "v4.581.0"),
        ("warm / Probe: run", "v4.581.0"),
    ]


def test_the_key_check_flags_each_field_that_names_another_ref():
    check = _check_module()
    clean = [("job / step: key", "v4.581.0")]
    assert check.problems("v4.581.0", {"a.yml": clean, "b.yml": clean}) == []
    # A suffix is another version: the pinned ref is compared whole.
    (suffixed,) = check.problems("v4.581.0-rc1", {"a.yml": clean})
    assert "a.yml" in suffixed and "v4.581.0-rc1" in suffixed
    dirty = [*clean, ("job / probe: run", "v4.580.0")]
    (drifted,) = check.problems("v4.581.0", {"a.yml": clean, "b.yml": dirty})
    assert drifted.startswith("b.yml: job / probe: run")
    assert check.problems("v4.581.0", {"a.yml": []}) == ["a.yml names no registry version"]
    assert check.problems(None, {"a.yml": clean})
