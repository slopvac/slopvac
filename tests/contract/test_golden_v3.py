"""The golden suite is complete, pinned, replayable and runnable against a binary."""

from __future__ import annotations

import copy
import datetime
import importlib.util
import json
import sys
import tomllib
from pathlib import Path

import pytest

ROOT = Path(__file__).resolve().parents[2]
_spec = importlib.util.spec_from_file_location(
    "golden", ROOT / "scripts" / "contract" / "golden.py"
)
assert _spec is not None and _spec.loader is not None
golden = importlib.util.module_from_spec(_spec)
sys.modules["golden"] = golden
_spec.loader.exec_module(golden)

INPUTS = golden.load_inputs()
IDS = [i["id"] for i in INPUTS]
# The real ``deltas_for``, which the autouse fixture below wraps in a per-test cache.
REAL_DELTAS_FOR = golden.deltas_for


@pytest.fixture(autouse=True)
def _validated_deltas_once_per_test(monkeypatch):
    """Validate the reviewed deltas once per test, not once per expectation.

    ``golden.expected`` calls ``deltas_for`` for every input, and each call parses
    ``deltas.toml`` and checks every delta again. A test that builds the expectation of the
    whole corpus did that more than a thousand times, and the parse alone took two minutes.
    The cache is per test and keyed on what the call reads, so a test that patches
    ``load_deltas``, ``load_inputs`` or ``DELTAS_TOML`` gets a fresh validation. Callers get
    a deep copy, so each owns its nested values as before.
    """
    real = golden.deltas_for
    cache: dict = {}

    def deltas_for(mode, flavor, reviewed=None):
        if reviewed is not None or flavor == "2x":
            return real(mode, flavor, reviewed)
        path = golden.DELTAS_TOML
        stamp = path.stat().st_mtime_ns if path.is_file() else None
        key = (mode, flavor, golden.load_deltas, golden.load_inputs, path, stamp)
        if key not in cache:
            cache[key] = real(mode, flavor, None)
        return copy.deepcopy(cache[key])

    monkeypatch.setattr(golden, "deltas_for", deltas_for)


# --- inputs and golden files ------------------------------------------


def test_input_ids_are_unique():
    assert len(IDS) == len(set(IDS))


@pytest.mark.parametrize("entry", INPUTS, ids=IDS)
def test_input_matches_its_recorded_hash(entry):
    assert golden.sha256(ROOT / entry["path"]) == entry["sha256"]


def test_inputs_manifest_equals_regenerated_output():
    assert golden.INPUTS_TOML.read_text("utf-8") == golden.render_inputs(
        golden.input_entries()
    )


def test_format_fixtures_cover_mdx_html_rst_and_two_comment_languages():
    formats = {i["language"]: i for i in INPUTS if i["tier"] == "formats"}
    assert set(formats) == {"mdx", "html", "rst", "python", "javascript"}
    assert {formats[k]["surface"] for k in ("python", "javascript")} == {
        "code-comments"
    }
    assert {formats[k]["surface"] for k in ("mdx", "html", "rst")} == {"prose"}


CORPUS = [i for i in INPUTS if i["tier"] == "corpus"]


def test_corpus_tier_is_every_third_small_human_markdown_document_by_id():
    manifest = json.loads((ROOT / "evals" / "manifest.json").read_text("utf-8"))
    small = sorted(
        d["id"]
        for d in manifest["documents"]
        if d["origin"] == "human"
        and d["format"] == "markdown"
        and d["committed"]
        and d["bytes"] <= 4096
        and d["genre"] != "vendor-docs"
    )
    assert [i["id"] for i in CORPUS] == [f"corpus-{d}" for d in small[::3]]
    assert 10 <= len(CORPUS) <= 20


def test_corpus_tier_leaves_out_vendor_docs():
    manifest = json.loads((ROOT / "evals" / "manifest.json").read_text("utf-8"))
    vendor = {
        f"corpus-{d['id']}"
        for d in manifest["documents"]
        if d["genre"] == "vendor-docs"
        and d["format"] == "markdown"
        and d["committed"]  # a pending model-twin slot has no text, so no bytes
        and d["bytes"] <= 4096
    }
    # The slice has small Markdown documents, so the exclusion is exercised.
    assert vendor
    assert not vendor & {i["id"] for i in CORPUS}


def test_corpus_inputs_keep_the_sha256_that_the_eval_manifest_pins():
    manifest = json.loads((ROOT / "evals" / "manifest.json").read_text("utf-8"))
    pinned = {f"corpus-{d['id']}": d["sha256"] for d in manifest["documents"]}
    assert {i["id"]: i["sha256"] for i in CORPUS} == {
        i["id"]: pinned[i["id"]] for i in CORPUS
    }


def test_corpus_documents_are_staged_as_markdown(captured):
    staged = {f for c in captured("parity", "3x") for f in c["files"]}
    assert {f"{i['id']}.md" for i in CORPUS} <= staged


@pytest.mark.parametrize("profile", golden.PROFILES)
def test_every_input_has_a_golden_file(profile):
    missing = [i for i in IDS if not golden.golden_path(profile, i).is_file()]
    assert missing == []


@pytest.mark.parametrize("profile", golden.PROFILES)
def test_every_run_group_has_a_run_record(profile):
    groups = {golden.group_key(i) for i in INPUTS}
    assert set(json.loads(golden.runs_path(profile).read_text("utf-8"))) == groups


def test_no_golden_file_lacks_an_input():
    for profile in golden.PROFILES:
        stems = {p.stem for p in (golden.GOLDEN / "parity" / profile).glob("*.json")}
        assert stems == set(IDS)




# --- how a binary is run ---------------------------------------------------

FAKE = (
    "import json, os, sys\n"
    "json.dump({'argv': sys.argv[1:], 'files': sorted(os.listdir('.')),\n"
    "           'config': open(sys.argv[sys.argv.index('--config') + 1]).read()},\n"
    "          open(os.environ['GOLDEN_CAPTURE'] + '/' + str(len(os.listdir(os.environ['GOLDEN_CAPTURE']))) + '.json', 'w'))\n"
    "print(json.dumps({'schema_version': 3, 'summary': {}, 'documents': []}))\n"
)


@pytest.fixture
def captured(tmp_path, monkeypatch):
    shim = tmp_path / "fake.py"
    shim.write_text(FAKE, encoding="utf-8")
    out = tmp_path / "captures"
    out.mkdir()
    monkeypatch.setenv("GOLDEN_CAPTURE", str(out))

    def run(mode, flavor, profile="normal"):
        for old in out.iterdir():
            old.unlink()
        golden.run_binary(f"{sys.executable} {shim}", mode, profile, INPUTS, flavor)
        return [json.loads(p.read_text("utf-8")) for p in sorted(out.iterdir())]

    return run


# --- check against a replayed 2.x candidate ----------------------------------

# The 2.x reference's output for two inputs, recorded at the oracle tag. Replayed unchanged it
# passes `check`; each test below changes one value that only the real check path compares.
REPLAY = Path(__file__).parent / "fixtures" / "golden_2x_replay.json"
SMALL_SUITE = ("format-mdx", "format-html")


@pytest.fixture
def small_suite(monkeypatch):
    """Narrow the golden suite and its recorded runs to ``SMALL_SUITE``."""
    inputs = [e for e in golden.load_inputs() if e["id"] in SMALL_SUITE]
    assert [e["id"] for e in inputs] == list(SMALL_SUITE)
    groups = {golden.group_key(e) for e in inputs}
    assert len(groups) == len(inputs)
    full_runs = golden.expected_runs_with
    monkeypatch.setattr(golden, "load_inputs", lambda: inputs)
    # The deltas file names inputs outside the small suite, so the full-suite test
    # `test_the_stored_baseline_of_each_derived_delta_is_the_one_the_goldens_give` checks
    # its stored baselines.
    monkeypatch.setattr(golden, "stale_baselines", lambda text: [])
    # `check` reads `expected_runs_with` directly and `expected_runs` calls it, so narrowing
    # it narrows both.
    monkeypatch.setattr(
        golden,
        "expected_runs_with",
        lambda *a, **k: {g: r for g, r in full_runs(*a, **k).items() if g in groups},
    )
    return inputs


def _named(text):
    """The small-suite input ids a report line names."""
    return {i for i in SMALL_SUITE if f"/{i}:" in text}


# The recorded 2.x output stays as the oracle emitted it; the shim brings it to the current
# golden through this allowlist and nothing else. Each entry names the ruling that moved the
# golden away from the 2.x text.
REPLAY_ALLOWLIST = (
    # Lead ruling 2026-12-26 (slopvac-sc49.29, PR #1788): the matched text quoted in a finding
    # message is trimmed of leading and trailing white space, so 2.x's `We  --` reads `We --`.
    # A match of only white space keeps its text.
    "for d in r['documents']:\n"
    "    for f in d['findings']:\n"
    "        m = f['matched_text']\n"
    "        if m.strip() and m != m.strip():\n"
    "            f['message'] = f['message'].replace(m, m.strip(), 1)\n"
)


def _replay(tmp_path, body=""):
    """A candidate that prints the recorded 2.x output after running `body` on `r` and `code`.

    ``REPLAY_ALLOWLIST`` runs first, so `body` changes the output the golden expects.
    """
    shim = tmp_path / "replay.py"
    shim.write_text(
        "import json, sys\n"
        "from pathlib import Path\n"
        "a = sys.argv[1:]\n"
        f"runs = json.loads(Path({str(REPLAY)!r}).read_text(encoding='utf-8'))['runs']\n"
        "profile = a[a.index('--profile') + 1]\n"
        "(run,) = [v for k, v in runs.items() if k.split('/')[0] == profile\n"
        "          and any(Path(x).name == k.split('/')[1] for x in a)]\n"
        "r, code = run['report'], run['exit']\n"
        + REPLAY_ALLOWLIST
        + body
        + "print(json.dumps(r))\nsys.exit(code)\n",
        encoding="utf-8",
    )
    return f"{sys.executable} {shim}"


def test_check_passes_the_unchanged_replay(small_suite, tmp_path, capsys):
    code = golden.main(["check", "--candidate", _replay(tmp_path), "--flavor", "2x"])
    assert code == 0, capsys.readouterr().err


@pytest.mark.parametrize(
    "change",
    [
        "f['rule_id'] = f['rule_id'] + '-renamed'",
        "f['line'] = f['line'] + 1",
        "f['column'] = f['column'] + 1",
        "f['severity'] = 'error' if f['severity'] != 'error' else 'warning'",
        "f['message'] = f['message'] + ' changed'",
    ],
)
def test_check_fails_for_a_replayed_finding_outside_the_allowlist(
    small_suite, tmp_path, capsys, change
):
    body = (
        "for d in r['documents']:\n"
        "    if d['path'].endswith('.mdx'):\n"
        "        f = d['findings'][0]\n"
        f"        {change}\n"
    )
    code = golden.main(["check", "--candidate", _replay(tmp_path, body), "--flavor", "2x"])
    assert code == 1
    err = capsys.readouterr().err
    assert _named(err) == {"format-mdx"}, err
    assert [p for p in golden.PROFILES if f"parity/{p}/format-mdx: differs in" in err] == list(
        golden.PROFILES
    ), err


def test_check_fails_for_a_candidate_with_a_different_gate(small_suite, tmp_path, capsys):
    body = "for d in r['documents']:\n    d['passed'] = not d['passed']\n"
    code = golden.main(["check", "--candidate", _replay(tmp_path, body), "--flavor", "2x"])
    assert code == 1
    err = capsys.readouterr().err
    assert "differs in" in err
    assert _named(err) == set(SMALL_SUITE), err


def test_check_fails_when_only_the_run_summary_differs(small_suite, tmp_path, capsys):
    body = "r['summary']['score'] = r['summary']['score'] - 1\n"
    code = golden.main(["check", "--candidate", _replay(tmp_path, body), "--flavor", "2x"])
    assert code == 1
    err = capsys.readouterr().err
    assert "summary differs in ['score']" in err
    assert "differs in ['" not in err.replace("summary differs in", "")
    assert _named(err) == set()


def test_check_fails_when_only_the_process_exit_status_differs(
    small_suite, tmp_path, capsys
):
    body = "code = 0 if code == 1 else code\n"
    code = golden.main(["check", "--candidate", _replay(tmp_path, body), "--flavor", "2x"])
    assert code == 1
    assert "exit status 0, expected 1" in capsys.readouterr().err


@pytest.mark.parametrize("mode", ["parity", "preserve"])
def test_a_3x_candidate_runs_the_legacy_style_in_parity_and_preserve(captured, mode):
    for call in captured(mode, "3x"):
        assert 'styles = ["core:legacy-normal"]' in call["config"]
        assert 'profile = "normal"' in call["config"]
        assert "--profile" not in call["argv"]


def test_a_3x_candidate_runs_the_default_styles_in_policy_mode(captured):
    for call in captured("policy", "3x"):
        assert "styles" not in call["config"]
        assert 'profile = "normal"' in call["config"]
        assert "--profile" not in call["argv"]


def test_a_2x_reference_gets_a_profile_flag_and_a_config_with_spelling_off(captured):
    for call in captured("parity", "2x", "strict"):
        assert tomllib.loads(call["config"]) == {"rules": {"ste-words.spelling": "off"}}
        assert call["argv"][call["argv"].index("--profile") + 1] == "strict"


def test_each_surface_runs_once_and_code_comments_are_selected_explicitly(captured):
    modes = sorted(
        c["argv"][c["argv"].index("--mode") + 1] for c in captured("parity", "3x")
    )
    assert modes == [
        "code-comments",
        "code-comments",
        "prose",
        "prose",
        "prose",
        "prose",
    ]


def test_staged_files_keep_their_real_extension(captured):
    staged = {f for c in captured("parity", "3x") for f in c["files"]}
    for name in (
        "format-mdx.mdx",
        "format-html.html",
        "format-rst.rst",
        "format-python-comments.py",
        "format-javascript-comments.js",
    ):
        assert name in staged


# --- replay and runner -----------------------------------------------------


# --- projection ------------------------------------------------------------

SOURCE = "Café ok. The cache is bad.\n".encode()


def _doc_2x(**finding):
    base = {
        "path": "a.md",
        "line": 1,
        "column": 10,
        "end_column": 19,
        "rule_id": "ste-sentences.x",
        "category": "ste-sentences",
        "severity": "warning",
        "message": "m",
        "ai_signal": "none",
        "matched_text": "The cache",
        "replacement": None,
    }
    return {
        "path": "a.md",
        "profile": "normal",
        "words": 6,
        "sentences": 2,
        "paragraphs": 1,
        "total_findings": 1,
        "errors": 0,
        "warnings": 1,
        "suggestions": 0,
        "per_100_words": 1.0,
        "score": 90.0,
        "passed": True,
        "failure_reasons": [],
        "categories": [],
        "unchecked": ["note"],
        "ai_register": {},
        "prose": {},
        "findings": [{**base, **finding}],
    }


def test_2x_finding_gets_a_byte_span_for_code_point_columns():
    projected = golden.project_document(_doc_2x(), SOURCE, 1)
    # "Café ok. " is 9 code points and 10 bytes, so the match starts at byte 10.
    assert projected["findings"][0]["span"] == {"start": 10, "end": 19}


def test_2x_finding_with_a_masked_match_keeps_line_and_column_only():
    doc = _doc_2x(matched_text="The ***** x", end_column=20)
    finding = golden.project_document(doc, SOURCE, 1)["findings"][0]
    assert (finding["line"], finding["column"]) == (1, 10)
    assert (finding["span"], finding["end_line"], finding["end_column"]) == (
        None,
        None,
        None,
    )


def test_2x_and_v3_reports_project_to_the_same_document():
    two = golden.project_document(_doc_2x(), SOURCE, 1)
    v3 = _doc_2x()
    # 2.x had no `spelling` category; the projection adds its empty row, as 3.x lists it.
    v3["categories"] = [dict(c) for c in two["categories"]]
    v3["gate"] = {"passed": True, "reasons": []}
    v3["unchecked"] = [{"code": "note", "level": "info", "message": "note"}]
    f = v3["findings"][0]
    f.update(rule_id="core:ste-sentences.x", end_line=1, span={"start": 10, "end": 19})
    f.pop("replacement")
    assert golden.project_document(v3, SOURCE, 3) == two


@pytest.mark.parametrize(
    ("source", "line", "column", "offset"),
    [
        # "Café " is 5 code points and 6 bytes, so column 6 starts at byte 6.
        pytest.param("Café ok.\n", 1, 6, 6, id="multibyte"),
        # "one\r\n" is 5 bytes, so column 1 of line 2 is byte 5 and the text has no final newline.
        pytest.param("one\r\ntwo", 2, 1, 5, id="crlf-last-line"),
        # The BOM is 3 bytes in offsets but no column: column 2 is "i", after "\ufeffH" (4 bytes).
        pytest.param("\ufeffHi\nyo", 1, 2, 4, id="bom"),
    ],
)
def test_v3_metric_finding_without_a_range_is_a_point_at_its_offset(
    source, line, column, offset
):
    doc = _doc_2x()
    f = doc["findings"][0]
    f.update(rule_id="core:metric.x", line=line, column=column, matched_text="")
    f.pop("end_column")
    f.pop("replacement")
    doc["gate"] = {"passed": True, "reasons": []}
    finding = golden.project_document(doc, source.encode(), 3)["findings"][0]
    assert finding["span"] == {"start": offset, "end": offset}
    assert (finding["end_line"], finding["end_column"]) == (line, column)


def test_multi_edit_fix_has_no_2x_replacement():
    doc = _doc_2x()
    f = doc["findings"][0]
    f.update(rule_id="core:a.b", end_line=1, span={"start": 10, "end": 19})
    f["fix"] = {
        "edits": [
            {"start": 10, "end": 12, "text": "a"},
            {"start": 13, "end": 15, "text": "b"},
        ]
    }
    doc["gate"] = {"passed": True, "reasons": []}
    with pytest.raises(ValueError, match="multi-edit"):
        golden.project_document(doc, SOURCE, 3)


def test_a_document_with_an_unchecked_note_exits_2_whatever_its_gate():
    assert golden.exit_for({"unchecked": ["x"], "gate": {"passed": False}}) == 2
    assert golden.exit_for({"unchecked": [], "gate": {"passed": False}}) == 1
    assert golden.exit_for({"unchecked": [], "gate": {"passed": True}}) == 0


# --- what only 3.x reports -------------------------------------------------

MARKDOWN_INPUT = next(e for e in INPUTS if golden.group_key(e) == "prose:markdown")


def _category(name):
    return {
        "category": name,
        "findings": 0,
        "errors": 0,
        "warnings": 0,
        "suggestions": 0,
        "per_100_words": 0.0,
        "score": 100.0,
    }


def _doc_3(**fields):
    """The v3 form of ``_doc_2x``: same counts, a gate object and notice entries."""
    doc = _doc_2x()
    doc.update(gate={"passed": True, "reasons": []}, unchecked=[])
    f = doc["findings"][0]
    f.update(rule_id="core:ste-sentences.x", end_line=1, span={"start": 10, "end": 19})
    f.pop("replacement")
    return {**doc, **fields}


def _report(schema_version, doc):
    return {
        "schema_version": schema_version,
        "summary": {"score": doc["score"], "categories": doc["categories"]},
        "documents": [doc],
    }


def _binary(tmp_path, report, exit_code=0):
    """A command that prints ``report`` with one copy of its document per linted file."""
    recorded = tmp_path / "report.json"
    recorded.write_text(json.dumps(report), encoding="utf-8")
    script = tmp_path / "binary.py"
    script.write_text(
        "import json, sys\n"
        f"report = json.loads(open({str(recorded)!r}, encoding='utf-8').read())\n"
        "names = sys.argv[2 : sys.argv.index('--config')]\n"
        "doc = report['documents'][0]\n"
        "report['documents'] = [{**doc, 'path': n, 'findings': []} for n in names]\n"
        "print(json.dumps(report))\n"
        f"sys.exit({exit_code})\n",
        encoding="utf-8",
    )
    return f"{sys.executable} {script}"


def test_categories_that_only_3x_reports_are_outside_the_projection():
    shared = [_category("ste-sentences")]
    only_3x = [_category("terms"), _category("diagram")]
    two = golden.project_report(
        _report(1, {**_doc_2x(), "categories": shared}), 0, {"a.md": SOURCE}
    )
    v3 = _doc_3(
        categories=shared + only_3x,
        unchecked=[{"level": "info", "message": "note"}],
    )
    report = _report(3, v3)
    report["summary"]["categories"] = [*shared, *only_3x]
    assert golden.project_report(report, 0, {"a.md": SOURCE}) == two


def test_the_run_record_of_a_3x_binary_drops_the_3x_only_categories(tmp_path):
    doc = _doc_3(
        categories=[
            _category("ste-sentences"),
            _category("terms"),
            _category("diagram"),
        ]
    )
    results, runs = golden.run_binary(
        _binary(tmp_path, _report(3, doc)), "parity", "normal", [MARKDOWN_INPUT]
    )
    (run,) = runs.values()
    assert [c["category"] for c in run["summary"]["categories"]] == ["ste-sentences"]
    (result,) = results.values()
    assert [c["category"] for c in result["document"]["categories"]] == [
        "ste-sentences"
    ]


def test_no_recorded_golden_holds_a_3x_only_category():
    """Dropping the 3.x-only categories leaves the recorded parity golden as it is."""
    assert sorted(golden.V3_ONLY_CATEGORIES) == ["diagram", "terms"]
    for path in (golden.GOLDEN / "parity").rglob("*.json"):
        doc = json.loads(path.read_text(encoding="utf-8"))["document"]
        assert (
            not {c["category"] for c in doc["categories"]} & golden.V3_ONLY_CATEGORIES
        )
    for path in (golden.GOLDEN / "runs").glob("*.json"):
        for run in json.loads(path.read_text(encoding="utf-8")).values():
            names = {c["category"] for c in run["summary"]["categories"]}
            assert not names & golden.V3_ONLY_CATEGORIES


@pytest.mark.parametrize(
    ("level", "passed", "exit_code"),
    [
        pytest.param("info", True, 0, id="info-passed"),
        pytest.param("info", False, 1, id="info-failed"),
        pytest.param("warning", True, 2, id="warning"),
    ],
)
def test_only_a_warning_level_3x_entry_makes_a_document_incomplete(
    tmp_path, level, passed, exit_code
):
    entry = {"code": "comment-rules-not-run", "level": level, "message": "note"}
    doc = _doc_3(gate={"passed": passed, "reasons": []}, unchecked=[entry])
    results, _ = golden.run_binary(
        _binary(tmp_path, _report(3, doc)), "parity", "normal", [MARKDOWN_INPUT]
    )
    (result,) = results.values()
    assert result["exit_code"] == exit_code
    # The projection keeps the message alone, as the recorded golden holds it.
    assert result["document"]["unchecked"] == ["note"]


@pytest.mark.parametrize(
    "level",
    [
        pytest.param("<missing>", id="missing"),
        pytest.param(None, id="null"),
        pytest.param("notice", id="unknown"),
        pytest.param("INFO", id="wrong-case"),
        pytest.param(1, id="non-string"),
    ],
)
def test_a_3x_entry_without_the_info_level_makes_a_document_incomplete(tmp_path, level):
    entry = {"code": "x", "message": "note"}
    if level != "<missing>":
        entry["level"] = level
    doc = _doc_3(gate={"passed": True, "reasons": []}, unchecked=[entry])
    results, _ = golden.run_binary(
        _binary(tmp_path, _report(3, doc)), "parity", "normal", [MARKDOWN_INPUT]
    )
    (result,) = results.values()
    assert result["exit_code"] == 2


def test_a_2x_string_entry_still_makes_a_document_incomplete(tmp_path):
    doc = {**_doc_2x(), "unchecked": ["note"]}
    results, _ = golden.run_binary(
        _binary(tmp_path, _report(1, doc)), "parity", "normal", [MARKDOWN_INPUT], "2x"
    )
    (result,) = results.values()
    assert result["exit_code"] == 2


@pytest.mark.parametrize(
    ("matched", "replacement", "cased"),
    [
        pytest.param("start", "begin", "begin", id="lower"),
        pytest.param("Start", "begin", "Begin", id="sentence-initial"),
        pytest.param("START", "begin", "BEGIN", id="all-caps"),
        pytest.param("2FA", "two-factor", "TWO-FACTOR", id="caps-and-digits"),
        pytest.param("Utilize it", "use it", "Use it", id="mixed-case"),
        pytest.param("start", None, None, id="no-replacement"),
        # Python 3.14 (Unicode 16) and the pinned Rust (Unicode 17) disagree on
        # whether U+16EA0 is upper-case, so only ASCII letters decide the case.
        pytest.param("\U00016ea0", "begin", "begin", id="unicode-17-letter"),
        pytest.param("Ünder", "begin", "begin", id="non-ascii-capital"),
        pytest.param("ÜNDER", "begin", "BEGIN", id="ascii-caps-beside-non-ascii"),
        pytest.param("Start", "élan", "élan", id="non-ascii-replacement-head"),
        pytest.param("START", "ünder", "üNDER", id="non-ascii-replacement-caps"),
    ],
)
def test_a_3x_check_cases_the_recorded_replacement_like_its_match(
    tmp_path, monkeypatch, matched, replacement, cased
):
    finding = {"matched_text": matched, "replacement": replacement}
    recorded = {
        "exit_code": 0,
        "document": {"unchecked": [], "gate": {"passed": True}, "findings": [finding]},
    }
    path = tmp_path / "golden.json"
    path.write_text(golden.render_golden(recorded), encoding="utf-8")
    monkeypatch.setattr(golden, "golden_path", lambda profile, input_id: path)
    monkeypatch.setattr(golden, "load_deltas", list)

    def replacement_for(flavor):
        want = golden.expected("parity", "normal", "x", flavor)
        return want["document"]["findings"][0]["replacement"]

    assert replacement_for("3x") == cased
    # The 2.x reference reports the replacement as the rule gives it, and the file stays.
    assert replacement_for("2x") == replacement
    assert json.loads(path.read_text(encoding="utf-8")) == recorded


# --- policy deltas ---------------------------------------------------------


def _finding(rule_id, line, column, **kw):
    return {
        "rule_id": rule_id,
        "line": line,
        "column": column,
        "end_line": line,
        "end_column": column + 4,
        "severity": "warning",
        **kw,
    }


def _base(passed=True):
    return {
        "exit_code": 0 if passed else 1,
        "document": {
            "score": 90.0,
            "unchecked": [],
            "gate": {"passed": passed, "reasons": [] if passed else ["x"]},
            "findings": [
                _finding("core:a.b", 3, 1),
                _finding("core:a.c", 5, 1, severity="error"),
                _finding("core:ste-verbs.complex-tense", 5, 10),
                _finding("core:ste-verbs.complex-tense", 5, 30),
            ],
        },
    }


def _delta(**kw):
    return {
        "input": "x",
        "profile": "normal",
        "rule_id": "core:a.b",
        "line": 3,
        "column": 1,
        "kind": "removed",
        "reason": "r",
        **kw,
    }


def _rules(result):
    return [
        (f["rule_id"], f["line"], f["column"]) for f in result["document"]["findings"]
    ]


def test_removed_delta_drops_the_finding():
    out = golden.apply_deltas(_base(), "normal", "x", [_delta()])
    assert ("core:a.b", 3, 1) not in _rules(out)


def test_changed_delta_patches_the_finding_and_the_document():
    out = golden.apply_deltas(
        _base(),
        "normal",
        "x",
        [
            _delta(
                kind="changed", set={"severity": "suggestion"}, document={"score": 95.0}
            )
        ],
    )
    assert out["document"]["findings"][0]["severity"] == "suggestion"
    assert out["document"]["score"] == 95.0


def test_changed_delta_clears_the_keys_it_lists():
    base = _base()
    base["document"]["findings"][0]["replacement"] = "begin"
    out = golden.apply_deltas(
        base, "normal", "x", [_delta(kind="changed", clear=["replacement"])]
    )
    assert out["document"]["findings"][0]["replacement"] is None


@pytest.mark.parametrize(
    ("extra", "error"),
    [
        ({"set": {"severity": "error"}, "clear": ["severity"]}, "both"),
        ({"clear": ["no_such_key"]}, "unknown"),
    ],
)
def test_changed_delta_refuses_a_bad_clear(extra, error):
    with pytest.raises(ValueError, match=error):
        golden.apply_deltas(_base(), "normal", "x", [_delta(kind="changed", **extra)])


def test_added_delta_clears_the_keys_it_lists():
    finding = _finding("core:a.d", 7, 1)
    out = golden.apply_deltas(
        _base(),
        "normal",
        "x",
        [_delta(kind="added", finding=finding, clear=["replacement"])],
    )
    added = next(f for f in out["document"]["findings"] if f["rule_id"] == "core:a.d")
    assert added == {**finding, "replacement": None}


@pytest.mark.parametrize(
    ("clear", "error"), [(["severity"], "both"), (["no_such_key"], "unknown")]
)
def test_added_delta_refuses_a_bad_clear(clear, error):
    delta = _delta(kind="added", finding=_finding("core:a.d", 7, 1), clear=clear)
    with pytest.raises(ValueError, match=error):
        golden.apply_deltas(_base(), "normal", "x", [delta])


def test_delta_for_another_input_is_ignored():
    base = _base()
    assert golden.apply_deltas(base, "normal", "y", [_delta()]) == base


def test_delta_that_matches_no_finding_is_an_error():
    with pytest.raises(ValueError, match="one finding"):
        golden.apply_deltas(_base(), "normal", "x", [_delta(line=99)])


def test_delta_without_a_column_is_an_error():
    d = _delta()
    del d["column"]
    with pytest.raises(ValueError, match="needs a column"):
        golden.apply_deltas(_base(), "normal", "x", [d])


def test_delta_picks_one_of_two_matches_of_one_rule_on_one_line_by_column():
    out = golden.apply_deltas(
        _base(),
        "normal",
        "x",
        [_delta(rule_id="core:ste-verbs.complex-tense", line=5, column=30)],
    )
    assert _rules(out).count(("core:ste-verbs.complex-tense", 5, 10)) == 1
    assert ("core:ste-verbs.complex-tense", 5, 30) not in _rules(out)


def test_a_delta_that_fails_the_gate_changes_the_expected_exit_status():
    gate = {"passed": False, "reasons": ["1 error(s), limit 0"]}
    out = golden.apply_deltas(
        _base(passed=True), "normal", "x", [_delta(document={"gate": gate})]
    )
    assert (out["document"]["gate"]["passed"], out["exit_code"]) == (False, 1)


def test_a_delta_that_passes_the_gate_changes_the_expected_exit_status():
    gate = {"passed": True, "reasons": []}
    out = golden.apply_deltas(
        _base(passed=False), "normal", "x", [_delta(document={"gate": gate})]
    )
    assert (out["document"]["gate"]["passed"], out["exit_code"]) == (True, 0)


def test_a_run_delta_patches_the_run_summary_and_exit_status():
    base = {
        "prose:markdown": {"exit_code": 0, "summary": {"score": 90.0, "passed": True}}
    }
    delta = {
        "profile": "normal",
        "run": {
            "group": "prose:markdown",
            "exit_code": 1,
            "summary": {"passed": False},
        },
    }
    out = golden.apply_run_deltas(base, "normal", [delta])
    assert out["prose:markdown"] == {
        "exit_code": 1,
        "summary": {"score": 90.0, "passed": False},
    }


def _document_delta(**kw):
    return {
        "input": "x",
        "profile": "normal",
        "kind": "document",
        "reason": "r",
        **kw,
    }


def test_a_document_delta_moves_document_values_and_names_no_finding():
    base = _base()
    out = golden.apply_deltas(
        base, "normal", "x", [_document_delta(document={"score": 80.0})]
    )
    assert out["document"]["score"] == 80.0
    assert _rules(out) == _rules(base)


def test_a_document_delta_sets_the_expected_exit_status():
    # A recorded 2.x note makes the document exit 2; the delta records the 3.x exit.
    base = _base()
    base["document"]["unchecked"] = ["comment rules did not run"]
    assert golden.apply_deltas(base, "normal", "x", [])["exit_code"] == 2
    out = golden.apply_deltas(
        base,
        "normal",
        "x",
        [_document_delta(document={"unchecked": ["notice"]}, exit_code=0)],
    )
    assert (out["document"]["unchecked"], out["exit_code"]) == (["notice"], 0)


def test_a_document_delta_for_another_input_is_ignored():
    base = _base()
    delta = _document_delta(input="y", document={"score": 1.0}, exit_code=2)
    assert golden.apply_deltas(base, "normal", "x", [delta]) == base


def _categories():
    return [
        {"category": "a", "findings": 1, "budget": None, "score": 90.0},
        {"category": "b", "findings": 0, "budget": None, "score": 100.0},
    ]


def test_a_keyed_categories_table_merges_into_the_recorded_entries():
    base = _base()
    base["document"]["categories"] = _categories()
    patch = {"categories": {"a": {"findings": 2, "score": 80.0}}}
    out = golden.apply_deltas(base, "normal", "x", [_document_delta(document=patch)])
    want = _categories()
    want[0].update(findings=2, score=80.0)
    assert out["document"]["categories"] == want


def test_a_run_delta_merges_a_keyed_categories_table():
    base = {"prose:mdx": {"exit_code": 0, "summary": {"categories": _categories()}}}
    run = {"group": "prose:mdx", "summary": {"categories": {"b": {"findings": 3}}}}
    out = golden.apply_run_deltas(base, "normal", [{"profile": "normal", "run": run}])
    assert [c["findings"] for c in out["prose:mdx"]["summary"]["categories"]] == [1, 3]


def test_a_keyed_categories_table_clears_a_budget():
    base = _base()
    base["document"]["categories"] = _categories()
    base["document"]["categories"][0]["budget"] = 1.5
    patch = {"categories": {"a": {"score": 80.0, "clear": ["budget"]}}}
    out = golden.apply_deltas(base, "normal", "x", [_document_delta(document=patch)])
    want = _categories()
    want[0].update(score=80.0)
    assert out["document"]["categories"] == want


def test_a_run_delta_clears_a_category_budget():
    categories = _categories()
    categories[1]["budget"] = 0.4
    base = {"prose:mdx": {"exit_code": 0, "summary": {"categories": categories}}}
    run = {
        "group": "prose:mdx",
        "summary": {"categories": {"b": {"clear": ["budget"]}}},
    }
    out = golden.apply_run_deltas(base, "normal", [{"profile": "normal", "run": run}])
    assert out["prose:mdx"]["summary"]["categories"][1]["budget"] is None


@pytest.mark.parametrize(
    ("patch", "error"),
    [
        ({"zzz": {"findings": 1}}, "unknown category"),
        ({"a": {"nope": 1}}, "unknown key"),
        ({"a": {"clear": ["score"]}}, "clears only"),
        ({"a": {"clear": "budget"}}, "clears only"),
        ({"a": {"budget": 1.0, "clear": ["budget"]}}, "both"),
    ],
)
def test_a_keyed_categories_table_refuses_unknown_names(patch, error):
    base = _base()
    base["document"]["categories"] = _categories()
    delta = _document_delta(document={"categories": patch})
    with pytest.raises(ValueError, match=error):
        golden.apply_deltas(base, "normal", "x", [delta])


def _mode_deltas(monkeypatch, *deltas):
    monkeypatch.setattr(golden, "load_deltas", lambda: list(deltas))


# A malformed keyed category patch, and the words its refusal names.
BAD_CATEGORY_PATCHES = [
    pytest.param({"a": {"clear": "budget"}}, "clear", id="clear-is-a-string"),
    pytest.param({"a": {"clear": [1]}}, "clear", id="clear-holds-a-number"),
    pytest.param({"a": {"clear": ["score"]}}, "clears only", id="clear-score"),
    pytest.param({"a": {"nope": 1}}, "unknown key", id="unknown-key"),
    pytest.param(
        {"a": {"budget": 1.0, "clear": ["budget"]}}, "both", id="set-and-clear"
    ),
    pytest.param({"a": 1}, "not a table", id="patch-is-a-number"),
]


@pytest.mark.parametrize(("patch", "error"), BAD_CATEGORY_PATCHES)
@pytest.mark.parametrize("where", ["document", "run"])
def test_deltas_for_refuses_a_malformed_category_patch(
    monkeypatch, patch, error, where
):
    table = {"categories": patch}
    if where == "document":
        delta = _document_delta(input="issue-254", document=table)
    else:
        delta = _document_delta(input="issue-254", run={"group": "g", "summary": table})
    _mode_deltas(monkeypatch, {**delta, "modes": ["parity"]})
    with pytest.raises(ValueError, match=error):
        golden.deltas_for("policy", "3x")


def _known(**kw):
    """A delta for a real golden input, which ``deltas_for`` validates."""
    return _delta(**{"input": "issue-254", **kw})


@pytest.mark.parametrize(
    ("delta", "key"),
    [
        (_known(kind="changed", clear={"replacement": True}), "clear"),
        (_known(kind="changed", clear=["replacement", 1]), "clear"),
        (_known(kind="document"), "rule_id"),
        (_document_delta(input="issue-254", line=3), "line"),
        (_document_delta(input="issue-254", column=1), "column"),
        (_document_delta(input="issue-254", finding={}), "finding"),
        (_document_delta(input="issue-254", set={}), "set"),
        (_document_delta(input="issue-254", clear=[]), "clear"),
        (_document_delta(input="issue-25x"), "issue-25x"),
        (_known(input="issue-25x"), "issue-25x"),
        (_known(profile="lax"), "lax"),
        (_known(kind="moved"), "moved"),
        (_known(kind="changed", cleer=["replacement"]), "cleer"),
        (_known(kind="changed"), "set"),
        (_known(kind="changed", set={}, clear=[]), "set"),
        (_known(reasn="typo"), "reasn"),
        (_document_delta(input="issue-254", document={"findings": []}), "findings"),
        (_known(kind="changed", clear=["span"]), "span"),
        (_known(kind="changed", clear=["end_line"]), "end_line"),
        (_known(kind="added", finding={}, clear=["end_column"]), "end_column"),
        (_known(kind="changed", set=["replacement"]), "set"),
        (_known(kind="added", finding=[]), "finding"),
        (_document_delta(input="issue-254", document=[]), "document"),
        (_known(kind="changed", set={"message": "x"}, clear=["message"]), "message"),
        (_known(kind="changed", set={"note_text": "x"}), "note_text"),
        (_known(kind="added", finding={"rule": "a"}), "rule"),
        (
            _document_delta(input="issue-254", document={"category_scores": []}),
            "category_scores",
        ),
    ],
)
@pytest.mark.parametrize("mode", ["parity", "policy"])
def test_deltas_for_refuses_a_malformed_delta(monkeypatch, delta, key, mode):
    # Every entry is checked before the mode filter, so a parity-only delta is
    # refused in a policy run too. The refusal names the key and the delta.
    _mode_deltas(monkeypatch, {**delta, "modes": ["parity"]})
    with pytest.raises(ValueError, match=key) as refusal:
        golden.deltas_for(mode, "3x")
    assert "issue-25" in str(refusal.value)


@pytest.mark.parametrize(
    ("mode", "applies"),
    [("parity", False), ("preserve", False), ("policy", True)],
)
def test_a_delta_without_modes_applies_to_policy_only(monkeypatch, mode, applies):
    _mode_deltas(monkeypatch, _known())
    assert bool(golden.deltas_for(mode, "3x")) is applies


@pytest.mark.parametrize(
    ("mode", "applies"),
    [("parity", True), ("preserve", False), ("policy", True)],
)
def test_a_delta_applies_to_the_modes_it_lists(monkeypatch, mode, applies):
    _mode_deltas(monkeypatch, _known(modes=["parity", "policy"]))
    assert bool(golden.deltas_for(mode, "3x")) is applies


@pytest.mark.parametrize("mode", ["parity", "preserve", "policy"])
def test_the_2x_reference_never_gets_a_delta(monkeypatch, mode):
    _mode_deltas(monkeypatch, _known(modes=["parity", "preserve", "policy"]))
    assert golden.deltas_for(mode, "2x") == []


def _rule_delta(**kw):
    return {
        "profile": "normal",
        "kind": "rule",
        "reason": "r",
        "approved_by": "a",
        **kw,
    }


def test_a_rule_delta_removes_every_finding_of_its_rule_id_in_its_profile_only():
    deltas = [
        _rule_delta(rule_id="core:a.b", removed=True),
        _rule_delta(profile="strict", rule_id="core:a.c", removed=True),
    ]
    out = golden.apply_deltas(_base(), "normal", "any-input", deltas)
    assert _rules(out) == _rules(_base())[1:]


def test_a_rule_delta_sets_the_severity_of_every_finding_of_its_prefix_only():
    deltas = [
        _rule_delta(rule_prefix="core:ste-", set={"severity": "suggestion"}),
        _rule_delta(profile="strict", rule_prefix="core:a.", set={"severity": "error"}),
    ]
    out = golden.apply_deltas(_base(), "normal", "any-input", deltas)
    severities = [f["severity"] for f in out["document"]["findings"]]
    assert severities == ["warning", "error", "suggestion", "suggestion"]


@pytest.mark.parametrize(
    ("delta", "key"),
    [
        (_rule_delta(rule_id="core:a.b", removed=True, line=3), "line"),
        (_rule_delta(rule_id="core:a.b", removed=True, input="issue-254"), "input"),
        (_rule_delta(rule_id="a", rule_prefix="a", removed=True), "rule_prefix"),
        (_rule_delta(removed=True), "rule_prefix"),
        (_rule_delta(rule_id="a", removed=True, set={"severity": "error"}), "set"),
        (_rule_delta(rule_id="a"), "set"),
        (_rule_delta(rule_id="a", removed=False), "removed"),
        (_rule_delta(rule_id="a", set={"message": "x"}), "set"),
        (_rule_delta(rule_id="a", set={"severity": "fatal"}), "fatal"),
        (_rule_delta(profile="lax", rule_id="a", removed=True), "lax"),
        (_rule_delta(rule_id="", removed=True), "nonempty string"),
        (_rule_delta(rule_prefix="", removed=True), "nonempty string"),
        (_rule_delta(rule_id=1, removed=True), "nonempty string"),
        (_rule_delta(rule_prefix=["core:"], removed=True), "nonempty string"),
        (
            {
                k: v
                for k, v in _rule_delta(rule_id="a", removed=True).items()
                if k != "profile"
            },
            "profile",
        ),
    ],
)
def test_deltas_for_refuses_a_malformed_rule_delta(monkeypatch, delta, key):
    _mode_deltas(monkeypatch, {**delta, "modes": ["parity"]})
    with pytest.raises(ValueError, match=key):
        golden.deltas_for("policy", "3x")


def test_a_well_formed_rule_delta_is_accepted(monkeypatch):
    _mode_deltas(monkeypatch, _rule_delta(rule_prefix="core:ste-", removed=True))
    assert len(golden.deltas_for("policy", "3x")) == 1


def _deltas_copy(monkeypatch, tmp_path):
    path = tmp_path / "deltas.toml"
    path.write_bytes(golden.DELTAS_TOML.read_bytes())
    monkeypatch.setattr(golden, "DELTAS_TOML", path)
    return path


def test_derive_with_a_missing_binary_leaves_the_deltas_byte_identical(
    monkeypatch, tmp_path
):
    path = _deltas_copy(monkeypatch, tmp_path)
    before = path.read_bytes()
    args = golden.argparse.Namespace(candidate=str(tmp_path / "no-such-binary"))
    with pytest.raises((OSError, SystemExit)):
        golden.cmd_derive(args)
    assert path.read_bytes() == before
    assert sorted(p.name for p in tmp_path.iterdir()) == ["deltas.toml"]


def test_derive_reads_the_reviewed_deltas_only_and_rewrites_the_derived_ones(
    monkeypatch, tmp_path
):
    path = _deltas_copy(monkeypatch, tmp_path)
    head = path.read_text(encoding="utf-8").split(f"\n{golden.DERIVED_MARKER}\n")[0]
    seen = []

    def derived(candidate, reviewed):
        seen.append(reviewed)
        return [("issue-254", "normal", {"document": {"score": 1.0}})]

    monkeypatch.setattr(golden, "derived_deltas", derived)
    assert golden.cmd_derive(golden.argparse.Namespace(candidate="c")) == 0
    assert seen == [tomllib.loads(head)["delta"]]
    text = path.read_text(encoding="utf-8")
    assert text.startswith(head.rstrip("\n") + f"\n\n{golden.DERIVED_MARKER}\n")
    last = tomllib.loads(text)["delta"][-1]
    assert (last["input"], last["profile"], last["kind"]) == (
        "issue-254",
        "normal",
        "document",
    )
    assert last["document"] == {"score": 1.0}
    assert sorted(p.name for p in tmp_path.iterdir()) == ["deltas.toml"]


def _derive_with(monkeypatch, tmp_path, derived_rows):
    path = _deltas_copy(monkeypatch, tmp_path)
    base = tomllib.loads(path.read_text(encoding="utf-8"))["delta"]
    monkeypatch.setattr(golden, "derived_deltas", lambda candidate, reviewed: derived_rows)
    assert golden.cmd_derive(golden.argparse.Namespace(candidate="c")) == 0
    return base, tomllib.loads(path.read_text(encoding="utf-8"))["delta"]


def _load_audit(monkeypatch):
    """``audit_ruling_citations.py`` as a module; its own ``golden`` import is separate."""
    monkeypatch.setitem(sys.modules, "golden", golden)
    spec = importlib.util.spec_from_file_location(
        "audit_ruling_citations", golden.ROOT / "scripts" / "contract" / "audit_ruling_citations.py"
    )
    assert spec is not None and spec.loader is not None
    audit = importlib.util.module_from_spec(spec)
    spec.loader.exec_module(audit)
    return audit


def test_derive_cites_no_ruling_for_an_unrelated_score_or_gate_change(monkeypatch, tmp_path):
    # A score and a gate change that no reviewed delta supports: derive cannot approve them.
    rows = [
        ("issue-254", "normal", {"document": {"score": 12.5}}),
        ("issue-254", "strict", {"document": {"gate": {"passed": False, "reasons": ["x"]}}}),
    ]
    base, head = _derive_with(monkeypatch, tmp_path, rows)
    missing = golden.uncited_deltas(base, head)
    assert [(d["input"], d["profile"], d["document"]) for d in missing] == [
        (input_id, profile, delta["document"]) for input_id, profile, delta in rows
    ]


def _derive_from(monkeypatch, baseline: float, candidate: float) -> list[dict]:
    """Run ``cmd_derive`` over one document whose reviewed score and candidate score vary.

    The candidate run and the reviewed expectation are the two independent inputs of a
    derived delta, so the fixture sets each one alone.
    """
    want = {"document": {"score": baseline}, "exit_code": 0}
    got = {"document": {"score": candidate}, "exit_code": 0}
    monkeypatch.setattr(golden, "PROFILES", ("normal",))
    monkeypatch.setattr(golden, "load_inputs", lambda: [{"id": "issue-254", "surface": "s", "language": "l"}])
    # The reviewed deltas of the copied file name the other inputs, which the one input above
    # would refuse; their validation has its own tests.
    monkeypatch.setattr(golden, "check_deltas", lambda deltas: deltas)
    monkeypatch.setattr(golden, "expected", lambda *a, **k: json.loads(json.dumps(want)))
    monkeypatch.setattr(golden, "expected_runs", lambda *a, **k: {})
    monkeypatch.setattr(
        golden, "run_binary", lambda *a: ({"issue-254": json.loads(json.dumps(got))}, {})
    )
    assert golden.cmd_derive(golden.argparse.Namespace(candidate="c")) == 0
    return tomllib.loads(golden.DELTAS_TOML.read_text(encoding="utf-8"))["delta"]


def _cite_last_derived(reason: str) -> None:
    text = golden.DELTAS_TOML.read_text(encoding="utf-8")
    golden.DELTAS_TOML.write_text(
        text.replace(golden.toml_value(golden.DERIVED_REASON), golden.toml_value(reason)),
        encoding="utf-8",
    )


def test_derive_keeps_the_reviewed_reason_of_an_unchanged_derived_delta(
    monkeypatch, tmp_path, capsys
):
    # A reviewer writes the ruling into a derived delta's reason. The ruling approves one
    # transition: a rerun keeps it only while both the reviewed value and the candidate
    # value stay the same.
    _deltas_copy(monkeypatch, tmp_path)
    first = _derive_from(monkeypatch, baseline=90.0, candidate=80.0)
    assert (first[-1]["input"], first[-1]["document"]) == ("issue-254", {"score": 80.0})
    reviewed = "Reviewed move (lead ruling 2026-12-25)."
    _cite_last_derived(reviewed)
    cited = tomllib.loads(golden.DELTAS_TOML.read_text(encoding="utf-8"))["delta"]
    audit = _load_audit(monkeypatch)
    monkeypatch.setattr(audit, "golden", golden)
    base = audit.transitions(golden.DELTAS_TOML.read_text(encoding="utf-8"))
    monkeypatch.setattr(audit, "base_transitions", lambda _: base)
    monkeypatch.setattr(sys, "argv", ["audit_ruling_citations.py"])

    kept = _derive_from(monkeypatch, baseline=90.0, candidate=80.0)
    assert kept[-1]["reason"] == reviewed
    assert golden.uncited_deltas(cited, kept) == []
    assert audit.main() == 0
    capsys.readouterr()

    # Only the reviewed baseline moves (90 to 70); the candidate stays 80. The approved
    # transition was 90 to 80, so the 70 to 80 one is new and needs its own ruling.
    rebased = _derive_from(monkeypatch, baseline=70.0, candidate=80.0)
    assert rebased[-1]["document"] == {"score": 80.0}
    assert rebased[-1]["reason"] == golden.DERIVED_REASON
    assert [(d["input"], d["document"]) for d in golden.uncited_deltas(cited, rebased)] == [
        ("issue-254", {"score": 80.0})
    ]
    assert audit.main() == 1
    assert capsys.readouterr().out.splitlines()[0] == (
        "uncited ('issue-254', 'normal', 'document', None): moves ['document.score']"
    )

    # A citation without its date names no ruling; the dated one does.
    _cite_last_derived("Awaiting lead ruling")
    assert audit.main() == 1
    assert capsys.readouterr().out.splitlines()[0] == (
        "uncited ('issue-254', 'normal', 'document', None): moves ['document.score']"
    )
    text = golden.DELTAS_TOML.read_text(encoding="utf-8")
    golden.DELTAS_TOML.write_text(
        text.replace('"Awaiting lead ruling"', golden.toml_value(reviewed)), encoding="utf-8"
    )
    assert audit.main() == 0
    capsys.readouterr()

    # Only the candidate moves (80 to 85) under the approved baseline: also uncited.
    _ = _derive_from(monkeypatch, baseline=90.0, candidate=80.0)
    _cite_last_derived(reviewed)
    cited = tomllib.loads(golden.DELTAS_TOML.read_text(encoding="utf-8"))["delta"]
    moved = _derive_from(monkeypatch, baseline=90.0, candidate=85.0)
    assert moved[-1]["reason"] == golden.DERIVED_REASON
    assert [(d["input"], d["document"]) for d in golden.uncited_deltas(cited, moved)] == [
        ("issue-254", {"score": 85.0})
    ]
    assert golden.RULING_CITATION not in golden.DERIVED_REASON


@pytest.mark.parametrize(
    ("base_reason", "status"),
    [
        ("Per rule 134 (lead ruling 2026-12-25).", 0),
        ("Reviewed move (lead ruling 2026-12-25).", 1),
    ],
    ids=["inherited", "added-on-head"],
)
def test_audit_reports_an_unmoved_delta_only_when_it_gains_the_citation(
    monkeypatch, tmp_path, capsys, base_reason, status
):
    _deltas_copy(monkeypatch, tmp_path)
    _ = _derive_from(monkeypatch, baseline=90.0, candidate=80.0)
    _cite_last_derived("Per rule 134 (lead ruling 2026-12-25).")
    audit = _load_audit(monkeypatch)
    monkeypatch.setattr(audit, "golden", golden)
    head = golden.DELTAS_TOML.read_text(encoding="utf-8")
    base = audit.transitions(
        head.replace("Per rule 134 (lead ruling 2026-12-25).", base_reason)
    )
    monkeypatch.setattr(audit, "base_transitions", lambda _: base)
    monkeypatch.setattr(sys, "argv", ["audit_ruling_citations.py"])
    capsys.readouterr()

    assert audit.main() == status
    rows = capsys.readouterr().out.splitlines()[:-1]
    assert rows == [
        "unchanged ('issue-254', 'normal', 'document', None): cites 'rule 134' and moves nothing"
    ][:status]


# --- flavor isolation through compare ---------------------------------------


# The recorded (match, replacement) pairs whose replacement a 3.x binary capitalises.
# Every other recorded pair keeps its replacement as recorded.
CASED_REPLACEMENTS = {
    ("Architected", "designed"): "Designed",
    ("As mentioned above", "earlier on this page"): "Earlier on this page",
    ("Ensure", "make sure"): "Make sure",
    ("Set up", "configure"): "Configure",
    ("Spin up", "start"): "Start",
    ("The example below", "the following one"): "The following one",
}


def _parity_binary(monkeypatch, deltas):
    """A fake binary that reports exactly the parity golden, plus fixed deltas."""
    inputs = golden.load_inputs()
    profile = "normal"
    source = next(
        e["id"]
        for e in inputs
        if json.loads(golden.golden_path(profile, e["id"]).read_text("utf-8"))[
            "document"
        ]["findings"]
    )
    parity = {
        e["id"]: json.loads(golden.golden_path(profile, e["id"]).read_text("utf-8"))
        for e in inputs
    }
    runs = json.loads(golden.runs_path(profile).read_text("utf-8"))
    extra = json.loads(json.dumps(parity[source]["document"]["findings"][0]))
    extra["column"] += 1000
    delta = {
        "input": source,
        "profile": profile,
        "kind": "added",
        "finding": extra,
        "reason": "r",
        "approved_by": "a",
        "run": {"group": next(iter(runs)), "summary": {"score": -1.0}},
        **deltas,
    }
    monkeypatch.setattr(golden, "load_deltas", lambda: [delta])
    # A 3.x binary reports each replacement in the case of its match. The cased
    # forms are spelled out here, not computed, so a bug in the harness's casing
    # helper cannot make the candidate and the expectation agree.
    cased = json.loads(json.dumps(parity))
    for value in cased.values():
        for f in value["document"]["findings"]:
            if f.get("replacement") is not None:
                key = (f["matched_text"], f["replacement"])
                f["replacement"] = CASED_REPLACEMENTS.get(key, f["replacement"])
    monkeypatch.setattr(
        golden,
        "run_binary",
        lambda command, mode, _prof, _ins, flavor="3x": (
            cased if flavor == "3x" else parity,
            runs,
        ),
    )


def _compare(mode, flavor):
    return golden.compare(mode, "unused", only_profile="normal", flavor=flavor)


@pytest.mark.parametrize("mode", ["parity", "preserve", "policy"])
def test_the_2x_reference_is_compared_without_deltas_in_every_mode(monkeypatch, mode):
    _parity_binary(monkeypatch, {"modes": ["parity", "preserve", "policy"]})
    assert _compare(mode, "2x") == []


@pytest.mark.parametrize(
    ("modes", "mode", "reported"),
    [
        (None, "policy", True),
        (None, "parity", False),
        (["parity"], "parity", True),
        (["parity"], "policy", False),
        (["parity", "preserve", "policy"], "preserve", True),
    ],
)
def test_a_3x_candidate_is_compared_with_the_deltas_of_its_mode(
    monkeypatch, modes, mode, reported
):
    _parity_binary(monkeypatch, {"modes": modes} if modes else {})
    problems = _compare(mode, "3x")
    # A parity-only candidate differs from the delta-adjusted expectation in the
    # document (the added finding) and in the run summary (the patched score).
    assert bool(problems) is reported
    if reported:
        assert any("differs in" in p and "/normal/" in p for p in problems)
        assert any("summary differs in ['score']" in p for p in problems)


def test_every_recorded_delta_has_a_reason_and_an_approver():
    for delta in golden.load_deltas():
        assert delta["reason"].strip()
        assert delta["approved_by"].strip()
        assert set(delta.get("modes", ["policy"])) <= {"parity", "preserve", "policy"}


def test_a_run_puts_the_python_directory_first_on_the_path(tmp_path, monkeypatch):
    monkeypatch.setattr(sys, "executable", str(tmp_path / "py" / "python"))
    monkeypatch.setenv("PATH", "/usr/bin:/bin")
    assert golden.execution_env()["PATH"].split(":")[0] == str(tmp_path / "py")


# --- residue: classified check lines -----------------------------------------

LINE = "strict/stacklok-before: differs in ['findings']"
FP = "0" * 64


def _residue(**kw):
    return {
        "line": LINE,
        "fingerprint": FP,
        "class": "vale",
        "reason": "r",
        "modes": ["parity", "preserve"],
        **kw,
    }


def _check(monkeypatch, mode, problems, *entries):
    pairs = [(p, FP) if isinstance(p, str) else p for p in problems]
    monkeypatch.setattr(golden, "differences", lambda *a, **k: list(pairs))
    monkeypatch.setattr(golden, "load_residue", lambda: list(entries))
    return golden.main(["check", "--candidate", "unused", "--mode", mode])


def test_an_unlisted_check_line_fails(monkeypatch, capsys):
    code = _check(monkeypatch, "parity", [f"parity/{LINE}"])
    assert code == 1
    assert f"unclassified: parity/{LINE}" in capsys.readouterr().err


def test_a_listed_line_with_another_fingerprint_fails(monkeypatch, capsys):
    code = _check(monkeypatch, "parity", [(f"parity/{LINE}", "1" * 64)], _residue())
    assert code == 1
    err = capsys.readouterr().err
    assert f"unclassified: parity/{LINE} [fingerprint {'1' * 64}]" in err
    assert f"stale residue entry for parity: {LINE}" in err


def test_a_stale_residue_entry_fails(monkeypatch, capsys):
    code = _check(monkeypatch, "parity", [], _residue())
    assert code == 1
    assert f"stale residue entry for parity: {LINE}" in capsys.readouterr().err


@pytest.mark.parametrize("mode", ["parity", "preserve"])
def test_a_fully_classified_run_passes_and_still_prints_the_residue(
    monkeypatch, capsys, mode
):
    other = "normal: run prose:markdown summary differs in ['score']"
    entries = (
        _residue(),
        _residue(line=other, **{"class": ["vale", "block-position"]}),
    )
    code = _check(monkeypatch, mode, [f"{mode}/{LINE}", f"{mode}/{other}"], *entries)
    assert code == 0
    err = capsys.readouterr().err
    assert f"residue [vale]: {mode}/{LINE}" in err
    assert f"residue [vale, block-position]: {mode}/{other}" in err


def test_a_residue_entry_applies_only_to_its_modes(monkeypatch, capsys):
    code = _check(monkeypatch, "policy", [f"policy/{LINE}"], _residue())
    assert code == 1
    err = capsys.readouterr().err
    assert f"unclassified: policy/{LINE}" in err
    assert "stale" not in err


def _golden_binary(monkeypatch, mutate):
    """A fake binary that reports the expected documents, changed by ``mutate``."""

    def run(command, mode, profile, inputs, flavor="3x"):
        results = {e["id"]: golden.expected(mode, profile, e["id"]) for e in inputs}
        if profile == "normal":
            mutate(results)
        return results, golden.expected_runs(mode, profile)

    monkeypatch.setattr(golden, "run_binary", run)


def test_a_new_change_in_a_listed_document_fails_though_its_line_is_the_same(
    monkeypatch, capsys
):
    # A document with a replacement and another finding: move the other finding, list
    # that line, then also change the replacement. The line text stays the same.
    doc_id, rep, other = next(
        (e["id"], i, j)
        for e in INPUTS
        for fs in [golden.expected("parity", "normal", e["id"])["document"]["findings"]]
        for i, f in enumerate(fs)
        if f.get("replacement")
        for j in range(len(fs))
        if j != i
    )

    def moved(results):
        results[doc_id]["document"]["findings"][other]["column"] += 1000

    def moved_and_replaced(results):
        moved(results)
        results[doc_id]["document"]["findings"][rep]["replacement"] = "zzz"

    _golden_binary(monkeypatch, moved)
    ((line, fingerprint),) = golden.differences("parity", "unused")
    entry = _residue(line=line.removeprefix("parity/"), fingerprint=fingerprint)
    monkeypatch.setattr(golden, "load_residue", lambda: [entry])
    assert golden.main(["check", "--candidate", "unused"]) == 0

    _golden_binary(monkeypatch, moved_and_replaced)
    ((changed, _),) = golden.differences("parity", "unused")
    assert changed == line
    assert golden.main(["check", "--candidate", "unused"]) == 1
    assert f"unclassified: {line} [fingerprint " in capsys.readouterr().err


@pytest.mark.parametrize(
    ("entry", "key"),
    [
        (_residue(**{"class": "other"}), "class"),
        (_residue(**{"class": []}), "class"),
        (_residue(**{"class": ["vale", "vale"]}), "class"),
        (_residue(**{"class": ["vale", "other"]}), "class"),
        (_residue(reason=""), "reason"),
        (_residue(modes=[]), "modes"),
        (_residue(modes=["lax"]), "modes"),
        (_residue(line=""), "line"),
        (_residue(fingerprint="abc"), "fingerprint"),
        (_residue(reasn="typo"), "reasn"),
    ],
)
def test_residue_for_refuses_a_malformed_entry(monkeypatch, entry, key):
    monkeypatch.setattr(golden, "load_residue", lambda: [entry])
    with pytest.raises(ValueError, match=key):
        golden.residue_for("parity", "3x")


ENTRY_TOML = (
    f'[[residue]]\nline = "x"\nreason = "r"\nmodes = ["parity"]\nfingerprint = "{FP}"\n'
)


@pytest.mark.parametrize(
    ("text", "key"),
    [
        ("resdiue = []\n", "resdiue"),
        ("residue = 1\n", "residue"),
        ("residue = [1]\n", "residue"),
        (ENTRY_TOML + 'class = [["vale"]]\n', "class"),
        (ENTRY_TOML + "class = 1\n", "class"),
        (ENTRY_TOML.replace('["parity"]', "[1]") + 'class = "vale"\n', "modes"),
        (ENTRY_TOML.replace('"r"', "1") + 'class = "vale"\n', "reason"),
        (
            ENTRY_TOML.replace(f'fingerprint = "{FP}"\n', "") + 'class = "vale"\n',
            "fingerprint",
        ),
    ],
)
def test_check_refuses_a_malformed_residue_file(monkeypatch, tmp_path, text, key):
    path = tmp_path / "residue.toml"
    path.write_text(text, encoding="utf-8")
    monkeypatch.setattr(golden, "RESIDUE_TOML", path)
    monkeypatch.setattr(golden, "differences", lambda *a, **k: [])
    with pytest.raises(ValueError, match=key):
        golden.main(["check", "--candidate", "unused"])


def test_a_duplicate_residue_line_is_refused(monkeypatch):
    monkeypatch.setattr(golden, "load_residue", lambda: [_residue(), _residue()])
    with pytest.raises(ValueError, match="duplicate"):
        golden.residue_for("parity", "3x")


def test_the_2x_reference_gets_no_residue(monkeypatch):
    monkeypatch.setattr(golden, "load_residue", lambda: [_residue()])
    assert golden.residue_for("parity", "2x") == []


@pytest.mark.parametrize("mode", golden.MODES)
def test_the_recorded_residue_list_is_well_formed(mode):
    golden.residue_for(mode, "3x")


def test_write_atomically_keeps_the_existing_file_mode(tmp_path):
    target = tmp_path / "deltas.toml"
    target.write_text("old\n", encoding="utf-8")
    target.chmod(0o644)
    golden.write_atomically(target, "new\n")
    assert target.read_text(encoding="utf-8") == "new\n"
    assert target.stat().st_mode & 0o777 == 0o644


def _reasoned_delta(reason: str, **values) -> dict:
    return {"input": "a", "profile": "strict", "kind": "document", "reason": reason} | values


def test_a_new_or_changed_delta_without_the_citation_is_reported():
    kept = _reasoned_delta("old", document={"score": 1.0})
    changed = _reasoned_delta("old", document={"score": 2.0})
    cited = _reasoned_delta("moved (lead ruling 2026-12-12)", document={"score": 3.0})
    uncited = _reasoned_delta("moved", document={"score": 4.0})
    assert golden.uncited_deltas([kept, changed], [kept, changed | {"input": "b"}]) == [
        changed | {"input": "b"}
    ]
    assert golden.uncited_deltas([kept], [kept, cited, uncited]) == [uncited]
    assert golden.uncited_deltas([kept], [cited], "lead ruling 2026-12-13") == [cited]


def test_the_stored_baseline_of_each_derived_delta_is_the_one_the_goldens_give():
    # Needs no base revision: each stored digest is checked against this tree's goldens.
    assert golden.stale_baselines(golden.DELTAS_TOML.read_text(encoding="utf-8")) == []


def _derived_text(baseline: str, values: str) -> str:
    """A deltas.toml with one derived delta of input ``a`` under ``strict``."""
    return (
        f"\n{golden.DERIVED_MARKER}\n\n[[delta]]\n"
        'input = "a"\nprofile = "strict"\nkind = "document"\nreason = "moved"\n'
        f'approved_by = "lead"\nbaseline = "{baseline}"\n{values}\n'
    )


def test_a_baseline_only_golden_edit_makes_the_stored_digest_stale(monkeypatch, tmp_path, capsys):
    # The reviewed score moves from 90 to 70 while the delta still moves it to 80 under
    # the digest of 90: the approval names another transition, and check rejects it
    # without a derive run.
    reviewed = {"document": {"score": 90.0}, "exit_code": 0}
    monkeypatch.setattr(golden, "expected", lambda *a, **k: json.loads(json.dumps(reviewed)))
    digest = golden.baseline_digest({"document": {"score": 90.0}})
    deltas = tmp_path / "deltas.toml"
    deltas.write_text(_derived_text(digest, "document = { score = 80.0 }"), encoding="utf-8")
    monkeypatch.setattr(golden, "DELTAS_TOML", deltas)
    assert golden.stale_baselines(deltas.read_text(encoding="utf-8")) == []
    reviewed["document"]["score"] = 70.0
    moved = golden.baseline_digest({"document": {"score": 70.0}})
    stale = [f"stale baseline strict/a: stored {digest}, the goldens give {moved}"]
    assert golden.stale_baselines(deltas.read_text(encoding="utf-8")) == stale
    monkeypatch.setattr(golden, "residue_for", lambda *a: {})
    monkeypatch.setattr(golden, "differences", lambda *a, **k: [])
    args = golden.argparse.Namespace(mode="policy", candidate="unused", flavor="3x")
    assert golden.cmd_check(args) == 1
    assert capsys.readouterr().err.splitlines()[0] == stale[0]


_MARKER_EDITS = {
    "edited": lambda m: m.replace("rewritten", "regenerated"),
    "deleted": lambda m: "",
    "repeated": lambda m: f"{m}\n{m}",
}


@pytest.mark.parametrize("edit", sorted(_MARKER_EDITS))
def test_an_edited_marker_fails_check_and_the_audit_on_a_stale_digest(
    edit, monkeypatch, tmp_path, capsys
):
    # The 90 to 70 fixture above with only its marker edited: the derived part must not
    # read as empty, so neither entry point accepts a selection of no deltas.
    reviewed = {"document": {"score": 70.0}, "exit_code": 0}
    stale_digest = golden.baseline_digest({"document": {"score": 90.0}})
    text = _derived_text(stale_digest, "document = { score = 80.0 }")
    marker = golden.DERIVED_MARKER
    text = text.replace(marker, _MARKER_EDITS[edit](marker))
    deltas = tmp_path / "deltas.toml"
    deltas.write_text(text, encoding="utf-8")
    found = {"edited": 0, "deleted": 0, "repeated": 2}[edit]
    error = f"deltas.toml holds the derived marker {found} times, not once: {marker!r}"
    audit = _load_audit(monkeypatch)
    for module in (golden, audit.golden):
        monkeypatch.setattr(module, "expected", lambda *a, **k: json.loads(json.dumps(reviewed)))
        monkeypatch.setattr(module, "DELTAS_TOML", deltas)
    monkeypatch.setattr(golden, "residue_for", lambda *a: {})
    monkeypatch.setattr(golden, "differences", lambda *a, **k: [])
    args = golden.argparse.Namespace(mode="policy", candidate="unused", flavor="3x")
    assert golden.cmd_check(args) == 1
    assert capsys.readouterr().err.splitlines()[0] == error
    monkeypatch.setattr(audit, "base_transitions", lambda base: {})
    monkeypatch.setattr(sys, "argv", ["audit_ruling_citations.py"])
    assert audit.main() == 1
    assert capsys.readouterr().err.splitlines() == [error]


def test_a_derived_delta_above_the_marker_fails_the_split():
    # The marker moved below the derived delta: the delta would read as a reviewed one.
    marker = golden.DERIVED_MARKER
    text = _derived_text("0" * 64, "document = { score = 80.0 }").replace(f"\n{marker}\n", "\n")
    with pytest.raises(ValueError) as raised:
        golden.split_derived(f"{text}\n{marker}\n")
    assert str(raised.value) == "deltas.toml holds derived delta strict/a above the derived marker"


# --- malformed delta sets (slopvac-8l4.3.v3-golden-parity.1) -----------------


def _removed(**kw):
    return _delta(input="issue-254", **kw)


def _case_document_delta(**kw):
    return {
        "input": "issue-254",
        "profile": "normal",
        "kind": "document",
        "reason": "r",
        "exit_code": 1,
        **kw,
    }


@pytest.mark.parametrize(
    ("deltas", "error"),
    [
        pytest.param([_removed(reason="")], "empty reason", id="empty-reason"),
        pytest.param([_removed(reason="  ")], "empty reason", id="blank-reason"),
        pytest.param(
            [{k: v for k, v in _removed().items() if k != "reason"}],
            "empty reason",
            id="no-reason",
        ),
        pytest.param([_removed(), _removed()], "duplicate", id="duplicate"),
        pytest.param(
            [_removed(), _removed(kind="changed", set={"severity": "error"})],
            "conflicting",
            id="removed-and-changed",
        ),
        pytest.param(
            [
                _rule_delta(rule_id="a", set={"severity": "error"}),
                _rule_delta(rule_id="a", set={"severity": "warning"}),
            ],
            "conflicting",
            id="two-severities-for-one-rule",
        ),
        pytest.param(
            [_case_document_delta(), _case_document_delta()],
            "duplicate",
            id="duplicate-document",
        ),
        pytest.param(
            [
                _rule_delta(rule_id="core:a.b", set={"severity": "error"}),
                _rule_delta(rule_prefix="core:a.", set={"severity": "warning"}),
            ],
            "conflicting",
            id="rule-id-inside-a-prefix",
        ),
        pytest.param(
            [
                _rule_delta(rule_prefix="core:a.", removed=True),
                _rule_delta(rule_prefix="core:a", removed=True),
            ],
            "conflicting",
            id="prefix-inside-a-prefix",
        ),
        pytest.param([_removed(modes=[["policy"]])], "modes", id="nested-modes"),
        pytest.param([_removed(modes="policy")], "modes", id="modes-a-string"),
        pytest.param([_removed(modes=["nope"])], "modes", id="unknown-mode"),
        pytest.param([_removed(modes=[])], "modes", id="no-modes"),
    ],
)
def test_deltas_for_refuses_a_malformed_delta_set(monkeypatch, deltas, error):
    _mode_deltas(monkeypatch, *deltas)
    with pytest.raises(ValueError, match=error):
        golden.deltas_for("policy", "3x")


def test_deltas_for_refuses_a_delta_for_a_case_with_no_golden_file(monkeypatch):
    monkeypatch.setattr(golden, "golden_path", lambda profile, input_id: Path("/nope"))
    _mode_deltas(monkeypatch, _removed())
    with pytest.raises(ValueError, match="missing golden case"):
        golden.deltas_for("policy", "3x")


def test_deltas_for_accepts_deltas_that_share_no_mode_or_move_one_rule_two_ways(
    monkeypatch,
):
    kept = [
        _removed(kind="changed", set={"severity": "error"}, modes=["policy"]),
        _rule_delta(rule_id="a", set={"severity": "error"}),
        _rule_delta(rule_id="a", removed=True),
    ]
    _mode_deltas(monkeypatch, _removed(modes=["parity"]), *kept)
    assert golden.deltas_for("policy", "3x") == kept


def test_deltas_for_accepts_a_rule_id_and_a_prefix_over_it_in_disjoint_modes(
    monkeypatch,
):
    prefix = _rule_delta(rule_prefix="core:a.", set={"severity": "warning"})
    _mode_deltas(
        monkeypatch,
        _rule_delta(rule_id="core:a.b", set={"severity": "error"}, modes=["parity"]),
        prefix,
        _rule_delta(rule_id="core:ab", set={"severity": "error"}),
        _case_document_delta(),
        _case_document_delta(exit_code=0, modes=["parity"]),
    )
    assert golden.deltas_for("policy", "3x") == [
        prefix,
        _rule_delta(rule_id="core:ab", set={"severity": "error"}),
        _case_document_delta(),
    ]


# A case delta that names its finding badly, and the field its refusal names.
BAD_FINDING_NAMES = [
    pytest.param({"line": [3]}, "`line`", id="line-a-list"),
    pytest.param({"line": True}, "`line`", id="line-a-bool"),
    pytest.param({"line": "3"}, "`line`", id="line-a-string"),
    pytest.param({"line": 0}, "`line`", id="line-zero"),
    pytest.param({"line": None}, "`line`", id="no-line"),
    pytest.param({"column": [1]}, "`column`", id="column-a-list"),
    pytest.param({"column": False}, "`column`", id="column-a-bool"),
    pytest.param({"column": 1.0}, "`column`", id="column-a-float"),
    pytest.param({"column": None}, "`column`", id="no-column"),
    pytest.param({"rule_id": ""}, "`rule_id`", id="rule-id-empty"),
    pytest.param({"rule_id": ["core:a.b"]}, "`rule_id`", id="rule-id-a-list"),
    pytest.param({"rule_id": None}, "`rule_id`", id="no-rule-id"),
]


@pytest.mark.parametrize("kind", ["removed", "changed"])
@pytest.mark.parametrize(("fields", "error"), BAD_FINDING_NAMES)
def test_deltas_for_refuses_a_badly_named_finding_in_an_inactive_mode(
    monkeypatch, kind, fields, error
):
    """The finding a delta names becomes a set key, so a list there raised a TypeError."""
    delta = _removed(kind=kind, modes=["parity"], **fields)
    if kind == "changed":
        delta["set"] = {"severity": "error"}
    delta = {k: v for k, v in delta.items() if v is not None}
    _mode_deltas(monkeypatch, delta)
    with pytest.raises(ValueError, match=error):
        golden.deltas_for("policy", "3x")


def test_differences_validates_the_deltas_once_per_comparison(monkeypatch):
    """Every case and run expectation of a comparison reads one validated selection."""
    profile = golden.PROFILES[0]
    inputs = golden.load_inputs()
    # A binary that answers what the policy expects, built before the counting starts.
    answers = (
        {e["id"]: golden.expected("policy", profile, e["id"]) for e in inputs},
        golden.expected_runs("policy", profile),
    )
    monkeypatch.setattr(golden, "run_binary", lambda *a: answers)
    monkeypatch.setattr(golden, "deltas_for", REAL_DELTAS_FOR)
    checked, probes = [], []
    real_check, real_path = golden.check_delta, golden.golden_path

    def check_delta(delta, input_ids):
        checked.append(delta)
        return real_check(delta, input_ids)

    def golden_path(profile, input_id):
        probes.append((profile, input_id))
        return real_path(profile, input_id)

    monkeypatch.setattr(golden, "check_delta", check_delta)
    monkeypatch.setattr(golden, "golden_path", golden_path)
    reviewed = golden.load_deltas()
    case_deltas = [d for d in reviewed if d["kind"] != "rule"]
    assert case_deltas, "deltas.toml holds case deltas"
    assert golden.differences("policy", "x", only_profile=profile) == []
    assert len(checked) == len(reviewed)
    # One probe per case delta, and one read of each case's golden file.
    assert len(probes) == len(case_deltas) + len(inputs)


def test_derive_validates_the_reviewed_deltas_once_for_two_cases(monkeypatch):
    """The policy and parity derivations read one validated selection per call."""
    inputs = golden.load_inputs()
    reviewed = golden.load_deltas()
    first = next(d for d in reviewed if d["kind"] != "rule")["input"]
    two = [e for e in inputs if e["id"] == first] + [
        e for e in inputs if e["id"] != first
    ][:1]
    ids = {e["id"] for e in two}
    reviewed = [d for d in reviewed if d["kind"] == "rule" or d["input"] in ids]
    monkeypatch.setattr(golden, "load_inputs", lambda: two)
    monkeypatch.setattr(golden, "deltas_for", REAL_DELTAS_FOR)
    # A binary that answers what each mode expects, built before the counting starts.
    answers = {
        (mode, profile): (
            {
                e["id"]: golden.expected(mode, profile, e["id"], reviewed=reviewed)
                for e in two
            },
            golden.expected_runs(mode, profile, reviewed=reviewed),
        )
        for mode in ("policy", "parity")
        for profile in golden.PROFILES
    }
    monkeypatch.setattr(
        golden, "run_binary", lambda _bin, mode, profile, _inputs: answers[mode, profile]
    )
    checked = []
    real_check = golden.check_delta

    def check_delta(delta, input_ids):
        checked.append(delta)
        return real_check(delta, input_ids)

    monkeypatch.setattr(golden, "check_delta", check_delta)
    golden.mode_selections(reviewed)
    derived = golden.derived_deltas("x", reviewed)
    assert derived, "two cases and their groups give derived entries"
    # One validation for the selections above and one inside `derived_deltas`.
    assert len(checked) == 2 * len(reviewed)


def test_a_toml_date_in_approved_by_is_refused_by_field(monkeypatch):
    """An inactive delta with a date for ``approved_by`` raises a ValueError, not a TypeError."""
    delta = _removed(rule_id="r", line=1, column=1, modes=["parity"])
    delta["approved_by"] = datetime.date(2026, 12, 21)
    _mode_deltas(monkeypatch, delta)
    with pytest.raises(ValueError, match="approved_by"):
        golden.deltas_for("policy", "3x")


def _positioned(rule_id, line, column, end_line, end_column, start, end, text):
    return {
        "rule_id": rule_id,
        "line": line,
        "column": column,
        "end_line": end_line,
        "end_column": end_column,
        "span": {"start": start, "end": end},
        "matched_text": text,
        "message": f"{rule_id} message",
        "severity": "warning",
    }


_STACK = "core:ste-nouns.multiword-noun-too-long"
_PASSIVE = "core:orwell.not-un"


def _metric_parity(monkeypatch, lexical_got):
    """Compare a 2.x point at the sentence start with a 3.x noun stack on its second line."""
    want = {
        "document": {
            "findings": [
                _positioned(_STACK, 54, 1, None, None, 0, 0, ""),
                _positioned(_PASSIVE, 54, 4, 54, 12, 3, 11, "was made"),
            ]
        },
        "exit_code": 1,
    }
    got = {
        "document": {
            "findings": [
                lexical_got,
                _positioned(_STACK, 55, 7, 55, 40, 70, 103, "release gate check run step"),
            ]
        },
        "exit_code": 1,
    }
    monkeypatch.setattr(
        golden, "load_inputs", lambda: [{"id": "doc", "surface": "prose", "language": "markdown"}]
    )
    monkeypatch.setattr(golden, "deltas_for", lambda *a: [])
    monkeypatch.setattr(golden, "expected_with", lambda *a: json.loads(json.dumps(want)))
    monkeypatch.setattr(golden, "expected_runs_with", lambda *a: {})
    monkeypatch.setattr(
        golden, "run_binary", lambda *a: ({"doc": json.loads(json.dumps(got))}, {})
    )
    return golden.differences("parity", "unused", only_profile="normal")


def test_a_noun_stack_on_the_second_line_of_a_sentence_is_no_parity_difference(
    monkeypatch,
):
    assert _STACK in golden.metric_rule_ids()
    same = _positioned(_PASSIVE, 54, 4, 54, 12, 3, 11, "was made")
    assert _metric_parity(monkeypatch, same) == []


def test_a_lexical_finding_that_moves_is_still_a_parity_difference(monkeypatch):
    assert _PASSIVE not in golden.metric_rule_ids()
    moved = _positioned(_PASSIVE, 55, 4, 55, 12, 73, 81, "was made")
    ((line, _),) = _metric_parity(monkeypatch, moved)
    assert line == (
        "parity/normal/doc: differs in ['findings']; "
        f"missing [('{_PASSIVE}', 54, 4)], extra [('{_PASSIVE}', 55, 4)]"
    )


def test_a_signed_zero_is_the_same_transition():
    # A rate that serializes as -0.0 in one run and 0.0 in another moves nothing: the
    # transition keeps its identity, and a ruling it acquires is reported.
    zero, signed = {"document": {"gating_per_100_words": 0.0}}, {
        "document": {"gating_per_100_words": -0.0}
    }
    assert golden.baseline_digest(signed) == golden.baseline_digest(zero)
    archived = _reasoned_delta(
        "old (lead ruling 2026-12-12)", baseline=golden.baseline_digest(zero), **zero
    )
    current = archived | {"baseline": golden.baseline_digest(signed)} | signed
    assert golden._derived_key("a", "strict", current) == golden._derived_key(
        "a", "strict", archived
    )
    plain = {"reason": "old"}
    assert golden.uncited_deltas([archived | plain], [current | plain]) == []
    assert golden.misattributed_rulings([archived], [current]) == []
    cited = current | {"reason": f"{archived['reason']} (rule 134, lead ruling 2026-12-25)"}
    assert golden.misattributed_rulings([archived], [cited]) == [cited]


def test_an_exit_only_delta_keeps_its_digest_when_reloaded(monkeypatch):
    # derive drops an empty `document`, so the digest it writes must not hash one.
    want = {"document": {"score": 50.0}, "exit_code": 0}
    monkeypatch.setattr(golden, "PROFILES", ("strict",))
    monkeypatch.setattr(golden, "load_inputs", lambda: [{"id": "a"}])
    monkeypatch.setattr(golden, "expected", lambda *a, **k: json.loads(json.dumps(want)))
    monkeypatch.setattr(
        golden, "run_binary", lambda *a, **k: ({"a": want | {"exit_code": 1}}, {})
    )
    monkeypatch.setattr(golden, "_run_group_deltas", lambda *a, **k: [])
    digest = golden.baseline_digest({"exit_code": 0})
    assert golden.derived_deltas("unused", []) == [
        ("a", "strict", {"exit_code": 1, "baseline": digest})
    ]
    assert golden.stale_baselines(_derived_text(digest, "exit_code = 1")) == []


# The strict run of the JavaScript comment group, which held no spelling finding: the
# removal of the locale spelling rule moves none of its values.
_STRICT_JAVASCRIPT_RUN: dict = {
    "input": "format-javascript-comments",
    "profile": "strict",
    "kind": "document",
    "approved_by": "lead",
    "run": {
        "group": "code-comments:javascript",
        "summary": {"categories": {"ste-practices": {"findings": 0, "score": 100.0}}},
    },
}


def test_an_unchanged_derived_delta_that_acquires_the_rule_134_ruling_is_reported():
    reason = "Ste-practices row (lead ruling 2026-12-12)."
    old = _STRICT_JAVASCRIPT_RUN | {"reason": reason}
    spelling = "Locale spelling removed (rule 134, lead ruling 2026-12-25)."
    retold = old | {"reason": f"{reason} {spelling}"}
    assert golden.misattributed_rulings([old], [retold]) == [retold]
    assert golden.misattributed_rulings([old], [old]) == []
    # The same row with a baseline digest, against a base that predates the digest.
    digested = retold | {"baseline": "sha256:0123456789abcdef"}
    assert golden.misattributed_rulings([old], [digested]) == [digested]
    # A delta the change moves may cite the ruling that approves the move.
    moved = retold | {"run": _STRICT_JAVASCRIPT_RUN["run"] | {"exit_code": 1}}
    assert golden.misattributed_rulings([old], [moved]) == []
    # Once the base carries digests, a new baseline is a new transition, not a retelling.
    based = old | {"baseline": "sha256:aaaaaaaaaaaaaaaa"}
    rebased = retold | {"baseline": "sha256:bbbbbbbbbbbbbbbb"}
    assert golden.misattributed_rulings([based], [rebased]) == []
    assert golden.misattributed_rulings([based], [retold | {"baseline": based["baseline"]}]) == [
        retold | {"baseline": based["baseline"]}
    ]


def test_the_baseline_of_a_category_patch_reads_only_the_categories_it_moves():
    # Another category of the reviewed document, here one a removed rule leaves, does not
    # move the baseline of a delta that patches `ste-practices`.
    practices = {"category": "ste-practices", "findings": 1, "score": 90.0}
    spelling = {"category": "spelling", "findings": 2, "score": 80.0}
    moved = {"document": {"categories": {"ste-practices": {"findings": 0}}}}
    with_spelling = {"document": {"categories": [practices, spelling]}}
    without = {"document": {"categories": [practices]}}
    assert golden._moved_from(with_spelling, moved) == {
        "document": {"categories": {"ste-practices": {"findings": 1}}}
    }
    assert golden._moved_from(with_spelling, moved) == golden._moved_from(without, moved)
    rescored = {"document": {"categories": [practices | {"findings": 3}]}}
    assert golden.baseline_digest(golden._moved_from(rescored, moved)) != golden.baseline_digest(
        golden._moved_from(without, moved)
    )
    cleared = {"document": {"categories": {"ste-practices": {"clear": ["score"]}}}}
    assert golden._moved_from(without, cleared) == {
        "document": {"categories": {"ste-practices": {"clear": {"score": 90.0}}}}
    }


def test_a_base_with_baseline_digests_binds_each_ruling_to_its_transition():
    old = _reasoned_delta("moved (lead ruling 2026-12-12)", document={"score": 80.0})
    head = old | {"baseline": "sha256:0000000000000000"}
    # A base that predates the digest holds the same transition without it.
    assert golden.uncited_deltas([old | {"reason": "moved"}], [head | {"reason": "moved"}]) == []
    based = head | {"reason": "moved"}
    rebased = based | {"baseline": "sha256:1111111111111111"}
    assert golden.uncited_deltas([based], [based]) == []
    assert golden.uncited_deltas([based], [rebased]) == [rebased]
    # A committed approval without a digest, rerun after only the baseline moved: derive
    # drops its reason, so the legacy comparison still reports the new transition.
    rerun = head | {"reason": golden.DERIVED_REASON, "baseline": "sha256:2222222222222222"}
    assert golden.uncited_deltas([old], [rerun]) == [rerun]
