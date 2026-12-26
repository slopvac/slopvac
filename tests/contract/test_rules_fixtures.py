"""The token-cover fixture derives from the converted core rules.

`crates/slopvac-plugin-loader/core/categories` holds the converted core rules, and
`crates/slopvac-rules/tests/fixtures` holds the recorded spans (`pattern-parity.json`) and
the token cover. The 2.x generator that recorded the spans is gone; to record them again,
check out the 2.x oracle commit `f95e45165649e29dd876e60520425b60b53c73b4` (tag alias `slopvac-2x-oracle-final`; see
`tests/golden/v3/README.md`).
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


def test_the_corpus_and_the_cover_keep_the_dotted_i_phrasal_verb_at_the_start() -> None:
    """U+0130 folds differently across engines (``divergences.md``), and this text is the only
    one in which both phrasal-verb rules match a dotted-I span at the start of the sentence."""
    import json

    parity = json.loads((SCRIPT.parent / "pattern-parity.json").read_text(encoding="utf-8"))
    (index,) = [i for i, t in enumerate(parity["texts"]) if t == DOTTED_I]
    spans = {
        rule: hits[str(index)] for rule, hits in parity["spans"].items() if str(index) in hits
    }
    assert spans == {
        "prose-discipline.phrasal-verb": [[0, 7]],
        "ste-practices.phrasal-verb": [[0, 7]],
    }
    assert DOTTED_I[0:7] == "Sp\u0130n up"
    cover, _, _ = _cover_module().derive()
    assert DOTTED_I in cover
