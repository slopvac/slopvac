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


def flagged(tmp_path: Path, *sources: str) -> list[str]:
    """The files of a scratch tree that the real rule flags, given a literal at each source."""
    (tmp_path / RULE.parent).mkdir(parents=True)
    shutil.copy(ROOT / RULE, tmp_path / RULE)
    (tmp_path / "sgconfig.yml").write_text("ruleDirs:\n  - ast-grep/rules\n")
    for source in sources:
        target = tmp_path / source
        target.parent.mkdir(parents=True, exist_ok=True)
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


@pytest.mark.parametrize(
    ("ignored", "sibling"),
    [
        pytest.param(
            "crates/slopvac/src/messages.rs",
            "crates/slopvac/src/a_new_module.rs",
            id="permanent-exact-file",
        ),
        pytest.param(
            "crates/slopvac-schemas/src/main.rs",
            "crates/slopvac-schemas/src/error.rs",
            id="permanent-exact-file-in-a-generator",
        ),
        pytest.param(
            "crates/slopvac-context/src/reference.rs",
            "crates/slopvac-context/src/a_new_module.rs",
            id="permanent-generated-page",
        ),
        pytest.param(
            "crates/slopvac-rules/src/ext.rs",
            "crates/slopvac-rules/src/a_new_module.rs",
            id="temporary-exact-file",
        ),
        pytest.param(
            "crates/slopvac-packs/src/manifest.rs",
            "crates/slopvac-packs/src/a_new_module.rs",
            id="temporary-exact-file-in-packs",
        ),
        pytest.param(
            "crates/slopvac-pcre2/src/ffi.rs",
            "crates/slopvac-pcre2/src/a_new_module.rs",
            id="temporary-exact-file-in-pcre2",
        ),
    ],
)
def test_an_exact_file_ignore_leaves_its_siblings_flagged(
    ast_grep: None, tmp_path: Path, ignored: str, sibling: str
) -> None:
    assert flagged(tmp_path, ignored, sibling) == [sibling]


@pytest.mark.parametrize(
    "ignored",
    [
        pytest.param("crates/frontmatter-spans/src/lib.rs", id="frontmatter-spans-top"),
        pytest.param("crates/frontmatter-spans/src/inner/mod.rs", id="frontmatter-spans-deep"),
        pytest.param("crates/slopvac-messages-derive/src/lib.rs", id="messages-derive"),
    ],
)
def test_a_crate_wide_ignore_covers_the_crate_and_no_other(
    ast_grep: None, tmp_path: Path, ignored: str
) -> None:
    other = "crates/slopvac-fs/src/lib.rs"
    assert flagged(tmp_path, ignored, other) == [other]


@pytest.mark.parametrize(
    "source",
    [
        pytest.param("crates/slopvac-context/src/declared.rs", id="declared"),
        pytest.param("crates/slopvac-context/src/builtin/sentence.rs", id="sentence"),
    ],
)
def test_a_literal_outside_the_tag_evidence_is_flagged(
    ast_grep: None, tmp_path: Path, source: str
) -> None:
    assert flagged(tmp_path, source) == [source]
