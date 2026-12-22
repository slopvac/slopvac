"""The Pages artifact: CNAME, the old-base copies and redirects, and the post-deploy probe."""

from __future__ import annotations

import json
import sys
from html.parser import HTMLParser
from pathlib import Path
from urllib.parse import urlsplit

import pytest
from referencing import Registry, Resource
from referencing.jsonschema import DRAFT202012

ROOT = Path(__file__).resolve().parents[2]
sys.path.insert(0, str(ROOT / "scripts" / "docs"))

import build_site
import pages_artifact
import probe_site
from pages_artifact import Copy, Redirect

SITE = build_site.load_site()
SCHEMAS = ROOT / "schemas" / "v3"


class _Head(HTMLParser):
    """The refresh target and the canonical link of a page."""

    def __init__(self) -> None:
        super().__init__()
        self.refresh: str | None = None
        self.canonical: str | None = None

    def handle_starttag(self, tag: str, attrs: list[tuple[str, str | None]]) -> None:
        a = dict(attrs)
        if tag == "meta" and a.get("http-equiv") == "refresh":
            self.refresh = (a.get("content") or "").split("url=", 1)[1]
        if tag == "link" and a.get("rel") == "canonical":
            self.canonical = a.get("href")


def _head(text: str) -> _Head:
    head = _Head()
    head.feed(text)
    return head


@pytest.fixture
def dist(tmp_path: Path) -> Path:
    """A small built site at the root base, with a stale old-base tree to replace."""
    files = {
        "index.html": "<html>home</html>",
        "404.html": "<html>missing</html>",
        "v3/rules/ai-residue/chat-leakage/index.html": "<html>rule</html>",
        "api/slopvac/index.html": "<html>api</html>",
        "api/slopvac/struct.Thing.html": "<html>thing</html>",
        "_astro/site.css": "body{}",
        "llms.txt": "# slopvac\n",
        "llms-full.txt": "# slopvac full\n",
        "slopvac/stale.html": "old",
    }
    for path, text in files.items():
        (tmp_path / path).parent.mkdir(parents=True, exist_ok=True)
        (tmp_path / path).write_text(text)
    for name in ("common.schema.json", "config.schema.json"):
        (tmp_path / "schemas/v3").mkdir(parents=True, exist_ok=True)
        (tmp_path / "schemas/v3" / name).write_bytes((SCHEMAS / name).read_bytes())
    return tmp_path


def test_the_site_is_served_at_the_root_of_its_own_domain() -> None:
    assert urlsplit(SITE.url).path == "/"
    assert SITE.schema_base == f"{SITE.url}schemas/v3/"
    assert SITE.legacy_base == "/slopvac/"


def test_the_artifact_carries_cname_for_the_site_host(dist: Path) -> None:
    pages_artifact.finish(dist, SITE)
    assert (dist / "CNAME").read_text().strip() == urlsplit(SITE.url).hostname == "slopvac.dev"


def test_the_old_base_copies_schemas_and_llms_and_redirects_pages(dist: Path) -> None:
    plan = pages_artifact.legacy_plan(pages_artifact.files_below(dist), SITE)
    assert plan == {
        "slopvac/api/slopvac/index.html": Redirect(f"{SITE.url}api/slopvac/"),
        "slopvac/api/slopvac/struct.Thing.html": Redirect(
            f"{SITE.url}api/slopvac/struct.Thing.html"
        ),
        "slopvac/index.html": Redirect(SITE.url),
        "slopvac/llms-full.txt": Copy("llms-full.txt"),
        "slopvac/llms.txt": Copy("llms.txt"),
        "slopvac/schemas/v3/common.schema.json": Copy("schemas/v3/common.schema.json"),
        "slopvac/schemas/v3/config.schema.json": Copy("schemas/v3/config.schema.json"),
        "slopvac/v3/rules/ai-residue/chat-leakage/index.html": Redirect(
            f"{SITE.url}v3/rules/ai-residue/chat-leakage/"
        ),
    }


def test_old_schema_urls_serve_identical_bytes_and_old_pages_redirect(dist: Path) -> None:
    plan = pages_artifact.finish(dist, SITE)
    assert not (dist / "slopvac/stale.html").exists()
    for path, entry in plan.items():
        written = dist / path
        if isinstance(entry, Copy):
            assert written.read_bytes() == (dist / entry.source).read_bytes(), path
        else:
            head = _head(written.read_text())
            assert head.refresh == head.canonical == entry.target, path


def test_a_site_without_a_legacy_url_gets_no_old_base_tree(dist: Path) -> None:
    site = build_site.Site(url=SITE.url, api_version="v3", schema_base=SITE.schema_base)
    assert pages_artifact.legacy_plan(pages_artifact.files_below(dist), site) == {}


def _refs(node: object) -> list[str]:
    if isinstance(node, dict):
        found = [node["$ref"]] if isinstance(node.get("$ref"), str) else []
        return found + [r for value in node.values() for r in _refs(value)]
    if isinstance(node, list):
        return [r for value in node for r in _refs(value)]
    return []


def test_every_ref_resolves_offline_against_the_published_bytes() -> None:
    """Each `$ref` of each published schema resolves within the published set alone."""
    published = {
        path: json.loads(text)
        for path, text in build_site.generate_schemas(SITE).items()
        if path.endswith(".schema.json")
    }
    assert published
    registry = Registry().with_resources(
        (schema["$id"], Resource.from_contents(schema, default_specification=DRAFT202012))
        for schema in published.values()
    ).crawl()
    count = 0
    for schema in published.values():
        assert schema["$id"].startswith(SITE.schema_base)
        resolver = registry.resolver(base_uri=schema["$id"])
        for ref in _refs(schema):
            resolver.lookup(ref)
            count += 1
    assert count


def _config() -> dict:
    return {
        "site_url": "https://docs.test/",
        "api_version": "v3",
        "schema_base": "https://docs.test/schemas/v3/",
        "legacy_url": "https://old.test/docs/",
    }


def test_the_probe_covers_home_rule_llms_and_a_schema_at_both_addresses() -> None:
    want = "https://docs.test/schemas/v3/common.schema.json"
    assert probe_site.checks(_config()) == [
        probe_site.Check("https://docs.test/"),
        probe_site.Check("https://docs.test/v3/rules/ai-residue/chat-leakage/"),
        probe_site.Check("https://docs.test/llms.txt"),
        probe_site.Check(want, want),
        probe_site.Check("https://old.test/docs/schemas/v3/common.schema.json", want),
    ]


def test_the_probe_reports_a_bad_status_and_a_wrong_id() -> None:
    want = "https://docs.test/schemas/v3/common.schema.json"
    bodies = {
        "https://docs.test/": probe_site.Response(200, b"<html>"),
        "https://docs.test/v3/rules/ai-residue/chat-leakage/": probe_site.Response(404, b""),
        "https://docs.test/llms.txt": probe_site.Response(200, b"# slopvac"),
        want: probe_site.Response(200, json.dumps({"$id": want}).encode()),
        "https://old.test/docs/schemas/v3/common.schema.json": probe_site.Response(
            200, json.dumps({"$id": "https://old.test/x"}).encode()
        ),
    }
    problems = probe_site.probe(probe_site.checks(_config()), bodies.__getitem__)
    assert problems == [
        probe_site.Problem("https://docs.test/v3/rules/ai-residue/chat-leakage/", 404),
        probe_site.Problem(
            "https://old.test/docs/schemas/v3/common.schema.json", 200, "https://old.test/x"
        ),
    ]
