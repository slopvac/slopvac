"""Pins the repository's own Renovate overrides.

The shared ci-workflows preset (`github>sjors-agentic/ci-workflows//renovate/default`) owns the
schedule, the labels and the automerge policy: stable minor and patch updates, digest and
pin updates, lock file maintenance and vulnerability fixes automerge once the required
checks pass, and majors and 0.x minors wait for dashboard approval. This file pins what
this repository adds: merge-queue automerge, the Playwright group, the TOML parser hold and
the Cargo lock file hold. It also fails if the repository starts to automerge on its own.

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


# The reviewed preset. Adding another fails the test so that its automerge effect is reviewed.
REVIEWED_EXTENDS = ["github>sjors-agentic/ci-workflows//renovate/default"]
STABLE = "!/^[^0-9]*0(\\.|$)/"  # the shared preset's test for a version at 1.0 or later

CFG = load_json5_subset(CONFIG.read_text())
RULES = CFG["packageRules"]


def test_loader_drops_comment_lines_only() -> None:
    text = '// head\n{\n  // note\n  "a": "//keep"\n}\n'
    assert load_json5_subset(text) == {"a": "//keep"}


def test_platform_automerge_is_on_for_the_merge_queue() -> None:
    assert CFG["platformAutomerge"] is True
    assert "automerge" not in CFG  # the shared preset sets the automerge policy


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


def test_this_repository_never_opts_into_automerge_itself() -> None:
    assert _automerge_paths(CFG) == []


def test_vulnerability_alert_policy_is_inherited_from_the_preset() -> None:
    # Owner order: security fixes automerge. A local override could switch that off.
    assert "vulnerabilityAlerts" not in CFG


def _held(rule: dict) -> bool:
    return rule.get("automerge") is False


def test_the_toml_parser_crates_never_automerge_and_stay_out_of_groups() -> None:
    (rule,) = [r for r in RULES if "toml_parser" in r.get("matchPackageNames", [])]
    assert rule["matchManagers"] == ["cargo"]
    assert rule["matchPackageNames"] == ["toml", "toml_edit", "toml_parser"]
    assert _held(rule)
    assert rule["groupName"] is None


def test_cargo_lock_file_maintenance_is_manual_on_its_own_branch() -> None:
    (rule,) = [r for r in RULES if r.get("matchUpdateTypes") == ["lockFileMaintenance"]]
    assert rule["matchManagers"] == ["cargo"]
    assert _held(rule)
    assert rule["branchTopic"] == "lock-file-maintenance-cargo"


def test_every_automerge_hold_is_one_of_the_two_rules_above() -> None:
    assert [
        r.get("matchPackageNames") or r["matchUpdateTypes"] for r in RULES if _held(r)
    ] == [
        ["toml", "toml_edit", "toml_parser"],
        ["lockFileMaintenance"],
    ]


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


def test_the_playwright_image_and_npm_pin_share_a_group_for_stable_non_alert_updates() -> (
    None
):
    (rule,) = [r for r in RULES if r.get("groupName") == "playwright"]
    assert rule["matchPackageNames"] == ["playwright", "mcr.microsoft.com/playwright"]
    assert rule["matchCurrentVersion"] == STABLE
    assert rule["matchJsonata"] == ["$not(isVulnerabilityAlert = true)"]
    # No manager or update-type restriction: the npm pin and the workflow image (github-actions) both match.
    assert "matchManagers" not in rule
    assert "matchUpdateTypes" not in rule


def test_no_other_local_rule_regroups_and_overrides_the_playwright_group() -> None:
    # Later rules win. Any other local groupName could move the npm pin off the image's branch,
    # so the only local rules that set one are the Playwright group and the TOML ungroup.
    assert [r["groupName"] for r in RULES if "groupName" in r] == ["playwright", None]


@pytest.mark.parametrize(
    ("version", "grouped"),
    [("1.50.0", True), ("v1.50.0", True), ("0.4.0", False), ("^0.4.0", False)],
)
def test_the_playwright_group_excludes_zero_x(version: str, grouped: bool) -> None:
    # Renovate's "!/re/" form matches a version that does NOT match re.
    assert (re.search(STABLE[2:-1], version) is None) is grouped


def test_no_rule_sets_labels() -> None:
    assert all("labels" not in r and "addLabels" not in r for r in RULES)
