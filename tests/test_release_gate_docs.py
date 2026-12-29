"""The `docs-released` item: user install surfaces pin no prerelease on a stable release."""

from __future__ import annotations

import importlib.util
import sys
from pathlib import Path

import pytest

SCRIPT = Path(__file__).resolve().parents[1] / "scripts" / "release_gate.py"
SPEC = importlib.util.spec_from_file_location("release_gate", SCRIPT)
assert SPEC is not None and SPEC.loader is not None
gate = importlib.util.module_from_spec(SPEC)
sys.modules[SPEC.name] = gate
SPEC.loader.exec_module(gate)

ITEM = "docs-released"
STABLE, RC = "v3.0.0", "rc/v3.0.0-rc.14"
# Prerelease spellings that an earlier pattern missed: a version before a full stop or a
# comma, the PEP 440 aliases, separators and an implicit number, SemVer dotted numbers.
MISSED_FORMS = [
    "Install version 3.0.0rc14.",
    "Pin 3.0.0-rc.14, then upgrade.",
    "pip install slopvac==3.0.0c14",
    "pip install slopvac==3.0.0-rc14",
    "pip install slopvac==3.0.0.rc14",
    "pip install slopvac==3.0.0_rc14",
    "pip install slopvac==3.0.0rc",
    "pip install slopvac==3.0.0pre1",
    "pip install slopvac==3.0.0preview2",
    "pip install slopvac==3.1.0alpha1",
    "cargo install slopvac --version 3.1.0-alpha",
    "pip install slopvac==3.1.0-dev.3",
    "pip install slopvac==3.1.0dev",
    "cargo install slopvac --version 3.0.0-rc.1.2",
]


def tree(root: Path, files: dict[str, str | bytes]) -> Path:
    for name, text in files.items():
        path = root / name
        path.parent.mkdir(parents=True, exist_ok=True)
        if isinstance(text, bytes):
            path.write_bytes(text)
        else:
            path.write_text(text, encoding="utf-8")
    return root


def item(root: Path, tag: str | None, *, candidate: str | None = None, full: bool = False):
    return gate.check_docs_released(root, tag, candidate=candidate, full=full)


@pytest.mark.parametrize(
    "line",
    [
        "pip install slopvac==3.0.0rc9",
        "uv tool install 'slopvac==3.0.0rc14'",
        "    version: 3.0.0-rc.14",
        "rev: rc/v3.0.0-rc.2",
        "pipx install slopvac==3.1.0b1",
        "pipx install slopvac==3.1.0a2",
        "cargo install slopvac --version 3.1.0-beta.1",
        "pip install slopvac==3.1.0.dev3",
        "Until 3.0.0 ships, install the Release Candidate.",
        "Release candidates are published to PyPI.",
        *MISSED_FORMS,
    ],
)
def test_a_prerelease_pin_or_candidate_wording_fails_a_stable_tag(tmp_path, line):
    root = tree(tmp_path, {"README.md": f"# slopvac\n\n{line}\n"})
    result = item(root, STABLE)
    assert result.status == gate.FAIL
    assert "README.md:3" in result.evidence


@pytest.mark.parametrize(
    "line",
    [
        "pip install slopvac==3.0.0",
        "uses: slopvac/slopvac@v3.0.0",
        "slopvac 3.0.0 reads slopvac.toml.",
        "Python 3.11.4 or later.",
        "Install version 3.0.0.",
        "pip install slopvac==3.0.0.post1",
        "image: python:3.13.1-alpine",
        "Released 3.0.0, 3.0.1 and 3.1.0.",
    ],
)
def test_a_stable_pin_passes_a_stable_tag(tmp_path, line):
    root = tree(tmp_path, {"README.md": f"{line}\n"})
    assert item(root, STABLE).status == gate.PASS


@pytest.mark.parametrize(
    "name",
    [
        "README.md",
        "crates/slopvac/PYPI.md",
        "action.yml",
        "docs/ci/gitlab.md",
        "docs/hooks.md",
        "docs/migrate-2-to-3.md",
        "docs/guides/quick-start.md",
        "docs/guides/nested/deep.toml",
        "plugins/terms/README.md",
        "packages/slopvac-plugin/README.md",
    ],
)
def test_every_surface_in_scope_is_read(tmp_path, name):
    root = tree(tmp_path, {name: "pip install slopvac==3.0.0rc1\n"})
    result = item(root, STABLE)
    assert result.status == gate.FAIL
    assert name in result.evidence


@pytest.mark.parametrize(
    "name",
    [
        "docs/release/candidates.md",
        "docs/ci/nested/notes.md",
        "docs/ci/notes.txt",
        "CHANGELOG.md",
        "plugins/terms/docs/usage.md",
        "crates/slopvac/README.md",
    ],
)
def test_files_outside_the_scope_are_not_read(tmp_path, name):
    root = tree(tmp_path, {name: "pip install slopvac==3.0.0rc1 (release candidate)\n"})
    assert item(root, STABLE).status == gate.PASS


def test_an_rc_run_only_reports_the_hits(tmp_path):
    root = tree(tmp_path, {"README.md": "pip install slopvac==3.0.0rc9\n"})
    result = item(root, RC)
    assert result.status == gate.PASS
    assert "README.md:1" in result.evidence


def test_an_untagged_commands_only_run_only_reports_the_hits(tmp_path):
    root = tree(tmp_path, {"README.md": "pip install slopvac==3.0.0rc9\n"})
    assert item(root, None).status == gate.PASS


def test_a_full_run_with_a_candidate_fails_on_a_hit(tmp_path):
    root = tree(tmp_path, {"README.md": "pip install slopvac==3.0.0rc9\n"})
    assert item(root, None, candidate=RC, full=True).status == gate.FAIL
    assert item(root, RC, candidate=RC, full=True).status == gate.FAIL


@pytest.mark.parametrize("line", MISSED_FORMS)
def test_a_full_run_with_a_candidate_fails_on_every_prerelease_form(tmp_path, line):
    root = tree(tmp_path, {"README.md": f"{line}\n"})
    assert item(root, None, candidate=RC, full=True).status == gate.FAIL


def test_a_candidate_without_full_mode_only_reports(tmp_path):
    root = tree(tmp_path, {"README.md": "pip install slopvac==3.0.0rc9\n"})
    assert item(root, None, candidate=RC, full=False).status == gate.PASS


def test_an_unreadable_surface_is_incomplete_when_enforced(tmp_path):
    root = tree(tmp_path, {"README.md": b"pip install slopvac\xff\n"})
    assert item(root, STABLE).status == gate.INCOMPLETE
    assert item(root, RC).status == gate.PASS


def test_a_hit_outweighs_an_unreadable_surface(tmp_path):
    root = tree(
        tmp_path,
        {"README.md": b"\xff\n", "docs/hooks.md": "rev: v3.0.0-rc.1\n"},
    )
    assert item(root, STABLE).status == gate.FAIL


def test_a_tree_with_no_surface_passes(tmp_path):
    assert item(tmp_path, STABLE).status == gate.PASS


def test_run_gate_carries_the_item_in_both_modes(tmp_path):
    root = tree(tmp_path, {"README.md": "pip install slopvac==3.0.0rc9\n"})
    evidence = tmp_path / "missing-evidence.toml"

    def runner(argv):
        raise AssertionError(f"no command expected: {argv}")

    commands = gate.run_gate(
        {}, runner, evidence, commands_only=True, tag=STABLE, docs_root=root
    )
    assert {r.id: r.status for r in commands}[ITEM] == gate.FAIL
    rc = gate.run_gate({}, runner, evidence, commands_only=True, tag=RC, docs_root=root)
    assert {r.id: r.status for r in rc}[ITEM] == gate.PASS

