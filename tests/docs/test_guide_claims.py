"""Guides that state a fact about the tree: the fact must hold for the tree they describe."""

from __future__ import annotations

import re
import tomllib
from pathlib import Path

ROOT = Path(__file__).resolve().parents[2]


def _conformance_filter() -> re.Pattern[str]:
    config = tomllib.loads((ROOT / "scripts" / "release-gate.toml").read_text(encoding="utf-8"))
    (run,) = [c["run"] for c in config["command"] if c["id"] == "conformance"]
    found = re.fullmatch(r"test\(/(.+)/\)", run[-1])
    assert found, run[-1]
    return re.compile(found[1])


def test_the_testing_guide_names_each_test_name_form_the_conformance_gate_selects() -> None:
    selects = _conformance_filter()
    forms = {"`conformance::`": "conformance::case", "`<file module>::conformance::`": "lint_fix::conformance::case"}
    assert {form: bool(selects.match(name)) for form, name in forms.items()} == dict.fromkeys(forms, True)
    text = (ROOT / "docs" / "testing-rust.md").read_text(encoding="utf-8")
    (rule,) = [line for line in text.splitlines() if line.startswith("The release gate runs every test")]
    assert [form for form in forms if form not in rule] == []


def test_an_approved_departure_that_cites_a_mod_support_declaration_names_a_file_that_has_one() -> None:
    rows = (ROOT / "docs" / "engineering.md").read_text(encoding="utf-8").splitlines()
    cited = [
        (path, (ROOT / path).read_text(encoding="utf-8"))
        for row in rows
        if row.startswith("| ") and "declares `mod support;`" in row
        for path in re.findall(r"`(crates/[^`]+\.rs)`", row)
    ]
    assert [path for path, source in cited if not re.search(r"^mod support;", source, re.M)] == []
