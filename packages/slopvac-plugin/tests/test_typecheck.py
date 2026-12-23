"""The native module's stub accepts what the wheel accepts, and rejects what it rejects.

basedpyright (pyright as a self-contained wheel) reads `_core.pyi`, which pyo3-stub-gen generates. A bare `str` for a `Vec<String>`
parameter passes a `Sequence[str]` annotation but raises `TypeError` in the wheel, so the
fixtures pin both sides: valid list calls type-check and each bare-string call is an error.
"""

import json
import os
import shutil
import subprocess
import sys
from pathlib import Path

import pytest

PACKAGE = Path(__file__).parents[1]
FIXTURES = Path(__file__).parent / "typecheck"
# The package's own pyright config excludes the invalid fixture, and basedpyright applies that
# exclusion to an explicit path too. FIXTURES/pyrightconfig.json has the same stub path and
# includes the fixtures, so the test checks them through `--project`.


def pyright(name):
    """The type checker's diagnostics for one fixture, as ``(line, message)`` pairs."""
    # The interpreter's own bin directory first: `uv run --no-sync` puts it on PATH, but a
    # bare `python -m pytest` from the venv may not.
    path = os.pathsep.join([str(Path(sys.executable).parent), os.environ.get("PATH", "")])
    exe = shutil.which("basedpyright", path=path)
    if exe is None:
        if os.environ.get("CI"):
            pytest.fail("basedpyright is not on PATH")
        pytest.skip("basedpyright is not installed")
    done = subprocess.run(
        [exe, "--outputjson", "--project", str(FIXTURES), str(FIXTURES / name)],
        cwd=PACKAGE,
        capture_output=True,
        text=True,
        check=False,
    )
    report = json.loads(done.stdout)
    return [
        (d["range"]["start"]["line"] + 1, d["message"])
        for d in report["generalDiagnostics"]
        if d["severity"] == "error"
    ]


def test_list_arguments_type_check():
    assert pyright("valid_core_calls.py") == []


def test_bare_string_arguments_are_errors():
    source = (FIXTURES / "invalid_core_calls.py").read_text().splitlines()
    marked = [n for n, line in enumerate(source, 1) if "# expect-error" in line]
    errors = pyright("invalid_core_calls.py")
    assert sorted({line for line, _ in errors}) == marked, errors
