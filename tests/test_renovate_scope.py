"""Pins which Renovate updates automerge.

Scope (lead ruling 2026-12-11): patch updates (nonzero major only) and vulnerability alerts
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
PATCH_PATTERN = AUTOMERGE_RULES[0]["matchCurrentVersion"]


def test_loader_drops_comment_lines_only() -> None:
    text = '// head\n{\n  // note\n  "a": "//keep"\n}\n'
    assert load_json5_subset(text) == {"a": "//keep"}


def test_platform_automerge_is_on_and_default_stays_manual() -> None:
    assert CFG["platformAutomerge"] is True
    assert CFG["automergeType"] == "pr"
    assert CFG["automerge"] is False


def test_only_one_patch_rule_automerges() -> None:
    assert len(AUTOMERGE_RULES) == 1
    (rule,) = AUTOMERGE_RULES
    assert rule["matchUpdateTypes"] == ["patch"]
    assert PATCH_PATTERN.startswith("/") and PATCH_PATTERN.endswith("/")


# Fail closed: only an explicit nonzero major matches. Renovate uses the same regex syntax.
@pytest.mark.parametrize(
    ("version", "automerges"),
    [
        ("0", False),
        ("0.2.3", False),
        ("v0.2.3", False),
        ("V0.2.3", False),
        ("00.2.3", False),
        ("v00.1", False),
        ("0-rc.1", False),
        ("0+build", False),
        ("1.2.3", True),
        ("v1.2.3", True),
        ("V1.2.3", True),
        ("01.2.3", True),
        ("10.0.1", True),
        ("v10.0.1", True),
        ("1-rc.1", True),
    ],
)
def test_patch_rule_version_match(version: str, automerges: bool) -> None:
    assert bool(re.search(PATCH_PATTERN[1:-1], version)) is automerges


def test_vulnerability_alerts_automerge() -> None:
    assert CFG["vulnerabilityAlerts"]["enabled"] is True
    assert CFG["vulnerabilityAlerts"]["automerge"] is True


def _automerge_paths(node: object, path: str = "") -> list[str]:
    """Paths of every `automerge: true`, at any depth."""
    found: list[str] = []
    if isinstance(node, dict):
        for key, value in node.items():
            here = f"{path}.{key}" if path else key
            if key == "automerge" and value is True:
                found.append(here)
            found.extend(_automerge_paths(value, here))
    elif isinstance(node, list):
        for index, value in enumerate(node):
            found.extend(_automerge_paths(value, f"{path}[{index}]"))
    return found


def test_automerge_true_only_at_the_two_allowed_paths() -> None:
    patch_index = CFG["packageRules"].index(AUTOMERGE_RULES[0])
    assert sorted(_automerge_paths(CFG)) == sorted(
        [f"packageRules[{patch_index}].automerge", "vulnerabilityAlerts.automerge"]
    )


def test_automerge_walk_finds_nested_keys() -> None:
    sample = {"npm": {"minor": {"automerge": True}}, "rules": [{"automerge": True}]}
    assert _automerge_paths(sample) == ["npm.minor.automerge", "rules[0].automerge"]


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
    assert _extends_paths(sample) == [
        "extends",
        "digest.extends",
        "packageRules[0].extends",
    ]


def _group_of(manager: str, package: str, update_type: str) -> str | None:
    """The group Renovate picks: the last matching rule that sets one wins."""
    group = None
    for rule in CFG["packageRules"]:
        if "groupName" not in rule:
            continue
        if "matchManagers" in rule and manager not in rule["matchManagers"]:
            continue
        if "matchPackageNames" in rule and package not in rule["matchPackageNames"]:
            continue
        if "matchUpdateTypes" in rule and update_type not in rule["matchUpdateTypes"]:
            continue
        group = rule["groupName"]
    return group


@pytest.mark.parametrize("update_type", ["minor", "patch", "digest", "pin", "pinDigest"])
@pytest.mark.parametrize(
    ("manager", "package"),
    [("github-actions", "mcr.microsoft.com/playwright"), ("npm", "playwright")],
)
def test_the_playwright_image_and_npm_pin_keep_their_group(
    manager: str, package: str, update_type: str
) -> None:
    assert _group_of(manager, package, update_type) == "playwright"
