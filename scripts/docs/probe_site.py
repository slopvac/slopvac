"""Probe the deployed docs site: the home page, a rule page, llms.txt, every schema, and the old address.

    python3 scripts/docs/probe_site.py              # probe site_url from docs/site.toml
    python3 scripts/docs/probe_site.py --attempts 1

Each URL must answer 200 after redirects. Every schema of the checkout under
``schemas/<api_version>/`` must parse as JSON at the new address and carry the
``$id`` that ``schema_base`` gives. With ``legacy_url`` set, every schema at the old
GitHub Pages address must answer with the same bytes as its copy at the new
address, and an old rule page must redirect to the same page under ``site_url``.

A failed round is retried, because a fresh Pages deploy and the CDN in front of it
take a few minutes to serve the new files. Each round logs every URL that failed and
why. The run stops at ``--deadline`` seconds, below the timeout of the workflow job,
and no fetch waits past it. Exit 0 when every check passes, 1 otherwise. Uses only
the standard library, so it runs without the project environment.
"""

from __future__ import annotations

import argparse
import http.client
import json
import sys
import threading
import time
import tomllib
import urllib.error
import urllib.parse
import urllib.request
from collections.abc import Callable, Sequence
from dataclasses import dataclass
from html.parser import HTMLParser
from pathlib import Path

SITE_CONFIG = Path(__file__).resolve().parents[2] / "docs" / "site.toml"
RULE_PAGE = "rules/ai-residue/chat-leakage/"
FETCH_TIMEOUT = 30.0  # seconds one request may take
# Seconds the whole run may take. The probe job in docs-deploy.yml has a ten-minute
# timeout; a test keeps this value and one fetch below it.
DEFAULT_DEADLINE = 480.0
DEADLINE_PASSED = "not checked: the probe deadline passed"
FETCH_TIMED_OUT = "timed out: the response did not finish within the fetch time"


@dataclass(frozen=True)
class Check:
    url: str
    want_id: str | None = None  # the `$id` the body must carry, for a schema
    same_as: str | None = None  # a URL whose body this one must equal byte for byte
    redirect_to: str | None = None  # where the page must send the reader, for an old page


@dataclass(frozen=True)
class Response:
    status: int
    body: bytes
    error: str | None = None  # the transport error, when no HTTP status arrived
    url: str = ""  # the address the body came from, after redirects; empty when unknown


@dataclass(frozen=True)
class Problem:
    url: str
    status: int
    got_id: str | None = None  # the `$id` a schema carried, when it was the wrong one
    differs_from: str | None = None  # the URL whose bytes this body does not equal
    moved_to: str | None = None  # where a page redirected, when it was the wrong place
    error: str | None = None  # a transport error, or why the URL was not checked

    def __str__(self) -> str:
        if self.error is not None:
            return f"{self.url}: {self.error}"
        if self.status != 200:
            return f"{self.url}: status {self.status}"
        if self.differs_from is not None:
            return f"{self.url}: bytes differ from {self.differs_from}"
        if self.moved_to is not None:
            return f"{self.url}: redirects to {self.moved_to or 'nowhere'!r}"
        return f"{self.url}: $id is {self.got_id!r}"


Fetch = Callable[[str, float], Response]


def schema_names(root: Path, api_version: str) -> list[str]:
    """The schema files of the checkout at ``root``, which the site publishes byte for byte."""
    return sorted(p.name for p in (root / "schemas" / api_version).glob("*.schema.json"))


def checks(config: dict, schemas: Sequence[str]) -> list[Check]:
    site = config["site_url"]
    api = config["api_version"]
    base = config["schema_base"]
    rule = f"{site}{api}/{RULE_PAGE}"
    out = [Check(site), Check(rule), Check(f"{site}llms.txt")]
    out += [Check(f"{site}schemas/{api}/{name}", base + name) for name in schemas]
    legacy = config.get("legacy_url")
    if legacy:
        out += [
            Check(
                f"{legacy}schemas/{api}/{name}",
                base + name,
                same_as=f"{site}schemas/{api}/{name}",
            )
            for name in schemas
        ]
        out.append(Check(f"{legacy}{api}/{RULE_PAGE}", redirect_to=rule))
    return out


class _Refresh(HTMLParser):
    """The target of a page's ``<meta http-equiv="refresh">``."""

    def __init__(self) -> None:
        super().__init__()
        self.target = ""

    def handle_starttag(self, tag: str, attrs: list[tuple[str, str | None]]) -> None:
        a = dict(attrs)
        if tag == "meta" and (a.get("http-equiv") or "").lower() == "refresh":
            _, _, url = (a.get("content") or "").partition("url=")
            self.target = url.strip()


def refresh_target(body: bytes) -> str:
    parser = _Refresh()
    parser.feed(body.decode("utf-8", "replace"))
    return parser.target


def _same_page(url: str, expected: str) -> bool:
    """Whether ``url`` is ``expected`` in host, path and query; the scheme is ignored.

    GitHub Pages redirects a legacy address to the custom domain over http, and the
    CDN upgrades the connection, so the scheme is not the site's to promise.
    """
    if not url:
        return False
    a, b = urllib.parse.urlsplit(url), urllib.parse.urlsplit(expected)
    return (a.hostname, a.port, a.path, a.query) == (b.hostname, b.port, b.path, b.query)


def _destination(url: str) -> str:
    """``url`` without credentials, query or fragment, for a diagnostic."""
    if not url:
        return ""
    parts = urllib.parse.urlsplit(url)
    host = parts.hostname or ""
    if ":" in host:
        host = f"[{host}]"
    try:
        port = parts.port
    except ValueError:
        port = None
    netloc = host if port is None else f"{host}:{port}"
    return urllib.parse.urlunsplit((parts.scheme, netloc, parts.path, "", ""))


def problem(check: Check, response: Response, same: Response | None = None) -> Problem | None:
    """Why ``response`` fails ``check``, or None when it passes.

    ``same`` is the response for ``check.same_as``, when the check has one.
    """
    if response.error is not None:
        return Problem(check.url, response.status, error=response.error)
    if response.status != 200:
        return Problem(check.url, response.status)
    if check.redirect_to is not None:
        moved = refresh_target(response.body)
        # A refresh the page names decides; the final URL counts only without one.
        ok = moved == check.redirect_to if moved else _same_page(response.url, check.redirect_to)
        if not ok:
            return Problem(check.url, response.status, moved_to=moved or _destination(response.url))
    if check.want_id is not None:
        try:
            body = json.loads(response.body)
        except ValueError:
            body = None
        got = body.get("$id") if isinstance(body, dict) else None
        if got != check.want_id:
            return Problem(check.url, response.status, got)
    if same is not None and same.status == 200 and same.body != response.body:
        return Problem(check.url, response.status, differs_from=check.same_as)
    return None


def _fetch_once(url: str, timeout: float, end: float) -> Response:
    request = urllib.request.Request(url, headers={"User-Agent": "slopvac-docs-probe"})
    try:
        with urllib.request.urlopen(request, timeout=timeout) as reply:
            chunks: list[bytes] = []
            while chunk := reply.read1(65536):
                if time.monotonic() >= end:
                    return Response(0, b"", error=FETCH_TIMED_OUT)
                chunks.append(chunk)
            if reply.length:  # a declared Content-Length the body fell short of
                raise http.client.IncompleteRead(b"".join(chunks), reply.length)
            return Response(reply.status, b"".join(chunks), url=reply.geturl())
    except urllib.error.HTTPError as error:
        return Response(error.code, b"")
    except (urllib.error.URLError, OSError, http.client.HTTPException) as error:
        return Response(0, b"", error=str(error) or type(error).__name__)


def fetch(url: str, timeout: float) -> Response:
    """GET ``url``; give up ``timeout`` seconds after the call, however the bytes arrive.

    A socket timeout bounds each wait, not the whole response, so the request runs in
    a daemon thread and the call returns at the deadline. A transport error or a body
    shorter than its ``Content-Length`` is a failure with ``error`` set, which the
    next round retries.
    """
    end = time.monotonic() + timeout
    result: list[Response] = []
    worker = threading.Thread(
        target=lambda: result.append(_fetch_once(url, timeout, end)), daemon=True
    )
    worker.start()
    worker.join(timeout)
    return result[0] if result else Response(0, b"", error=FETCH_TIMED_OUT)


def probe(
    items: Sequence[Check], get: Fetch, remaining: Callable[[], float] = lambda: FETCH_TIMEOUT
) -> list[Problem]:
    """One round: every check, each URL fetched once. ``remaining`` is the time left."""
    seen: dict[str, Response] = {}
    problems: list[Problem] = []
    for check in items:
        left = remaining()
        if check.url not in seen:
            if left <= 0:
                problems.append(Problem(check.url, 0, error=DEADLINE_PASSED))
                continue
            seen[check.url] = get(check.url, min(FETCH_TIMEOUT, left))
        same = seen.get(check.same_as) if check.same_as else None
        if (found := problem(check, seen[check.url], same)) is not None:
            problems.append(found)
    return problems


def _stderr(line: str) -> None:
    print(line, file=sys.stderr, flush=True)


def run(
    items: Sequence[Check],
    get: Fetch,
    *,
    attempts: int,
    wait: float,
    deadline: float,
    clock: Callable[[], float] = time.monotonic,
    sleep: Callable[[float], None] = time.sleep,
    log: Callable[[str], None] = _stderr,
) -> list[Problem]:
    """Probe up to ``attempts`` rounds within ``deadline`` seconds; return the last problems."""
    end = clock() + deadline

    def remaining() -> float:
        return end - clock()

    problems: list[Problem] = []
    for attempt in range(1, attempts + 1):
        problems = probe(items, get, remaining)
        if not problems:
            return []
        for found in problems:
            log(f"docs probe: attempt {attempt}/{attempts}: {found}")
        if attempt == attempts or remaining() <= wait:
            break
        sleep(wait)
    return problems


def main(argv: Sequence[str] | None = None) -> int:
    parser = argparse.ArgumentParser(description=(__doc__ or "").splitlines()[0])
    parser.add_argument("--config", type=Path, default=SITE_CONFIG)
    parser.add_argument("--attempts", type=int, default=10)
    parser.add_argument("--wait", type=float, default=30.0, help="seconds between attempts")
    parser.add_argument(
        "--deadline", type=float, default=DEFAULT_DEADLINE, help="seconds the whole run may take"
    )
    args = parser.parse_args(argv)
    config = tomllib.loads(args.config.read_text())
    names = schema_names(args.config.resolve().parents[1], config["api_version"])
    if not names:
        print("docs probe: the checkout has no schemas to compare", file=sys.stderr)
        return 1
    items = checks(config, names)
    problems = run(items, fetch, attempts=args.attempts, wait=args.wait, deadline=args.deadline)
    if problems:
        print(f"docs probe: {len(problems)} of {len(items)} checks failed", file=sys.stderr)
        return 1
    print(f"docs probe: {len(items)} checks passed")
    return 0


if __name__ == "__main__":
    raise SystemExit(main())
