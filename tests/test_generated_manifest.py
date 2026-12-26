"""The generated-file manifest names only files that exist.

`scripts/generated.py` runs every entry's command and compares its outputs. An entry whose
script or outputs were deleted fails only when its group runs, and the `pre-release-once`
group runs by hand or in the pre-3.0 workflow, so a stale entry can sit unnoticed. This test
reads every entry, in every group, and checks each repository path it names.
"""

from __future__ import annotations

import importlib.util
import sys
from pathlib import Path

import pytest

ROOT = Path(__file__).resolve().parents[1]
_spec = importlib.util.spec_from_file_location("generated", ROOT / "scripts" / "generated.py")
assert _spec and _spec.loader
generated = importlib.util.module_from_spec(_spec)
# A dataclass looks its module up in sys.modules.
sys.modules[_spec.name] = generated
_spec.loader.exec_module(generated)

SCRIPT_SUFFIXES = (".py", ".sh", ".ts", ".mjs", ".js")


def _missing(pattern: str) -> bool:
    if any(ch in pattern for ch in "*?["):
        return not any(ROOT.glob(pattern))
    return not (ROOT / pattern).exists()


@pytest.mark.parametrize("entry", generated.ENTRIES, ids=lambda e: e.name)
def test_entry_names_existing_paths(entry) -> None:
    scripts = [arg for arg in entry.command if arg.endswith(SCRIPT_SUFFIXES) and "/" in arg]
    missing = {
        "scripts": [s for s in scripts if _missing(s)],
        "inputs": [p for p in entry.inputs if _missing(p)],
        "outputs": [p for p in entry.outputs if _missing(p)],
    }
    assert missing == {"scripts": [], "inputs": [], "outputs": []}


def test_both_groups_are_covered() -> None:
    groups = {entry.group for entry in generated.ENTRIES}
    assert groups == {generated.RECURRING, generated.PRE_RELEASE_ONCE}
