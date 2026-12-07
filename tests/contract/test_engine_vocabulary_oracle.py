"""The vocabulary generator replays stored Vale results only where replay is allowed.

CI sets ``SLOPVAC_REQUIRE_VALE=1`` on the one step that regenerates the vocabulary fixture
from Vale. There, a missing, old or unusable Vale must fail the check instead of replaying
the stored findings, which would pass a stale fixture. So must a Vale run that left
documents unchecked, whose empty findings would otherwise read as a clean fixture.
"""

from __future__ import annotations

import importlib.util
import json
import os
import subprocess
import sys
from pathlib import Path

import pytest

GENERATOR = (
    Path(__file__).resolve().parents[2]
    / "crates/slopvac-engine/tests/fixtures/generate_vocabulary.py"
)


def _stub(tmp_path: Path, body: str) -> Path:
    stub = tmp_path / "vale"
    stub.write_text(f"#!/bin/sh\n{body}\n", encoding="utf-8")
    stub.chmod(0o755)
    return stub


def _old_vale(tmp_path: Path) -> Path:
    return _stub(tmp_path, 'echo "vale version 3.24.0"')


# Vale 3.27 that loads every compiled rule but fails the lint run itself, so the run
# returns no findings and an unchecked note, as a timeout does.
_FAILING_RUN = """case "$*" in
--version) echo "vale version 3.27.0" ;;
*--output=JSON*) echo "stub vale: simulated crash" >&2; exit 3 ;;
esac"""


def _check(vale: Path, *, require: bool) -> subprocess.CompletedProcess[str]:
    env = {**os.environ, "SLOPVAC_VALE": str(vale)}
    env.pop("SLOPVAC_REQUIRE_VALE", None)
    if require:
        env["SLOPVAC_REQUIRE_VALE"] = "1"
    return subprocess.run(
        [sys.executable, str(GENERATOR), "--check"],
        capture_output=True,
        text=True,
        check=False,
        env=env,
    )


@pytest.mark.parametrize("kind", ["missing", "old"])
def test_required_vale_refuses_to_replay(tmp_path: Path, kind: str) -> None:
    vale = tmp_path / "no-such-vale" if kind == "missing" else _old_vale(tmp_path)
    result = _check(vale, require=True)
    assert result.returncode != 0, result.stdout
    assert "SLOPVAC_REQUIRE_VALE" in result.stderr
    assert "3.27" in result.stderr
    assert "unusable" not in result.stderr


@pytest.mark.parametrize(
    "body",
    ["exit 2", 'echo "vale version unknown"'],
    ids=["version-fails", "version-unparseable"],
)
def test_required_vale_refuses_an_unusable_vale(tmp_path: Path, body: str) -> None:
    vale = _stub(tmp_path, body)
    result = _check(vale, require=True)
    assert result.returncode != 0, result.stdout
    assert "SLOPVAC_REQUIRE_VALE" in result.stderr
    assert "unusable" in result.stderr
    assert str(vale) in result.stderr
    assert "--version" in result.stderr
    assert "missing or older" not in result.stderr


def test_required_vale_refuses_an_incomplete_run(tmp_path: Path) -> None:
    result = _check(_stub(tmp_path, _FAILING_RUN), require=True)
    assert result.returncode != 0, result.stdout
    assert "unchecked" in result.stderr
    assert "simulated crash" in result.stderr
    assert "stale" not in result.stderr


# Vale 3.27 that cannot report its resolved configuration, a note on the whole run
# (vale.py:168), and returns invalid alerts for the first document only, a note on that
# document (vale.py:261).
_MIXED_RUN = """case "$*" in
--version) echo "vale version 3.27.0" ;;
*ls-config*) echo "stub vale: no config" >&2; exit 1 ;;
*--output=JSON*)
  for arg; do
    case "$arg" in *.md) printf '{"%s": "not a list"}' "$arg"; exit 0 ;; esac
  done ;;
esac"""


def test_a_run_wide_note_leaves_every_document_unchecked(tmp_path: Path) -> None:
    """The reviewer's case: a note on one document must not hide a note on the run."""
    fixture = GENERATOR.parent / "vocabulary-parity.json"
    names = [
        d["name"] for d in json.loads(fixture.read_text(encoding="utf-8"))["documents"]
    ]
    assert len(names) >= 2
    result = _check(_stub(tmp_path, _MIXED_RUN), require=True)
    assert result.returncode != 0, result.stdout
    listed = result.stderr.split("unchecked: ", 1)[1].split(". Cause: ", 1)[0]
    assert listed.split(", ") == names
    assert "could not report its resolved configuration" in result.stderr
    assert f"Vale returned invalid alerts for {names[0]}." in result.stderr


def test_an_incomplete_run_cannot_pass_a_fixture_without_findings(
    tmp_path: Path, monkeypatch: pytest.MonkeyPatch
) -> None:
    """The reviewer's case: no stored findings, so an empty Vale run matches the fixture."""
    spec = importlib.util.spec_from_file_location("generate_vocabulary", GENERATOR)
    assert spec is not None and spec.loader is not None
    generator = importlib.util.module_from_spec(spec)
    spec.loader.exec_module(generator)
    fixture = tmp_path / "vocabulary-parity.json"
    docs = [{"name": "clean", "text": "The cat sat on the mat.\n", "findings": []}]
    fixture.write_text(generator.render(docs), encoding="utf-8")
    monkeypatch.setattr(generator, "FIXTURE", fixture)
    monkeypatch.setattr(generator, "VALE", str(_stub(tmp_path, _FAILING_RUN)))
    monkeypatch.setattr(generator, "REQUIRE_VALE", True)
    monkeypatch.setattr(sys, "argv", [str(GENERATOR), "--check"])
    with pytest.raises(SystemExit) as refused:
        generator.main()
    assert "unchecked" in str(refused.value)
    assert "clean" in str(refused.value)
    assert json.loads(fixture.read_text(encoding="utf-8"))["documents"] == docs


def test_a_write_refuses_an_incomplete_run_and_keeps_the_fixture(
    tmp_path: Path, monkeypatch: pytest.MonkeyPatch
) -> None:
    """Without --check or the requirement, partial findings must not overwrite the file."""
    spec = importlib.util.spec_from_file_location("generate_vocabulary", GENERATOR)
    assert spec is not None and spec.loader is not None
    generator = importlib.util.module_from_spec(spec)
    spec.loader.exec_module(generator)
    fixture = tmp_path / "vocabulary-parity.json"
    docs = [
        {
            "name": "kept",
            "text": "The cat sat on the mat.\n",
            "findings": [{"stored": "finding"}],
        }
    ]
    fixture.write_text(generator.render(docs), encoding="utf-8")
    before = fixture.read_text(encoding="utf-8")
    monkeypatch.setattr(generator, "FIXTURE", fixture)
    monkeypatch.setattr(generator, "VALE", str(_stub(tmp_path, _FAILING_RUN)))
    monkeypatch.setattr(generator, "REQUIRE_VALE", False)
    monkeypatch.setattr(sys, "argv", [str(GENERATOR)])
    with pytest.raises(SystemExit) as refused:
        generator.main()
    assert "unchecked" in str(refused.value)
    assert "kept" in str(refused.value)
    assert "simulated crash" in str(refused.value)
    assert fixture.read_text(encoding="utf-8") == before


def test_without_the_requirement_the_check_replays(tmp_path: Path) -> None:
    result = _check(_old_vale(tmp_path), require=False)
    assert result.returncode == 0, result.stderr or result.stdout
