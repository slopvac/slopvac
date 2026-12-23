"""The native module's stub accepts what the wheel accepts, and rejects what it rejects.

Pyright reads `_core.pyi`, which pyo3-stub-gen generates. A bare `str` for a `Vec<String>`
parameter passes a `Sequence[str]` annotation but raises `TypeError` in the wheel, so the
fixtures pin both sides: valid list calls type-check and each bare-string call is an error.
"""

import json
import os
import shutil
import subprocess
from pathlib import Path

import pytest

PACKAGE = Path(__file__).parents[1]
FIXTURES = Path(__file__).parent / "typecheck"


def pyright(name):
    """Pyright's diagnostics for one fixture, as ``(line, message)`` pairs."""
    exe = shutil.which("pyright")
    if exe is None:
        if os.environ.get("CI"):
            pytest.fail("pyright is not on PATH")
        pytest.skip("pyright is not installed")
    done = subprocess.run(
        [exe, "--outputjson", str(FIXTURES / name)],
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
