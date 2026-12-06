"""Contract docs carry no bead IDs, PR numbers or development history links."""

from __future__ import annotations

import re
from pathlib import Path

ROOT = Path(__file__).resolve().parents[2]
DOCS = sorted((ROOT / "docs" / "contract").glob("*.md"))

# Real crate and package names are not bead IDs.
NAMES = {p.name for p in (*(ROOT / "crates").iterdir(), *(ROOT / "packages").iterdir()) if p.is_dir()}

# `slopvac-<token>`: not a hyphenated name, not a file name such as slopvac-3.md.
BEAD = re.compile(r"\bslopvac-([0-9a-z]+)(?:\.\d+)*(?![\w-]|\.(?:md|toml|pub)\b)")
PR_NUMBER = re.compile(r"(?<![\w/&])#\d{3,4}\b")
PR_URL = re.compile(r"github\.com/[\w.-]+/[\w.-]+/pull/\d+")


def _findings(line: str) -> list[str]:
    hits = []
    for m in BEAD.finditer(line):
        token = m.group(1)
        if f"slopvac-{token}" in NAMES:
            continue
        # Bead ids carry a digit or are short hashes; plain words are names.
        if any(c.isdigit() for c in token) or len(token) <= 3:
            hits.append(m.group(0))
    hits += PR_NUMBER.findall(line) + PR_URL.findall(line)
    return hits


def test_contract_docs_have_no_internal_ids() -> None:
    problems = [
        f"{doc.relative_to(ROOT)}:{n}: {hit}"
        for doc in DOCS
        for n, line in enumerate(doc.read_text(encoding="utf-8").splitlines(), 1)
        for hit in _findings(line)
    ]
    assert not problems, "internal IDs in contract docs:\n" + "\n".join(problems)
