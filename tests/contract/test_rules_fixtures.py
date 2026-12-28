"""The parity corpus recorder and the token-cover fixture.

`crates/slopvac-plugin-loader/core/categories` holds the core rules, and
`crates/slopvac-rules/tests/fixtures` holds the parity corpus (`pattern-parity.json`), its
recorder (`record_parity.py`) and the token cover. The recorder takes its spans from the
shipped matcher through the `record-parity` example; `scripts/generated.py` runs its
`--check`. These tests cover the parts that need no cargo build.
"""

from __future__ import annotations

from pathlib import Path

SCRIPT = (
    Path(__file__).resolve().parents[2]
    / "crates/slopvac-rules/tests/fixtures/record_parity.py"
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


def test_the_corpus_and_the_cover_keep_the_dotted_i_phrasal_verb_text() -> None:
    """PCRE2 does not fold U+0130 onto `i` (``divergences.md``), so the shipped matcher finds no
    span in this text, where Python's `regex` found both phrasal-verb rules; the corpus and the
    cover keep it, so a matcher that starts to fold it changes the record."""
    import json

    parity = json.loads(
        (SCRIPT.parent / "pattern-parity.json").read_text(encoding="utf-8")
    )
    (index,) = [i for i, t in enumerate(parity["texts"]) if t == DOTTED_I]
    assert [rule for rule, hits in parity["spans"].items() if str(index) in hits] == []
    cover, _, _ = _cover_module().derive()
    assert DOTTED_I in cover


def _recorder_module():
    import importlib.util

    spec = importlib.util.spec_from_file_location("record_parity_under_test", SCRIPT)
    assert spec is not None and spec.loader is not None
    module = importlib.util.module_from_spec(spec)
    spec.loader.exec_module(module)
    return module


def test_merge_corpus_keeps_every_stored_text_in_order_and_appends_new_ones() -> None:
    merge = _recorder_module().merge_corpus
    assert merge(["b", "a", "stale"], ["a", "new", "b", "new"]) == [
        "b",
        "a",
        "stale",
        "new",
    ]


def test_the_corpus_takes_the_examples_of_lexical_rules_only(tmp_path) -> None:
    import json

    category = {
        "id": "demo",
        "rules": [
            {
                "id": "b",
                "match": {"kind": "pattern"},
                "examples": [{"bad": "B bad", "good": "B ok"}],
            },
            {"id": "a", "match": {"kind": "tokens"}, "examples": [{"bad": "A bad"}]},
            {"id": "c", "match": {"kind": "structure"}, "examples": [{"bad": "C bad"}]},
        ],
    }
    (tmp_path / "demo.json").write_text(json.dumps(category), encoding="utf-8")
    module = _recorder_module()
    texts = module.build_corpus(module.lexical_examples(tmp_path), prose=False)
    assert texts[:3] == ["A bad", "B bad", "B ok"]
    assert "C bad" not in texts
    assert "A BAD" in texts  # the `upper` transform of the first bad example


def test_refresh_keeps_the_stored_texts_and_appends_the_rebuilt_ones(
    tmp_path, monkeypatch
) -> None:
    import json

    module = _recorder_module()
    monkeypatch.setattr(module, "build_corpus", lambda rules: ["new", "stored"])
    monkeypatch.setattr(module, "record_spans", lambda texts: {"r.x": {"0": [[0, 1]]}})
    out = tmp_path / "pattern-parity.json"
    out.write_text(
        json.dumps({"texts": ["stored", "kept"], "spans": {}}), encoding="utf-8"
    )
    assert module.main(["--refresh", "--out", str(out)]) == 0
    written = json.loads(out.read_text(encoding="utf-8"))
    assert written == {
        "texts": ["stored", "kept", "new"],
        "spans": {"r.x": {"0": [[0, 1]]}},
    }


def test_check_fails_on_moved_spans_and_reads_no_prose(tmp_path, monkeypatch) -> None:
    import json

    module = _recorder_module()
    monkeypatch.setattr(module, "ROOT", tmp_path)
    parity = tmp_path / "pattern-parity.json"
    parity.write_text(
        json.dumps({"texts": ["t"], "spans": {"r.x": {"0": [[0, 1]]}}}), encoding="utf-8"
    )
    monkeypatch.setattr(module, "PARITY", parity)
    monkeypatch.setattr(module, "record_spans", lambda texts: {"r.x": {"0": [[0, 1]]}})
    assert module.main(["--refresh", "--check"]) == 0
    monkeypatch.setattr(module, "record_spans", lambda texts: {"r.x": {}})
    assert module.main(["--check"]) == 1
