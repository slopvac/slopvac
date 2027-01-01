"""scripts/third_party_notices.py refuses notices that would name no copyright holder."""

from __future__ import annotations

import importlib.util
from pathlib import Path

import pytest

ROOT = Path(__file__).resolve().parents[1]
SPEC = importlib.util.spec_from_file_location(
    "third_party_notices", ROOT / "scripts" / "third_party_notices.py"
)
assert SPEC is not None and SPEC.loader is not None
notices = importlib.util.module_from_spec(SPEC)
SPEC.loader.exec_module(notices)

TEMPLATE = {"id": "MIT", "text": "Copyright (c) <year> <copyright holders>\n"}


def test_a_licence_template_for_a_crate_without_its_upstream_file_is_refused():
    with pytest.raises(SystemExit, match="example got the MIT template"):
        notices.own_text(TEMPLATE, {"name": "example"})


def test_a_crate_that_publishes_no_licence_file_gets_its_upstream_one():
    assert "Ayman Nadeem" in notices.own_text(TEMPLATE, {"name": "tree-sitter-java"})
