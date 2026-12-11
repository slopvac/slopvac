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
from evals.textops import PLACEHOLDER_RE, outline_for, prose_paragraphs, split_sentences

MANIFEST = lib.load_manifest()
DOCS = MANIFEST["documents"]
BY_ID = {d["id"]: d for d in DOCS}
SLOTS = twins.slots(MANIFEST)
PARENTS = sorted({s["source"]["outline_of"] for s in SLOTS})
# The 48 anthropic and openai slot ids of twin generator v1, sorted and joined
# by newlines. Lead ruling 2026-12-11: these ids never change.
V1_KEPT_IDS_SHA256 = "1589c32ef1bafa726999ecc15331234bfe3dfcd5208e3e07714c48fcd4bf522f"
V1_PARENTS = (
    "adrs.alphagov-content-publisher.docs-adr-0003-initial-domain-modelling-md.072214",
    "adrs.alphagov-govuk-infrastructure.docs-architecture-decisions-0005-use-eks-managed.fdded5",
    "adrs.backstage-backstage.docs-architecture-decisions-adr002-default-catal.edd43a",
    "product.docker-docs.engine-release-notes-18-09-md.7429a1",
    "product.fastapi-fastapi.docs-en-docs-advanced-nosql-databases-md.385980",
    "product.fastapi-fastapi.docs-en-docs-advanced-openapi-callbacks-md.b5ee34",
    "product.fastapi-fastapi.docs-en-docs-deployment-manually-md.adda67",
    "product.github-docs.content-actions-automating-builds-and-tests-buil.0ecfd6",
    "product.kubernetes-website.content-en-docs-concepts-configuration-configmap.2ec3f1",
    "product.kubernetes-website.content-en-docs-concepts-scheduling-eviction-sch.b694d7",
    "product.pydantic-pydantic.docs-usage-validation-decorator-md.abe953",
    "readmes.jesseduffield-lazygit.readme-md.e2d28f",
    "readmes.jqlang-jq.readme-md.67e38c",
    "readmes.redis-redis.readme-md.15e5f2",
    "readmes.textualize-rich.readme-md.42a816",
    "readmes.tokio-rs-tokio.readme-md.aa3f36",
    "reference.kubernetes-website.content-en-docs-reference-setup-tools-kubeadm-ku.0cbbcf",
    "reference.rust-lang-reference.src-expressions-array-expr-md.96b1b6",
    "reference.rust-lang-reference.src-trait-bounds-md.5218db",
    "tutorials.fastapi-fastapi.docs-en-docs-tutorial-dependencies-dependencies.667268",
    "tutorials.fastapi-fastapi.docs-en-docs-tutorial-security-index-md.cafc96",
    "tutorials.fastapi-fastapi.docs-en-docs-tutorial-security-simple-oauth2-md.b778fd",
    "tutorials.kubernetes-website.content-en-docs-tutorials-security-cluster-level.5a164f",
    "tutorials.kubernetes-website.content-en-docs-tutorials-stateless-application.61e897",
)


def _text(doc):
    return lib.committed_file(doc).read_text("utf-8")


def _words(text: str) -> list[str]:
    """Lowercase words, placeholders such as `%(day)s` removed: they are markup."""
    text = PLACEHOLDER_RE.sub(" ", text)
    return [w.lower() for w in re.findall(r"[A-Za-z][A-Za-z'-]*", text)]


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


@pytest.mark.parametrize("parent_id", PARENTS)
def test_no_sentence_of_a_twin_parent_survives_into_its_outline(parent_id):
    parent = BY_ID[parent_id]
    text = _text(parent)
    outline = twins.outline_text(parent, text)
    lines = text.split("\n")
    for first, last in prose_paragraphs(text):
        for sentence in split_sentences("\n".join(lines[first : last + 1])):
            if len(sentence.split()) >= 8:
                assert sentence not in outline
    if parent["genre"] in ("code-comments", "ui-strings"):
        # Outside the listed identifiers (in backticks), no run of six words
        # from the parent, so no comment or string text.
        described = re.sub(r"`[^`]*`", " ", outline)
        assert not _grams(_words(text), 6) & _grams(_words(described), 6)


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
