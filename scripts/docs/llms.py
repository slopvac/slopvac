"""The ``llms.txt`` and ``llms-full.txt`` pair for the published site.

One pair sits at the configured site base. Both list v3 pages only, in a fixed order,
with canonical absolute links. ``llms.txt`` is an index. ``llms-full.txt`` also carries
the text of the guides and the command line, error code and configuration references.

Neither file carries prime notes or any checkout state: the pages come from the
generated inventory, and the generators that feed it run in isolated workspaces.
Unshipped features stay out: a page that names one is refused (see ``FORBIDDEN``).
"""

from __future__ import annotations

import json
import posixpath
import re
from collections.abc import Collection, Sequence
from urllib.parse import urlsplit

import capabilities
import guide_pages
import mdlinks
import nav

Pages = dict[str, str]

# Phrases of features that are not shipped, each with the SDK languages whose publication
# lifts it (None: never). A guide or llms page that holds one fails the build.
_GATED: tuple[tuple[re.Pattern[str], tuple[str, ...] | None], ...] = (
    (re.compile(r"slopvac\s+recipe", re.I), None),
    (re.compile(r"\bPyO3\b"), ("python",)),
    (re.compile(r"\bnapi-rs\b", re.I), ("typescript",)),
    (re.compile(r"\bcrates/slopvac-plugin\b"), ("rust",)),
    # The plugin SDK guidance waits for its own release slice.
    # Each package path lifts with its own language: `packages/slopvac-plugin` is the Python
    # package, `packages/slopvac-plugin-ts` the TypeScript one, and neither matches the other.
    (re.compile(r"\bpackages/slopvac-plugin(?![\w-])"), ("python",)),
    (re.compile(r"\bpackages/slopvac-plugin-ts(?![\w-])"), ("typescript",)),
    (re.compile(r"\bslopvac-plugin-conformance\b"), ("python",)),
    (re.compile(r"\bpip install\b[^\n]*\bslopvac-plugin(?![\w-])"), ("python",)),
    (re.compile(r"\bcargo add\b[^\n]*\bslopvac-plugin(?![\w-])"), ("rust",)),
    (re.compile(r"@slopvac/plugin\b"), ("typescript",)),
    # An SDK named by its language lifts with that language.
    (re.compile(r"\bRust SDK\b", re.I), ("rust",)),
    (re.compile(r"\bPython SDK\b", re.I), ("python",)),
    (re.compile(r"\bTypeScript SDK\b", re.I), ("typescript",)),
    # A generic "plugin SDK" lifts once any SDK language is published.
    (re.compile(r"\bplugin SDK\b", re.I), ("rust", "python", "typescript")),
)
FORBIDDEN = tuple(rx for rx, _ in _GATED)
SDK_SECTIONS = (
    ("Rust SDK", "sdk/rust.md"),
    ("Python SDK", "sdk/python.md"),
    ("TypeScript SDK", "sdk/typescript.md"),
)
# An SDK page links the generated API reference beside the site pages.
_API_LINK = re.compile(r"\]\((?:\.\./)+api/")


def forbidden_patterns(published: Collection[str] = ()) -> tuple[re.Pattern[str], ...]:
    """The unshipped-feature patterns that stay in force once ``published`` languages pass the gate."""
    return tuple(
        rx for rx, lifted_by in _GATED
        if lifted_by is None or not set(lifted_by) & set(published)
    )


REFERENCE_PAGES = (
    ("Command line", "cli/index.md"),
    ("Error codes", "reference/error-codes.md"),
    ("Configuration", "config/index.md"),
)
INDEX_ONLY = (
    ("Rules", "rules/index.md"),
    ("Plugin protocol", "plugins/protocol.md"),
    ("Plugin manifest", "plugins/manifest.md"),
    ("Schemas", "schemas/index.md"),
)


def _url(base: str, api: str, page: str) -> str:
    stem = page.removesuffix(".md")
    stem = stem.removesuffix("/index") if stem.endswith("/index") else ("" if stem == "index" else stem)
    return f"{base}{api}/{stem}/" if stem else f"{base}{api}/"


def _absolute_links(text: str, source: str, pages: Pages, base: str, api: str) -> str:
    """Point each relative link of a page body at its canonical URL.

    The body is read at the site base, so a link that is relative to the source route
    would resolve in the wrong place. A page keeps its fragment and title.
    """
    for link in reversed(mdlinks.find_fragments(text)):
        url = _url(base, api, source)
        text = text[: link.start] + f"]({url}{link.fragment}{link.title})" + text[link.end :]
    for link in reversed(mdlinks.find_links(text)):
        resolved = posixpath.normpath(posixpath.join(posixpath.dirname(source), link.target))
        if resolved not in pages:
            raise SystemExit(f"llms files: {source} links {link.target}, which is not published")
        url = f"{base}{resolved}" if resolved.endswith(".json") else _url(base, api, resolved)
        text = text[: link.start] + f"]({url}{link.fragment}{link.title})" + text[link.end :]
    return text


def _title(text: str) -> str:
    return text.splitlines()[0].removeprefix("# ").strip()


def _guide_pages(pages: Pages) -> list[str]:
    """The guide pages in the order of the site navigation (``nav.json``), the rest by path."""
    guides = sorted(p for p in pages if p.startswith("guides/") and p != "guides/index.md")
    order: list[str] = []
    if nav.NAV_FILE in pages:
        for section in json.loads(pages[nav.NAV_FILE])["sections"]:
            order += [i["target"] for i in section["items"] if i["target"] in guides]
    return [*order, *(p for p in guides if p not in order)]


def effective_site_url(site_url: str, docs_base: str | None) -> str:
    """The site URL with the base that Astro will use: ``DOCS_BASE`` replaces the path."""
    if docs_base is None:
        return site_url
    parts = urlsplit(site_url)
    base = "/" + docs_base.strip("/") + "/" if docs_base.strip("/") else "/"
    return f"{parts.scheme}://{parts.netloc}{base}"


def forbidden_problems(
    pages: Pages,
    names: Sequence[str],
    patterns: Sequence[re.Pattern[str]] | None = None,
    published: Collection[str] = (),
) -> list[str]:
    """Pages that name something this release does not ship.

    The default patterns are the fixed phrases plus every hook kind that no code uses yet
    (``capabilities.unwired_kind_patterns``).
    """
    if patterns is None:
        patterns = (*forbidden_patterns(published), *capabilities.unwired_kind_patterns())
    return [
        f"{name}: names an unshipped feature ({rx.pattern})"
        for name in names for rx in patterns if rx.search(pages[name])
    ]


def generate_llms(
    pages: Pages,
    site_url: str,
    api_version: str,
    *,
    docs_base: str | None = None,
    patterns: Sequence[re.Pattern[str]] | None = None,
    published: Collection[str] = (),
) -> Pages:
    """``llms.txt`` and ``llms-full.txt`` keyed by their path at the site base.

    ``docs_base`` is the ``DOCS_BASE`` value that the Astro build runs with, so links
    follow the routes the site really serves. ``published`` names the SDK languages that
    passed the publication gate: each adds its ``sdk/<lang>.md`` section to both files and
    lifts the unshipped-feature patterns that only its publication makes true.
    """
    site_url = effective_site_url(site_url, docs_base)
    guides = _guide_pages(pages)
    sdk = [page for lang, (_, page) in zip(guide_pages.SDK_LANGUAGES, SDK_SECTIONS) if lang in published]
    for page in sdk:
        if page not in pages:
            raise SystemExit(f"llms files: {page} is published but missing")
    covered = [*guides, *(p for _, p in REFERENCE_PAGES), *sdk]
    # Only hand-written guides can teach what this release does not ship. The reference pages
    # are generated from the binary and its registries, so they state what the code holds,
    # such as the error codes that refuse an unwired hook kind.
    problems = forbidden_problems(pages, guides, patterns, published)
    if problems:
        raise SystemExit("llms files: " + "; ".join(problems))
    index = ["# slopvac", "", "> Lint prose and source comments for AI writing patterns and general prose quality.", ""]
    index += ["## Guides", ""]
    index += [f"- [{_title(pages[p])}]({_url(site_url, api_version, p)})" for p in guides]
    index += ["", "## Reference", ""]
    for label, page in (*REFERENCE_PAGES, *INDEX_ONLY):
        index.append(f"- [{label}]({_url(site_url, api_version, page)})")
    if sdk:
        index += ["", "## SDKs", ""]
        index += [f"- [{label}]({_url(site_url, api_version, page)})" for label, page in SDK_SECTIONS if page in sdk]
    index += ["", "## Optional", "", f"- [llms-full.txt]({site_url}llms-full.txt): the guides, the command line index, the error codes and the configuration reference in one file"]
    full = ["# slopvac", "", "> Lint prose and source comments for AI writing patterns and general prose quality.", ""]
    full += [
        "This file inlines the guides, the command line index, the error codes and the "
        f"configuration reference. The page of each command is under {_url(site_url, api_version, 'cli/index.md')}.",
        "",
    ]
    for page in covered:
        body = _absolute_links(pages[page].rstrip("\n"), page, pages, site_url, api_version)
        body = _API_LINK.sub(f"]({site_url}api/", body)
        full += [f"Source: {_url(site_url, api_version, page)}", "", body, ""]
    return {
        "llms.txt": "\n".join(index) + "\n",
        "llms-full.txt": "\n".join(full).rstrip("\n") + "\n",
    }
