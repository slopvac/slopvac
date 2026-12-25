"""The token-cover fixture derives from the converted core rules.

`crates/slopvac-plugin-loader/core/categories` holds the converted core rules, and
`crates/slopvac-rules/tests/fixtures` holds the recorded spans (`pattern-parity.json`) and
the token cover. The 2.x generator that recorded the spans is gone; to record them again,
check out the `slopvac-2x-oracle-final` tag (see `crates/slopvac-rules/tests/fixtures/README.md`).
"""

from __future__ import annotations

from pathlib import Path

SCRIPT = (
    Path(__file__).resolve().parents[2]
    / "crates/slopvac-rules/tests/fixtures/generate.py"
)


COVER_SCRIPT = SCRIPT.with_name("derive_token_cover.py")


def test_a_token_that_only_full_case_folding_matches_gets_a_probe(tmp_path) -> None:
    """PCRE2's caseless match does not equate `ß` and `ss`, so `seamleß` needs its own probe."""
    import importlib.util
    import json
    import shutil

    spec = importlib.util.spec_from_file_location("token_cover_under_test", COVER_SCRIPT)
    assert spec is not None and spec.loader is not None
    module = importlib.util.module_from_spec(spec)
    spec.loader.exec_module(module)
    categories = tmp_path / "categories"
    shutil.copytree(module.CORE, categories)
    orwell = categories / "orwell.json"
    data = json.loads(orwell.read_text(encoding="utf-8"))
    rule = next(r for r in data["rules"] if r["id"] == "unsupported-evaluative")
    assert "seamless" in rule["match"]["tokens"]
    rule["match"]["tokens"].append("seamleß")
    orwell.write_text(json.dumps(data), encoding="utf-8")
    module.CORE = categories

    cover, _, declared = module.derive()
    committed = json.loads(module.OUT.read_text(encoding="utf-8"))["texts"]

    assert ("orwell.unsupported-evaluative", "seamleß", False) in declared
    assert "Probe: seamleß." in cover
    assert module.uncovered_tokens(committed, declared) == [
        "orwell.unsupported-evaluative: 'seamleß'"
    ]


def _cover_module():
    import importlib.util

    spec = importlib.util.spec_from_file_location("token_cover_marks", COVER_SCRIPT)
    assert spec is not None and spec.loader is not None
    module = importlib.util.module_from_spec(spec)
    spec.loader.exec_module(module)
    return module


def test_the_cover_keeps_every_text_with_a_combining_mark_after_a_letter() -> None:
    """No rule pair needs the Devanagari probe any more, and it stays in the PR-tier cover."""
    cover, _, _ = _cover_module().derive()
    assert "Please leverage\u0903 this, then leverage this." in cover


DOTTED_I = "Sp\u0130n up a repl\u0130ca before you m\u0130grate."


