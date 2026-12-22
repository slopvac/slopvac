"""Probe the deployed docs site: the home page, a rule page, llms.txt and a schema.

    python3 scripts/docs/probe_site.py              # probe site_url from docs/site.toml
    python3 scripts/docs/probe_site.py --attempts 1

Each URL must answer 200 after redirects. The schema must parse as JSON and carry
the ``$id`` that ``schema_base`` gives. With ``legacy_url`` set, the schema at the
old GitHub Pages address must answer with the same ``$id``. A failed round is
retried, because a fresh Pages deploy and the CDN in front of it take a few
minutes to serve the new files. Exit 0 when every check passes, 1 otherwise.
Uses only the standard library, so it runs without the project environment.
"""

from __future__ import annotations

import argparse
import json
import sys
import time
import tomllib
import urllib.error
import urllib.request
from collections.abc import Callable, Sequence
from dataclasses import dataclass
from pathlib import Path

SITE_CONFIG = Path(__file__).resolve().parents[2] / "docs" / "site.toml"
RULE_PAGE = "rules/ai-residue/chat-leakage/"
SCHEMA = "common.schema.json"


@dataclass(frozen=True)
class Check:
    url: str
    want_id: str | None = None  # the `$id` the body must carry, for a schema


@dataclass(frozen=True)
class Response:
    status: int
    body: bytes


@dataclass(frozen=True)
class Problem:
    url: str
    status: int
    got_id: str | None = None  # the `$id` a schema carried, when it was the wrong one

    def __str__(self) -> str:
        if self.status != 200:
            return f"{self.url}: status {self.status}"
        return f"{self.url}: $id is {self.got_id!r}"


Fetch = Callable[[str], Response]


def checks(config: dict) -> list[Check]:
    site = config["site_url"]
    api = config["api_version"]
    want = config["schema_base"] + SCHEMA
    out = [
        Check(site),
        Check(f"{site}{api}/{RULE_PAGE}"),
        Check(f"{site}llms.txt"),
        Check(f"{site}schemas/{api}/{SCHEMA}", want),
    ]
    legacy = config.get("legacy_url")
    if legacy:
        out.append(Check(f"{legacy}schemas/{api}/{SCHEMA}", want))
    return out


def problem(check: Check, response: Response) -> Problem | None:
    """Why ``response`` fails ``check``, or None when it passes."""
    if response.status != 200:
        return Problem(check.url, response.status)
    if check.want_id is None:
        return None
    try:
        body = json.loads(response.body)
    except ValueError:
        body = None
    got = body.get("$id") if isinstance(body, dict) else None
    if got != check.want_id:
        return Problem(check.url, response.status, got)
    return None


def fetch(url: str) -> Response:
    request = urllib.request.Request(url, headers={"User-Agent": "slopvac-docs-probe"})
    try:
        with urllib.request.urlopen(request, timeout=30) as reply:
            return Response(reply.status, reply.read())
    except urllib.error.HTTPError as error:
        return Response(error.code, b"")
    except (urllib.error.URLError, TimeoutError) as error:
        return Response(0, str(error).encode())


def probe(items: Sequence[Check], get: Fetch) -> list[Problem]:
    return [p for c in items if (p := problem(c, get(c.url))) is not None]


def main(argv: Sequence[str] | None = None) -> int:
    parser = argparse.ArgumentParser(description=(__doc__ or "").splitlines()[0])
    parser.add_argument("--config", type=Path, default=SITE_CONFIG)
    parser.add_argument("--attempts", type=int, default=10)
    parser.add_argument("--wait", type=float, default=30.0, help="seconds between attempts")
    args = parser.parse_args(argv)
    items = checks(tomllib.loads(args.config.read_text()))
    problems: list[Problem] = []
    for attempt in range(1, args.attempts + 1):
        problems = probe(items, fetch)
        if not problems:
            print(f"docs probe: {len(items)} URLs passed (attempt {attempt})")
            return 0
        if attempt < args.attempts:
            time.sleep(args.wait)
    for found in problems:
        print(f"docs probe: {found}", file=sys.stderr)
    return 1


if __name__ == "__main__":
    raise SystemExit(main())
