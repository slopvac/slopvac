"""The ``guides/install.md`` page: the README's install section, published as is.

The README owns the install channels and the pinned candidate version, and the release
tooling moves that pin (``scripts/release_provenance.py``). The page copies the section,
so it never drifts from the README. It refuses a relative link, which would not resolve
from the page, and a hand-written fenced block, which the guides' provenance gate forbids.
"""

from __future__ import annotations

import re
from pathlib import Path

import guide_pages
import mdlinks

PAGE = "guides/install.md"
HEADING = "## Install"


def generate_install(readme: Path, tag: str | None = None) -> dict[str, str]:
    text = readme.read_text(encoding="utf-8")
    match = re.search(rf"^{re.escape(HEADING)}\n(.*?)(?=^## |\Z)", text, re.M | re.S)
    if not match:
        raise SystemExit(f"{readme}: no {HEADING!r} section for the install page")
    page = f"# Install\n\n{match[1].strip()}\n"
    if tag:
        # The site never links `main`: a README link to it names the release's files.
        page = page.replace("/slopvac/blob/main/", f"/slopvac/blob/{tag}/")
    if mdlinks.find_links(page, any_target=True):
        raise SystemExit(f"{readme}: the install section must use absolute links only")
    if guide_pages.hand_written_fences(page):
        raise SystemExit(f"{readme}: the install section must hold no fenced command block")
    return {PAGE: page}
