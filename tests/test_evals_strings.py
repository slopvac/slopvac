"""The ui-strings extractor, its line map and the runner path that uses them."""

from __future__ import annotations

import copy
import json
import subprocess
import sys
from pathlib import Path

import pytest
from real_binary import slopvac_binary  # noqa: F401

from evals import __main__ as cli
from evals import ab, gate, runner, scoring, strings

# A phrase that core rules flag as prose; `test_the_phrase_is_flagged_as_prose`
# proves that against the real binary, so the fixtures below cannot rot quietly.
SLOPPY = "This groundbreaking solution is obviously revolutionary and truly innovative."

JSON_DOC = f"""{{
  "{SLOPPY}": "Save your changes.",
  "count": 3,
  "nested": {{
    "flag": true,
    "none": null,
    "items": ["Open the {{count}} files", "Delete %s now", "Hi %(name)s"]
  }},
  "{SLOPPY} again": {{"title": "Line one\\nline two\\n\\nNew paragraph"}}
}}
"""

INI_DOC = f"""; {SLOPPY}
[{SLOPPY}]
{SLOPPY} = Save your changes.
plain = 100% done, %(missing)s kept
note = first
  continued

  after a blank line
bare
[other]
plain = second value
plain = third value
"""


def test_json_emits_values_only_in_document_order():
    out = strings.extract("json", JSON_DOC)
    assert out.text.split("\n\n")[:-1] + [out.text.split("\n\n")[-1].strip()] == [
        "Save your changes.",
        "Open the {count} files",
        "Delete %s now",
        "Hi %(name)s",
        "Line one line two",
        "New paragraph",
    ]
    assert SLOPPY not in out.text
    for noise in ("count", "flag", "nested", "true", "null", '"', "{\n"):
        assert noise not in out.text.replace("{count}", "")


def test_json_maps_each_value_to_its_source_line():
    out = strings.extract("json", JSON_DOC)
    source = JSON_DOC.splitlines()
    for i, line in enumerate(out.text.splitlines(), 1):
        if line:
            assert line.split()[0].strip('"') in source[out.source_line(i) - 1]
    # "Save your changes." is on source line 2, the three list items on line 7.
    assert out.lines[:3] == (2, 2, 7)
    assert out.source_line(1) == 2
    assert out.source_line(99) == out.lines[-1]


def test_json_values_that_look_like_keys_stay_values():
    out = strings.extract("json", '{"a": ["b", "c"], "d": "e : f"}')
    assert out.text == "b\n\nc\n\ne : f\n"


def test_ini_emits_values_only_and_keeps_duplicates_and_placeholders():
    out = strings.extract("ini", INI_DOC)
    assert out.text.split("\n\n") == [
        "Save your changes.",
        "100% done, %(missing)s kept",
        "first continued",
        "after a blank line",
        "second value",
        "third value\n",
    ]
    assert SLOPPY not in out.text
    for noise in ("plain", "other", "bare", "note ="):
        assert noise not in out.text


def test_ini_maps_each_value_to_its_source_line():
    out = strings.extract("ini", INI_DOC)
    # Source lines: value 1 on 3, 2 on 4, the continued value starts on 5, the
    # `[other]` values are on 11 and 12.
    assert out.lines == (3, 3, 4, 4, 5, 5, 5, 5, 11, 11, 12)


@pytest.mark.parametrize(
    ("fmt", "text"),
    [
        ("json", '{"a": '),
        ("json", ""),
        ("ini", "[a\n"),
        ("ini", "key\n  indented\n"),
        ("ini", "a = 1\n[broken\n"),
        ("ini", "[s]\nx = 1\n[broken\n"),
    ],
)
def test_a_document_that_does_not_parse_raises_without_its_text(fmt, text):
    with pytest.raises(strings.StringsError) as err:
        strings.extract(fmt, text)
    assert str(err.value) in {"not valid JSON", "not valid INI"}


def test_ini_keys_before_the_first_section_are_extracted():
    # gitea's locale_en-US.ini opens with bare keys, so nothing precedes them.
    out = strings.extract("ini", "home = Home\nhelp = Help\n[sec]\nx = X\n")
    assert out.text == "Home\n\nHelp\n\nX\n"
    assert out.lines == (1, 1, 2, 2, 4)


def test_the_committed_gitea_locale_parses():
    path = next(
        (Path(__file__).parent.parent / "evals/corpus/ui-strings").glob("*gitea*.corpus")
    )
    assert strings.extract_file("ini", path).text


def test_an_empty_document_has_no_text():
    assert strings.extract("json", "{}") == strings.Extracted("", ())


FAKE = """\
import json, os, sys
paths = [a for a in sys.argv[1:] if a.endswith(".txt")]
seen = {os.path.basename(p): open(p).read() for p in paths}
with open(os.environ["FAKE_ENGINE_LOG"], "a") as fh:
    fh.write(json.dumps(seen) + "\\n")
docs = [{"path": p, "words": 3, "findings": [
    {"rule_id": "cat.one", "line": 1, "end_line": 3, "severity": "warning"}]}
    for p in paths]
print(json.dumps({"slopvac_version": "9.9.9", "documents": docs}))
"""


def make_doc(doc_id, fmt):
    return {
        "id": doc_id,
        "origin": "human",
        "format": fmt,
        "committed": False,
        "source": {},
    }


def test_the_runner_stages_values_maps_lines_and_skips_bad_documents(
    tmp_path, monkeypatch
):
    script = tmp_path / "fake.py"
    script.write_text(FAKE)
    log = tmp_path / "log.jsonl"
    monkeypatch.setenv("FAKE_ENGINE_LOG", str(log))
    docs = [make_doc("j", "json"), make_doc("i", "ini"), make_doc("bad", "json")]
    cache = tmp_path / "cache"
    (cache / "docs").mkdir(parents=True)
    (cache / "docs" / "j.txt").write_text(JSON_DOC)
    (cache / "docs" / "i.txt").write_text(INI_DOC)
    (cache / "docs" / "bad.txt").write_text('{"truncated": ')
    engine = runner.Engine("fake", (sys.executable, str(script)))

    out = runner.run_engine(engine, {"documents": docs}, cache)

    seen = {k: v for line in log.read_text().splitlines() for k, v in json.loads(line).items()}
    assert set(seen) == {"j.txt", "i.txt"}
    assert SLOPPY not in "".join(seen.values())
    assert "count" not in seen["j.txt"].replace("{count}", "")
    # Extracted lines 1 and 3 map to source lines 2 and 7 (JSON) and 3 and 4 (INI).
    assert [(f["line"], f["end_line"]) for f in out["documents"]["j"]["findings"]] == [(2, 7)]
    assert [(f["line"], f["end_line"]) for f in out["documents"]["i"]["findings"]] == [(3, 4)]
    assert out["skipped"] == {"bad": "not valid JSON"}
    assert [b["kind"] for b in out["batches"]] == ["strings"]
    assert out["batches"][0]["documents"] == ["i", "j"]
    assert out["staging"] == {"ui_strings_extractor": strings.EXTRACTOR_VERSION}


def test_an_engine_without_string_extractors_skips_json_and_ini():
    engine = runner.Engine("python", ("x",), unsupported=runner.PYTHON_UNSUPPORTED)
    for fmt in ("json", "ini"):
        assert "no extractor" in runner.classify(make_doc("d", fmt), engine)


def _lint(binary: Path, project: Path, name: str) -> list[dict]:
    proc = subprocess.run(
        [str(binary), "--offline", "lint", name, "--format", "json"],
        cwd=project,
        capture_output=True,
        text=True,
        check=False,
    )
    assert proc.returncode in (0, 1), proc.stderr
    return [f for d in json.loads(proc.stdout)["documents"] for f in d["findings"]]


@pytest.fixture
def project(tmp_path) -> Path:
    (tmp_path / "slopvac.toml").write_text('schema_version = 3\nprofile = "normal"\n')
    return tmp_path


def test_the_phrase_is_flagged_as_prose(slopvac_binary, project):  # noqa: F811
    (project / "p.txt").write_text(SLOPPY + "\n")
    assert _lint(slopvac_binary, project, "p.txt")


@pytest.mark.parametrize("fmt", ["json", "ini"])
def test_the_real_binary_sees_no_findings_in_keys_and_syntax(
    slopvac_binary,  # noqa: F811
    project,
    fmt,
):
    clean = (
        f'{{"{SLOPPY}": "Save your changes."}}\n'
        if fmt == "json"
        else f"[{SLOPPY}]\n{SLOPPY} = Save your changes.\n"
    )
    (project / "raw.txt").write_text(clean)
    if fmt == "ini":
        # The engine exempts quoted text, so raw JSON keys are not flagged;
        # raw INI keys and section names are, which is the old defect.
        assert _lint(slopvac_binary, project, "raw.txt"), "raw text must be flagged"
    values = strings.extract(fmt, clean).text
    assert values == "Save your changes.\n"
    (project / "values.txt").write_text(values)
    assert _lint(slopvac_binary, project, "values.txt") == []


@pytest.mark.parametrize("fmt", ["json", "ini"])
def test_the_real_binary_flags_a_sloppy_value_on_its_source_line(
    slopvac_binary,  # noqa: F811
    project,
    fmt,
):
    source = (
        f'{{\n  "a": "Save your changes.",\n  "b": "{SLOPPY}"\n}}\n'
        if fmt == "json"
        else f"[s]\na = Save your changes.\nb = {SLOPPY}\n"
    )
    extracted = strings.extract(fmt, source)
    assert extracted.text == f"Save your changes.\n\n{SLOPPY}\n"
    (project / "v.txt").write_text(extracted.text)
    findings = _lint(slopvac_binary, project, "v.txt")
    # The empty-text document-level finding sits on line 1; the rest are on the value.
    assert {
        extracted.source_line(f["line"]) for f in findings if f["matched_text"]
    } == {3}


FAKE_DOC_WIDE = """\
import json, sys
paths = [a for a in sys.argv[1:] if a.endswith(".txt")]
findings = [
    {"rule_id": "cat.wide", "line": 1, "severity": "warning", "matched_text": ""},
    {"rule_id": "cat.p1", "line": 1, "end_line": 1, "severity": "warning",
     "matched_text": "x"},
    {"rule_id": "cat.p2", "line": 3, "end_line": 3, "severity": "warning",
     "matched_text": "y"},
]
docs = [{"path": p, "words": 3, "findings": findings} for p in paths]
print(json.dumps({"slopvac_version": "9.9.9", "documents": docs}))
"""


def _run(tmp_path, script_text, docs, files: dict[str, bytes], monkeypatch=None):
    script = tmp_path / "fake.py"
    script.write_text(script_text)
    cache = tmp_path / "cache"
    (cache / "docs").mkdir(parents=True)
    for name, data in files.items():
        (cache / "docs" / f"{name}.txt").write_bytes(data)
    engine = runner.Engine("fake", (sys.executable, str(script)))
    return runner.run_engine(engine, {"documents": docs}, cache)


def test_a_document_wide_finding_keeps_line_one(tmp_path):
    # One value on source line 5 holds two paragraphs, so both map to line 5.
    doc = '{\n\n\n\n "a": "first\\n\\nsecond"\n}\n'
    out = _run(tmp_path, FAKE_DOC_WIDE, [make_doc("j", "json")], {"j": doc.encode()})
    got = [(f["rule"], f["line"]) for f in out["documents"]["j"]["findings"]]
    assert got == [("cat.wide", 1), ("cat.p1", 5), ("cat.p2", 5)]


def test_malformed_utf8_and_a_lone_surrogate_are_skipped_not_fatal(tmp_path):
    docs = [make_doc(i, "json") for i in ("ok", "bytes", "surrogate")]
    out = _run(
        tmp_path,
        FAKE_DOC_WIDE,
        docs,
        {
            "ok": b'{"a": "fine"}',
            "bytes": b'{"a": "caf\xe9"}',
            "surrogate": b'{"a": "\\ud800"}',
        },
    )
    assert list(out["documents"]) == ["ok"]
    assert out["skipped"] == {
        "bytes": "not valid UTF-8",
        "surrogate": "holds a lone surrogate",
    }


def test_a_vertical_tab_does_not_start_an_ini_line():
    # configparser splits on newline only, so `\x0b` stays inside the value.
    text = "[s]\na = one\x0btwo\nb = three\n"
    out = strings.extract("ini", text)
    assert out.lines == (2, 2, 3)
    assert out.text.split("\n\n")[0].replace("\x0b", " ") == "one two"


def test_a_key_that_starts_with_a_bracket_is_an_assignment():
    sectioned = strings.extract("ini", "[section]\n[label = Hello\n")
    assert sectioned.text == "Hello\n"
    sectionless = strings.extract("ini", "[label = Hello\n")
    assert sectionless.text == "Hello\n"


@pytest.mark.parametrize("text", ["[broken\n", "[s]\n[broken\n", "k = v\n[broken\n"])
def test_a_bare_bracket_line_is_still_malformed(text):
    with pytest.raises(strings.StringsError, match="not valid INI"):
        strings.extract("ini", text)


@pytest.mark.parametrize("text", ["[s]\nk\n  v\n", "k\n  v\n"])
def test_a_valueless_key_before_an_indented_line_is_a_strings_error(text):
    # Python 3.12 raises AttributeError here; 3.13 raises a configparser error.
    with pytest.raises(strings.StringsError, match="not valid INI"):
        strings.extract("ini", text)


def _results(manifest, version):
    results = {
        "schema": 2,
        "engine": {"name": "t"},
        "corpus": {"manifest_sha256": runner.manifest_digest(manifest)},
        "documents": {
            d["id"]: {"words": 100, "findings": []} for d in manifest["documents"]
        },
    }
    if version is not None:
        results["staging"] = {"ui_strings_extractor": version}
    return results


def _manifest(fmt):
    doc = {
        "id": "h",
        "origin": "human",
        "genre": "ui-strings",
        "format": fmt,
        "source": {},
    }
    return {"documents": [doc]}


def test_ab_refuses_arms_staged_with_different_extractors():
    manifest = _manifest("json")
    old, new = _results(manifest, None), _results(manifest, strings.EXTRACTOR_VERSION)
    with pytest.raises(runner.EngineError, match="staged ui-strings documents"):
        ab.ab(manifest, old, new, resamples=5)
    ab.ab(manifest, new, copy.deepcopy(new), resamples=5)


def test_ab_of_python_style_runs_without_strings_documents_ignores_staging():
    manifest = _manifest("markdown")
    old, new = _results(manifest, None), _results(manifest, strings.EXTRACTOR_VERSION)
    ab.ab(manifest, old, new, resamples=5)


@pytest.fixture
def gate_files(tmp_path, monkeypatch):
    def make(fmt, baseline_version, run_version):
        manifest = _manifest(fmt)
        monkeypatch.setattr(cli.lib, "load_manifest", lambda: manifest)
        base_run, run = tmp_path / "base_run.json", tmp_path / "run.json"
        base_run.write_text(json.dumps(_results(manifest, baseline_version)))
        run.write_text(json.dumps(_results(manifest, run_version)))
        baseline = tmp_path / "baseline.json"
        assert cli.main(["baseline", str(base_run), "--out", str(baseline)]) == 0
        return baseline, run

    return make


def test_the_baseline_records_the_staging_identity(gate_files):
    baseline, _ = gate_files("json", strings.EXTRACTOR_VERSION, None)
    data = gate.load_baseline(baseline)
    assert data["staging"] == {"ui_strings_extractor": strings.EXTRACTOR_VERSION}


def test_gate_refuses_an_old_baseline_for_a_new_strings_run(gate_files, capsys):
    baseline, run = gate_files("json", None, strings.EXTRACTOR_VERSION)
    assert cli.main(["gate", str(run), "--baseline", str(baseline)]) == 2
    err = capsys.readouterr().err
    assert "staged ui-strings documents differently" in err
    assert str(baseline.parent) not in err


def test_gate_accepts_matching_staging(gate_files):
    baseline, run = gate_files("json", 1, 1)
    assert cli.main(["gate", str(run), "--baseline", str(baseline)]) == 0


def test_gate_compares_a_python_run_with_an_old_baseline(gate_files):
    # Python runs skip json and ini, so neither side lists such a document.
    baseline, run = gate_files("markdown", None, None)
    assert "staging" not in json.loads(baseline.read_text())
    assert cli.main(["gate", str(run), "--baseline", str(baseline)]) == 0


def test_score_card_carries_the_staging_identity():
    manifest = _manifest("ini")
    card = scoring.score(manifest, _results(manifest, 1))
    assert card["staging"] == {"ui_strings_extractor": 1}
    manifest = _manifest("markdown")
    assert scoring.score(manifest, _results(manifest, 1))["staging"] is None
