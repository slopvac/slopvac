"""Finish the built docs site for GitHub Pages: the custom domain and the old base.

    uv run python scripts/docs/pages_artifact.py site/dist

Run it on the built site after rustdoc is copied in. It reads ``docs/site.toml``
and changes only the directory it is given:

- ``CNAME`` names the host of ``site_url``, so the artifact carries the custom domain.
- ``api/index.html`` lists the crates under ``api/``, because rustdoc writes an index per
  crate and none for the directory, so ``/api/`` would answer 404.
- Under the base path of ``legacy_url`` (``/slopvac/``, the base before the move), each schema and
  each ``llms`` text file is a byte-for-byte copy, and each HTML page is a small page
  that redirects to the same page under ``site_url``. GitHub Pages has no server
  redirects, so a short inline script moves the reader to the fixed destination and
  keeps the fragment of the old link, such as a rustdoc method anchor. A
  ``<meta http-equiv="refresh">`` moves a reader without JavaScript, without the
  fragment. Without ``legacy_url`` the step writes ``CNAME`` only.

The step deletes only the old-base tree it rewrites, and only when that tree lies
strictly below the directory it is given.
"""

from __future__ import annotations

import argparse
import html
import json
import os
import posixpath
import shutil
import sys
import tempfile
from collections.abc import Iterable, Sequence
from dataclasses import dataclass
from pathlib import Path
from urllib.parse import urlsplit

from build_site import SITE_CONFIG, Site, load_site


@dataclass(frozen=True)
class Copy:
    """Serve the file at ``source`` (relative to the site root) unchanged."""

    source: str


@dataclass(frozen=True)
class Redirect:
    """Serve a page that sends the reader to ``target``, an absolute URL."""

    target: str


Entry = Copy | Redirect


def cname(site: Site) -> str:
    """The ``CNAME`` file body: the host of ``site_url``."""
    host = urlsplit(site.url).hostname
    if not host:
        raise SystemExit(f"site_url {site.url!r} has no host")
    return host + "\n"


def _page_url(site: Site, path: str) -> str:
    """The URL a built HTML file serves at: ``a/index.html`` is ``a/``."""
    if posixpath.basename(path) == "index.html":
        path = posixpath.dirname(path)
        path = f"{path}/" if path else ""
    return site.url + path


def legacy_plan(paths: Iterable[str], site: Site) -> dict[str, Entry]:
    """What the site serves under the old base path, keyed by path below the site root.

    ``paths`` are the files of the built site, relative to its root. Schemas and the
    ``llms`` files are copied; HTML pages redirect; other assets are left out.
    """
    if site.legacy_base is None:
        return {}
    legacy = site.legacy_base.strip("/")
    schemas = site.schema_path("")
    plan: dict[str, Entry] = {}
    for path in sorted(paths):
        if path == legacy or path.startswith(f"{legacy}/") or path == "404.html":
            continue
        if path.startswith(schemas) and path.endswith(".json"):
            plan[f"{legacy}/{path}"] = Copy(path)
        elif "/" not in path and path.startswith("llms") and path.endswith(".txt"):
            plan[f"{legacy}/{path}"] = Copy(path)
        elif path.endswith(".html"):
            plan[f"{legacy}/{path}"] = Redirect(_page_url(site, path))
    return plan


def redirect_page(target: str) -> str:
    """A page that moves the reader to ``target`` and tells search engines it moved.

    The script appends the fragment of the address the reader opened, percent-encoded,
    to the fixed ``target``; a fragment that does not decode is dropped.
    """
    url = html.escape(target, quote=True)
    # JSON is a JavaScript string literal; escaping <, > and & keeps `</script>` out.
    literal = (
        json.dumps(target)
        .replace("<", "\\u003c")
        .replace(">", "\\u003e")
        .replace("&", "\\u0026")
    )
    script = (
        "var h=location.hash;"
        'try{h=h?"#"+encodeURIComponent(decodeURIComponent(h.slice(1))):""}catch(e){h=""}'
        f"location.replace({literal}+h);"
    )
    return (
        "<!doctype html>\n"
        '<html lang="en">\n'
        "<head>\n"
        '<meta charset="utf-8">\n'
        "<title>Moved</title>\n"
        f'<link rel="canonical" href="{url}">\n'
        '<meta name="robots" content="noindex">\n'
        f"<script>{script}</script>\n"
        f'<meta http-equiv="refresh" content="0; url={url}">\n'
        "</head>\n"
        f'<body><p>This page moved to <a href="{url}">{url}</a>.</p></body>\n'
        "</html>\n"
    )


def files_below(root: Path) -> list[str]:
    return sorted(p.relative_to(root).as_posix() for p in root.rglob("*") if p.is_file())


def legacy_dir(dist: Path, site: Site) -> Path | None:
    """The directory of the old-base tree inside ``dist``, or None without ``legacy_url``.

    Refuses a base with an empty, ``.`` or ``..`` segment, and a base any of whose
    segments below ``dist`` is a link: a link could alias the canonical tree or a place
    outside the artifact, so the rewrite would delete or overwrite it.
    """
    if site.legacy_base is None:
        return None
    parts = site.legacy_base.strip("/").split("/")
    if any(part in {"", ".", ".."} or "\\" in part for part in parts):
        raise SystemExit(
            f"legacy base {site.legacy_base!r} must be plain path segments, without . or .."
        )
    target = dist.resolve()
    for part in parts:
        target = target / part
        if target.is_symlink():
            raise SystemExit(f"legacy base {site.legacy_base!r} passes through link {target}")
    return target


# Directories that rustdoc and the Python reference put under ``api/`` that are not crates.
_API_SKIP = frozenset(
    {"python", "src", "static.files", "implementors", "trait.impl", "type.impl"}
)


def api_index(api: Path) -> str | None:
    """A page that links each crate below ``api``, or None when ``api`` has no crate."""
    crates = sorted(
        d.name
        for d in api.iterdir()
        if d.is_dir() and d.name not in _API_SKIP and (d / "index.html").is_file()
    )
    if not crates:
        return None
    items = [
        f'<li><a href="{html.escape(c, quote=True)}/">{html.escape(c)}</a></li>'
        for c in crates
    ]
    if (api / "python" / "index.html").is_file():
        items.append('<li><a href="python/">Python plugin SDK</a></li>')
    return (
        "<!doctype html>\n"
        '<html lang="en">\n'
        '<head><meta charset="utf-8"><title>API reference</title></head>\n'
        "<body><h1>API reference</h1>\n"
        "<p>Rustdoc for the workspace crates, and the Python plugin SDK.</p>\n"
        f"<ul>\n{chr(10).join(items)}\n</ul></body>\n"
        "</html>\n"
    )


def check_api_unlinked(dist: Path) -> None:
    """Refuse a linked ``api`` directory or ``api/index.html``: a write would leave ``dist``."""
    for path in (dist / "api", dist / "api" / "index.html"):
        if path.is_symlink():
            raise SystemExit(f"{path} is a link; the API index is written only inside {dist}")


def publish_api_index(dist: Path, page: str) -> None:
    """Write ``api/index.html`` whole or not at all, and never replace an existing page.

    The page goes to a staging file that this call alone creates, in a fresh directory
    beside ``dist`` (the same filesystem, outside the published tree), and a hard link
    publishes it. Another publisher or a killed run therefore cannot share or leave a
    file in the artifact, and an interrupted run leaves no partial ``index.html``.
    """
    staging = Path(tempfile.mkdtemp(prefix=".api-index-", dir=dist.resolve().parent))
    try:
        staged = staging / "index.html"
        staged.write_text(page)
        try:
            os.link(staged, dist / "api" / "index.html")
        except FileExistsError:
            pass
    finally:
        shutil.rmtree(staging, ignore_errors=True)


def finish(dist: Path, site: Site) -> dict[str, Entry]:
    """Write ``CNAME``, the API index and the legacy tree into ``dist``; return the legacy plan."""
    check_api_unlinked(dist)
    legacy = legacy_dir(dist, site)
    if legacy is not None and legacy.exists():
        shutil.rmtree(legacy)
    api = dist / "api"
    if api.is_dir() and not (api / "index.html").exists():
        page = api_index(api)
        if page is not None:
            publish_api_index(dist, page)
    plan = legacy_plan(files_below(dist), site)
    (dist / "CNAME").write_text(cname(site))
    for path, entry in plan.items():
        target = dist / path
        target.parent.mkdir(parents=True, exist_ok=True)
        if isinstance(entry, Copy):
            shutil.copyfile(dist / entry.source, target)
        else:
            target.write_text(redirect_page(entry.target))
    return plan


def main(argv: Sequence[str] | None = None) -> int:
    parser = argparse.ArgumentParser(description=(__doc__ or "").splitlines()[0])
    parser.add_argument("dist", type=Path, help="the built site, such as site/dist")
    parser.add_argument("--config", type=Path, default=SITE_CONFIG)
    args = parser.parse_args(argv)
    if not (args.dist / "index.html").is_file():
        print(f"{args.dist}: no built site (index.html is missing)", file=sys.stderr)
        return 1
    plan = finish(args.dist, load_site(args.config))
    copies = sum(isinstance(e, Copy) for e in plan.values())
    print(f"CNAME written; {copies} copies and {len(plan) - copies} redirects under the old base")
    return 0


if __name__ == "__main__":
    raise SystemExit(main())
