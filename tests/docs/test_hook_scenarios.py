"""Every hook kind that the host calls has a scenario that runs it.

The scenarios are argv fixtures that ``test_scenarios`` runs against the built binary, so a
scenario that lists a hook kind has run that hook through the host. The test compares sets of
kinds, never prose.
"""

from __future__ import annotations

import re
import sys
import tomllib
import zipfile
from pathlib import Path

import pytest

ROOT = Path(__file__).resolve().parents[2]
sys.path.insert(0, str(ROOT / "scripts" / "docs"))

import capabilities
import scenarios

ALL = scenarios.load_all()

# Kinds that no scenario runs yet. A provider runs only in `slopvac review`, which refuses
# offline, and the scenarios always run offline (review refuses before it selects even a local
# fake: crates/slopvac-agents/src/review.rs). Remove the kind here when its scenario lands.
NOT_YET = {"provider"}


def _slug(kind: str) -> str:
    return re.sub(r"(?<=[a-z])(?=[A-Z])", "-", kind).lower()


def _declared_kinds(s: scenarios.Scenario) -> set[str]:
    """The hook kinds that the scenario's own plugin manifest declares."""
    manifest = tomllib.loads(s.files["plugins/acme/slopvac-plugin.toml"])
    return {hook["kind"] for hook in manifest["plugin"]["hooks"]}


def test_every_wired_hook_kind_has_a_scenario_except_the_known_gaps() -> None:
    wired = {_slug(k) for k in capabilities.wired_hook_kinds()}
    covered = {kind for s in ALL.values() for kind in s.hooks}
    assert wired - covered == NOT_YET


def test_a_scenario_labels_exactly_the_hook_kinds_its_plugin_declares() -> None:
    """The label is not decoration: the manifest the host loads must declare the kind."""
    for s in ALL.values():
        if s.executable and s.hooks:
            assert set(s.hooks) == _declared_kinds(s), s.id


def test_the_binary_extractor_scenario_reads_checked_in_binary_files() -> None:
    s = ALL["hook-binary-extractor"]
    assert s.binary_files == {
        "notes.docx": "synthetic.docx",
        "packed.docx": "synthetic-deflated.docx",
        "blank.docx": "synthetic-blank.docx",
    }
    for name in s.binary_files.values():
        assert (scenarios.FIXTURES_DIR / name).read_bytes()[:2] == b"PK"


def test_the_deflated_fixture_stores_its_document_compressed() -> None:
    with zipfile.ZipFile(scenarios.FIXTURES_DIR / "synthetic-deflated.docx") as package:
        assert package.getinfo("word/document.xml").compress_type == zipfile.ZIP_DEFLATED


@pytest.mark.parametrize("sid", sorted(s.id for s in ALL.values() if s.executable and s.hooks))
def test_a_hook_scenario_is_an_example_unless_its_page_waits_for_a_gate(sid: str) -> None:
    s = ALL[sid]
    assert s.example != bool(s.gate), sid
    assert not (s.example and s.gate), sid
