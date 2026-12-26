"""Fail when the slopvac-rules fixtures drift from the Python reference.

`crates/slopvac-plugin-loader/core/categories` holds the converted core rules, and
`crates/slopvac-rules/tests/fixtures` holds the
spans Python's `regex` module finds in a frozen corpus (`pattern-parity.json`). If a 2.x rule
or `engine.rule_pattern` changes, this test fails until the fixtures are regenerated, and the
Rust parity test then tells whether the PCRE2 matcher still agrees.
"""

from __future__ import annotations

import subprocess
import sys
from pathlib import Path

import pytest

SCRIPT = (
    Path(__file__).resolve().parents[2]
    / "crates/slopvac-rules/tests/fixtures/generate.py"
)


_RUNNER = """
import importlib.util, sys
from pathlib import Path
spec = importlib.util.spec_from_file_location("generate_under_test", sys.argv[1])
module = importlib.util.module_from_spec(spec)
spec.loader.exec_module(module)
sandbox = Path(sys.argv[2])
module.CORE = sandbox / "default-categories"
module.PARITY = sandbox / "default-parity.json"
sys.argv = ["generate.py", *sys.argv[3:]]
module.main()
"""


def _run_generator(sandbox, *args, cwd=None):
    """Run generate.py with both default output paths redirected into ``sandbox``."""
    return subprocess.run(
        [sys.executable, "-c", _RUNNER, str(SCRIPT), str(sandbox), *args],
        capture_output=True,
        text=True,
        check=False,
        cwd=cwd,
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


def _generate_module():
    import importlib.util

    spec = importlib.util.spec_from_file_location("rules_fixtures_generate", SCRIPT)
    assert spec is not None and spec.loader is not None
    module = importlib.util.module_from_spec(spec)
    spec.loader.exec_module(module)
    return module


@pytest.mark.pre30_2x  # generate.py imports the 2.x package
def test_merge_corpus_keeps_every_stored_text_in_order_and_appends_new_ones() -> None:
    merge = _generate_module().merge_corpus
    stored = ["b", "a", "stale"]
    built = ["a", "new", "b", "new"]
    assert merge(stored, built) == ["b", "a", "stale", "new"]


@pytest.mark.pre30_2x  # generate.py imports the 2.x package
def test_refresh_keeps_a_stored_corpus_and_appends_the_new_rule_examples(tmp_path) -> None:
    import json

    stored = ["a stored text that no source produces", "another stored text"]
    (tmp_path / "pattern-parity.json").write_text(
        json.dumps({"regex": "0", "unicode": "0", "texts": stored, "spans": {}, "inert": {}}),
        encoding="utf-8",
    )
    result = _run_generator(tmp_path, "--refresh", "--out", str(tmp_path))
    assert result.returncode == 0, result.stderr or result.stdout
    texts = json.loads((tmp_path / "pattern-parity.json").read_text(encoding="utf-8"))[
        "texts"
    ]
    assert texts[:2] == stored
    assert len(texts) > 2
    assert len(texts) == len(set(texts))


@pytest.mark.pre30_2x  # generate.py imports the 2.x package
def test_refresh_seeds_the_corpus_with_the_stored_and_the_rebuilt_texts(tmp_path) -> None:
    import json

    module = _generate_module()
    rebuilt = module.build_corpus(module.lexical_rules())
    stored = ["a stored text that no source produces", rebuilt[0]]
    (tmp_path / "pattern-parity.json").write_text(
        json.dumps({"regex": "0", "unicode": "0", "texts": stored, "spans": {}, "inert": {}}),
        encoding="utf-8",
    )
    result = _run_generator(tmp_path, "--refresh", "--out", str(tmp_path))
    assert result.returncode == 0, result.stderr or result.stdout
    texts = json.loads((tmp_path / "pattern-parity.json").read_text(encoding="utf-8"))[
        "texts"
    ]
    assert texts[:2] == stored
    assert set(rebuilt) <= set(texts)


@pytest.mark.pre30_2x  # generate.py imports the 2.x package
def test_refresh_appends_repository_prose_missing_from_the_stored_corpus(tmp_path) -> None:
    import json

    module = _generate_module()
    rules = module.lexical_rules()
    without_prose = set(module.build_corpus(rules, prose=False))
    prose_only = [t for t in module.build_corpus(rules) if t not in without_prose]
    assert prose_only, "the repository prose adds texts beyond the rule examples"
    stored = ["a stored text that no source produces"]
    (tmp_path / "pattern-parity.json").write_text(
        json.dumps({"regex": "0", "unicode": "0", "texts": stored, "spans": {}, "inert": {}}),
        encoding="utf-8",
    )
    result = _run_generator(tmp_path, "--refresh", "--out", str(tmp_path))
    assert result.returncode == 0, result.stderr or result.stdout
    texts = json.loads((tmp_path / "pattern-parity.json").read_text(encoding="utf-8"))[
        "texts"
    ]
    assert prose_only[0] in texts
    assert set(prose_only) <= set(texts)


@pytest.mark.pre30_2x  # generate.py imports the 2.x package
def test_output_paths_default_to_the_shipped_files_and_out_moves_both(tmp_path) -> None:
    module = _generate_module()
    assert module.output_paths(None) == (module.CORE, module.PARITY)
    assert module.output_paths(tmp_path) == (
        tmp_path / "categories",
        tmp_path / "pattern-parity.json",
    )


@pytest.mark.pre30_2x  # generate.py imports the 2.x package
def test_a_bare_out_is_a_usage_error_not_a_traceback(tmp_path) -> None:
    result = _run_generator(tmp_path, "--out")
    assert result.returncode == 2
    assert "--out: expected one argument" in result.stderr
    assert "Traceback" not in result.stderr


@pytest.mark.pre30_2x  # generate.py imports the 2.x package
def test_a_repeated_out_is_a_usage_error_and_writes_nothing(tmp_path) -> None:
    first, second = tmp_path / "sandbox", tmp_path / "existing"
    first.mkdir()
    (second / "categories").mkdir(parents=True)
    keep = second / "categories" / "keep.json"
    keep.write_text("{}", encoding="utf-8")
    result = _run_generator(tmp_path, "--out", str(first), "--out", str(second))
    assert result.returncode == 2
    assert "--out" in result.stderr
    assert "Traceback" not in result.stderr
    assert list(first.iterdir()) == []
    assert keep.read_text(encoding="utf-8") == "{}"


@pytest.mark.pre30_2x  # generate.py imports the 2.x package
def test_an_empty_out_is_a_usage_error_and_writes_nothing(tmp_path) -> None:
    (tmp_path / "categories").mkdir()
    keep = tmp_path / "categories" / "keep.json"
    keep.write_text("{}", encoding="utf-8")
    result = _run_generator(tmp_path / "sandbox", "--out=", cwd=tmp_path)
    assert result.returncode == 2
    assert "--out" in result.stderr
    assert "Traceback" not in result.stderr
    assert keep.read_text(encoding="utf-8") == "{}"


@pytest.mark.pre30_2x  # generate.py imports the 2.x package
def test_out_equals_form_selects_a_directory_that_starts_with_a_dash(tmp_path) -> None:
    import json

    (tmp_path / "-fixtures").mkdir()
    (tmp_path / "-fixtures" / "pattern-parity.json").write_text(
        json.dumps({"texts": ["stored"]}), encoding="utf-8"
    )
    result = _run_generator(tmp_path, "--refresh", "--out=-fixtures", cwd=tmp_path)
    assert result.returncode == 0, result.stderr or result.stdout
    assert (tmp_path / "-fixtures" / "categories").is_dir()
    texts = json.loads((tmp_path / "-fixtures" / "pattern-parity.json").read_text())
    assert texts["texts"][0] == "stored"


def _run_check(module, monkeypatch, parity) -> None:
    monkeypatch.setattr(module, "PARITY", parity)
    monkeypatch.setattr(module.sys, "argv", ["generate.py", "--check"])
    module.main()


def test_check_does_not_read_the_docs_that_seeded_the_corpus(tmp_path, monkeypatch) -> None:
    """Run the real parser over a tree with none of the seed docs: --check must not open them."""
    module = _generate_module()
    monkeypatch.setattr(module, "ROOT", tmp_path)
    assert not any((tmp_path / name).exists() for name in module.PROSE_SOURCES)
    with pytest.raises(FileNotFoundError):
        module.paragraphs(tmp_path / module.PROSE_SOURCES[0])
    _run_check(module, monkeypatch, module.PARITY)
