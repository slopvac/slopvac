"""The ui-strings extractor, its line map and the runner path that uses them."""

from __future__ import annotations

import json
import subprocess
import sys
from pathlib import Path

import pytest
from real_binary import slopvac_binary  # noqa: F401

from evals import runner, strings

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
    [("json", '{"a": '), ("json", ""), ("ini", "orphan = no section\n"), ("ini", "[a\n")],
)
def test_a_document_that_does_not_parse_raises_without_its_text(fmt, text):
    with pytest.raises(strings.StringsError) as err:
        strings.extract(fmt, text)
    assert str(err.value) in {"not valid JSON", "not valid INI"}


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


def test_the_python_reference_still_skips_json_and_ini():
    engine = runner.Engine.parse("python")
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
    (project / "values.txt").write_text(strings.extract(fmt, clean).text)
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
    (project / "v.txt").write_text(extracted.text)
    findings = _lint(slopvac_binary, project, "v.txt")
    # The empty-text document-level finding sits on line 1; the rest are on the value.
    assert {
        extracted.source_line(f["line"]) for f in findings if f["matched_text"]
    } == {3}
