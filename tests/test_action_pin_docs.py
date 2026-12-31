"""Docs pin this repository's Action to a full commit SHA, never to a tag.

The release flow creates only immutable ``vX.Y.Z`` tags and no moving major
tag, so a ``@v3`` reference would not resolve. See docs/release/distribution.md.
"""

from __future__ import annotations

import fnmatch
import re
from pathlib import Path

ROOT = Path(__file__).resolve().parents[1]

# Docs name no release, so a reference is a placeholder and its comment names the tag placeholder.
PLACEHOLDER = "<commit SHA of the release tag>"

_USES = re.compile(
    r"""uses:\s*["']?slopvac/slopvac(?:/[^@\s"']*)?@(?P<ref><[^>]+>|[^\s#"']+)["']?(?P<rest>[^\n]*)"""
)
# The 2.x surface (README.md until the 3.0 cutover) still names its release tag.
_LEGACY = re.compile(r"v[12]\.\d+\.\d+")
_SHA = re.compile(r"[0-9a-f]{40}")
# A literal SHA names its concrete release tag; the placeholder SHA names the tag placeholder.
_SHA_COMMENT = re.compile(r"\s+# v\d+\.\d+\.\d+\s*$")
_PLACEHOLDER_COMMENT = re.compile(r"\s+# <release tag>\s*$")

# Repository-relative roots that hold generated output or sample input text,
# which may quote a floating reference on purpose. A directory that merely has
# one of these names elsewhere (docs/guide/fixtures) is still scanned.
_EXCLUDED_ROOTS = (
    "tests/fixtures",
    "tests/golden",
    "tests/a11y/fixtures",
    "scripts/perf/fixtures",
    "fuzz/fixtures",
    ".github/action-fixtures",
    "crates/*/tests/fixtures",
    "packages/*/tests/fixtures",
)
_EXCLUDED_PARTS = {"node_modules", ".venv", "target", ".git"}


def problems(text: str) -> list[str]:
    """Return one message per Action reference in ``text`` that breaks the pin rule."""
    found = []
    for match in _USES.finditer(text):
        ref, rest = match["ref"], match["rest"]
        if _LEGACY.fullmatch(ref):
            continue
        if ref == PLACEHOLDER:
            if not _PLACEHOLDER_COMMENT.match(rest):
                found.append(f"{ref}: missing '# <release tag>' comment")
        elif _SHA.fullmatch(ref):
            if not _SHA_COMMENT.match(rest):
                found.append(f"{ref}: missing '# vX.Y.Z' comment")
        else:
            found.append(f"{ref}: not a full commit SHA")
    return found


def _in_excluded_root(rel: Path) -> bool:
    """True when a repository-relative path sits under one of the excluded roots."""
    return any(
        fnmatch.fnmatchcase(parent.as_posix(), pattern)
        for parent in rel.parents
        for pattern in _EXCLUDED_ROOTS
    )


def doc_files(root: Path = ROOT) -> list[Path]:
    """Markdown files and the workflow files that the docs site embeds."""
    markdown = (
        p
        for p in root.glob("**/*.md")
        if not p.name.startswith("CHANGELOG")
        and not _EXCLUDED_PARTS & set(p.relative_to(root).parts)
        and not _in_excluded_root(p.relative_to(root))
    )
    return sorted([*markdown, *root.glob("examples/github-workflow-*.yml")])


def test_repository_docs_pin_the_action() -> None:
    files = doc_files()
    assert files, "no documentation files found"
    bad = {
        str(path.relative_to(ROOT)): found
        for path in files
        if (found := problems(path.read_text(encoding="utf-8")))
    }
    assert bad == {}
