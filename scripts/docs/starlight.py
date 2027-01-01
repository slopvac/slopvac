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
from collections.abc import Callable
from pathlib import Path

import landing
import mdlinks
import nav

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


def _html(text: str) -> str:
    """Text for an Astro template: HTML specials and JSX braces escaped."""
    return html.escape(text, quote=True).replace("{", "&#123;").replace("}", "&#125;")


# --- the landing page -----------------------------------------------------------------

_INLINE = re.compile(r"(`+)(.+?)\1|\[([^\]]+)\]\(([^)\s]+)\)|\*([^*]+)\*")
_COPY_ICON = (
    '<svg viewBox="0 0 16 16" fill="none" stroke="currentColor" stroke-width="1.5" '
    'aria-hidden="true"><rect x="5.25" y="5.25" width="8" height="8"/>'
    '<path d="M10.75 5.25V2.25h-8.5v8.5h3"/></svg>'
)


def _href(target: str, api_version: str) -> str:
    """The route of a link of the copy, as the page at the site root reaches it."""
    if target.startswith("#") or target in landing.API_ROUTES | landing.EXTERNAL:
        return target
    return _route_link(target, api_version)


def _inline(text: str, api_version: str) -> str:
    """Inline Markdown of the copy as HTML: code spans, links and emphasis."""
    out, at = [], 0
    for m in _INLINE.finditer(text):
        out.append(_html(text[at:m.start()]))
        if m[1]:
            out.append(f"<code>{_html(m[2])}</code>")
        elif m[3]:
            out.append(f'<a href="{_html(_href(m[4], api_version))}">'
                       f"{_inline(m[3], api_version)}</a>")
        else:
            out.append(f"<em>{_inline(m[5], api_version)}</em>")
        at = m.end()
    out.append(_html(text[at:]))
    return "".join(out)


def _copy_button(target: str, label: str, aria: str) -> str:
    """A copy button. Its accessible name starts with the visible ``label`` (WCAG 2.5.3) and
    adds what it copies. The label and the name never change: ``landing.js`` shows the result in
    ``.copy-result`` and announces it through ``#copy-status``."""
    if not aria.startswith(label):
        raise ValueError(f"the name {aria!r} of a copy button must start with {label!r}")
    return (f'<button class="copy" type="button" data-copy="{target}" aria-label="{aria}">'
            f'{_COPY_ICON}<span class="copy-label">{label}</span>'
            '<span class="copy-result" aria-hidden="true"></span></button>')


def _hits(text: str, findings: tuple[landing.Finding, ...]) -> list[tuple[int, int, list]]:
    """The matched byte spans of ``text``, overlapping ones merged, each with its findings.
    The whitespace at the edge of a span stays outside it."""
    data = text.encode()
    spans: list[tuple[int, int, list]] = []
    located = [(f.start, f.end, f) for f in findings if f.start is not None and f.end is not None]
    for start, end, f in sorted(located, key=lambda x: (x[0], x[1])):
        while start < end and data[start:start + 1].isspace():
            start += 1
        while end > start and data[end - 1:end].isspace():
            end -= 1
        if spans and start <= spans[-1][1]:
            spans[-1] = (spans[-1][0], max(spans[-1][1], end), [*spans[-1][2], f])
        else:
            spans.append((start, end, [f]))
    return spans


def _marked(text: str, spans: list[tuple[int, int, list]], mark: Callable[[int, str], str]) -> str:
    """``text`` with each span rendered by ``mark(index, html)``."""
    data, out, at = text.encode(), [], 0
    for n, (start, end, _) in enumerate(spans):
        out += [_html(data[at:start].decode()), mark(n, _html(data[start:end].decode()))]
        at = end
    out.append(_html(data[at:].decode()))
    return "".join(out)


def _toml(text: str) -> str:
    """TOML for a ``pre``: each comment in ``<i>``, so the stylesheet softens it."""
    lines = []
    for line in text.split("\n"):
        quoted, cut = False, None
        for i, ch in enumerate(line):
            if ch == '"':
                quoted = not quoted
            elif ch == "#" and not quoted:
                cut = i
                break
        if cut is None:
            lines.append(_html(line))
        else:
            lines.append(_html(line[:cut]) + f"<i>{_html(line[cut:])}</i>")
    return "\n".join(lines)


def _status(run: landing.Run) -> str:
    word, cls = ("PASS", ' class="pass"') if run.passed else ("FAIL", "")
    return f'<div class="status"><span>{_html(run.status())} · <b{cls}>{word}</b></span></div>'


def _proof(page: landing.Landing) -> list[str]:
    """The before-and-after sheet; ``site/src/scripts/landing.js`` switches it."""
    before, after = page.runs.before, page.runs.after
    spans = _hits(before.text, before.findings)
    sentence = _marked(before.text, spans, lambda n, t: (
        f'<button class="hit" type="button" data-hit="{n}" '
        f'aria-expanded="{"true" if n == 0 else "false"}">{t}</button>'))
    notes = []
    for n, (_, _, found) in enumerate(spans):
        body = "".join(
            f'<p><span class="sev">{_html(f.severity)} </span><code>{_html(f.rule_id)}</code></p>'
            f'<p class="hint">{_html(f.hint())}</p>' for f in found)
        notes.append(f'<div data-note="{n}"{"" if n == 0 else " hidden"}>{body}</div>')
    return [
        '<figure class="proof" aria-label="Interactive example: one sentence before and after">',
        f'<div class="head"><span class="file">{_html(before.file)}</span>',
        '<div class="seg" role="group" aria-label="Show version">',
        '<button type="button" aria-pressed="true" data-view="before">Before</button>',
        '<button type="button" aria-pressed="false" data-view="after">After</button>',
        "</div></div>",
        '<div data-panel="before">',
        f'<p class="sentence">{sentence}</p>',
        f'<div class="note" aria-live="polite">{"".join(notes)}</div>',
        _status(before),
        "</div>",
        '<div data-panel="after" hidden>',
        f'<p class="sentence"><span class="ask">&gt; {_html(page.hero.ask)}</span>'
        f"{_html(after.text)}</p>",
        f'<div class="note"><p class="hint">{_html(page.hero.after_note)}</p></div>',
        _status(after),
        "</div>",
        "</figure>",
    ]


def _hero(page: landing.Landing, v: str) -> list[str]:
    hero = page.hero
    (first, first_link), (second, second_link) = hero.actions
    return [
        '<div class="hero"><div>',
        f'<h1 id="headline">{_inline(hero.title, v)}</h1>',
        f'<p class="lede">{_inline(hero.lede, v)}</p>',
        f'<div class="install"><code id="install">{_html(page.install)}</code>',
        _copy_button("install", "Copy", "Copy install command") + "</div>",
        f'<a class="btn" href="{_html(_href(first_link, v))}">{_inline(first, v)}</a>',
        f'<a class="after-btn" href="{_html(_href(second_link, v))}">{_inline(second, v)}</a>',
        "</div>",
        *_proof(page),
        "</div>",
    ]


def _h2(section: landing.Section, v: str) -> str:
    return f'<h2 id="{section.layout}-h">{_inline(section.heading, v)}</h2>'


def _open(section: landing.Section, cls: str = "") -> str:
    return (f'<section{f" class={chr(34)}{cls}{chr(34)}" if cls else ""} id="{section.layout}" '
            f'aria-labelledby="{section.layout}-h">')


def _lede(text: str, v: str) -> str:
    return f'<p class="section-lede">{_inline(text, v)}</p>'


def _columns(columns: list[tuple[str, list[tuple[str, str]]]], v: str) -> list[str]:
    out = ['<div class="columns">']
    for heading, items in columns:
        lis = "".join(
            f"<li>{_inline(label, v)}" + (f"<span>{_inline(detail, v)}</span>" if detail else "")
            + "</li>" for label, detail in items)
        out.append(f"<div><h3>{_inline(heading, v)}</h3><ul>{lis}</ul></div>")
    out.append("</div>")
    return out


def _rows(items: tuple[tuple[str, str], ...], v: str, cls: str = "") -> str:
    rows = "".join(f'<tr><th scope="row">{_inline(k, v)}</th><td>{_inline(t, v)}</td></tr>'
                   for k, t in items)
    return f'<table{f" class={chr(34)}{cls}{chr(34)}" if cls else ""}><tbody>{rows}</tbody></table>'


def _inputs(page: landing.Landing, s: landing.Section, v: str) -> list[str]:
    lede = s.blocks[0].text
    columns = [(c.heading, list(c.items)) for c in page.columns]
    return [_open(s), _h2(s, v), _lede(lede, v), *_columns(columns, v), "</section>"]


def _agents(s: landing.Section, v: str) -> list[str]:
    lede, steps, slip, prompt, guide = s.blocks
    flow = []
    for item in steps.items:
        command, _, text = item.partition(": ")
        flow.append(f"<li><div>{_inline(command, v)}<p>{_inline(text, v)}</p></div></li>")
    prompt_html = _html(prompt.text).replace("/", "/<wbr>")
    return [
        '</div>',
        f'<section class="agentic" id="{s.layout}" aria-labelledby="{s.layout}-h"><div class="wrap">',
        _h2(s, v), _lede(lede.text, v),
        '<div class="cols">',
        f'<ol class="flow">{"".join(flow)}</ol>',
        '<div><div class="slip">',
        f"<h3>{_inline(slip.text, v)}</h3>",
        f'<blockquote id="agent-prompt">{prompt_html}</blockquote>',
        f'<div class="row">{_inline(guide.text, v)}',
        _copy_button("agent-prompt", "Copy prompt", "Copy prompt for the agent") + "</div>",
        "</div></div></div></div></section>",
        '<div class="wrap">',
    ]


def _pre(body: str, name: str) -> str:
    """A code block that a keyboard can scroll: a named tab stop that is not a landmark."""
    return f'<pre tabindex="0" role="group" aria-label="{_html(name)}">{body}</pre>'


def _runs(s: landing.Section, v: str) -> list[str]:
    items = landing.labelled(s.heading, s.blocks[0].items)
    return [_open(s), _h2(s, v), _rows(items, v), "</section>"]


def _tune(page: landing.Landing, s: landing.Section, v: str) -> list[str]:
    lede, knobs, hint = s.blocks
    house = page.runs.house
    files = []
    for name, text in page.runs.house_files:
        files += [f'<p class="fname">{_html(name)}</p>', _pre(_toml(text), name)]
    line = _marked(house.text, _hits(house.text, house.findings), lambda _, t: f"<u>{t}</u>")
    found = "".join(f'<p><span class="sev">{_html(f.severity)}</span> {_html(f.message)}</p>'
                    for f in house.findings)
    return [
        _open(s, "tune"), _h2(s, v), _lede(lede.text, v),
        '<div class="tune-grid">',
        f'<div class="sheet-code">{"".join(files)}</div>',
        "<div>",
        _rows(landing.labelled(s.heading, knobs.items), v, "knobs"),
        '<div class="result">',
        f'<p class="fname">{_html(house.command)}</p>',
        f'<p class="line">{line}</p>',
        found,
        f'<p class="hint">{_inline(hint.text, v)}</p>',
        "</div></div></div>",
        "</section>",
    ]


def _plugins(page: landing.Landing, s: landing.Section, v: str) -> list[str]:
    blocks = list(s.blocks)
    lede = blocks.pop(0)
    columns = []
    for _ in range(3):
        heading, items = blocks.pop(0), blocks.pop(0)
        columns.append((heading.text, list(landing.labelled(s.heading, items.items))))
    trust_heading, trust, lock = blocks
    transcript = "\n".join(
        f"<b>$</b> {_html(cmd)}\n{_html(out)}" for cmd, out in page.runs.plugin.steps)
    return [
        _open(s, "plugins"), _h2(s, v), _lede(lede.text, v),
        *_columns(columns, v),
        f'<div class="trust"><h3>{_inline(trust_heading.text, v)}</h3>'
        f"<p>{_inline(trust.text, v)}</p></div>",
        '<div class="plug-run">'
        + _pre(transcript, "Plugin commands and their output")
        + _pre(_toml(lock.text), "Plugin entry in slopvac.toml")
        + "</div>",
        "</section>",
    ]


def _next(s: landing.Section, v: str) -> list[str]:
    command, links = s.blocks
    lis = "".join(f'<li><a href="{_html(_href(t, v))}">{_inline(label, v)}</a></li>'
                  for label, t in landing.link_items(s.heading, links.items))
    return [
        _open(s, "next"),
        f"<div>{_h2(s, v)}",
        f'<div class="install"><code id="lint-command">{_html(command.text)}</code>',
        _copy_button("lint-command", "Copy", "Copy lint command") + "</div></div>",
        f"<ul>{lis}</ul>",
        "</section>",
    ]


def home_page(page: landing.Landing, api_version: str) -> str:
    """The landing page as a standalone Astro page outside Starlight's layout.

    ``site/src/styles/landing.css`` and ``fonts.css`` style it, ``site/src/csp.mjs`` holds
    the Content-Security-Policy that the Starlight pages carry too, and
    ``site/src/scripts/landing.js`` runs the copy buttons and the before-and-after switch.
    Every text is escaped, braces included, so no copy becomes an Astro expression.
    """
    v = api_version
    nav = "".join(f'<a href="{_html(_href(t, v))}">{_html(label)}</a>' for label, t in landing.NAV)
    body: list[str] = []
    for s in page.sections:
        match s.layout:
            case "inputs":
                body += _inputs(page, s, v)
            case "agents":
                body += _agents(s, v)
            case "runs":
                body += _runs(s, v)
            case "tune":
                body += _tune(page, s, v)
            case "plugins":
                body += _plugins(page, s, v)
            case "next":
                body += _next(s, v)
    title = page.hero.title.replace("*", "")
    return "\n".join([
        "---",
        "// Generated by scripts/docs/landing.py from docs/landing.md; edit those, not this.",
        "import { CSP } from '../csp.mjs';",
        "import '../styles/fonts.css';",
        "import '../styles/tokens.css';",
        "import '../styles/landing.css';",
        "---",
        "<!doctype html>",
        '<html lang="en">',
        "<head>",
        '<meta charset="utf-8">',
        '<meta name="viewport" content="width=device-width, initial-scale=1">',
        '<meta http-equiv="Content-Security-Policy" content={CSP}>',
        f"<title>slopvac: {_html(title)}</title>",
        f'<meta name="description" content="{_html(landing._prose(page.hero.lede))}">',
        '<link rel="icon" href="favicon.svg" type="image/svg+xml">',
        "</head>",
        '<body class="sv-landing">',
        '<div class="wrap"><header class="top">',
        '<a class="brand" href="./">slopvac</a>',
        f'<nav class="top" aria-label="Site">{nav}</nav>',
        "</header></div>",
        "<main>",
        '<div class="wrap">',
        *_hero(page, v),
        *body,
        "</div>",
        "</main>",
        f'<div class="wrap"><footer>{_inline(page.footer, v)}</footer></div>',
        '<p id="copy-status" class="sr-only" role="status" aria-live="polite"></p>',
        "<script>import '../scripts/landing.js';</script>",
        "</body>",
        "</html>",
    ]) + "\n"


def write_home(page: landing.Landing, site_dir: Path, api_version: str) -> None:
    """Write the landing page to ``src/pages/index.astro``, and remove the ``index.md`` or
    ``index.mdx`` an older build left in the content collection, which would claim the
    same route."""
    docs = site_dir / "src" / "content" / "docs"
    for stale in ("index.md", "index.mdx"):
        (docs / stale).unlink(missing_ok=True)
    pages = site_dir / "src" / "pages"
    pages.mkdir(parents=True, exist_ok=True)
    (pages / "index.astro").write_text(home_page(page, api_version), encoding="utf-8")
    generated = site_dir / "generated"
    generated.mkdir(exist_ok=True)
    (generated / "chrome.json").write_text(
        json.dumps(chrome(api_version, _inline(page.footer, api_version)), indent=2) + "\n"
    )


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
        if path == nav.NAV_FILE:
            continue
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
    if nav.NAV_FILE in pages:
        (generated / "sidebar.json").write_text(
            json.dumps(sidebar(json.loads(pages[nav.NAV_FILE]), api_version), indent=2) + "\n"
        )
    (generated / "chrome.json").write_text(json.dumps(chrome(api_version), indent=2) + "\n")


def _sidebar_item(item: dict, api_version: str) -> dict:
    """One entry of ``nav.json`` as a Starlight sidebar item. A page becomes a ``slug``,
    which Starlight checks against its content; an anchor or a URL becomes a ``link``."""
    target, label = item["target"], item["label"]
    if "://" in target:
        entry: dict = {"label": label, "link": target}
    elif "#" in target:
        page, fragment = target.split("#", 1)
        entry = {"label": label, "link": f"/{_route(page, api_version)}#{fragment}"}
    else:
        entry = {"label": label, "slug": _route(target, api_version).rstrip("/")}
    children = item.get("children")
    if not children:
        return entry
    overview = [{**entry, "label": "Overview"}] if target else []
    return {
        "label": label,
        "collapsed": True,
        "items": [*overview, *(_sidebar_item(c, api_version) for c in children)],
    }


def sidebar(tree: dict, api_version: str) -> list[dict]:
    """The Starlight ``sidebar`` config of the navigation tree: a group per section."""
    return [
        {"label": s["label"], "items": [_sidebar_item(i, api_version) for i in s["items"]]}
        for s in tree["sections"]
    ]


def chrome(api_version: str, footer: str = "") -> dict:
    """The header links and the footer that the docs pages share with the landing page.

    Each href is a route relative to the site base or an absolute URL; the site's
    components add the base. ``footer`` is the landing page's footer as HTML.
    """
    return {
        "nav": [{"label": label, "href": _href(t, api_version)} for label, t in landing.NAV],
        "footer": footer,
    }
