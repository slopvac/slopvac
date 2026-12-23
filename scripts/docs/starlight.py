"""Adapt the neutral generated pages for the Starlight site under ``site/``.

Starlight needs a ``title`` in front matter and renders the page title itself,
so the leading ``# Title`` line moves into front matter. Relative links between
pages are rewritten from file paths to route paths. Routes end in a slash, so a
link from ``rules/index.md`` to ``rules/x/index.md`` becomes ``x/``. Raw schema
files go to ``public/schemas/<api>/`` and link by relative path, so links work
under any base path.
"""

from __future__ import annotations

import html
import json
import posixpath
import re
import shutil
from pathlib import Path

import mdlinks
from landing import CARD_ICONS, READ_NEXT, Example, Item, Landing, Mark

Pages = dict[str, str]

_TITLE = re.compile(r"\A# (.+)\n+")


def _route(path: str, api_version: str) -> str:
    """Site-relative route (no leading slash) for a neutral page path."""
    if path.endswith((".json", ".txt")):
        return path
    stem = path.removesuffix(".md")
    if posixpath.basename(stem) == "index":
        stem = posixpath.dirname(stem)
    return posixpath.join(api_version, stem).rstrip("/") + "/"


def _rewrite_links(path: str, text: str, api_version: str) -> str:
    # Every page URL ends in a slash, so its links resolve against the page route itself.
    start = _route(path, api_version).rstrip("/")

    def replace(link: mdlinks.Link) -> str:
        target = posixpath.normpath(posixpath.join(posixpath.dirname(path), link.target))
        route = _route(target, api_version)
        relative = posixpath.relpath(route.rstrip("/"), start or ".")
        if route.endswith("/"):
            relative += "/"
        return f"]({relative}{link.fragment}{link.title})"

    # Links in code, and text that is not a link, stay as written.
    for link in reversed(mdlinks.find_links(text)):
        text = text[: link.start] + replace(link) + text[link.end :]
    return text


def _with_front_matter(text: str) -> str:
    match = _TITLE.match(text)
    if not match:
        raise ValueError("generated page has no leading '# Title' line")
    return f"---\ntitle: {json.dumps(match[1])}\n---\n\n{text[match.end() :]}"


def _root_links(text: str, api_version: str) -> str:
    """Rewrite the neutral page links of a page served at the site root to routes."""
    for link in reversed(mdlinks.find_links(text, any_target=True)):
        route = _route(posixpath.normpath(link.target), api_version)
        text = text[: link.start] + f"]({route}{link.fragment}{link.title})" + text[link.end :]
    return text


def _route_link(link: str, api_version: str) -> str:
    """The route of one neutral link target, as the page at the site root reaches it."""
    return _root_links(f"[x]({link})", api_version)[len("[x](") : -1]


def _attr(value: str) -> str:
    """A JSX string attribute. The copy holds no quote or brace, so none is escaped."""
    if re.search(r'["{}<>]', value):
        raise ValueError(f"landing copy {value!r} holds a quote, brace or angle bracket")
    return f'"{value}"'


def _html(text: str) -> str:
    """Text for an MDX HTML element: HTML specials and JSX braces escaped."""
    return html.escape(text, quote=True).replace("{", "&#123;").replace("}", "&#125;")


def _marked(sentence: str, marks: tuple[Mark, ...]) -> str:
    """``sentence`` with each matched span in ``<mark>``. Overlapping spans merge, and
    the whitespace at the edge of a span stays outside it."""
    data = sentence.encode()
    spans: list[list[int]] = []
    for start, end in sorted(
        (m.start, m.end) for m in marks if m.start is not None and m.end is not None
    ):
        while start < end and data[start:start + 1].isspace():
            start += 1
        while end > start and data[end - 1:end].isspace():
            end -= 1
        if start == end:
            continue
        if spans and start <= spans[-1][1]:
            spans[-1][1] = max(spans[-1][1], end)
        else:
            spans.append([start, end])
    out, at = [], 0
    for start, end in spans:
        out += [_html(data[at:start].decode()), f"<mark>{_html(data[start:end].decode())}</mark>"]
        at = end
    out.append(_html(data[at:].decode()))
    return "".join(out)


def _example_panel(example: Example, api_version: str) -> str:
    """The styled before-and-after panel; ``site/src/styles/landing.css`` lays it out."""
    rules = []
    for rule, link, words in example.rules():
        name = f"<code>{_html(rule)}</code>"
        if link:
            name = f'<a href="{_html(_route_link(link, api_version))}">{name}</a>'
        said = ", ".join(_html(w) for w in words)
        rules.append(f"<li>{name}{': ' + said if said else ''}</li>")
    count = len(example.marks)
    return "\n".join([
        '<div class="sv-example not-content">',
        f'<p class="sv-example-command"><code>{_html(example.command)}</code> on one sentence '
        "and on its rewrite</p>",
        '<div class="sv-example-side sv-example-before">',
        f'<p class="sv-example-label">Before <span>exit {example.exit_before}, '
        f"{count} finding{'' if count == 1 else 's'}</span></p>",
        f'<p class="sv-example-text">{_marked(example.before, example.marks)}</p>',
        f'<ul class="sv-example-rules">{"".join(rules)}</ul>',
        "</div>",
        '<div class="sv-example-side sv-example-after">',
        f'<p class="sv-example-label">After <span>exit {example.exit_after}, no findings</span></p>',
        f'<p class="sv-example-text">{_html(example.after)}</p>',
        "</div>",
        "</div>",
    ])


def _item_markdown(item: Item, api_version: str) -> str:
    return _root_links(f"- [{item.label}]({item.link}): {item.text}", api_version)


def home_page(landing: Landing, api_version: str) -> str:
    """The landing page as a Starlight splash page in MDX, its hero in front matter.

    Front matter values are JSON strings, which YAML reads as they are. The overview
    sections become cards with an ``h2`` title in one ``CardGrid``, the read-next items ``LinkCard``s,
    and the example a styled panel; other sections stay Markdown.
    """
    lines = [
        "---",
        f"title: {json.dumps(landing.title)}",
        f"description: {json.dumps(landing.tagline)}",
        "template: splash",
        "hero:",
        f"  title: {json.dumps(landing.title)}",
        f"  tagline: {json.dumps(landing.tagline)}",
        "  actions:",
    ]
    for n, (label, link) in enumerate(landing.actions):
        lines += [
            f"    - text: {json.dumps(label)}",
            f"      link: {json.dumps(_route_link(link, api_version))}",
            f"      variant: {'primary' if n == 0 else 'minimal'}",
        ]
        if n == 0:
            lines.append("      icon: right-arrow")
    lines += [
        "---",
        "",
        "import { CardGrid, Icon, LinkCard } from '@astrojs/starlight/components';",
    ]
    grid_open = False
    for section in landing.sections:
        if section.heading in CARD_ICONS:
            if not grid_open:
                lines += ["", '<div class="sv-overview">', "", "<CardGrid>"]
                grid_open = True
            lines += [
                "",
                # Starlight's Card renders its title as a paragraph, so the card is plain
                # markup with a real heading; site/src/styles/landing.css styles it.
                '<article class="sv-card">',
                f'<h2 class="sv-card-title"><Icon name={_attr(CARD_ICONS[section.heading])} '
                f'class="sv-card-icon" size="1.333em" />{_html(section.heading)}</h2>',
                '<div class="sv-card-body">',
                "",
                *(_item_markdown(i, api_version) for i in section.items),
                "",
                "</div>",
                "</article>",
            ]
            continue
        if grid_open:
            lines += ["", "</CardGrid>", "", "</div>"]
            grid_open = False
        lines += ["", f"## {section.heading}", ""]
        if section.example is not None:
            lines.append(_example_panel(section.example, api_version))
        elif section.heading == READ_NEXT:
            lines.append("<CardGrid>")
            lines += [
                f"<LinkCard title={_attr(i.label)} "
                f"href={_attr(_route_link(i.link, api_version))} "
                f"description={_attr(i.text[:1].upper() + i.text[1:])} />"
                for i in section.items
            ]
            lines.append("</CardGrid>")
        else:
            lines.append(_root_links(section.body, api_version))
    if grid_open:
        lines += ["", "</CardGrid>", "", "</div>"]
    return "\n".join(lines) + "\n"


def write_home(landing: Landing, site_dir: Path, api_version: str) -> None:
    """Write the landing page to the root of the Starlight content collection, and
    remove an ``index.md`` an older build left, which would claim the same route."""
    docs = site_dir / "src" / "content" / "docs"
    docs.mkdir(parents=True, exist_ok=True)
    (docs / "index.md").unlink(missing_ok=True)
    (docs / "index.mdx").write_text(home_page(landing, api_version), encoding="utf-8")


def write_site(
    pages: Pages, site_dir: Path, api_version: str, site_url: str, base: str
) -> None:
    """Write pages, raw schemas and the site config into ``site_dir``."""
    content = site_dir / "src" / "content" / "docs" / api_version
    public = site_dir / "public" / "schemas"
    for directory in (content, public):
        if directory.exists():
            shutil.rmtree(directory)
        directory.mkdir(parents=True)
    for path, text in pages.items():
        if path.endswith((".json", ".txt")):
            target = site_dir / "public" / path
            target.parent.mkdir(parents=True, exist_ok=True)
            target.write_text(text)
            continue
        target = content / path
        target.parent.mkdir(parents=True, exist_ok=True)
        target.write_text(_with_front_matter(_rewrite_links(path, text, api_version)))
    generated = site_dir / "generated"
    generated.mkdir(exist_ok=True)
    (generated / "site.json").write_text(
        json.dumps({"site": site_url, "base": base}) + "\n"
    )
