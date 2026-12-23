"""Every hook kind that the host calls has a scenario that runs it.

The scenarios are argv fixtures that ``test_scenarios`` runs against the built binary, so a
scenario that lists a hook kind has run that hook through the host. The test compares sets of
kinds, never prose.
"""

from __future__ import annotations

import re
import sys
from pathlib import Path

ROOT = Path(__file__).resolve().parents[2]
sys.path.insert(0, str(ROOT / "scripts" / "docs"))

import capabilities
import scenarios

ALL = scenarios.load_all()

# Kinds that no scenario runs yet. A provider runs only in `slopvac review`, which refuses
# offline, and the scenarios always run offline. A binary extractor reads a binary file, and a
# scenario holds text files only. Remove a kind here when its scenario lands.
NOT_YET = {"provider", "binary-extractor"}


def _slug(kind: str) -> str:
    return re.sub(r"(?<=[a-z])(?=[A-Z])", "-", kind).lower()


def test_every_wired_hook_kind_has_a_scenario_except_the_known_gaps() -> None:
    wired = {_slug(k) for k in capabilities.wired_hook_kinds()}
    covered = {kind for s in ALL.values() for kind in s.hooks}
    assert wired - covered == NOT_YET


def test_a_hook_scenario_is_an_example_unless_its_page_waits_for_a_gate() -> None:
    for s in ALL.values():
        if s.executable and s.hooks:
            assert s.example != bool(s.gate), s.id


def test_a_scenario_that_runs_a_plugin_asks_for_the_host_network_only_then() -> None:
    assert {s.id for s in ALL.values() if s.host_network} == {
        s.id for s in ALL.values() if s.executable
    }
