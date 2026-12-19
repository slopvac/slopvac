"""Publish the hand-written guides under ``docs/guides/`` as ``guides/<slug>.md``.

Each guide keeps its text. Its links change, because a guide links to files that
the site does not publish. A link to another guide stays relative. Any other link
to a file in the repository becomes an absolute link to that file on the
repository's default branch. The page ``guides/index.md`` lists the guides by
slug, with each page's title.
"""

from __future__ import annotations

import posixpath
import re
from pathlib import Path

import mdlinks

Pages = dict[str, str]

_TITLE = re.compile(r"\A# (.+)\n")


def _title(path: Path, text: str) -> str:
    match = _TITLE.match(text)
    if not match:
        raise SystemExit(f"{path}: a guide must start with a '# Title' line")
    return match[1].strip()


_CODE = re.compile(r"^ {0,3}(`{3,}|~{3,}).*?^ {0,3}\1[ \t]*$|(`+).*?\2", re.S | re.M)
_ANGLE_DESTINATION = re.compile(r"\]\(\s*<")


def _refuse_angle_destinations(path: Path, text: str) -> None:
    if _ANGLE_DESTINATION.search(_CODE.sub("", text)):
        raise SystemExit(
            f"{path}: a guide link must use a plain relative path, not an "
            "angle-bracket destination such as [text](<file.md>)"
        )


def _rewrite(text: str, source: str, repo_url: str, slugs: frozenset[str]) -> str:
    """Point each relative link at a guide page or at the file on the repository."""
    for link in reversed(mdlinks.find_links(text, any_target=True)):
        resolved = posixpath.normpath(
            posixpath.join(posixpath.dirname(source), link.target)
        )
        if resolved.startswith("../"):
            raise SystemExit(f"{source}: link {link.target} leaves the repository")
        if posixpath.dirname(resolved) == "docs/guides" and (
            posixpath.basename(resolved).removesuffix(".md") in slugs
            and resolved.endswith(".md")
        ):
            target = posixpath.basename(resolved)
        else:
            target = f"{repo_url}/blob/main/{resolved}"
        text = (
            text[: link.start]
            + f"]({target}{link.fragment}{link.title})"
            + text[link.end :]
        )
    return text


def generate_guides(guides_dir: Path, repo_url: str) -> Pages:
    """The guide pages and their index, keyed by site path. No guides give no pages."""
    files = sorted(guides_dir.glob("*.md"))
    for path in files:
        if path.is_symlink():
            raise SystemExit(f"{path}: a guide must not be a symlink")
        if path.stem == "index":
            raise SystemExit(
                f"{path}: the slug 'index' is reserved for the generated guide index"
            )
    if not files:
        return {}
    slugs = frozenset(path.stem for path in files)
    pages: Pages = {}
    titles: list[tuple[str, str]] = []
    for path in files:
        text = path.read_text().lstrip("\n")
        _refuse_angle_destinations(path, text)
        titles.append((path.stem, _title(path, text)))
        source = f"docs/guides/{path.name}"
        pages[f"guides/{path.name}"] = _rewrite(text, source, repo_url, slugs)
    index = ["# Guides", "", "Task-oriented guides for using and extending slopvac.", ""]
    index += [f"- [{title}]({slug}.md)" for slug, title in titles]
    pages["guides/index.md"] = "\n".join(index) + "\n"
    return pages
