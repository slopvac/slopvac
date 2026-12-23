"""The native module's stub accepts what the wheel accepts, and rejects what it rejects.

basedpyright (pyright as a self-contained wheel) reads `_core.pyi`, which pyo3-introspection
generates. A bare `str` for a `Vec<String>` parameter passes a `Sequence[str]` annotation but
raises `TypeError` in the wheel, so the fixtures pin both sides: valid list calls type-check
and each bare-string call is an error.

Runtime: one basedpyright run over both fixtures, about 0.8 s, most of it the checker's start.
PR-justified: a PR that changes the binding regenerates the stub, and only a type checker
reading it proves the stub still rejects a bare string and accepts a list.
"""

import json
import os
import shutil
import subprocess
import sys
from collections import defaultdict
from pathlib import Path

import pytest

PACKAGE = Path(__file__).parents[1]
FIXTURES = Path(__file__).parent / "typecheck"
VALID = "valid_core_calls.py"
INVALID = "invalid_core_calls.py"
# The package's own pyright config excludes the invalid fixture. FIXTURES/pyrightconfig.json has
# the same stub path and includes both fixtures, so one `--project` run checks them.


@pytest.fixture(scope="module")
def errors():
    """The checker's error lines by fixture file name, from one run over both fixtures."""
    # The interpreter's own bin directory first: `uv run --no-sync` puts it on PATH, but a
    # bare `python -m pytest` from the venv may not.
    path = os.pathsep.join([str(Path(sys.executable).parent), os.environ.get("PATH", "")])
    exe = shutil.which("basedpyright", path=path)
    if exe is None:
        if os.environ.get("CI"):
            pytest.fail("basedpyright is not on PATH")
        pytest.skip("basedpyright is not installed")
    done = subprocess.run(
        [exe, "--outputjson", "--project", str(FIXTURES)],
        cwd=PACKAGE,
        capture_output=True,
        text=True,
        check=False,
    )
    report = json.loads(done.stdout)
    # Both fixtures, and nothing else: a run that analysed no file reports no error either.
    assert report["summary"]["filesAnalyzed"] == 2, report["summary"]
    by_file = defaultdict(set)
    for d in report["generalDiagnostics"]:
        if d["severity"] == "error":
            by_file[Path(d["file"]).name].add(d["range"]["start"]["line"] + 1)
    return by_file


def test_list_arguments_type_check(errors):
    assert set(errors) <= {VALID, INVALID}, errors
    assert errors[VALID] == set()


def test_bare_string_arguments_are_errors(errors):
    source = (FIXTURES / INVALID).read_text().splitlines()
    marked = {n for n, line in enumerate(source, 1) if "# expect-error" in line}
    assert len(marked) == 3
    assert errors[INVALID] == marked
