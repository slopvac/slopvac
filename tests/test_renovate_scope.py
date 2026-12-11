"""Pins which Renovate updates automerge.

Scope (lead ruling 2026-12-11): patch updates (not 0.x) and vulnerability alerts
automerge through the merge queue; everything else stays manual.

No JSON5 parser is in uv.lock, so the loader drops whole-line `//` comments and
parses the rest as strict JSON. A config that needs more JSON5 than that fails here.
"""

from __future__ import annotations

import json
from pathlib import Path

import pytest

CONFIG = Path(__file__).resolve().parents[1] / ".github" / "renovate.json5"


def load_json5_subset(text: str) -> dict:
    """Parse JSON5 limited to whole-line `//` comments."""
    body = "\n".join(line for line in text.splitlines() if not line.lstrip().startswith("//"))
    return json.loads(body)


CFG = load_json5_subset(CONFIG.read_text())
AUTOMERGE_RULES = [r for r in CFG["packageRules"] if r.get("automerge") is True]


def test_loader_drops_comment_lines_only() -> None:
    text = '// head\n{\n  // note\n  "a": "//keep"\n}\n'
    assert load_json5_subset(text) == {"a": "//keep"}


def test_platform_automerge_is_on_and_default_stays_manual() -> None:
    assert CFG["platformAutomerge"] is True
    assert CFG["automergeType"] == "pr"
    assert CFG["automerge"] is False


def test_only_patch_updates_outside_0x_automerge_via_package_rules() -> None:
    assert len(AUTOMERGE_RULES) == 1
    (rule,) = AUTOMERGE_RULES
    assert rule["matchUpdateTypes"] == ["patch"]
    assert rule["matchCurrentVersion"] == "!/^0/"


def test_vulnerability_alerts_automerge() -> None:
    assert CFG["vulnerabilityAlerts"]["enabled"] is True
    assert CFG["vulnerabilityAlerts"]["automerge"] is True


@pytest.mark.parametrize("key", ["lockFileMaintenance"])
def test_lock_file_maintenance_does_not_automerge(key: str) -> None:
    assert CFG[key].get("automerge") is not True


def test_no_top_level_section_besides_alerts_and_rules_automerges() -> None:
    for key, value in CFG.items():
        if key in {"packageRules", "vulnerabilityAlerts", "automerge"}:
            continue
        if isinstance(value, dict):
            assert value.get("automerge") is not True, key
