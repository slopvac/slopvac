"""Links in rustdoc pages that a dependency's own doc comments break.

A trait impl that comes from a dependency carries that crate's doc comment into our page,
links and all. Those links are relative to the dependency's docs, which ``cargo doc
--no-deps`` does not build. Each known link is pointed at docs.rs, and only where it resolves
to nothing here. Any other broken link stays, and ``scripts/ci/check_site_links.sh``
reports it.
"""

from __future__ import annotations

import os
import shutil
import tempfile
from pathlib import Path

_TRACING = "https://docs.rs/tracing/0.1/tracing/"
_TRACING_CORE = "https://docs.rs/tracing-core/0.1/tracing_core/"
_CROSSTERM = "https://docs.rs/crossterm/0.29/crossterm/"
LINKS = {
    "dispatcher#setting-the-default-subscriber": (
        f"{_TRACING}dispatcher/index.html#setting-the-default-subscriber"
    ),
    "tracing_core::Level": f"{_TRACING_CORE}struct.Level.html",
    "tracing_core::Metadata": f"{_TRACING_CORE}struct.Metadata.html",
    "index.html#command-api": f"{_CROSSTERM}index.html#command-api",
    "trait.Command.html": f"{_CROSSTERM}trait.Command.html",
    "trait.ExecutableCommand.html": f"{_CROSSTERM}trait.ExecutableCommand.html",
    "trait.QueueableCommand.html": f"{_CROSSTERM}trait.QueueableCommand.html",
}


def _resolves(page: Path, href: str) -> bool:
    path, _, fragment = href.partition("#")
    target = page.parent / path
    if target.is_dir():
        target /= "index.html"
    if not target.is_file():
        return False
    return not fragment or f'id="{fragment}"' in target.read_text(encoding="utf-8")


def _replace(page: Path, text: str) -> None:
    """Replace ``page`` with ``text`` whole or not at all.

    A page cut short cannot be rebuilt by a second run, so the text goes to a file beside it,
    on the same mount, which then takes the page's name and mode.
    """
    fd, name = tempfile.mkstemp(dir=page.parent, prefix=f".{page.name}.", suffix=".tmp")
    staged = Path(name)
    try:
        with os.fdopen(fd, "w", encoding="utf-8") as out:
            out.write(text)
            out.flush()
            os.fsync(out.fileno())
        shutil.copymode(page, staged)
        os.replace(staged, page)
    finally:
        staged.unlink(missing_ok=True)


def repoint(api: Path) -> None:
    """Point each unresolved dependency link of the pages below ``api`` at docs.rs."""
    for page in api.rglob("*.html"):
        if page.is_symlink():
            continue
        text = new = page.read_text(encoding="utf-8")
        for href, url in LINKS.items():
            for attr in (f'href="{href}"', f'href="./{href}"'):
                if attr in new and not _resolves(page, href):
                    new = new.replace(attr, f'href="{url}"')
        if new != text:
            _replace(page, new)
