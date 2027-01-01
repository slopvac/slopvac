"""`rule_baseline.py record` against the built binary: which repo docs a run must report."""

from __future__ import annotations

import json
import os
import sys
from collections.abc import Iterator
from pathlib import Path
from typing import Any

import pytest
from real_binary import slopvac_binary  # noqa: F401
from test_rule_baseline import rule_baseline

# Runs the built binary, and leaves `docs/topic/guide.md` out of the lint of the directory.
DROPPING_SLOPVAC = """
import json, subprocess, sys

proc = subprocess.run([REAL, *sys.argv[1:]], capture_output=True, text=True)
out = proc.stdout
if sys.argv[1:3] == ["lint", "docs"]:
    report = json.loads(out)
    report["documents"] = [
        d for d in report["documents"] if d["path"] != "docs/topic/guide.md"
    ]
    out = json.dumps(report)
sys.stdout.write(out)
sys.stderr.write(proc.stderr)
sys.exit(proc.returncode)
"""


@pytest.fixture
def record_docs(tmp_path: Path, monkeypatch: pytest.MonkeyPatch) -> Iterator[Any]:
    """Run `record` on two corpus documents and a nested docs tree under `exclude`."""
    manifest = rule_baseline.lib.load_manifest()
    two = [
        next(
            d
            for d in manifest["documents"]
            if d.get("committed") and d["origin"] == origin and d["format"] == "markdown"
        )
        for origin in rule_baseline.CORPUS_ORIGINS
    ]
    monkeypatch.setattr(
        rule_baseline.lib, "load_manifest", lambda: manifest | {"documents": two}
    )

    def run(binary: Path, exclude: str) -> int:
        def export(ref: str, scratch: Path) -> tuple[str, Path]:
            tree = scratch / "repo"
            (tree / "docs" / "topic").mkdir(parents=True)
            (tree / "slopvac.toml").write_text(
                f'schema_version = 3\nexclude = ["{exclude}"]\n', encoding="utf-8"
            )
            for name in ("docs/other.md", "docs/topic/guide.md"):
                (tree / name).write_text("one two three\n", encoding="utf-8")
            return "abc123", tree

        monkeypatch.setattr(rule_baseline, "export_revision", export)
        out = str(tmp_path / "out")
        return rule_baseline.main(["record", "--slopvac", str(binary), "--out", out])

    environment = dict(os.environ)
    yield run
    # `record` points this process at scratch directories.
    os.environ.clear()
    os.environ.update(environment)


@pytest.mark.parametrize(
    ("exclude", "linted"),
    [
        # A pattern without a slash matches the name at any depth.
        pytest.param("guide.md", "docs/other.md", id="basename"),
        # `*` does not cross a directory, so the nested file stays.
        pytest.param("docs/*.md", "docs/topic/guide.md", id="single-level"),
    ],
)
def test_record_expects_the_repo_docs_that_the_binary_does_not_exclude(
    record_docs: Any,
    slopvac_binary: Path,  # noqa: F811
    tmp_path: Path,
    exclude: str,
    linted: str,
) -> None:
    assert record_docs(slopvac_binary, exclude) == 0
    data = json.loads((tmp_path / "out" / "baseline.json").read_text(encoding="utf-8"))
    # The side hash names each linted file and its text.
    docs = [{"file": linted, "text": "one two three\n", "words": 3, "findings": []}]
    assert data["sides"]["repo-docs"] == rule_baseline._side_summary(docs)


def test_record_refuses_a_report_without_a_nested_file_that_is_not_excluded(
    record_docs: Any,
    slopvac_binary: Path,  # noqa: F811
    tmp_path: Path,
    capsys: pytest.CaptureFixture[str],
) -> None:
    binary = tmp_path / "slopvac"
    script = f"#!{sys.executable}\nREAL = {str(slopvac_binary)!r}\n{DROPPING_SLOPVAC}"
    binary.write_text(script, encoding="utf-8")
    binary.chmod(0o755)
    assert record_docs(binary, "docs/*.md") == 2
    assert "left out 1, first ['docs/topic/guide.md']" in capsys.readouterr().err
    assert not (tmp_path / "out").exists()
