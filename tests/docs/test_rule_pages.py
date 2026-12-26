"""The rule pages match what the binary ships and what its reports link to.

The oracle is the ``rules`` output of the binary built from this checkout. The expected
paths come from the ``url`` each rule prints, not from the generator's listing or from
the 2.x rule files.
"""

from __future__ import annotations

import json
import os
import re
import subprocess
import sys
import tempfile
from pathlib import Path
from urllib.parse import urlsplit

import pytest

ROOT = Path(__file__).resolve().parents[2]
sys.path.insert(0, str(ROOT / "scripts" / "docs"))

import build_site


def _built_catalogue() -> dict:
    """``slopvac rules --format json`` of the binary built from this checkout."""
    result = build_site.isolated_run(
        build_site.slopvac_binary(), "rules", "--format", "json"
    )
    assert result.returncode == 0, result.stderr
    return json.loads(result.stdout)


@pytest.fixture(scope="module")
def catalogue() -> dict:
    return _built_catalogue()


# The example fence lines the renderer records on each rule page (``site_gate.py``).
_SPECIMENS: dict[str, list[list[int]]] = {}


@pytest.fixture(scope="module")
def pages() -> dict[str, str]:
    _SPECIMENS.clear()
    return build_site.build(build_site.load_site(), specimens=_SPECIMENS)


def _core_rules(catalogue: dict) -> list[dict]:
    return [r for r in catalogue["rules"] if r["id"].startswith("core:")]


def _expected_pages(catalogue: dict) -> dict[str, str]:
    """Rule id -> page path, read from the ``url`` the binary prints for the rule.

    The URL is where a report sends a reader, so the page must sit under it:
    ``<site>/v3/rules/<category>/<name>/`` is the page ``rules/<category>/<name>.md``.
    """
    return {
        r["id"]: urlsplit(r["url"]).path.split("/v3/", 1)[1].rstrip("/") + ".md"
        for r in _core_rules(catalogue)
    }


def test_the_catalogue_lists_the_rules_this_test_covers(catalogue: dict) -> None:
    ids = _expected_pages(catalogue)
    assert "core:terms.casing" in ids
    assert "core:orwell.not-un" in ids


def test_every_core_rule_of_the_built_catalogue_has_a_generated_page(
    catalogue: dict, pages: dict[str, str]
) -> None:
    missing = [i for i, path in _expected_pages(catalogue).items() if path not in pages]
    assert missing == []


def test_every_rule_page_belongs_to_a_core_rule_of_the_catalogue(
    catalogue: dict, pages: dict[str, str]
) -> None:
    generated = {
        path
        for path in pages
        if path.startswith("rules/") and not path.endswith("index.md")
    }
    assert generated == set(_expected_pages(catalogue).values())


def test_the_page_of_a_rule_sits_at_the_url_the_binary_prints(
    catalogue: dict,
) -> None:
    site = build_site.load_site()
    for rule in catalogue["rules"]:
        if rule["id"].startswith("core:"):
            local = rule["id"].removeprefix("core:")
            assert build_site.rule_url(rule["category"], local, site) == rule["url"]


@pytest.mark.parametrize(
    ("category", "local", "path"),
    [
        pytest.param("orwell", "orwell.not-un", "v3/rules/orwell/not-un/", id="orwell"),
        pytest.param(
            "prose-inflation",
            "prose-inflation.slop-lexicon",
            "v3/rules/prose-inflation/slop-lexicon/",
            id="hyphenated-category",
        ),
        pytest.param("terms", "terms.casing", "v3/rules/terms/casing/", id="casing"),
        pytest.param("demo", "hit", "v3/rules/demo/hit/", id="no-category-prefix"),
        pytest.param(
            "ste", "ste-words.spelling", "v3/rules/ste/ste-words.spelling/",
            id="prefix-without-dot",
        ),
    ],
)  # fmt: skip
def test_rule_url_follows_the_report_crate_rule(
    category: str, local: str, path: str
) -> None:
    # Expected paths come from crates/slopvac-report/tests/it/conformance.rs and the
    # rustdoc of `RenderOptions::rule_url`, not from the code under test.
    site = build_site.load_site()
    assert urlsplit(build_site.rule_url(category, local, site)).path.endswith(
        "/" + path
    )


def test_a_prebuilt_binary_named_by_the_environment_does_not_supply_the_pages(
    tmp_path: Path, monkeypatch: pytest.MonkeyPatch
) -> None:
    # A binary from another commit could list other rules than this checkout ships.
    stale = tmp_path / "slopvac-stale"
    stale.write_text(
        "#!/bin/sh\n"
        "echo '{\"schema_version\":3,\"plugin\":\"core\",\"plugins\":[],"
        "\"categories\":[],\"rules\":[]}'\n"
    )
    stale.chmod(0o755)
    monkeypatch.setenv("SLOPVAC_BIN", str(stale))
    build_site.rules_listing.cache_clear()
    try:
        ids = [r["id"] for r in build_site.rules_listing()["rules"]]
    finally:
        build_site.rules_listing.cache_clear()
    assert "core:terms.casing" in ids


def test_a_bad_project_config_above_the_temp_directory_does_not_reach_the_listing(
    tmp_path: Path, monkeypatch: pytest.MonkeyPatch
) -> None:
    # The command looks for the nearest slopvac.toml above its directory.
    project = tmp_path / "project"
    scratch = project / "tmp"
    scratch.mkdir(parents=True)
    (project / "slopvac.toml").write_text("this is [[[ not toml\n")
    monkeypatch.setenv("TMPDIR", str(scratch))
    monkeypatch.setattr(tempfile, "tempdir", None)
    result = build_site.isolated_run(
        build_site.slopvac_binary(), "rules", "--format", "json"
    )
    assert result.returncode == 0, result.stderr
    ids = [r["id"] for r in json.loads(result.stdout)["rules"]]
    assert "core:terms.casing" in ids


def test_a_malformed_rule_url_stops_the_build_without_echoing_it() -> None:
    # `rules-output.schema.json` accepts any nonempty url, and `urlsplit` raises on a
    # bracketed host that never closes. The build must stop with its own error.
    site = build_site.load_site()
    rule = {"id": "core:terms.casing", "url": "https://[::1/secret-token/v3/rules/terms/casing/"}
    with pytest.raises(build_site.RulesListingError) as caught:
        build_site._check_rule_url(rule, "rules/terms/casing.md", site)
    assert "core:terms.casing" in str(caught.value)
    assert "secret-token" not in str(caught.value)


def test_the_shared_registry_holds_every_schema_under_its_id() -> None:
    from plugin_pages import SchemaSet

    schemas = SchemaSet(build_site.SCHEMAS_DIR)
    registry = schemas.registry()
    for name, doc in schemas.raw.items():
        assert registry.contents(doc["$id"]) == doc, name


def test_a_listing_that_breaks_the_schema_still_stops_the_build() -> None:
    with pytest.raises(build_site.RulesListingError, match="does not match"):
        build_site._check_against_schema({"schema_version": 3})


_URL = re.compile(r"https?://\S+")
_REPO_PATH = re.compile(
    r"(?<![\w./-])(?:crates|docs|packages|scripts|schemas|evals|tests|site|fuzz|plugins|\.github)"
    r"(?:/[\w.-]+)+/?"
)
_FILE_NAME = re.compile(r"(?<![\w/-])[\w-]*\.?[\w-]+\.(?:md|json|ya?ml|toml|py|rs|ini|sh)\b")


# 2.x documents that the notes name and that now live only at the `v2.18.1` tag.
RETIRED_2X_DOCS = frozenset({"metrics.md"})


def _stale_pointers(note: str, tracked: set[str]) -> list[str]:
    """Repository paths and file names that ``note`` names and this branch lacks.

    A file name that follows the word "retired" names a 2.x artifact the note says is gone.
    """
    text = _URL.sub(" ", note)
    missing = []
    for match in _REPO_PATH.finditer(text):
        path = match.group(0).rstrip(".,;:)")
        if not (ROOT / path).exists():
            missing.append(path)
    for match in _FILE_NAME.finditer(text):
        if "retired" in text[max(0, match.start() - 24) : match.start()]:
            continue
        name = match.group(0)
        if name in RETIRED_2X_DOCS:
            continue
        if name not in tracked:
            missing.append(name)
    return missing


def test_the_pointer_check_flags_a_path_that_does_not_exist() -> None:
    note = "See crates/slopvac-context/src/builtin/genres.yaml and gone.md; the retired old.ini."
    assert _stale_pointers(note, {"here.md"}) == [
        "crates/slopvac-context/src/builtin/genres.yaml",
        "gone.md",
    ]


def test_a_citation_note_names_only_repository_paths_that_exist(catalogue: dict) -> None:
    tracked_paths = subprocess.run(
        ["git", "ls-files"], cwd=ROOT, capture_output=True, text=True, check=True
    ).stdout.splitlines()
    tracked = {Path(path).name for path in tracked_paths}
    stale = {
        rule["id"]: found
        for rule in catalogue["rules"]
        if (note := (rule.get("citation") or {}).get("note"))
        and (found := _stale_pointers(note, tracked))
    }
    assert stale == {}


def test_a_citation_note_is_shown_as_fenced_quoted_text() -> None:
    category = {"title": "Content shape"}
    rule = {
        "id": "core:demo.rule",
        "name": "Demo",
        "kind": "tokens",
        "severity": "warning",
        "scope": "sentence",
        "text_type": "prose",
        "message": "m",
        "citation": {"source": "A source.", "note": 'Quotes "over 100+" and "a wide range of".'},
    }
    page = build_site._rule_page(category, rule)
    assert "Note:\n\n```text\nQuotes \"over 100+\" and \"a wide range of\".\n```\n" in page
    assert page.index("A source.") < page.index("Note:")


def _headings(page: str) -> list[str]:
    return [line.removeprefix("## ") for line in page.splitlines() if line.startswith("## ")]


def _page_rule(**fields: object) -> dict[str, object]:
    return {
        "id": "core:demo.rule",
        "name": "Demo",
        "kind": "tokens",
        "severity": "warning",
        "scope": "sentence",
        "text_type": "prose",
        "message": "m",
        "fix": "Cut it.",
        "examples": [{"bad": "a b", "good": "a"}],
        "citation": {"source": "S."},
        **fields,
    }


def test_a_rule_without_what_or_why_keeps_the_fix_before_the_examples() -> None:
    page = build_site._rule_page({"title": "C"}, _page_rule())
    assert _headings(page) == ["Message", "Fix", "Examples", "Provenance"]


@pytest.mark.parametrize(
    ("fields", "reasons"),
    [
        pytest.param({"what": "Flags w.", "why": "Costs y."}, ["What it flags", "Why it matters"], id="both"),
        pytest.param({"why": "Costs y."}, ["Why it matters"], id="why-only"),
        pytest.param({"what": "Flags w."}, ["What it flags"], id="what-only"),
    ],
)
def test_a_rule_with_what_or_why_reads_what_why_examples_then_fix(
    fields: dict[str, str], reasons: list[str]
) -> None:
    page = build_site._rule_page({"title": "C"}, _page_rule(**fields))
    assert _headings(page) == ["Message", *reasons, "Examples", "Fix", "Provenance"]
    for value in fields.values():
        assert f"\n{value}\n" in page


def test_a_judgement_rule_heads_its_what_with_what_to_check() -> None:
    # A judgement rule produces no finding, so the page does not say what it flags.
    rule = _page_rule(kind="judgement", what="Asks the reviewer w.", why="Costs y.")
    page = build_site._rule_page({"title": "C"}, rule)
    assert _headings(page) == [
        "Message", "What to check", "Why it matters", "Examples", "Fix", "Provenance",
    ]


@pytest.mark.parametrize(
    "rule_id",
    ["core:ste-descriptive.information-not-gradual", "core:ste-descriptive.missing-key-word-structure"],
)
def test_a_rendered_judgement_page_says_what_to_check(
    catalogue: dict, pages: dict[str, str], rule_id: str
) -> None:
    [rule] = [r for r in catalogue["rules"] if r["id"] == rule_id]
    assert rule["kind"] == "judgement"
    headings = _headings(pages[_expected_pages(catalogue)[rule_id]])
    assert "What to check" in headings
    assert "What it flags" not in headings


def test_the_key_word_page_allows_a_key_phrase(catalogue: dict, pages: dict[str, str]) -> None:
    # The judgement question accepts a key word or a key phrase, and the summary says so too.
    rule_id = "core:ste-descriptive.missing-key-word-structure"
    page = pages[_expected_pages(catalogue)[rule_id]]
    what = page.split("## What to check\n\n", 1)[1].split("\n", 1)[0]
    assert "key word or key phrase" in what


def test_a_judgement_page_states_the_question_after_what_to_check() -> None:
    # The owner's `what` summarises the check; the question is the check the reviewer answers.
    rule = _page_rule(
        kind="judgement",
        what="Asks the reviewer w.",
        match={"kind": "judgement", "question": "Is it so?"},
    )
    page = build_site._rule_page({"title": "C"}, rule)
    section = page.split("## What to check\n\n", 1)[1].split("\n\n", 1)[0]
    assert section == "Asks the reviewer w. The reviewer asks: Is it so?"


def test_a_judgement_page_without_what_still_states_the_question() -> None:
    rule = _page_rule(kind="judgement", match={"kind": "judgement", "question": "Is it so?"})
    page = build_site._rule_page({"title": "C"}, rule)
    assert _headings(page) == ["Message", "What to check", "Examples", "Fix", "Provenance"]
    assert "\n\nThe reviewer asks: Is it so?\n" in page


def test_every_rendered_judgement_page_states_its_question(
    catalogue: dict, pages: dict[str, str]
) -> None:
    judgement = [r for r in _core_rules(catalogue) if r["kind"] == "judgement"]
    assert judgement
    paths = _expected_pages(catalogue)
    missing = []
    for rule in judgement:
        line = pages[paths[rule["id"]]].split("## What to check\n\n", 1)[1].split("\n", 1)[0]
        if not line.endswith(f"The reviewer asks: {build_site._text(rule['match']['question'])}"):
            missing.append(rule["id"])
    assert missing == []

def test_a_citation_note_keeps_no_unicode_dash() -> None:
    # The page gate counts Unicode dashes even inside a fence.
    rule = {
        "id": "core:demo.rule",
        "name": "Demo",
        "kind": "tokens",
        "severity": "warning",
        "scope": "sentence",
        "text_type": "prose",
        "message": "m",
        "citation": {"source": "S.", "note": "one \u2014 two \u2013 three"},
    }
    page = build_site._rule_page({"title": "C"}, rule)
    assert "one -- two -- three" in page
    assert "\u2014" not in page
    assert "\u2013" not in page


def test_a_citation_note_spells_out_a_dash_it_quotes_as_a_character(catalogue: dict) -> None:
    # The page turns Unicode dashes into `--`, so a note that quotes the character itself in
    # a code span would claim the wrong character. It names the code point instead.
    quoted = {
        rule["id"]: span
        for rule in catalogue["rules"]
        if (note := (rule.get("citation") or {}).get("note"))
        for span in re.findall(r"`([^`]*)`", note)
        if "\u2014" in span or "\u2013" in span
    }
    assert quoted == {}
    dash = next(r for r in catalogue["rules"] if r["id"].endswith(".no-unicode-dash"))
    page = build_site._rule_page({"title": "C"}, dash)
    assert "rewritten as the literal U+2014 character" in page


def _site_gate(
    pages: dict[str, str], tmp_path: Path, lint: str = "rules"
) -> tuple[int, list[dict]]:
    """Lint the pages under ``lint`` as the docs-site workflow does: on a copy with the
    recorded specimens of the rule pages blanked (``site_gate.py``), at
    ``docs/site-lint.toml``. Returns the exit code and the documents of the JSON report."""
    import site_gate

    root = tmp_path / "site-src"
    for rel, text in pages.items():
        target = root / rel
        target.parent.mkdir(parents=True, exist_ok=True)
        target.write_text(text, encoding="utf-8")
    gate = tmp_path / "site-gate"
    assert _SPECIMENS, "the pages fixture recorded no specimen"
    site_gate.prepare(root, gate, {k: v for k, v in _SPECIMENS.items() if k in pages})
    result = subprocess.run(
        [
            str(build_site.slopvac_binary()),
            "lint",
            str(gate / lint),
            "--config",
            str(ROOT / "docs" / "site-lint.toml"),
            "--format",
            "json",
        ],
        env={
            "PATH": os.environ.get("PATH", ""),
            "HOME": str(tmp_path),
            "XDG_CONFIG_HOME": str(tmp_path),
            "XDG_CACHE_HOME": str(tmp_path),
            "XDG_DATA_HOME": str(tmp_path),
            "XDG_STATE_HOME": str(tmp_path),
            "SLOPVAC_OFFLINE": "1",
            "SLOPVAC_NO_UPDATE_CHECK": "1",
        },
        capture_output=True,
        text=True,
        check=False,
        cwd=tmp_path,
    )
    assert result.stdout, result.stderr
    return result.returncode, json.loads(result.stdout)["documents"]


def _document(documents: list[dict], page: str) -> dict:
    (found,) = [d for d in documents if d["path"].endswith("/" + page)]
    return found


def _rule_findings(document: dict, rule: str) -> list[int]:
    return [f["line"] for f in document["findings"] if f["rule_id"] == rule]


def test_every_rule_page_passes_the_docs_site_page_lint(
    pages: dict[str, str], tmp_path: Path
) -> None:
    code, documents = _site_gate(pages, tmp_path)
    failed = [(d["path"], d["gate"]["reasons"]) for d in documents if not d["gate"]["passed"]]
    assert (code, failed) == (0, [])


def test_the_recorded_specimens_of_a_rule_page_are_its_example_texts(
    catalogue: dict, pages: dict[str, str]
) -> None:
    # Each recorded range is a whole fence whose body is one example text, and every example
    # text the page shows is recorded: nothing else on a rule page is blanked.
    for rule in _core_rules(catalogue):
        local = rule["id"].split(":", 1)[1]
        category = local.split(".", 1)[0]
        path = build_site.rule_page_path(category, local)
        if path not in pages:
            continue
        lines = pages[path].split("\n")
        bodies = [
            "\n".join(lines[first : last - 1]) for first, last in _SPECIMENS.get(path, [])
        ]
        expected = []
        for example in rule.get("examples") or []:
            expected.append(example["bad"].strip("\n"))
            keep = (example.get("note") or "").startswith("preserve:")
            if not keep and (example.get("good") or "").strip():
                expected.append(example["good"].strip("\n"))
        assert (path, bodies) == (path, expected)


DASH_PAGE = "rules/prose-format/no-unicode-dash.md"
CONFLICT_PAGE = "rules/prose-craft/conflict-markers.md"


def test_a_rule_page_shows_its_specimens_and_the_gate_reads_none_of_them(
    catalogue: dict, pages: dict[str, str], tmp_path: Path
) -> None:
    # The published page keeps each example as written; the gate blanks only those lines.
    dash = next(r for r in catalogue["rules"] if r["id"] == "core:prose-format.no-unicode-dash")
    specimens = [e["bad"] for e in dash["examples"]]
    assert sum(t.count("\u2014") + t.count("\u2013") for t in specimens) > 1
    assert all(t in pages[DASH_PAGE] for t in specimens)
    assert "<<<<<<< HEAD" in pages[CONFLICT_PAGE]
    _, documents = _site_gate(pages, tmp_path)
    assert _rule_findings(_document(documents, DASH_PAGE), dash["id"]) == []
    assert _rule_findings(
        _document(documents, CONFLICT_PAGE), "core:prose-craft.conflict-markers"
    ) == []


def test_a_specimen_moved_into_the_page_prose_still_fails_the_gate(
    pages: dict[str, str], tmp_path: Path
) -> None:
    # The same text outside a marked fence is authored prose: it reports at its own line,
    # and two dashes break the page ceiling of one.
    dash_line = len(pages[DASH_PAGE].splitlines()) + 2
    conflict_line = len(pages[CONFLICT_PAGE].splitlines()) + 2
    moved = {
        DASH_PAGE: pages[DASH_PAGE] + "\nThe loader retries \u2014 twice \u2014 at most.\n",
        CONFLICT_PAGE: pages[CONFLICT_PAGE] + "\n<<<<<<< HEAD\n",
    }
    code, documents = _site_gate(moved, tmp_path)
    dash = _document(documents, DASH_PAGE)
    assert code == 1
    assert dash["gate"]["reasons"] == ["2 Unicode dash(es), limit 1"]
    assert _rule_findings(dash, "core:prose-format.no-unicode-dash") == [dash_line, dash_line]
    assert _rule_findings(
        _document(documents, CONFLICT_PAGE), "core:prose-craft.conflict-markers"
    ) == [conflict_line]


def test_the_gate_blanks_a_specimen_of_a_rule_page_and_no_fence_of_another_page(
    catalogue: dict, pages: dict[str, str], tmp_path: Path
) -> None:
    # The same fence, with the old marker line before it, on a generated rule page and on a
    # page the renderer did not record. Only the fences the renderer recorded are blanked.
    import site_gate

    rule = next(r for r in catalogue["rules"] if r["id"] == "core:prose-craft.conflict-markers")
    specimen = rule["examples"][2]["bad"]
    lines = pages[CONFLICT_PAGE].split("\n")
    (fence,) = [
        lines[first - 1 : last]
        for first, last in _SPECIMENS[CONFLICT_PAGE]
        if "\n".join(lines[first : last - 1]) == specimen
    ]
    other = "\n".join(["# A guide", "", "<!-- specimen -->", *fence, ""])
    _, documents = _site_gate(
        {CONFLICT_PAGE: pages[CONFLICT_PAGE], "guides/specimen.md": other}, tmp_path, lint="."
    )
    gated = tmp_path / "site-gate"
    blanked = site_gate.blank_specimens(pages[CONFLICT_PAGE], _SPECIMENS[CONFLICT_PAGE])
    assert specimen not in blanked
    assert (gated / CONFLICT_PAGE).read_text(encoding="utf-8") == blanked
    assert (gated / "guides" / "specimen.md").read_text(encoding="utf-8") == other
    conflict = "core:prose-craft.conflict-markers"
    assert _rule_findings(_document(documents, CONFLICT_PAGE), conflict) == []
    # The guide's fence holds the three markers of the specimen, on lines 5, 7 and 9.
    assert _rule_findings(_document(documents, "guides/specimen.md"), conflict) == [5, 7, 9]
