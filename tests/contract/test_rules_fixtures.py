"""The parity corpus recorder and the token-cover fixture.

`crates/slopvac-plugin-loader/core/categories` holds the core rules, and
`crates/slopvac-rules/tests/fixtures` holds the parity corpus (`pattern-parity.json`), its
recorder (`record_parity.py`) and the token cover. The recorder takes its spans from the
shipped matcher through the `record-parity` example; `scripts/generated.py` runs its
`--check`. These tests cover the parts that need no cargo build.
"""

from __future__ import annotations

import fcntl
import importlib.util
import os
import resource
import sys
from pathlib import Path

import pytest

GENERATED = Path(__file__).resolve().parents[2] / "scripts/generated.py"
SCRIPT = (
    Path(__file__).resolve().parents[2]
    / "crates/slopvac-rules/tests/fixtures/record_parity.py"
)


COVER_SCRIPT = SCRIPT.with_name("derive_token_cover.py")


def test_a_token_that_only_full_case_folding_matches_gets_a_probe(tmp_path) -> None:
    """PCRE2's caseless match does not equate `ß` and `ss`, so `effortleß` needs its own probe."""
    import importlib.util
    import json
    import shutil

    spec = importlib.util.spec_from_file_location("token_cover_under_test", COVER_SCRIPT)
    assert spec is not None and spec.loader is not None
    module = importlib.util.module_from_spec(spec)
    spec.loader.exec_module(module)
    categories = tmp_path / "categories"
    shutil.copytree(module.CORE, categories)
    discipline = categories / "prose-discipline.json"
    data = json.loads(discipline.read_text(encoding="utf-8"))
    rule = next(r for r in data["rules"] if r["id"] == "marketing-lexicon")
    assert "effortless" in rule["match"]["tokens"]
    rule["match"]["tokens"].append("effortleß")
    discipline.write_text(json.dumps(data), encoding="utf-8")
    module.CORE = categories

    cover, _, declared = module.derive()
    committed = json.loads(module.OUT.read_text(encoding="utf-8"))["texts"]

    assert ("prose-discipline.marketing-lexicon", "effortleß", False) in declared
    assert "Probe: effortleß." in cover
    assert module.uncovered_tokens(committed, declared) == [
        "prose-discipline.marketing-lexicon: 'effortleß'"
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


def _stored_corpus(tmp_path, monkeypatch, spans=None):
    """A recorder module with stubbed sources and matcher, and a corpus file for it."""
    import json

    module = _recorder_module()
    monkeypatch.setattr(module, "build_corpus", lambda rules: ["new"])
    monkeypatch.setattr(module, "record_spans", lambda texts: {"r.x": {}})
    out = tmp_path / "pattern-parity.json"
    out.write_text(
        json.dumps({"texts": ["stored"], "spans": spans or {"r.x": {}}}),
        encoding="utf-8",
    )
    return module, out


def test_refresh_refuses_to_overwrite_a_corpus_that_changed_while_it_ran(
    tmp_path, monkeypatch
) -> None:
    module, out = _stored_corpus(tmp_path, monkeypatch)
    edited = b'{"texts": ["stored", "edited"], "spans": {}}'

    def record(texts):
        out.write_bytes(edited)
        return {}

    monkeypatch.setattr(module, "record_spans", record)
    with pytest.raises(SystemExit, match="changed while"):
        module.main(["--refresh", "--out", str(out)])
    assert out.read_bytes() == edited
    assert list(tmp_path.iterdir()) == [out]


def test_a_write_that_fails_part_way_leaves_the_corpus_intact(
    tmp_path, monkeypatch
) -> None:
    module, out = _stored_corpus(tmp_path, monkeypatch)
    before = out.read_bytes()
    limits = resource.getrlimit(resource.RLIMIT_FSIZE)
    resource.setrlimit(resource.RLIMIT_FSIZE, (16, limits[1]))
    try:
        with pytest.raises(OSError):
            module.main(["--refresh", "--out", str(out)])
    finally:
        resource.setrlimit(resource.RLIMIT_FSIZE, limits)
    assert out.read_bytes() == before
    assert list(tmp_path.iterdir()) == [out]


def test_a_recorder_holds_the_directory_lock_while_it_records(
    tmp_path, monkeypatch
) -> None:
    module, out = _stored_corpus(tmp_path, monkeypatch)
    blocked = []

    def record(texts):
        other = os.open(tmp_path, os.O_RDONLY)
        try:
            fcntl.flock(other, fcntl.LOCK_EX | fcntl.LOCK_NB)
        except BlockingIOError:
            blocked.append(True)
        finally:
            os.close(other)
        return {}

    monkeypatch.setattr(module, "record_spans", record)
    out.chmod(0o640)
    assert module.main(["--refresh", "--out", str(out)]) == 0
    assert blocked == [True]
    assert out.stat().st_mode & 0o777 == 0o640


def test_a_recorder_does_not_write_through_a_symbolic_link(
    tmp_path, monkeypatch
) -> None:
    module, out = _stored_corpus(tmp_path, monkeypatch)
    before = out.read_bytes()
    link = tmp_path / "link.json"
    link.symlink_to(out)
    with pytest.raises(SystemExit, match="symbolic link"):
        module.main(["--refresh", "--out", str(link)])
    assert link.is_symlink()
    assert out.read_bytes() == before


def test_check_fails_on_an_empty_corpus_before_it_records(
    tmp_path, monkeypatch
) -> None:
    module, out = _stored_corpus(tmp_path, monkeypatch)
    out.write_text('{"texts": [], "spans": {"r.x": {}}}', encoding="utf-8")
    recorded = []
    monkeypatch.setattr(
        module, "record_spans", lambda texts: recorded.append(texts) or {"r.x": {}}
    )
    with pytest.raises(SystemExit, match="holds no texts"):
        module.main(["--check", "--out", str(out)])
    assert recorded == []


def test_check_reads_the_out_file_instead_of_the_committed_corpus(
    tmp_path, monkeypatch, capsys
) -> None:
    module, stale = _stored_corpus(
        tmp_path, monkeypatch, spans={"r.x": {"0": [[0, 1]]}}
    )
    clean = tmp_path / "committed.json"
    clean.write_text('{"texts": ["stored"], "spans": {"r.x": {}}}', encoding="utf-8")
    monkeypatch.setattr(module, "PARITY", clean)
    assert module.main(["--check"]) == 0
    assert module.main(["--check", "--out", str(stale)]) == 1
    assert f"--refresh --out {stale} " in capsys.readouterr().err


@pytest.mark.parametrize(
    "span", [[False, True], [0.0, 1.0], [1, 0], [-1, 1], [0, 7], [0], [0, 1, 2]]
)
def test_check_rejects_a_malformed_stored_span(tmp_path, monkeypatch, span) -> None:
    """`[false, true] == [0, 1]` in Python, so the comparison alone would pass it."""
    module, out = _stored_corpus(tmp_path, monkeypatch, spans={"r.x": {"0": [span]}})
    monkeypatch.setattr(module, "record_spans", lambda texts: {"r.x": {"0": [[0, 1]]}})
    with pytest.raises(SystemExit, match="malformed span"):
        module.main(["--check", "--out", str(out)])


def test_the_parity_corpus_is_recorded_after_the_generators_it_reads() -> None:
    """The matcher compiles the Unicode tables, and a generator writes a prose seed."""
    spec = importlib.util.spec_from_file_location("generated_under_test", GENERATED)
    assert spec is not None and spec.loader is not None
    generated = importlib.util.module_from_spec(spec)
    sys.modules[spec.name] = generated  # `dataclass` looks its module up there.
    spec.loader.exec_module(generated)

    seeds = set(_recorder_module().PROSE_SOURCES)
    producers = {e.name for e in generated.ENTRIES if seeds & set(e.outputs)}
    producers.add("text-unicode-tables")
    order = [[e.name for e in layer] for layer in generated.layers(list(generated.ENTRIES))]
    position = {name: i for i, layer in enumerate(order) for name in layer}
    assert "schemas" in producers
    assert all(position[p] < position["parity-corpus"] for p in producers), order


def test_the_rule_change_steps_leave_snapshot_changes_pending_for_review() -> None:
    """`docs/engineering.md`: review insta snapshots and never auto-accept them."""
    readme = (SCRIPT.parent / "README.md").read_text(encoding="utf-8")
    assert "INSTA_UPDATE=always" not in readme
    assert "INSTA_UPDATE=new cargo nextest" in readme
    assert "cargo insta review" in readme
