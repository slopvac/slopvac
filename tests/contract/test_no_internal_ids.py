"""Contract docs carry no bead IDs, PR numbers or development history links."""

from __future__ import annotations

import re
from pathlib import Path

import pytest

ROOT = Path(__file__).resolve().parents[2]
DOCS = sorted((ROOT / "docs" / "contract").glob("*.md"))

# Real crate and package names are not bead IDs.
NAMES = {
    p.name
    for p in (*(ROOT / "crates").iterdir(), *(ROOT / "packages").iterdir())
    if p.is_dir()
}

# Other real names the docs use; never add a bead ID here.
OTHER_NAMES = {
    "slopvac-allow",  # inline suppression comment
    "slopvac-disable",  # inline disable comment
    "slopvac-extensible",  # schema keyword x-slopvac-extensible
    "slopvac-exec",  # `.slopvac-exec` archive entry
    "slopvac-installer",  # `slopvac-installer.sh` release asset
    "slopvac-lint",  # the retired 2.x package, named in the contract's 2.x references
    "slopvac-revocations",  # revocation list OCI image name
}

# `slopvac-<token>`: not a hyphenated name, not a file name such as slopvac-3.md.
BEAD = re.compile(r"\bslopvac-([0-9a-z]+)(?:\.\d+)*(?![\w-]|\.(?:md|toml|pub)\b)")
# Explicit PR and issue references, any digit count. A bare `#NNNN` of four or more
# digits is checked too; shorter bare numbers are not, since they cannot be told
# from colour literals or numbered headings.
PR_NUMBER = re.compile(r"\b(?:PR|pull\s+request|issue)[\s*_`]*#\d+", re.IGNORECASE)
BARE_PR = re.compile(r"(?<![\w/&])#\d{4,}\b")
PR_URL = re.compile(r"github\.com/[\w.-]+/[\w.-]+/(?:pull|issues)/\d+", re.IGNORECASE)


def _findings(line: str) -> list[str]:
    hits = [
        m.group(0)
        for m in BEAD.finditer(line)
        if f"slopvac-{m.group(1)}" not in NAMES | OTHER_NAMES
    ]
    hits += PR_NUMBER.findall(line) + BARE_PR.findall(line) + PR_URL.findall(line)
    return hits


def test_contract_docs_have_no_internal_ids() -> None:
    problems = [
        f"{doc.relative_to(ROOT)}:{n}: {hit}"
        for doc in DOCS
        for n, line in enumerate(doc.read_text(encoding="utf-8").splitlines(), 1)
        for hit in _findings(line)
    ]
    assert not problems, "internal IDs in contract docs:\n" + "\n".join(problems)


_CRATE = min(n for n in NAMES if n.startswith("slopvac-"))


@pytest.mark.parametrize(
    "text",
    [
        "slopvac-mypw",
        "slopvac-pgbn",
        "slopvac-pgbn.2",
        "slopvac-8l4.2.67",
        "PR #99",
        "PR #10000",
        "PR  #999",
        "PR **#999**",
        "PR _#999_",
        "PR `#999`",
        "pull  request #12",
        "see #1035",
        "(#10000)",
        "https://GitHub.com/slopvac/slopvac/pull/12",
    ],
)
def test_findings_flags_internal_ids(text: str) -> None:
    assert _findings(f"See {text} for details.")


@pytest.mark.parametrize(
    "text",
    [
        _CRATE,
        "slopvac-plugin-loader",
        "slopvac-3.md",
        "#/$defs/Edit",
        "CSS color #333",
        "&#1234;",
    ],
)
def test_findings_allows_names_and_anchors(text: str) -> None:
    assert _findings(f"See {text} for details.") == []
