"""The user-text-literal rule covers the sources of every crate.

`ast-grep test` cannot check the rule's `files` and `ignores` globs, because it runs each
case on a snippet. These tests copy the real rule into a scratch tree, add a source file with
a literal message, and run `ast-grep scan` there, so a crate that the globs leave out shows up
as a missing finding.

They need ast-grep. The Rust static job in CI has it and sets REQUIRE_AST_GREP=1, so there a
missing binary fails the test instead of skipping it.
"""

from __future__ import annotations

import json
import os
import shutil
import subprocess
from pathlib import Path

import pytest

ROOT = Path(__file__).resolve().parents[1]
RULE = Path("ast-grep") / "rules" / "user-text-literal.yml"
LITERAL = 'pub fn f() {\n    println!("could not read the file");\n}\n'


@pytest.fixture
def ast_grep() -> None:
    if shutil.which("ast-grep") is None:
        if os.environ.get("REQUIRE_AST_GREP"):
            pytest.fail("ast-grep is not on PATH but REQUIRE_AST_GREP is set")
        pytest.skip("ast-grep is not on PATH")


def flagged(tmp_path: Path, source: str) -> list[str]:
    """The files of a scratch tree that the real rule flags, given one source at `source`."""
    (tmp_path / RULE.parent).mkdir(parents=True)
    shutil.copy(ROOT / RULE, tmp_path / RULE)
    (tmp_path / "sgconfig.yml").write_text("ruleDirs:\n  - ast-grep/rules\n")
    target = tmp_path / source
    target.parent.mkdir(parents=True)
    target.write_text(LITERAL)
    done = subprocess.run(
        ["ast-grep", "scan", "--json=compact"],
        cwd=tmp_path,
        capture_output=True,
        text=True,
        check=False,
    )
    assert done.returncode in (0, 1), done.stderr
    return sorted({finding["file"] for finding in json.loads(done.stdout)})


@pytest.mark.parametrize(
    "source",
    [
        pytest.param("crates/slopvac-comments/src/lib.rs", id="comments"),
        pytest.param("crates/slopvac-fs/src/lib.rs", id="fs"),
        pytest.param("crates/slopvac-a-new-crate/src/inner/mod.rs", id="a-crate-not-yet-written"),
    ],
)
def test_a_literal_message_in_any_crate_is_flagged(ast_grep: None, tmp_path: Path, source: str) -> None:
    assert flagged(tmp_path, source) == [source]


def test_a_literal_message_in_a_crate_test_directory_is_not_flagged(
    ast_grep: None, tmp_path: Path
) -> None:
    assert flagged(tmp_path, "crates/slopvac-fs/tests/io.rs") == []
