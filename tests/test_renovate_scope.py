"""Pins which Renovate updates automerge.

Scope (lead ruling 2026-12-11): patch updates (not 0.x) and vulnerability alerts
automerge through the merge queue; everything else stays manual.

No JSON5 parser is in uv.lock, so the loader drops whole-line `//` comments and
parses the rest as strict JSON. A config that needs more JSON5 than that fails here.
"""

from __future__ import annotations

import json
import re
from pathlib import Path

import pytest

CONFIG = Path(__file__).resolve().parents[1] / ".github" / "renovate.json5"


def load_json5_subset(text: str) -> dict:
    """Parse JSON5 limited to whole-line `//` comments."""
    # Split on "\n" only: splitlines() also splits on U+2028 and friends inside strings.
    lines = text.split("\n")
    body = "\n".join(line for line in lines if not line.lstrip().startswith("//"))
    return json.loads(body)


# The reviewed presets. Adding one fails the test so that its automerge effect is reviewed.
REVIEWED_EXTENDS = ["config:recommended", "helpers:pinGitHubActionDigests"]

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
    pattern = rule["matchCurrentVersion"]
    assert pattern.startswith("!/") and pattern.endswith("/")
    zero_major = re.compile(pattern[2:-1])  # Renovate negates "!/re/"; same syntax in re
    for excluded in ("0", "0.2.3", "00.2.3", "v0.2.3", "V0.2.3", "v00.1"):
        assert zero_major.search(excluded), excluded
    for included in ("1.2.3", "v1.2.3", "01.2.3", "10.0.1", "v10.0.1"):
        assert not zero_major.search(included), included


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


def test_loader_keeps_unicode_line_separator_inside_strings() -> None:
    text = '{\n  "a": "x\u2028y"\n}\n'
    assert load_json5_subset(text) == {"a": "x\u2028y"}


def test_extends_is_the_reviewed_allowlist() -> None:
    assert CFG["extends"] == REVIEWED_EXTENDS


def _extends_paths(node: object, path: str = "") -> list[str]:
    """Every path holding an `extends` key, at any depth."""
    found: list[str] = []
    if isinstance(node, dict):
        for key, value in node.items():
            here = f"{path}.{key}" if path else key
            if key == "extends":
                found.append(here)
            found.extend(_extends_paths(value, here))
    elif isinstance(node, list):
        for index, value in enumerate(node):
            found.extend(_extends_paths(value, f"{path}[{index}]"))
    return found


def test_extends_only_at_the_root() -> None:
    assert _extends_paths(CFG) == ["extends"]


def test_extends_walk_finds_nested_keys() -> None:
    sample = {"extends": [], "digest": {"extends": []}, "packageRules": [{"extends": []}]}
    assert _extends_paths(sample) == ["extends", "digest.extends", "packageRules[0].extends"]
