"""Offline tests for twin parents, outline kinds and the twin invocation ceiling.

No network and no model: the provider is a `python -c` command written here.
"""

from __future__ import annotations

import copy
import hashlib
import json
import re
import shlex
import sys
from collections import Counter

import pytest

from evals import build_derived, twins
from evals import corpuslib as lib
from evals.textops import outline_for, prose_paragraphs, split_sentences

MANIFEST = lib.load_manifest()
DOCS = MANIFEST["documents"]
BY_ID = {d["id"]: d for d in DOCS}
SLOTS = twins.slots(MANIFEST)
PARENTS = sorted({s["source"]["outline_of"] for s in SLOTS})
# The 48 anthropic and openai slot ids of twin generator v1, sorted and joined
# by newlines. Lead ruling 2026-12-11: these ids never change.
V1_KEPT_IDS_SHA256 = "1589c32ef1bafa726999ecc15331234bfe3dfcd5208e3e07714c48fcd4bf522f"


def _v1_parents() -> list[str]:
    """The 24 parents of twin generator v1, drawn the way v1 drew them."""
    parents = build_derived.eligible_parents(MANIFEST, build_derived.committed_reader)
    legacy = [p for p in parents if p["format"] == "markdown"]
    picked = build_derived._rng("twins").sample(legacy, build_derived.TWIN_PARENTS)
    return sorted(p["id"] for p in picked)


V1_PARENTS = _v1_parents()


def _text(doc):
    return lib.committed_file(doc).read_text("utf-8")


def _grams(words: list[str], n: int) -> set[tuple[str, ...]]:
    return {tuple(words[i : i + n]) for i in range(len(words) - n + 1)}


# --- twin parents ---------------------------------------------------------------


def test_every_human_genre_has_eight_twin_parents_and_96_in_all():
    genres = Counter(BY_ID[p]["genre"] for p in PARENTS)
    assert set(genres) == set(build_derived.TWIN_GENRES)
    assert set(genres.values()) == {build_derived.TWIN_PER_GENRE}
    assert len(PARENTS) == 96
    assert len(SLOTS) == 96 * len(build_derived.TWIN_FAMILIES)


def test_twin_parents_are_committed_human_text_and_diagrams_are_mermaid():
    for parent_id in PARENTS:
        parent = BY_ID[parent_id]
        assert parent["origin"] == "human" and parent["committed"]
        assert parent["words"] <= build_derived.TWIN_MAX_WORDS
        if parent["genre"] == "diagrams":
            assert parent["format"] == "mermaid-markdown"


def test_the_v1_twin_parents_stay_first_and_whole():
    assert len(V1_PARENTS) == 24
    assert set(V1_PARENTS) <= set(PARENTS)
    parents = build_derived.eligible_parents(MANIFEST, build_derived.committed_reader)
    picked = build_derived.pick_twin_parents(MANIFEST, parents)
    assert set(V1_PARENTS) <= {p["id"] for p in picked}


def test_google_slots_are_renamed_mistral_and_the_other_ids_are_unchanged():
    assert build_derived.TWIN_FAMILIES == ("anthropic", "openai", "mistral")
    assert MANIFEST["derived"]["twin_families"] == ["anthropic", "openai", "mistral"]
    assert not [s for s in SLOTS if s["source"]["family"] == "google"]
    assert not [s for s in SLOTS if ".google." in s["id"]]
    kept = sorted(
        f"twin.{family}.{parent}"
        for family in ("anthropic", "openai")
        for parent in V1_PARENTS
    )
    assert hashlib.sha256("\n".join(kept).encode()).hexdigest() == V1_KEPT_IDS_SHA256
    assert set(kept) <= {s["id"] for s in SLOTS}
    assert {f"twin.mistral.{p}" for p in V1_PARENTS} <= {s["id"] for s in SLOTS}


def test_twin_slots_are_versioned_apart_from_the_seeding_generator():
    assert MANIFEST["derived"]["generator_version"] == build_derived.GENERATOR_VERSION
    assert build_derived.GENERATOR_VERSION == "1"  # seeded output stays byte-identical
    assert MANIFEST["derived"]["twin_generator"] == (
        f"twins/v{build_derived.TWIN_GENERATOR_VERSION}"
    )


def test_twin_parents_do_not_change_the_seeding_genres():
    assert build_derived.PROSE_GENRES == (
        "product",
        "reference",
        "tutorials",
        "readmes",
        "adrs",
    )


# --- outline kinds --------------------------------------------------------------


MARKUP_RE = re.compile(
    r"^\s*(?:#{1,6}\s+|>\s*|[-*+]\s+|\d+[.)]\s+|//+!?\s*|/\*+\s*|\*+/?\s*|#+\s*)"
)
QUOTED_RE = re.compile(r'"((?:\\.|[^"\\])*)"')
COMMENT_LINE_RE = re.compile(r"^\s*(?://|/\*|\*|#)")
HEADING_LINE_RE = re.compile(r"^#{1,6}\s+(.*?)\s*#*\s*$")


def _sentences(text: str, genre: str) -> set[str]:
    """Everything in a parent that could be a sentence, more strictly than prose.

    - each sentence of 8 or more words in a prose paragraph (the v1 leak test);
    - each fragment of 3 or more words ending in `.`, `!` or `?` on any line,
      headings, list items, quotes and comments included, markers stripped;
    - each heading that ends in punctuation, starts with a list marker or has
      6 or more words;
    - in `ui-strings`, each quoted string (a JSON key or value) of 2 or more
      words, and each INI value or section name of 2 or more words;
    - in `code-comments`, each comment line of 3 or more words.
    """
    found: set[str] = set()
    lines = text.split("\n")
    for first, last in prose_paragraphs(text):
        for sentence in split_sentences("\n".join(lines[first : last + 1])):
            if len(sentence.split()) >= 8:
                found.add(sentence)
    for line in lines:
        heading = HEADING_LINE_RE.match(line)
        if heading:
            title = heading.group(1).strip()
            if (
                title.endswith((".", "!", "?", ":", ";", ","))
                or re.match(r"(?:\d+[.)]|[-*+])\s", title)
                or len(title.split()) >= 6
            ):
                found.add(title)
        body = MARKUP_RE.sub("", line).strip()
        for fragment in split_sentences(body):
            fragment = fragment.strip()
            if len(fragment.split()) >= 3 and fragment.endswith((".", "!", "?")):
                found.add(fragment)
        if genre == "code-comments" and COMMENT_LINE_RE.match(line):
            comment = MARKUP_RE.sub("", line).strip()
            if len(comment.split()) >= 3:
                found.add(comment)
        if genre != "ui-strings":
            continue
        for quoted in QUOTED_RE.findall(line):
            if len(quoted.split()) >= 2:
                found.add(quoted)
        ini = re.match(r"^\s*\[([^\]]+)\]\s*$|^\s*[\w.-]+\s*=\s*(.+?)\s*$", line)
        if ini:
            value = ini.group(1) or ini.group(2)
            if len(value.split()) >= 2:
                found.add(value)
    return found


def _tokens(text: str) -> list[str]:
    """Whitespace tokens, lowercased, edge punctuation and backticks removed."""
    stripped = (t.strip("`'\"()[]{}<>,.;:!?*_#/-").lower() for t in text.split())
    return [t for t in stripped if t]


def _prompt(parent: dict) -> str:
    outline = twins.outline_text(parent, _text(parent))
    return twins.PROMPT.format(
        genre=parent["genre"], format=parent["format"], outline=outline
    )


@pytest.mark.parametrize("parent_id", PARENTS)
def test_no_sentence_of_a_twin_parent_reaches_its_generation_prompt(parent_id):
    parent = BY_ID[parent_id]
    text = _text(parent)
    prompt = _prompt(parent)
    leaked = sorted(s for s in _sentences(text, parent["genre"]) if s in prompt)
    assert leaked == []
    # No run of six words either, backticked identifiers included.
    shared = _grams(_tokens(text), 6) & _grams(_tokens(prompt), 6)
    assert shared == set()


def test_the_leak_check_catches_a_sentence_heading():
    text = "# Guide\n\n### 1. Install the `X.Y` NuGet package.\n\nDo it.\n"
    assert "1. Install the `X.Y` NuGet package." in _sentences(text, "diagrams")
    assert "Install the `X.Y` NuGet package." in _sentences(text, "diagrams")
    outline = outline_for(text, "diagrams", "mermaid-markdown")
    assert "Install" not in outline and "NuGet" not in outline
    assert "[level 3 heading of 6 words]" in outline
    assert "   Mention: `X.Y`" in outline


def test_a_short_title_heading_is_kept_and_a_long_one_described():
    text = "## Getting Started\n\ntext\n\n## Creating a ConfigMap from a file\n\nmore\n"
    outline = outline_for(text, "tutorials", "markdown")
    assert "1. Getting Started (about 10 words)" in outline
    assert "2. [level 2 heading of 6 words] (about 10 words)" in outline
    assert "ConfigMap from" not in outline


def test_an_outline_names_short_code_spans_only():
    text = (
        "Use ``default_rng``. We have introduced a new ``PCG64DXSM``.\n"
        "Run `docker run -d -p 80:80 nginx` or `make`.\n"
    )
    outline = outline_for(text, "changelogs", "rst")
    assert "`default_rng`" in outline and "`make`" in outline
    assert "introduced" not in outline and "docker run" not in outline


@pytest.mark.parametrize(
    "genre",
    ["commits", "prs", "changelogs", "vendor-docs", "code-comments", "ui-strings"],
)
def test_each_genre_gets_a_nonempty_outline(genre):
    parents = [BY_ID[p] for p in PARENTS if BY_ID[p]["genre"] == genre]
    for parent in parents:
        outline = twins.outline_text(parent, _text(parent))
        assert outline.startswith(f"Document type: {genre}\nFormat: {parent['format']}\n")
        assert "Target length: about" in outline


def test_an_rst_parent_is_one_section_outline():
    rst = [BY_ID[p] for p in PARENTS if BY_ID[p]["format"] == "rst"]
    assert rst
    for parent in rst:
        outline = twins.outline_text(parent, _text(parent))
        assert "Sections, in order:\n1. " in outline


CODE = """\
use std::path::PathBuf;

/// Return the path of the global ignore file.
///
/// The file may not exist.
fn excludes_path() -> Option<PathBuf> {
    // git reads $HOME/.gitconfig first, then `core.excludesFile`
    // from the XDG directory when both exist.
    let x = "not // a comment";
    None // nothing found yet
}

/* A block comment that spans
   two lines. */
struct Matcher;
"""


def test_a_code_outline_lists_language_identifiers_and_comment_sizes():
    outline = outline_for(CODE, "code-comments", "rust")
    assert "Language: rust" in outline
    assert "Identifiers, in order: `excludes_path`, `Matcher`" in outline
    assert "1. doc comment, 3 lines, about 13 words, before `excludes_path`" in outline
    assert "2. line comment, 2 lines, about 15 words" in outline
    assert "   Mention: `core.excludesFile`" in outline
    assert "3. trailing comment, 1 line, about 3 words" in outline
    assert "4. block comment, 2 lines, about 7 words, before `Matcher`" in outline
    assert "with 4 comments" in outline
    for phrase in ("global ignore file", "nothing found", "spans two", "a comment"):
        assert phrase not in outline


def test_a_python_outline_counts_hash_comments_and_docstrings():
    code = (
        'def run(x):\n    """Run the job once."""\n    # retry later\n    return "#no"\n'
    )
    outline = outline_for(code, "code-comments", "python")
    assert "Identifiers, in order: `run`" in outline
    assert "1. docstring, 1 line, about 4 words" in outline
    assert "2. line comment, 1 line, about 2 words" in outline
    assert "with 2 comments" in outline
    assert "Run the job" not in outline and "retry" not in outline


def test_a_strings_outline_shows_identifier_keys_and_hides_values():
    table = json.dumps(
        {
            "config": {
                "title": "Connect your account to the service",
                "host": "Host name for the %(server)s",
            },
            "Delete this room for everyone": "Delete this room for everyone",
            "ok": "OK",
        },
        indent=2,
    )
    outline = outline_for(table, "ui-strings", "json")
    assert "Strings: 4" in outline
    assert "Placeholders: `%(server)s`" in outline
    assert "1. `config` (2 strings, about 5 words each)" in outline
    assert "   Keys: `title`, `host`" in outline
    assert "   Keys that repeat their English string: 1" in outline
    assert "   Keys: `ok`" in outline
    for phrase in ("Connect your", "Host name", "Delete this room", '"OK"'):
        assert phrase not in outline


def test_prose_group_names_get_ordinal_labels():
    table = json.dumps(
        {
            "Room settings for everyone": {"title": "Name"},
            "config": {"Delete this room now": {"ok": "OK"}, "step": {"host": "Host"}},
        },
        indent=2,
    )
    outline = outline_for(table, "ui-strings", "json")
    assert "1. `<group 1>` (1 strings, about 1 words each)" in outline
    assert "2. `config.<group 2>` (1 strings, about 1 words each)" in outline
    assert "3. `config.step` (1 strings, about 1 words each)" in outline
    for phrase in ("Room settings", "Delete this room"):
        assert phrase not in outline
    ini = outline_for("[Welcome to the app]\nhi = Hello there\n", "ui-strings", "ini")
    assert "1. `<group 1>` (1 strings, about 2 words each)" in ini
    assert "Welcome" not in ini and "Hello" not in ini


def test_an_ini_strings_outline_groups_by_section():
    table = "home = Home\n\n[error]\nnot_found = The page was not found.\noccurred = An error %s\n"
    outline = outline_for(table, "ui-strings", "ini")
    assert "1. `top level` (1 strings, about 1 words each)" in outline
    assert "2. `error` (2 strings, about 4 words each)" in outline
    assert "   Keys: `not_found`, `occurred`" in outline
    assert "page was not found" not in outline


def test_a_mermaid_outline_names_each_diagram_but_no_label():
    text = "# Flow\n\nSome text here.\n\n```mermaid\ngraph TD\n  A[Start here] --> B[Stop]\n```\n"
    outline = outline_for(text, "diagrams", "mermaid-markdown")
    assert "   Diagram: Mermaid `graph`, about 2 lines" in outline
    assert "Start here" not in outline
    # Other formats keep the v1 outline, so their pinned hashes hold.
    assert "Diagram:" not in outline_for(text, "readmes", "markdown")


# --- the mistral family ---------------------------------------------------------


def test_the_mistral_frontier_model_is_listed_priced_and_mapped():
    from evals import labelling, models

    roster = {m["name"]: m for m in models.load_models(lib.EVALS_DIR / "models.json")}
    mistral = roster["mistral-large-3"]
    assert (mistral["family"], mistral["tier"]) == ("mistral", "frontier")
    model_id = mistral["command"].split("--model ")[1]
    assert model_id == "amazon-bedrock/mistral.mistral-large-3-675b-instruct"
    assert labelling.model_family(model_id) == "mistral"
    prices = json.loads((lib.EVALS_DIR / "prices.json").read_text("utf-8"))
    assert prices["models"]["mistral-large-3"] == {"input": 0.5, "output": 1.5}
    families = {m["family"] for m in roster.values() if m["tier"] == "frontier"}
    assert set(build_derived.TWIN_FAMILIES) <= families


# --- the twin invocation ceiling ------------------------------------------------


def _fake_provider(tmp_path, fail_on: int | None = None) -> str:
    """A provider command that writes a twin and counts its spawns in a file."""
    counter = tmp_path / "spawns.txt"
    script = (
        "import pathlib, sys\n"
        f"p = pathlib.Path({str(counter)!r})\n"
        "n = int(p.read_text()) + 1 if p.exists() else 1\n"
        "p.write_text(str(n))\n"
        "sys.stdin.read()\n"
        f"sys.exit(3) if n == {fail_on!r} else print(f'# Twin {{n}}')\n"
    )
    return shlex.join([sys.executable, "-c", script])


def _spawns(tmp_path) -> int:
    path = tmp_path / "spawns.txt"
    return int(path.read_text()) if path.exists() else 0


def _ledger(cache):
    path = twins.ledger_path(cache, "anthropic")
    return [json.loads(line) for line in path.read_text("utf-8").splitlines()]


def _generate(cache, provider, cap, limit=None):
    return twins.cmd_generate(
        copy.deepcopy(MANIFEST), cache, "anthropic", provider, limit, 30, cap, "m"
    )


def test_generate_reserves_each_call_and_stops_at_the_cap(tmp_path, capsys):
    cache = tmp_path / "cache"
    provider = _fake_provider(tmp_path)
    assert _generate(cache, provider, 3) == 2
    assert "invocation ceiling of 3 reached" in capsys.readouterr().err
    assert _spawns(tmp_path) == 3
    written = sorted((cache / "twins").glob("twin.anthropic.*.txt"))
    assert len(written) == 3  # kept at the cap
    events = _ledger(cache)
    assert [e["event"] for e in events] == ["reserve", "finish"] * 3
    assert {e["model"] for e in events} == {"m"}


def test_a_resume_counts_earlier_reservations_as_spent(tmp_path, capsys):
    cache = tmp_path / "cache"
    provider = _fake_provider(tmp_path)
    assert _generate(cache, provider, 2) == 2
    assert _generate(cache, provider, 2) == 2  # nothing left under the same cap
    assert _spawns(tmp_path) == 2
    assert _generate(cache, provider, 4) == 2
    assert _spawns(tmp_path) == 4
    assert len(list((cache / "twins").glob("twin.anthropic.*.txt"))) == 4
    assert sum(e["event"] == "reserve" for e in _ledger(cache)) == 4


def test_a_failed_call_is_spent_and_recorded(tmp_path, capsys):
    cache = tmp_path / "cache"
    with pytest.raises(RuntimeError, match="provider exited 3"):
        _generate(cache, _fake_provider(tmp_path, fail_on=2), 5)
    events = _ledger(cache)
    assert [e.get("status") for e in events if e["event"] == "finish"] == [
        "ok",
        "failed",
    ]
    assert sum(e["event"] == "reserve" for e in events) == 2


def test_limit_still_bounds_one_run(tmp_path, capsys):
    cache = tmp_path / "cache"
    assert _generate(cache, _fake_provider(tmp_path), 50, limit=2) == 0
    assert _spawns(tmp_path) == 2
    assert "2 twins generated for family anthropic" in capsys.readouterr().out


def test_generate_refuses_twins_without_their_ledger(tmp_path, capsys):
    cache = tmp_path / "cache"
    provider = _fake_provider(tmp_path)
    assert _generate(cache, provider, 1) == 2
    twins.ledger_path(cache, "anthropic").unlink()
    assert _generate(cache, provider, 10) == 2
    assert "exists without anthropic.ledger.jsonl" in capsys.readouterr().err
    assert _spawns(tmp_path) == 1


def test_generate_refuses_a_lock_without_its_ledger(tmp_path, capsys):
    cache = tmp_path / "cache"
    ledger = twins.ledger_path(cache, "anthropic")
    ledger.parent.mkdir(parents=True)
    ledger.with_name(ledger.name + ".lock").touch()
    assert _generate(cache, _fake_provider(tmp_path), 10) == 2
    assert "ledger.jsonl.lock exists without" in capsys.readouterr().err
    assert _spawns(tmp_path) == 0


def test_the_cli_requires_a_cap_for_generate(monkeypatch, capsys):
    with pytest.raises(SystemExit) as exc:
        twins.main(["generate", "--family", "anthropic", "--provider-cmd", "true"])
    assert exc.value.code == 2
    assert "--max-invocations" in capsys.readouterr().err
