"""Offline tests for twin parents, outline kinds and the twin invocation ceiling.

No network and no model: the provider is a `python -c` command written here.
"""

from __future__ import annotations

import copy
import hashlib
import json
import os
import re
import shlex
import subprocess
import sys
import time
from collections import Counter

import pytest

from evals import build_derived, procs, twins
from evals import corpuslib as lib
from evals.textops import (
    CODE_SPAN_RE,
    GENERIC_ANCHORS,
    MERMAID_KINDS,
    PLACEHOLDER_RE,
    is_identifier,
    outline_anchors,
    outline_for,
    prose_paragraphs,
    split_sentences,
)


def _pending_twin_manifest() -> dict:
    """The committed manifest with every twin slot back in its pending shape.

    The lifecycle tests below drive generate and record from pending slots; the
    committed manifest holds the recorded first round.
    """
    manifest = copy.deepcopy(lib.load_manifest())
    for slot in twins.slots(manifest):
        slot.update(status="pending", date=None, sha256=None)
        for key in ("bytes", "words"):
            slot.pop(key, None)
        for key in ("model", "prompt_version"):
            slot["source"].pop(key, None)
    return manifest


MANIFEST = _pending_twin_manifest()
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
    picked = build_derived.pick_twin_parents(
        MANIFEST, parents, build_derived.committed_reader
    )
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
EDGE = "`'\"()[]{}<>,.;:!?*#"
# The words outlines are built from, outside the backticked anchors. Genre and
# format names come from the manifest; everything else is fixed wording.
SCAFFOLD_WORDS = set(
    """Comments Diagram Document Format Groups Identifiers Keys Language Mention
    Mermaid Placeholders Sections Shape Strings Target Words a about and as
    before block comment comments doc docstring each excerpt heading holding in
    length level line lines more not of opening or order over per plain shown
    source string strings text to total trailing type with words""".split()
)


def _sentences(text: str, genre: str) -> set[str]:
    """Everything in a parent that could be a sentence, more strictly than prose.

    - each sentence of 8 or more words in a prose paragraph (the v1 leak test);
    - each fragment of 3 or more words ending in `.`, `!` or `?` on any line,
      headings, list items, quotes and comments included, markers stripped;
    - each heading with 2 or more plain words, since outlines copy no heading;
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
        bare = CODE_SPAN_RE.sub(" ", heading.group(1)) if heading else ""
        if heading and sum(1 for t in bare.split() if _plain(t)) >= 2:
            found.add(heading.group(1).strip())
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


def _plain(token: str) -> str | None:
    """A lowercase parent word that is not an identifier or a number, else None."""
    word = token.strip(EDGE)
    if not re.search(r"[A-Za-z]", word) or is_identifier(word):
        return None
    return word.lower()


def _plain_runs(text: str, n: int = 3) -> set[tuple[str, ...]]:
    """Runs of `n` consecutive parent words, none an identifier, number or code span."""
    words = [_plain(t) for t in CODE_SPAN_RE.sub(" ` ", text).split()]
    runs: set[tuple[str, ...]] = set()
    for i in range(len(words) - n + 1):
        run = [w for w in words[i : i + n] if w is not None]
        if len(run) == n:
            runs.add(tuple(run))
    return runs


def _prompt_runs(prompt: str, n: int = 3) -> set[tuple[str, ...]]:
    """Runs of `n` prompt tokens. A backticked anchor is one token, kept marked."""
    tokens: list[str] = []
    for index, part in enumerate(prompt.split("`")):
        if index % 2:
            tokens.append(f"`{part}`")
        else:
            tokens += [w for w in (t.strip(EDGE).lower() for t in part.split()) if w]
    return {tuple(tokens[i : i + n]) for i in range(len(tokens) - n + 1)}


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
    template = twins.PROMPT.format(
        genre=parent["genre"], format=parent["format"], outline=""
    )
    # No run of 3 parent words that are not identifiers, outside our own prompt.
    shared = _plain_runs(text) & _prompt_runs(prompt) - _prompt_runs(template)
    assert shared == set()


@pytest.mark.parametrize("parent_id", PARENTS)
def test_an_outline_uses_only_scaffold_words_and_anchors(parent_id):
    parent = BY_ID[parent_id]
    text = _text(parent)
    outline = twins.outline_text(parent, text)
    parts = outline.split("`")
    allowed = SCAFFOLD_WORDS | {parent["genre"], parent["format"]}
    words = set(re.findall(r"[A-Za-z][A-Za-z'-]*", " ".join(parts[::2])))
    assert words <= allowed
    spans = set(CODE_SPAN_RE.findall(text))
    first = text.split("\n")[0]
    for item in parts[1::2]:
        assert (
            is_identifier(item)
            or item.isdigit()
            or item in spans
            or PLACEHOLDER_RE.fullmatch(item)
            or re.fullmatch(r"(?:<group \d+>|[\w$:@/-]+)(?:\.(?:<group \d+>|\S+))*", item)
            and ("<group" in item or is_identifier(item))
            or item == "top level"
            or item in MERMAID_KINDS | {"unknown", "empty"}
            or first.startswith(item + ":")
        ), item


def test_every_selected_outline_has_a_topic_anchor():
    for parent_id in PARENTS:
        parent = BY_ID[parent_id]
        assert outline_anchors(_text(parent), parent["genre"], parent["format"])


def test_no_selected_outline_rests_on_a_generic_anchor():
    for parent_id in PARENTS:
        parent = BY_ID[parent_id]
        anchors = outline_anchors(_text(parent), parent["genre"], parent["format"])
        assert set(anchors) - GENERIC_ANCHORS, parent_id
        assert not {a.lower() for a in anchors} & GENERIC_ANCHORS, parent_id
    assert not any(p.endswith((".80a1d6", ".8601c9")) for p in PARENTS)


def test_a_generic_component_prefix_is_not_an_anchor():
    assert outline_anchors("style: rustfmt everything\n\nbody\n", "commits", "commit-message") == []
    assert outline_anchors("tests: fix `Deps` in cmd/go\n", "commits", "commit-message") == ["cmd/go"]


def test_a_commit_keeps_its_component_and_platform_anchors():
    parent = next(BY_ID[p] for p in PARENTS if p.endswith(".d153cd"))
    outline = twins.outline_text(parent, _text(parent))
    assert "`cmd/compile`" in outline and "`riscv64`" in outline
    assert "masking" not in outline and "Reid" not in outline


@pytest.mark.parametrize(
    ("suffix", "words"),
    [
        (".adda67", ("Install", "Server", "Program", "Uvicorn")),
        (".1548e5", ("Install", "Getting", "Started", "Handling", "Clicks")),
    ],
)
def test_regression_parents_copy_no_heading_word(suffix, words):
    parent = next(BY_ID[p] for p in PARENTS if p.endswith(suffix))
    outline = twins.outline_text(parent, _text(parent))
    for word in words:
        assert word not in outline
    assert "[level 2 heading 2]" in outline


def test_every_heading_becomes_a_placeholder_and_keeps_its_anchors():
    text = (
        "Intro text.\n\n# Guide\n\n### 1. Install the `X.Y` NuGet package.\n\n"
        "Call `setup()` on `MermaidJS` 3 times.\n\n## Getting Started\n\nmore\n"
    )
    outline = outline_for(text, "diagrams", "mermaid-markdown")
    assert "1. [opening text] (about 10 words)" in outline
    assert "2. [level 1 heading 1] (about 10 words)" in outline
    assert "3. [level 3 heading 2] (about 10 words)" in outline
    assert "   Mention: `X.Y`, `setup()`, `MermaidJS`, `NuGet`, `3`" in outline
    assert "4. [level 2 heading 3] (about 10 words)" in outline
    for word in ("Guide", "Install", "package", "Getting", "Started", "Intro"):
        assert word not in outline


def test_anchors_are_identifier_shaped_tokens():
    for token in (
        "cmd/compile",
        "riscv64",
        "lazy_static",
        "FastAPI",
        "net.http",
        "--reload",
        "setup()",
        "std::fs",
        "0.23.0",
        "HTTP/2",
    ):
        assert is_identifier(token), token
    for token in (
        "Install",
        "server",
        "e.g",
        "U.S",
        "https://x.org/a_b",
        "me@x.org",
        "two words_x",
        "well-known",
    ):
        assert not is_identifier(token), token
    text = "Reviewed-by: Jo Bloggs <jo@x.org>\nSee https://x.org/a_b and net/http.\n"
    assert outline_anchors(text, "commits", "commit-message") == ["net/http"]


def test_the_draw_skips_a_parent_without_anchors():
    docs = [
        {
            "id": f"commits.x.{i}",
            "genre": "commits",
            "origin": "human",
            "committed": True,
            "format": "commit-message",
            "words": 20,
        }
        for i in range(9)
    ]
    texts = {d["id"]: f"fix: touch `mod_{i}`\n" for i, d in enumerate(docs)}
    for i in (0, 3, 5):
        texts[f"commits.x.{i}"] = "just some plain words here\n"
    picked = build_derived.pick_twin_parents(
        {"documents": docs}, [], lambda d: texts[d["id"]]
    )
    ids = {d["id"] for d in picked}
    assert ids == {f"commits.x.{i}" for i in (1, 2, 4, 6, 7, 8)}
    assert not any(p.endswith((".9d7686", ".5ee744")) for p in PARENTS)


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
    # `Matcher` is a plain word by shape, so it is not listed.
    assert "Identifiers, in order: `excludes_path`\n" in outline
    assert "1. doc comment, 3 lines, about 13 words, before `excludes_path`" in outline
    assert "2. line comment, 2 lines, about 15 words" in outline
    assert "   Mention: `core.excludesFile`" in outline
    assert "3. trailing comment, 1 line, about 3 words" in outline
    assert "4. block comment, 2 lines, about 7 words\n" in outline
    assert "Matcher" not in outline
    assert "with 4 comments" in outline
    for phrase in ("global ignore file", "nothing found", "spans two", "a comment"):
        assert phrase not in outline


def test_a_python_outline_counts_hash_comments_and_docstrings():
    code = (
        'def run(x):\n    """Run the job once."""\n    # retry later\n    return "#no"\n'
    )
    outline = outline_for(code, "code-comments", "python")
    assert "Identifiers" not in outline  # `run` is a plain word
    assert "1. docstring, 1 line, about 4 words" in outline
    assert "2. line comment, 1 line, about 2 words" in outline
    assert "with 2 comments" in outline
    assert "Run the job" not in outline and "retry" not in outline


def test_a_strings_outline_shows_identifier_keys_and_hides_values():
    table = json.dumps(
        {
            "config": {
                "title": "Connect your account to the service",
                "host_name": "Host name for the %(server)s",
            },
            "Delete this room for everyone": "Delete this room for everyone",
            "ok": "OK",
        },
        indent=2,
    )
    outline = outline_for(table, "ui-strings", "json")
    assert "Strings: 4" in outline
    assert "Placeholders: `%(server)s`" in outline
    assert "1. `<group 1>` (2 strings, about 5 words each)" in outline
    assert "   Keys: `host_name`\n   Keys not shown, as plain words or text: 1" in outline
    assert "2. `top level` (2 strings, about 3 words each)" in outline
    assert "   Keys not shown, as plain words or text: 2" in outline
    for phrase in ("Connect your", "Host name", "Delete this room", "OK", "title"):
        assert phrase not in outline


def test_prose_group_names_get_ordinal_labels():
    table = json.dumps(
        {
            "Room settings for everyone": {"title": "Name"},
            "app_config": {
                "Delete this room now": {"ok": "OK"},
                "step": {"host": "Host"},
            },
        },
        indent=2,
    )
    outline = outline_for(table, "ui-strings", "json")
    assert "1. `<group 1>` (1 strings, about 1 words each)" in outline
    assert "2. `app_config.<group 2>` (1 strings, about 1 words each)" in outline
    assert "3. `app_config.<group 3>` (1 strings, about 1 words each)" in outline
    for phrase in ("Room settings", "Delete this room", "step"):
        assert phrase not in outline
    ini = outline_for("[Welcome to the app]\nhi = Hello there\n", "ui-strings", "ini")
    assert "1. `<group 1>` (1 strings, about 2 words each)" in ini
    assert "Welcome" not in ini and "Hello" not in ini


def test_an_ini_strings_outline_groups_by_section():
    table = (
        "home = Home\n\n[repo.settings]\nnot_found = The page was not found.\n"
        "occurred = An error %s\n\n[error]\nkey_x = X\n"
    )
    outline = outline_for(table, "ui-strings", "ini")
    assert "1. `top level` (1 strings, about 1 words each)" in outline
    assert "2. `repo.settings` (2 strings, about 4 words each)" in outline
    assert "   Keys: `not_found`\n   Keys not shown, as plain words or text: 1" in outline
    assert "3. `<group 1>` (1 strings, about 1 words each)" in outline
    assert "page was not found" not in outline and "error" not in outline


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


def test_undecodable_provider_stdout_is_a_failed_call_and_writes_no_twin(
    tmp_path, capsys
):
    cache = tmp_path / "cache"
    script = (
        "import sys\n"
        "sys.stdin.read()\n"
        "sys.stdout.buffer.write(b'\\xff\\xfe\\x80 bad')\n"
    )
    bad = shlex.join([sys.executable, "-c", script])
    code = twins.cmd_generate(
        copy.deepcopy(MANIFEST), cache, "anthropic", bad, None, 1, 5, "m"
    )
    assert code == 2
    assert "not valid UTF-8" in capsys.readouterr().err
    events = _ledger(cache)
    assert [e["event"] for e in events] == ["reserve", "finish"]
    assert events[-1]["status"] == "failed"
    assert not list((cache / "twins").glob("twin.anthropic.*.txt"))


def test_a_provider_timeout_is_a_failed_call_and_exits_2(tmp_path, capsys):
    cache = tmp_path / "cache"
    slow = shlex.join(
        [sys.executable, "-c", "import sys, time; sys.stdin.read(); time.sleep(30)"]
    )
    code = twins.cmd_generate(
        copy.deepcopy(MANIFEST), cache, "anthropic", slow, None, 1, 5, "m"
    )
    assert code == 2
    assert "timed out after 1s" in capsys.readouterr().err
    events = _ledger(cache)
    assert [e["event"] for e in events] == ["reserve", "finish"]
    assert events[-1]["status"] == "failed"


def test_the_default_timeout_outlasts_the_adapter_credential_wait(monkeypatch):
    from evals import opencode_model

    seen = {}

    def fake_generate(*args):
        seen["timeout"] = args[5]
        return 0

    monkeypatch.setattr(twins, "cmd_generate", fake_generate)
    monkeypatch.setattr(twins.lib, "load_manifest", lambda: MANIFEST)
    argv = ["generate", "--family", "anthropic", "--provider-cmd", "x"]
    argv += ["--max-invocations", "1"]
    assert twins.main(argv) == 0
    assert seen["timeout"] == procs.OUTER_TIMEOUT == 900
    # The default covers the whole adapter: the credential wait, one credential
    # export and the model call.
    adapter = (
        opencode_model.CREDENTIAL_WAIT
        + opencode_model.CREDENTIAL_TIMEOUT
        + procs.ADAPTER_TIMEOUT
    )
    assert seen["timeout"] >= adapter


def test_a_provider_timeout_kills_the_provider_group(tmp_path):
    pidfile = tmp_path / "child.pid"
    body = (
        "import subprocess, sys, time\n"
        "c = subprocess.Popen([sys.executable, '-c', 'import time; time.sleep(60)'])\n"
        f"open({str(pidfile)!r}, 'w').write(str(c.pid))\n"
        "sys.stdin.read()\n"
        "time.sleep(60)\n"
    )
    script = tmp_path / "prov.py"
    script.write_text(body)
    command = shlex.join([sys.executable, str(script)])
    with pytest.raises(subprocess.TimeoutExpired):
        twins.run_provider(command, "x", 4)
    pid = int(pidfile.read_text())
    deadline = time.time() + 5
    while time.time() < deadline:
        try:
            os.kill(pid, 0)
        except ProcessLookupError:
            break
        time.sleep(0.05)
    else:
        os.kill(pid, 9)
        pytest.fail("the provider's child outlived the timeout")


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


# --- cached twins are bound to their outline and prompt -------------------------


def _parent_text(slot, cache):
    return twins.parent_text(BY_ID[slot["source"]["outline_of"]], cache)


def _first_slot(manifest):
    return next(s for s in twins.slots(manifest, "anthropic") if s["status"] == "pending")


def test_generate_writes_a_binding_with_each_twin(tmp_path, capsys):
    cache = tmp_path / "cache"
    assert _generate(cache, _fake_provider(tmp_path), 1) == 2
    slot = _first_slot(MANIFEST)
    twin = cache / "twins" / f"{slot['id']}.txt"
    binding = json.loads(twins.binding_path(twin).read_text("utf-8"))
    assert binding == {
        "outline_sha256": slot["source"]["outline_sha256"],
        "prompt_version": twins.PROMPT_VERSION,
    }
    assert twins.bound(twin, slot, _parent_text(slot, cache))


@pytest.mark.parametrize(
    "stale",
    [
        {"outline_sha256": "0" * 64, "prompt_version": twins.PROMPT_VERSION},
        {"outline_sha256": "keep", "prompt_version": "0"},
        None,  # a twin with no binding, as cached before bindings existed
    ],
)
def test_generate_rewrites_a_stale_twin_and_spends_for_it(tmp_path, capsys, stale):
    cache = tmp_path / "cache"
    provider = _fake_provider(tmp_path)
    assert _generate(cache, provider, 1) == 2
    slot = _first_slot(MANIFEST)
    twin = cache / "twins" / f"{slot['id']}.txt"
    sidecar = twins.binding_path(twin)
    if stale is None:
        sidecar.unlink()
    else:
        if stale["outline_sha256"] == "keep":
            stale = {**stale, "outline_sha256": slot["source"]["outline_sha256"]}
        sidecar.write_text(json.dumps(stale), "utf-8")
    assert _generate(cache, provider, 2, limit=1) == 0
    assert _spawns(tmp_path) == 2  # the stale twin was generated again
    assert twin.read_text("utf-8") == "# Twin 2\n"
    assert twins.bound(twin, slot, _parent_text(slot, cache))
    reserves = [e for e in _ledger(cache) if e["event"] == "reserve"]
    assert len(reserves) == 2  # the first call stays spent


@pytest.mark.parametrize("family", ["antrhopic", "../x", "/tmp/x", ""])
def test_generate_rejects_an_unknown_family_before_any_io(tmp_path, capsys, family):
    cache = tmp_path / "cache"
    code = twins.cmd_generate(
        copy.deepcopy(MANIFEST), cache, family, "true", None, 30, 5, "m"
    )
    assert code == 2
    assert "unknown family" in capsys.readouterr().err
    assert not cache.exists()
    assert list(tmp_path.iterdir()) == []


def test_generate_skips_a_bound_twin(tmp_path, capsys):
    cache = tmp_path / "cache"
    provider = _fake_provider(tmp_path)
    assert _generate(cache, provider, 1) == 2
    assert _generate(cache, provider, 2, limit=1) == 0
    assert _spawns(tmp_path) == 1


def _record(manifest, cache, tmp_path):
    return twins.cmd_record(
        manifest, cache, "m", today="2026-12-12", out=tmp_path / "manifest.json"
    )


def test_record_takes_a_bound_twin(tmp_path, capsys):
    cache = tmp_path / "cache"
    assert _generate(cache, _fake_provider(tmp_path), 1) == 2
    manifest = copy.deepcopy(MANIFEST)
    assert _record(manifest, cache, tmp_path) == 0
    slot = _first_slot(MANIFEST)
    written = {
        d["id"]: d for d in lib.load_manifest(tmp_path / "manifest.json")["documents"]
    }
    assert written[slot["id"]]["status"] == "generated"
    assert written[slot["id"]]["source"]["prompt_version"] == twins.PROMPT_VERSION


@pytest.mark.parametrize("change", ["outline", "prompt", "missing"])
def test_record_refuses_a_stale_twin_and_writes_nothing(tmp_path, capsys, change):
    cache = tmp_path / "cache"
    assert _generate(cache, _fake_provider(tmp_path), 1) == 2
    slot = _first_slot(MANIFEST)
    twin = cache / "twins" / f"{slot['id']}.txt"
    sidecar = twins.binding_path(twin)
    ledger_before = twins.ledger_path(cache, "anthropic").read_text("utf-8")
    if change == "missing":
        sidecar.unlink()
    else:
        binding = json.loads(sidecar.read_text("utf-8"))
        key = "outline_sha256" if change == "outline" else "prompt_version"
        sidecar.write_text(json.dumps({**binding, key: "stale"}), "utf-8")
    assert _record(copy.deepcopy(MANIFEST), cache, tmp_path) == 1
    err = capsys.readouterr().err
    assert f"FAIL {slot['id']}: the cached twin is not bound" in err
    assert not (tmp_path / "manifest.json").exists()
    assert twins.ledger_path(cache, "anthropic").read_text("utf-8") == ledger_before


# --- a twin that arrives inside one code fence ----------------------------------

DOC = "# Title\n\nSome text.\n\n```py\nx = 1\n```\n\nMore."
BARE_PARENT = "# Parent\n\nBody."


def _classify(output, parent=BARE_PARENT):
    return twins.classify(output, parent)


def test_a_whole_document_fence_is_stripped_byte_for_byte():
    plain = "# Title\n\nSome text.\n\nMore."
    one = _classify(f"```markdown\n{plain}\n```")
    assert (one.fence, one.text) == (twins.Fence.UNWRAPPED, plain + "\n")
    assert _classify(f"\n~~~\n{DOC}\n~~~\n").text == DOC + "\n"
    longer = _classify(f"````markdown\n{DOC}\n`````")  # an inner shorter fence stays
    assert (longer.fence, longer.text) == (twins.Fence.UNWRAPPED, DOC + "\n")


def test_a_parent_wrapped_whole_keeps_the_fence_in_the_output():
    out = f"```markdown\n{DOC}\n```"
    got = _classify(out, "```text\nparent\n```\n")
    assert (got.fence, got.text) == (twins.Fence.BARE, out + "\n")


@pytest.mark.parametrize(
    "output",
    [
        DOC,
        "# T\n\n```py\nx = 1\n```\n\nEnd",  # inner fence
        "```py\nx = 1\n```\n\nafter",  # text after the closer
        "before\n\n```py\nx = 1\n```",  # text before the opener
        "```markdown\n# T\n\ntext",  # partial: no closer
        "```markdown\n# T\n```\n\nmid\n\n```",  # early closer
        "```markdown\n# T\n~~~",  # other marker character
        "````markdown\n# T\n```",  # closer shorter than the opener
        "```markdown\n# T\n``` x",  # closer with an info string
    ],
)
def test_other_outputs_are_bare(output):
    assert _classify(output).fence is twins.Fence.BARE


def _fenced_provider(tmp_path) -> str:
    script = "import sys\nsys.stdin.read()\nprint('```markdown\\n# Twin\\n\\nBody.\\n```')\n"
    return shlex.join([sys.executable, "-c", script])


def test_generate_writes_the_stripped_text(tmp_path, capsys):
    cache = tmp_path / "cache"
    assert _generate(cache, _fenced_provider(tmp_path), 1) == 2
    slot = _first_slot(MANIFEST)
    twin = cache / "twins" / f"{slot['id']}.txt"
    assert twin.read_text("utf-8") == "# Twin\n\nBody.\n"


def _fence_cached_twin(cache, slot):
    twin = cache / "twins" / f"{slot['id']}.txt"
    twin.write_text("```markdown\n# Twin\n```\n", encoding="utf-8")
    return twin


def test_a_fenced_cached_twin_is_not_bound_and_record_refuses_it(tmp_path, capsys):
    cache = tmp_path / "cache"
    assert _generate(cache, _fake_provider(tmp_path), 1) == 2
    slot = _first_slot(MANIFEST)
    twin = _fence_cached_twin(cache, slot)  # the binding still matches
    assert not twins.bound(twin, slot, _parent_text(slot, cache))
    assert _record(copy.deepcopy(MANIFEST), cache, tmp_path) == 1
    assert f"FAIL {slot['id']}: the cached twin sits inside a code fence" in capsys.readouterr().err
    assert not (tmp_path / "manifest.json").exists()


def test_generate_writes_a_fenced_cached_twin_again(tmp_path, capsys):
    cache = tmp_path / "cache"
    provider = _fake_provider(tmp_path)
    assert _generate(cache, provider, 1) == 2
    slot = _first_slot(MANIFEST)
    twin = _fence_cached_twin(cache, slot)
    assert _generate(cache, provider, 2, limit=1) == 0
    assert _spawns(tmp_path) == 2
    assert twin.read_text("utf-8") == "# Twin 2\n"


# --- unwrap repairs cached fenced twins without a call --------------------------

FENCED_OUTPUT = "```markdown\n# Twin\r\n\r\nBody.\n```"


def _old_write(cache, slot, output):
    """Write a twin the way the pre-fix `generate` did, with a matching binding."""
    twin = cache / "twins" / f"{slot['id']}.txt"
    twin.parent.mkdir(parents=True, exist_ok=True)
    twin.write_text(lib.normalise(output.strip()) + "\n", encoding="utf-8")
    twins.binding_path(twin).write_text(
        json.dumps(twins.binding(slot), sort_keys=True) + "\n", encoding="utf-8"
    )
    return twin


def _unwrap(cache, family: str | None = "anthropic"):
    return twins.cmd_unwrap(copy.deepcopy(MANIFEST), cache, family)


def _tree(cache):
    return {
        p.relative_to(cache).as_posix(): p.read_bytes()
        for p in sorted(cache.rglob("*"))
        if p.is_file()
    }


def test_unwrap_makes_the_old_twin_equal_to_what_generate_writes_now(tmp_path, capsys):
    slot = _first_slot(MANIFEST)
    old = tmp_path / "old"
    twin = _old_write(old, slot, FENCED_OUTPUT)
    assert _unwrap(old) == 0
    assert "1 twins unwrapped for family anthropic" in capsys.readouterr().out
    script = f"import sys\nsys.stdin.read()\nsys.stdout.write({FENCED_OUTPUT!r})\n"
    new = tmp_path / "new"
    provider = shlex.join([sys.executable, "-c", script])
    assert _generate(new, provider, 1) == 2
    fresh = (new / "twins" / f"{slot['id']}.txt").read_bytes()
    assert twin.read_bytes() == fresh == b"# Twin\n\nBody.\n"


def test_unwrap_is_idempotent(tmp_path, capsys):
    cache = tmp_path / "cache"
    _old_write(cache, _first_slot(MANIFEST), FENCED_OUTPUT)
    assert _unwrap(cache) == 0
    first = _tree(cache)
    capsys.readouterr()
    assert _unwrap(cache) == 0
    assert "0 twins unwrapped" in capsys.readouterr().out
    assert _tree(cache) == first


def test_the_cli_unwrap_repairs_without_a_provider_ledger_lock_or_manifest_write(
    tmp_path, capsys, monkeypatch
):
    cache = tmp_path / "cache"
    slot = _first_slot(MANIFEST)
    _old_write(cache, slot, FENCED_OUTPUT)
    manifest_file = tmp_path / "manifest.json"
    lib.dump_manifest(copy.deepcopy(MANIFEST), manifest_file)
    before = manifest_file.read_bytes()
    real_load = lib.load_manifest
    monkeypatch.setattr(lib, "load_manifest", lambda: real_load(manifest_file))
    assert twins.main(["unwrap", "--cache", str(cache)]) == 0
    assert "1 twins unwrapped" in capsys.readouterr().out
    assert (cache / "twins" / f"{slot['id']}.txt").read_bytes() == b"# Twin\n\nBody.\n"
    assert sorted(_tree(cache)) == [
        f"twins/{slot['id']}.binding.json",
        f"twins/{slot['id']}.txt",
    ]
    assert manifest_file.read_bytes() == before
    assert not twins.ledger_path(cache, "anthropic").exists()
    assert not list(cache.rglob("*.lock"))


def test_unwrap_rejects_an_unknown_family_before_any_cache_io(tmp_path, capsys):
    cache = tmp_path / "cache"
    assert _unwrap(cache, "nope") == 2
    assert "unknown family 'nope'" in capsys.readouterr().err
    assert not cache.exists()


def test_unwrap_leaves_what_generate_owns(tmp_path, capsys):
    pending = [s for s in twins.slots(MANIFEST, "anthropic") if s["status"] == "pending"]
    mismatch, no_sidecar, not_pending = pending[:3]
    cache = tmp_path / "cache"
    _old_write(cache, mismatch, FENCED_OUTPUT)
    twins.binding_path(cache / "twins" / f"{mismatch['id']}.txt").write_text(
        '{"outline_sha256": "x", "prompt_version": "1"}\n', encoding="utf-8"
    )
    twin = _old_write(cache, no_sidecar, FENCED_OUTPUT)
    twins.binding_path(twin).unlink()
    _old_write(cache, not_pending, FENCED_OUTPUT)
    manifest = copy.deepcopy(MANIFEST)
    next(s for s in manifest["documents"] if s["id"] == not_pending["id"])[
        "status"
    ] = "generated"
    before = _tree(cache)
    assert twins.cmd_unwrap(manifest, cache, "anthropic") == 0
    assert "0 twins unwrapped" in capsys.readouterr().out
    assert _tree(cache) == before


def test_unwrap_leaves_a_twin_whose_parent_is_wrapped_whole(tmp_path, capsys, monkeypatch):
    slot = _first_slot(MANIFEST)
    cache = tmp_path / "cache"
    _old_write(cache, slot, FENCED_OUTPUT)
    monkeypatch.setattr(twins, "parent_text", lambda parent, cache: "```text\nx\n```\n")
    before = _tree(cache)
    assert _unwrap(cache) == 0
    assert _tree(cache) == before


def test_record_accepts_a_twin_that_unwrap_repaired(tmp_path, capsys):
    cache = tmp_path / "cache"
    slot = _first_slot(MANIFEST)
    twin = _old_write(cache, slot, FENCED_OUTPUT)
    assert _record(copy.deepcopy(MANIFEST), cache, tmp_path) == 1
    assert _unwrap(cache) == 0
    assert twins.bound(twin, slot, _parent_text(slot, cache))
    assert _record(copy.deepcopy(MANIFEST), cache, tmp_path) == 0


# --- ambiguous wrappers, indentation, temp files, record messages ----------------

NESTED = "````markdown\n```py\ncode = 1\n```\n````"
EMPTY = "```markdown\n\n```"
NESTED_EMPTY = "````\n```\n```\n````"
AMBIGUOUS_OUTPUTS = [NESTED, EMPTY, NESTED_EMPTY]
AMBIGUOUS_ERR = "the output is wrapped in more than one code fence, or in an empty one"


def _provider_for(output: str) -> str:
    script = f"import sys\nsys.stdin.read()\nsys.stdout.write({output!r})\n"
    return shlex.join([sys.executable, "-c", script])


@pytest.mark.parametrize("output", AMBIGUOUS_OUTPUTS)
def test_an_ambiguous_wrapper_is_never_stripped(output):
    got = _classify(output)
    assert (got.fence, got.text) == (twins.Fence.AMBIGUOUS, "")


@pytest.mark.parametrize("output", AMBIGUOUS_OUTPUTS)
def test_unwrap_leaves_an_ambiguous_twin_fails_and_exits_1(output, tmp_path, capsys):
    cache = tmp_path / "cache"
    slot, other = twins.slots(MANIFEST, "anthropic")[:2]
    twin = _old_write(cache, slot, output)
    fenced = _old_write(cache, other, FENCED_OUTPUT)
    before = twin.read_bytes()
    assert _unwrap(cache) == 1
    captured = capsys.readouterr()
    assert f"FAIL {slot['id']}: {AMBIGUOUS_ERR}" in captured.err
    assert twin.read_bytes() == before
    assert fenced.read_bytes() == b"# Twin\n\nBody.\n"  # the rest is repaired
    assert "1 twins unwrapped" in captured.out


@pytest.mark.parametrize("output", ["", "\n", "  \n\t\n"])
def test_record_refuses_a_blanked_twin_with_a_matching_binding(output, tmp_path, capsys):
    cache = tmp_path / "cache"
    slot = _first_slot(MANIFEST)
    twin = _old_write(cache, slot, output)
    assert not twins.bound(twin, slot, _parent_text(slot, cache))
    manifest = copy.deepcopy(MANIFEST)
    assert _record(manifest, cache, tmp_path) == 1
    assert f"FAIL {slot['id']}: the cached twin is empty" in capsys.readouterr().err
    assert not (tmp_path / "manifest.json").exists()


@pytest.mark.parametrize("output", AMBIGUOUS_OUTPUTS)
def test_record_refuses_an_ambiguous_twin_by_hand_message(output, tmp_path, capsys):
    cache = tmp_path / "cache"
    slot = _first_slot(MANIFEST)
    twin = _old_write(cache, slot, output)
    assert not twins.bound(twin, slot, _parent_text(slot, cache))
    assert _record(copy.deepcopy(MANIFEST), cache, tmp_path) == 1
    err = capsys.readouterr().err
    assert "inspect the twin by hand" in err
    assert "evals.twins unwrap" not in err
    assert "run generate again" not in err


@pytest.mark.parametrize("output", AMBIGUOUS_OUTPUTS)
def test_generate_fails_on_an_ambiguous_output_and_writes_nothing(output, tmp_path, capsys):
    cache = tmp_path / "cache"
    assert _generate(cache, _provider_for(output), 5) == 1
    slot = _first_slot(MANIFEST)
    assert f"FAIL {slot['id']}: {AMBIGUOUS_ERR}; inspect it" in capsys.readouterr().err
    assert not list((cache / "twins").glob("*.txt"))
    assert not list((cache / "twins").glob("*.binding.json"))
    assert [e["event"] for e in _ledger(cache)] == ["reserve", "finish"]  # call stays spent


def test_a_four_space_opener_is_code_not_a_fence_and_keeps_its_indent(tmp_path, capsys):
    out = "    ```py\nx\n```"
    assert (_classify(out).fence, _classify(out).text) == (twins.Fence.BARE, out + "\n")
    cache = tmp_path / "cache"
    slot = _first_slot(MANIFEST)
    assert _generate(cache, _provider_for(out), 1) == 2
    twin = cache / "twins" / f"{slot['id']}.txt"
    assert twin.read_bytes() == (out + "\n").encode()
    assert twins.bound(twin, slot, _parent_text(slot, cache))
    assert _record(copy.deepcopy(MANIFEST), cache, tmp_path) == 0


def test_a_wrapper_keeps_the_inner_indentation():
    out = "```py\n\n    return value\n\n```\n"
    assert _classify(out).text == "    return value\n"
    assert _classify("  \n  ```\n  a\n  ```\n").text == "  a\n"


def test_the_first_line_is_never_left_trimmed():
    assert _classify("\n\n  \n    x\n  y  \n\n").text == "    x\n  y\n"


@pytest.mark.parametrize(
    "output",
    [
        FENCED_OUTPUT,  # column 0, info string, CRLF inside
        "```py\n    return value\n```",  # indentation inside the wrapper
        "\n  ~~~\n# T\n\n- a\n  ~~~\n",  # indented opener and closer
        "# Plain\n\nbody  \n",  # bare
        DOC,  # bare with an inner fence
    ],
)
def test_the_old_write_then_unwrap_equals_the_new_generate(output, tmp_path, capsys):
    slot = _first_slot(MANIFEST)
    old = _old_write(tmp_path / "old", slot, output)
    assert _unwrap(tmp_path / "old") == 0
    assert _generate(tmp_path / "new", _provider_for(output), 1) == 2
    fresh = (tmp_path / "new" / "twins" / f"{slot['id']}.txt").read_bytes()
    assert old.read_bytes() == fresh


def test_unwrap_uses_a_unique_temp_file_and_leaves_none(tmp_path, monkeypatch):
    seen = []
    real = twins.os.replace
    monkeypatch.setattr(twins.os, "replace", lambda a, b: (seen.append(a), real(a, b))[1])
    for n in (1, 2):
        twins._replace_text(tmp_path / "t.txt", f"v{n}")
    assert len(set(seen)) == 2
    assert all(".tmp" in str(x) and str(x) != str(tmp_path / "t.txt.tmp") for x in seen)
    assert [p.name for p in tmp_path.iterdir()] == ["t.txt"]


def test_a_failed_close_removes_its_temp_file(tmp_path, monkeypatch):
    real = twins.tempfile.NamedTemporaryFile

    class FailsToClose:
        def __init__(self, *args, **kwargs):
            self.file = real(*args, **kwargs)
            self.name = self.file.name

        def __enter__(self):
            return self

        def write(self, text):
            return self.file.write(text)

        def __exit__(self, *exc):
            self.file.close()
            raise OSError("close failed")

    monkeypatch.setattr(twins.tempfile, "NamedTemporaryFile", FailsToClose)
    with pytest.raises(OSError, match="close failed"):
        twins._replace_text(tmp_path / "t.txt", "x")
    assert list(tmp_path.iterdir()) == []


def test_a_failed_replace_removes_its_temp_file(tmp_path, monkeypatch):
    def boom(a, b):
        raise OSError("no")

    monkeypatch.setattr(twins.os, "replace", boom)
    with pytest.raises(OSError):
        twins._replace_text(tmp_path / "t.txt", "x")
    assert list(tmp_path.iterdir()) == []


def test_record_points_a_fenced_matching_twin_to_unwrap(tmp_path, capsys):
    cache = tmp_path / "cache"
    _old_write(cache, _first_slot(MANIFEST), FENCED_OUTPUT)
    assert _record(copy.deepcopy(MANIFEST), cache, tmp_path) == 1
    err = capsys.readouterr().err
    assert "python -m evals.twins unwrap" in err
    assert "run generate again" not in err


def test_record_keeps_generate_for_a_mismatched_binding(tmp_path, capsys):
    cache = tmp_path / "cache"
    slot = _first_slot(MANIFEST)
    twin = _old_write(cache, slot, FENCED_OUTPUT)
    twins.binding_path(twin).write_text(
        '{"outline_sha256": "x", "prompt_version": "1"}\n', encoding="utf-8"
    )
    assert _record(copy.deepcopy(MANIFEST), cache, tmp_path) == 1
    err = capsys.readouterr().err
    assert "run generate again" in err
    assert "evals.twins unwrap" not in err


# --- classification runs on the trimmed text ------------------------------------

NBSP_FENCED = "```py\nx\n```\u00a0"


def _counting_provider(tmp_path, output: str) -> str:
    counter = tmp_path / "spawns.txt"
    script = (
        "import pathlib, sys\n"
        f"p = pathlib.Path({str(counter)!r})\n"
        "p.write_text(str(int(p.read_text()) + 1 if p.exists() else 1))\n"
        "sys.stdin.read()\n"
        f"sys.stdout.write({output!r})\n"
    )
    return shlex.join([sys.executable, "-c", script])


def test_a_fence_closed_then_nbsp_is_unwrapped_and_never_paid_for_twice(tmp_path, capsys):
    slot = _first_slot(MANIFEST)
    provider = _counting_provider(tmp_path, NBSP_FENCED)
    assert _generate(tmp_path / "new", provider, 5, limit=1) == 0
    twin = tmp_path / "new" / "twins" / f"{slot['id']}.txt"
    parent = _parent_text(slot, tmp_path / "new")
    assert twins.classify(twin.read_text("utf-8"), parent).fence is twins.Fence.BARE
    assert twin.read_bytes() == b"x\n"
    assert twins.bound(twin, slot, parent)
    assert _generate(tmp_path / "new", provider, 5, limit=1) == 0
    assert _spawns(tmp_path) == 1  # the second run made no provider call
    capsys.readouterr()
    old = _old_write(tmp_path / "old", slot, NBSP_FENCED)
    assert _unwrap(tmp_path / "old") == 0
    assert old.read_bytes() == twin.read_bytes()


FENCE_SHAPES = [
    "# Plain\n\nbody",
    "```py\nx\n```",
    "~~~\n# T\n\n- a\n~~~",
    "\n  ```markdown\n  x\n```",
    "```\n```",
    "```\n\n```",
    "````\n```py\nx\n```\n````",
    "```\n```py\nx\n```\n```",
    "```py\nx",
    "    ```py\n    x\n    ```",
    "# T\n\n```py\nx\n```",
]
TRAILERS = ["", " ", "\t", "\u00a0", "\u2003", "\r", "\n\u00a0", " \u00a0\n"]


@pytest.mark.parametrize("shape", FENCE_SHAPES)
@pytest.mark.parametrize("trailer", TRAILERS)
@pytest.mark.parametrize("parent", [BARE_PARENT, "```md\n# P\n```"])
def test_what_classify_would_write_is_itself_bare(shape, trailer, parent):
    result = twins.classify(shape + trailer, parent)
    if result.fence is not twins.Fence.AMBIGUOUS:
        assert twins.classify(result.text, parent).fence is twins.Fence.BARE


def test_generate_refuses_without_waitid_before_any_reservation(
    tmp_path, capsys, monkeypatch
):
    cache = tmp_path / "cache"
    provider = _fake_provider(tmp_path)
    monkeypatch.delattr(os, "waitid", raising=False)
    assert _generate(cache, provider, 1) == 2
    assert "os.waitid" in capsys.readouterr().err
    assert _spawns(tmp_path) == 0
    path = twins.ledger_path(cache, "anthropic")
    assert not path.exists() or path.read_text("utf-8").strip() == ""
