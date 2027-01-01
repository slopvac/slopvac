"""Finish the built docs site for GitHub Pages: the custom domain and the old base.

    uv run python scripts/docs/pages_artifact.py site/dist

Run it on the built site after rustdoc is copied in. It reads ``docs/site.toml``
and changes only the directory it is given:

- ``CNAME`` names the host of ``site_url``, so the artifact carries the custom domain.
- ``api/index.html`` lists the crates under ``api/``, because rustdoc writes an index per
  crate and none for the directory, so ``/api/`` would answer 404.
- Links under ``api/`` that a dependency's doc comment breaks point at docs.rs
  (``dependency_links``).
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
import errno
import html
import json
import os
import posixpath
import secrets
import shutil
import sys
from collections.abc import Iterable, Sequence
from dataclasses import dataclass
from pathlib import Path
from urllib.parse import urlsplit

import dependency_links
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
        '<head><meta charset="utf-8"><title>API reference</title>\n'
        '<meta name="viewport" content="width=device-width, initial-scale=1">\n'
        # Space the list, so that neighbouring links are separate targets (WCAG 2.2, target size).
        "<style>li { line-height: 2 }</style></head>\n"
        "<body><main><h1>API reference</h1>\n"
        "<p>Rustdoc for the workspace crates, and the Python plugin SDK.</p>\n"
        f"<ul>\n{chr(10).join(items)}\n</ul></main></body>\n"
        "</html>\n"
    )


def check_api_unlinked(dist: Path) -> None:
    """Refuse a linked ``api`` directory or ``api/index.html``: a write would leave ``dist``."""
    for path in (dist / "api", dist / "api" / "index.html"):
        if path.is_symlink():
            raise SystemExit(f"{path} is a link; the API index is written only inside {dist}")


_NO_HARD_LINK = frozenset({errno.EXDEV, errno.EPERM, errno.ENOTSUP, errno.EMLINK})


def staging_files(api: Path) -> list[str]:
    """Names of staging files left in ``api``; none may ship."""
    return sorted(p.name for p in api.iterdir() if p.name.endswith(".tmp"))


def _stage(api: Path, page: str) -> Path:
    """Write ``page`` to a new hidden file inside ``api``, so it shares ``api``'s mount."""
    flags = os.O_CREAT | os.O_EXCL | os.O_WRONLY | os.O_NOFOLLOW
    staged = api / f".index.html.{os.getpid()}.{secrets.token_hex(8)}.tmp"
    fd = os.open(staged, flags, 0o644)
    try:
        with os.fdopen(fd, "w") as out:
            out.write(page)
            out.flush()
            os.fsync(out.fileno())
    except BaseException:
        staged.unlink(missing_ok=True)
        raise
    return staged


def publish_api_index(dist: Path, page: str) -> None:
    """Write ``api/index.html`` whole or not at all, and never replace an existing page.

    The page goes to a hidden file inside ``api`` itself, created by this call alone, so
    the file is on the same mount as its destination by construction. A hard link
    publishes it without replacing a page that appeared meanwhile. A rename cannot do
    that atomically, so a filesystem without hard links fails the build here, before the
    old tree is touched. The staging file is removed on every path, so it never ships.
    """
    api = dist / "api"
    staged = _stage(api, page)
    try:
        try:
            os.link(staged, api / "index.html")
        except FileExistsError:
            pass
        except OSError as err:
            if err.errno not in _NO_HARD_LINK:
                raise
            raise SystemExit(
                f"{api} does not support hard links ({err.strerror}); the API index is "
                "published by link so it never replaces a page written meanwhile. "
                "Build on a filesystem with hard links."
            ) from err
    finally:
        staged.unlink(missing_ok=True)


def ensure_api_index(dist: Path) -> None:
    """Give ``api`` an index when it has none, and refuse a staging file before and after."""
    api = dist / "api"
    if not api.is_dir():
        return
    if left := staging_files(api):
        raise SystemExit(f"{api} holds staging files {left}; remove them before finishing")
    page = None if (api / "index.html").exists() else api_index(api)
    if page is not None:
        publish_api_index(dist, page)
    if left := staging_files(api):
        raise SystemExit(f"{api} holds staging files {left} after publication")


def finish(dist: Path, site: Site) -> dict[str, Entry]:
    """Write ``CNAME``, the API index, docs.rs links and the legacy tree; return the legacy plan.

    The new index is staged and published before the old-base tree is deleted, so a
    failed publication leaves the old URLs in place.
    """
    check_api_unlinked(dist)
    legacy = legacy_dir(dist, site)
    ensure_api_index(dist)
    dependency_links.repoint(dist / "api")
    if legacy is not None and legacy.exists():
        shutil.rmtree(legacy)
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
