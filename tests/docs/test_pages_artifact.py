"""The Pages artifact: CNAME, the old-base copies and redirects, and the post-deploy probe."""

from __future__ import annotations

import errno
import json
import os
import shutil
import signal
import subprocess
import sys
import threading
import time
from collections.abc import Iterator
from html.parser import HTMLParser
from http.server import BaseHTTPRequestHandler, ThreadingHTTPServer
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

SITE = build_site.load_site()
SCHEMAS = ROOT / "schemas" / "v3"
# The built files of the `dist` fixture other than the schemas, by path below the root.
TEXTS = {
    "index.html": "<html>home</html>",
    "404.html": "<html>missing</html>",
    "v3/rules/ai-residue/chat-leakage/index.html": "<html>rule</html>",
    "api/slopvac/index.html": "<html>api</html>",
    "api/slopvac/struct.Thing.html": "<html>thing</html>",
    "_astro/site.css": "body{}",
    "llms.txt": "# slopvac\n",
    "llms-full.txt": "# slopvac full\n",
}
SCHEMA_NAMES = ("common.schema.json", "config.schema.json")


class _Head(HTMLParser):
    """The refresh target, the canonical link and the inline script of a page."""

    def __init__(self) -> None:
        super().__init__()
        self.refresh: str | None = None
        self.canonical: str | None = None
        self.script = ""
        self._in_script = False

    def handle_starttag(self, tag: str, attrs: list[tuple[str, str | None]]) -> None:
        a = dict(attrs)
        if tag == "meta" and a.get("http-equiv") == "refresh":
            self.refresh = (a.get("content") or "").split("url=", 1)[1]
        if tag == "link" and a.get("rel") == "canonical":
            self.canonical = a.get("href")
        self._in_script = tag == "script"

    def handle_endtag(self, tag: str) -> None:
        self._in_script = False

    def handle_data(self, data: str) -> None:
        if self._in_script:
            self.script += data


def _head(text: str) -> _Head:
    head = _Head()
    head.feed(text)
    return head


def _write_site(root: Path) -> Path:
    for path, text in TEXTS.items():
        (root / path).parent.mkdir(parents=True, exist_ok=True)
        (root / path).write_text(text)
    (root / "schemas/v3").mkdir(parents=True, exist_ok=True)
    for name in SCHEMA_NAMES:
        (root / "schemas/v3" / name).write_bytes((SCHEMAS / name).read_bytes())
    return root


@pytest.fixture
def dist(tmp_path: Path) -> Path:
    """A small built site at the root base, with a stale old-base tree to replace."""
    root = _write_site(tmp_path)
    (root / "slopvac/stale.html").parent.mkdir(parents=True)
    (root / "slopvac/stale.html").write_text("old")
    return root


def _files(root: Path) -> set[str]:
    return {p.relative_to(root).as_posix() for p in root.rglob("*") if p.is_file()}


def test_the_artifact_carries_cname_for_the_site_host(dist: Path) -> None:
    pages_artifact.finish(dist, SITE)
    assert (dist / "CNAME").read_text().strip() == urlsplit(SITE.url).hostname == "slopvac.dev"


class _Links(HTMLParser):
    def __init__(self) -> None:
        super().__init__()
        self.hrefs: list[str] = []

    def handle_starttag(self, tag: str, attrs: list[tuple[str, str | None]]) -> None:
        if tag == "a":
            self.hrefs.append(dict(attrs).get("href") or "")


def test_the_api_directory_has_an_index_that_links_each_crate(dist: Path) -> None:
    (dist / "api/python").mkdir()
    (dist / "api/python/index.html").write_text("<html>py</html>")
    (dist / "api/static.files").mkdir()
    (dist / "api/static.files/index.html").write_text("x")
    pages_artifact.finish(dist, SITE)
    links = _Links()
    links.feed((dist / "api/index.html").read_text())
    assert links.hrefs == ["slopvac/", "python/"]


def test_an_api_index_from_rustdoc_is_kept(dist: Path) -> None:
    (dist / "api/index.html").write_text("<html>mine</html>")
    pages_artifact.finish(dist, SITE)
    assert (dist / "api/index.html").read_text() == "<html>mine</html>"


def test_a_linked_api_directory_is_refused_before_anything_changes(tmp_path: Path) -> None:
    dist = _write_site(tmp_path / "dist")
    outside = tmp_path / "outside"
    (outside / "slopvac").mkdir(parents=True)
    (outside / "slopvac/index.html").write_text("<html>crate</html>")
    shutil.rmtree(dist / "api")
    (dist / "api").symlink_to(outside, target_is_directory=True)
    before = _files(tmp_path)
    with pytest.raises(SystemExit, match="link"):
        pages_artifact.finish(dist, SITE)
    assert _files(tmp_path) == before
    assert not (dist / "CNAME").exists()


def test_a_dangling_api_index_link_is_refused_and_its_target_is_not_created(
    tmp_path: Path,
) -> None:
    dist = _write_site(tmp_path / "dist")
    (dist / "api/index.html").symlink_to(tmp_path / "outside.html")
    with pytest.raises(SystemExit, match="link"):
        pages_artifact.finish(dist, SITE)
    assert not (tmp_path / "outside.html").exists()
    assert not (dist / "CNAME").exists()


def _index_links(dist: Path) -> list[str]:
    links = _Links()
    links.feed((dist / "api/index.html").read_text())
    return links.hrefs


def test_an_interrupted_api_index_publication_leaves_nothing_and_a_retry_completes(
    dist: Path, monkeypatch: pytest.MonkeyPatch
) -> None:
    def interrupted(src: object, dst: object) -> None:
        raise KeyboardInterrupt

    with monkeypatch.context() as patch:
        patch.setattr(pages_artifact.os, "link", interrupted)
        with pytest.raises(KeyboardInterrupt):
            pages_artifact.finish(dist, SITE)
    assert sorted(p.name for p in (dist / "api").iterdir()) == ["slopvac"]
    pages_artifact.finish(dist, SITE)
    assert _index_links(dist) == ["slopvac/"]


def test_two_publishers_that_interleave_leave_a_complete_index(
    dist: Path, monkeypatch: pytest.MonkeyPatch
) -> None:
    link = os.link
    rival = "<html>rival page, complete</html>"
    nested: list[bool] = []

    def interleaved(src: str | os.PathLike[str], dst: str | os.PathLike[str]) -> None:
        if not nested:
            nested.append(True)
            # A second publisher runs from staging to publication before the first links.
            pages_artifact.publish_api_index(dist, rival)
        link(src, dst)

    monkeypatch.setattr(pages_artifact.os, "link", interleaved)
    pages_artifact.publish_api_index(dist, "<html>first page, complete</html>")
    assert (dist / "api/index.html").read_text() == rival
    assert sorted(p.name for p in (dist / "api").iterdir()) == ["index.html", "slopvac"]


KILL_AFTER_LINK = """
import os, signal, sys
from pathlib import Path
sys.path.insert(0, sys.argv[2])
import pages_artifact

link = os.link

def link_then_die(src, dst):
    link(src, dst)
    os.kill(os.getpid(), signal.SIGKILL)

os.link = link_then_die
pages_artifact.finish(Path(sys.argv[1]), pages_artifact.load_site())
"""


def test_a_run_killed_right_after_the_link_is_refused_until_its_staging_file_is_removed(
    dist: Path,
) -> None:
    script = ROOT / "scripts" / "docs"
    done = subprocess.run(
        [sys.executable, "-c", KILL_AFTER_LINK, str(dist), str(script)], check=False
    )
    assert done.returncode == -signal.SIGKILL
    written = (dist / "api/index.html").read_bytes()
    left = [p for p in (dist / "api").iterdir() if p.name.endswith(".tmp")]
    assert len(left) == 1
    with pytest.raises(SystemExit, match="staging"):
        pages_artifact.finish(dist, SITE)
    assert not (dist / "CNAME").exists()
    left[0].unlink()
    pages_artifact.finish(dist, SITE)
    assert (dist / "api/index.html").read_bytes() == written
    assert _index_links(dist) == ["slopvac/"]
    assert sorted(p for p in _files(dist) if p.startswith("api/")) == [
        "api/index.html",
        "api/slopvac/index.html",
        "api/slopvac/struct.Thing.html",
    ]


def _populate_legacy(dist: Path) -> None:
    (dist / "slopvac/old.html").write_text("old page")


@pytest.mark.parametrize("code", [errno.EXDEV, errno.EPERM])
def test_a_filesystem_without_hard_links_fails_before_the_old_tree_is_touched(
    dist: Path, monkeypatch: pytest.MonkeyPatch, code: int
) -> None:
    _populate_legacy(dist)
    before = _files(dist)

    def no_link(src: object, dst: object) -> None:
        raise OSError(code, os.strerror(code))

    monkeypatch.setattr(pages_artifact.os, "link", no_link)
    with pytest.raises(SystemExit, match="hard links"):
        pages_artifact.finish(dist, SITE)
    assert _files(dist) == before
    assert (dist / "slopvac/old.html").read_text() == "old page"
    assert not (dist / "CNAME").exists()


def test_a_link_failure_for_another_reason_leaves_the_old_tree_and_no_staging_file(
    dist: Path, monkeypatch: pytest.MonkeyPatch
) -> None:
    _populate_legacy(dist)
    before = _files(dist)

    def broken(src: object, dst: object) -> None:
        raise OSError(errno.EIO, "I/O error")

    monkeypatch.setattr(pages_artifact.os, "link", broken)
    with pytest.raises(OSError, match="I/O"):
        pages_artifact.finish(dist, SITE)
    assert _files(dist) == before
    assert not (dist / "CNAME").exists()


def test_the_link_never_overwrites_an_index_created_after_staging(
    dist: Path, monkeypatch: pytest.MonkeyPatch
) -> None:
    link = os.link

    def rival_first(src: str | os.PathLike[str], dst: str | os.PathLike[str]) -> None:
        Path(dst).write_text("rival")
        link(src, dst)

    monkeypatch.setattr(pages_artifact.os, "link", rival_first)
    pages_artifact.publish_api_index(dist, "<html>mine</html>")
    assert (dist / "api/index.html").read_text() == "rival"
    assert not [p for p in _files(dist) if p.endswith(".tmp")]


def test_the_old_base_serves_identical_bytes_and_redirects_pages(dist: Path) -> None:
    pages_artifact.finish(dist, SITE)
    copies = {
        "slopvac/llms.txt": TEXTS["llms.txt"].encode(),
        "slopvac/llms-full.txt": TEXTS["llms-full.txt"].encode(),
        **{f"slopvac/schemas/v3/{n}": (SCHEMAS / n).read_bytes() for n in SCHEMA_NAMES},
    }
    redirects = {
        "slopvac/index.html": "https://slopvac.dev/",
        "slopvac/api/index.html": "https://slopvac.dev/api/",
        "slopvac/api/slopvac/index.html": "https://slopvac.dev/api/slopvac/",
        "slopvac/api/slopvac/struct.Thing.html": "https://slopvac.dev/api/slopvac/struct.Thing.html",
        "slopvac/v3/rules/ai-residue/chat-leakage/index.html": (
            "https://slopvac.dev/v3/rules/ai-residue/chat-leakage/"
        ),
    }
    # The stale page is gone; the CSS and the 404 page are not carried over.
    assert {p for p in _files(dist) if p.startswith("slopvac/")} == set(copies) | set(redirects)
    for path, body in copies.items():
        assert (dist / path).read_bytes() == body, path
    for path, target in redirects.items():
        head = _head((dist / path).read_text())
        assert head.refresh == head.canonical == target, path


def test_a_site_without_a_legacy_url_gets_cname_and_the_api_index(dist: Path) -> None:
    site = build_site.Site(url=SITE.url, api_version="v3", schema_base=SITE.schema_base)
    before = {p: (dist / p).read_bytes() for p in _files(dist)}
    pages_artifact.finish(dist, site)
    after = {p: (dist / p).read_bytes() for p in _files(dist)}
    assert set(after) - set(before) == {"CNAME", "api/index.html"}
    assert after["CNAME"] == b"slopvac.dev\n"
    links = _Links()
    links.feed(after["api/index.html"].decode())
    assert links.hrefs == ["slopvac/"]
    assert {p: after[p] for p in before} == before


@pytest.mark.parametrize("base", ["/../outside/", "/a/../../outside/", "/./", "/a/../"])
def test_a_legacy_base_with_dot_segments_deletes_nothing(tmp_path: Path, base: str) -> None:
    dist = _write_site(tmp_path / "dist")
    (tmp_path / "outside").mkdir()
    (tmp_path / "outside/keep.txt").write_text("keep")
    before = _files(tmp_path)
    site = build_site.Site(
        url=SITE.url, api_version="v3", schema_base=SITE.schema_base, legacy_base=base
    )
    with pytest.raises(SystemExit, match="legacy"):
        pages_artifact.finish(dist, site)
    assert _files(tmp_path) == before


@pytest.mark.parametrize(
    ("link", "points_to", "base"),
    [
        ("old", "../outside", "/old/"),
        ("slopvac", "v3", "/slopvac/"),
        ("a", "v3", "/a/rules/"),
    ],
    ids=["leaves-the-artifact", "aliases-the-canonical-tree", "aliases-a-parent"],
)
def test_a_legacy_base_through_a_link_writes_and_deletes_nothing(
    tmp_path: Path, link: str, points_to: str, base: str
) -> None:
    dist = _write_site(tmp_path / "dist")
    (tmp_path / "outside").mkdir()
    (tmp_path / "outside/keep.txt").write_text("keep")
    (dist / link).symlink_to(points_to, target_is_directory=True)
    before = {p: (tmp_path / p).read_bytes() for p in _files(tmp_path)}
    site = build_site.Site(
        url=SITE.url, api_version="v3", schema_base=SITE.schema_base, legacy_base=base
    )
    with pytest.raises(SystemExit, match="legacy"):
        pages_artifact.finish(dist, site)
    assert {p: (tmp_path / p).read_bytes() for p in _files(tmp_path)} == before


@pytest.mark.parametrize(
    "legacy_url", ["https://old.test/../x/", "https://old.test/a/./", "https://old.test/a//b/"]
)
def test_the_config_rejects_a_legacy_url_with_dot_or_empty_segments(
    tmp_path: Path, legacy_url: str
) -> None:
    config = tmp_path / "site.toml"
    config.write_text(
        'site_url = "https://docs.test/"\napi_version = "v3"\n'
        'schema_base = "https://docs.test/schemas/v3/"\n'
        f'legacy_url = "{legacy_url}"\n'
    )
    with pytest.raises(SystemExit, match="legacy_url"):
        build_site.load_site(config)


needs_node = pytest.mark.skipif(
    shutil.which("node") is None and not os.environ.get("SLOPVAC_REQUIRE_NODE"),
    reason="node is not on PATH (CI sets SLOPVAC_REQUIRE_NODE)",
)
# Runs a redirect page's inline script against a stub `location` and prints where it went.
_NODE_SCRIPT = """
const page = require("fs").readFileSync(0, "utf8");
const script = page.match(/<script>([\\s\\S]*?)<\\/script>/)[1];
const location = {hash: process.argv[1], replace(url) { process.stdout.write(url); }};
new Function("location", script)(location);
"""


def _followed(page: str, hash_: str) -> str:
    node = shutil.which("node")
    assert node is not None, "node is not on PATH and SLOPVAC_REQUIRE_NODE is set"
    done = subprocess.run(
        [node, "-e", _NODE_SCRIPT, hash_],
        input=page,
        capture_output=True,
        text=True,
        check=True,
        timeout=60,
    )
    return done.stdout


@needs_node
@pytest.mark.parametrize(
    ("hash_", "fragment"),
    [
        ("#method.run", "#method.run"),
        ("#impl-From%3CT%3E-for-Thing", "#impl-From%3CT%3E-for-Thing"),
        ("#a%22b", "#a%22b"),
        ('#x"><script>', "#x%22%3E%3Cscript%3E"),
        ("#%E0%A4%A", ""),
        ("", ""),
    ],
)
def test_an_old_deep_link_keeps_its_fragment(dist: Path, hash_: str, fragment: str) -> None:
    pages_artifact.finish(dist, SITE)
    page = (dist / "slopvac/api/slopvac/struct.Thing.html").read_text()
    target = "https://slopvac.dev/api/slopvac/struct.Thing.html"
    assert _followed(page, hash_) == target + fragment
    # Without JavaScript the meta refresh still moves the reader, without the fragment.
    assert _head(page).refresh == target


def test_the_redirect_script_cannot_be_closed_by_its_target() -> None:
    page = pages_artifact.redirect_page("https://docs.test/a</script><b>&")
    script = _head(page).script
    assert "</" not in script and "<b>" not in script
    assert "\\u003c/script\\u003e" in script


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


NAMES = ("common.schema.json", "config.schema.json")
HOME = "https://docs.test/"
RULE = "https://docs.test/v3/rules/ai-residue/chat-leakage/"
LLMS = "https://docs.test/llms.txt"
NEW = {n: f"https://docs.test/schemas/v3/{n}" for n in NAMES}
OLD = {n: f"https://old.test/docs/schemas/v3/{n}" for n in NAMES}
OLD_RULE = "https://old.test/docs/v3/rules/ai-residue/chat-leakage/"


def test_the_probe_covers_every_schema_at_both_addresses_and_an_old_page() -> None:
    assert probe_site.checks(_config(), NAMES) == [
        probe_site.Check(HOME),
        probe_site.Check(RULE),
        probe_site.Check(LLMS),
        probe_site.Check(NEW["common.schema.json"], NEW["common.schema.json"]),
        probe_site.Check(NEW["config.schema.json"], NEW["config.schema.json"]),
        probe_site.Check(
            OLD["common.schema.json"], NEW["common.schema.json"], same_as=NEW["common.schema.json"]
        ),
        probe_site.Check(
            OLD["config.schema.json"], NEW["config.schema.json"], same_as=NEW["config.schema.json"]
        ),
        probe_site.Check(OLD_RULE, redirect_to=RULE),
    ]


def test_the_probe_reads_the_schema_names_from_the_checkout() -> None:
    names = probe_site.schema_names(probe_site.SITE_CONFIG.parents[1], "v3")
    assert names == sorted(p.name for p in SCHEMAS.glob("*.schema.json"))
    assert "common.schema.json" in names


def _healthy() -> dict[str, probe_site.Response]:
    """Every URL of the probe as a correct deploy answers it."""
    bodies = {
        HOME: probe_site.Response(200, b"<html>"),
        RULE: probe_site.Response(200, b"<html>rule"),
        LLMS: probe_site.Response(200, b"# slopvac"),
        OLD_RULE: probe_site.Response(200, pages_artifact.redirect_page(RULE).encode()),
    }
    for name in NAMES:
        body = json.dumps({"$id": NEW[name], "title": name}).encode()
        bodies[NEW[name]] = probe_site.Response(200, body)
        bodies[OLD[name]] = probe_site.Response(200, body)
    return bodies


def _get(bodies: dict[str, probe_site.Response]) -> probe_site.Fetch:
    return lambda url, timeout: bodies[url]


def test_a_healthy_deploy_passes_the_probe() -> None:
    assert probe_site.probe(probe_site.checks(_config(), NAMES), _get(_healthy())) == []


def test_the_probe_reports_a_bad_status_and_a_wrong_id() -> None:
    bodies = _healthy()
    bodies[RULE] = probe_site.Response(404, b"")
    bodies[OLD["common.schema.json"]] = probe_site.Response(
        200, json.dumps({"$id": "https://old.test/x"}).encode()
    )
    problems = probe_site.probe(probe_site.checks(_config(), NAMES), _get(bodies))
    assert problems == [
        probe_site.Problem(RULE, 404),
        probe_site.Problem(OLD["common.schema.json"], 200, "https://old.test/x"),
    ]


def test_the_probe_reports_a_missing_old_schema() -> None:
    bodies = _healthy()
    bodies[OLD["config.schema.json"]] = probe_site.Response(404, b"")
    problems = probe_site.probe(probe_site.checks(_config(), NAMES), _get(bodies))
    assert problems == [probe_site.Problem(OLD["config.schema.json"], 404)]


def test_the_probe_reports_an_old_schema_whose_bytes_differ_with_the_same_id() -> None:
    bodies = _healthy()
    stale = json.dumps({"$id": NEW["config.schema.json"], "title": "stale"}).encode()
    bodies[OLD["config.schema.json"]] = probe_site.Response(200, stale)
    problems = probe_site.probe(probe_site.checks(_config(), NAMES), _get(bodies))
    assert problems == [
        probe_site.Problem(OLD["config.schema.json"], 200, differs_from=NEW["config.schema.json"])
    ]


@pytest.mark.parametrize(
    ("answer", "want"),
    [
        ((404, b""), {"status": 404}),
        ((200, pages_artifact.redirect_page(HOME).encode()), {"status": 200, "moved_to": HOME}),
        ((200, b"<html>no redirect</html>"), {"status": 200, "moved_to": ""}),
    ],
)
def test_the_probe_reports_a_broken_old_page_redirect(
    answer: tuple[int, bytes], want: dict
) -> None:
    bodies = _healthy()
    bodies[OLD_RULE] = probe_site.Response(*answer)
    problems = probe_site.probe(probe_site.checks(_config(), NAMES), _get(bodies))
    assert problems == [probe_site.Problem(OLD_RULE, **want)]


class _Clock:
    """A clock that each fetch moves forward by ``step`` seconds, and each sleep by its length."""

    def __init__(self, step: float) -> None:
        self.now = 0.0
        self.step = step
        self.timeouts: list[float] = []
        self.sleeps: list[float] = []

    def fetch(self, url: str, timeout: float) -> probe_site.Response:
        self.timeouts.append(timeout)
        # A real fetch gives up at its timeout.
        self.now += min(self.step, timeout)
        return probe_site.Response(0, b"", error="connection refused")

    def sleep(self, seconds: float) -> None:
        self.sleeps.append(seconds)
        self.now += seconds


def test_every_failed_round_logs_each_failed_url() -> None:
    clock = _Clock(step=1.0)
    lines: list[str] = []
    items = [probe_site.Check(HOME), probe_site.Check(LLMS)]
    problems = probe_site.run(
        items, clock.fetch, attempts=3, wait=5.0, deadline=1000.0,
        clock=lambda: clock.now, sleep=clock.sleep, log=lines.append,
    )
    assert problems == [
        probe_site.Problem(HOME, 0, error="connection refused"),
        probe_site.Problem(LLMS, 0, error="connection refused"),
    ]
    assert lines == [
        f"docs probe: attempt {n}/3: {url}: connection refused"
        for n in (1, 2, 3)
        for url in (HOME, LLMS)
    ]
    assert clock.sleeps == [5.0, 5.0]


def test_retries_stop_at_the_deadline() -> None:
    # Each fetch takes 20 seconds; the deadline of 100 seconds ends the run long before
    # ten rounds of three URLs and 30-second waits would.
    clock = _Clock(step=20.0)
    lines: list[str] = []
    items = [probe_site.Check(HOME), probe_site.Check(RULE), probe_site.Check(LLMS)]
    problems = probe_site.run(
        items, clock.fetch, attempts=10, wait=30.0, deadline=100.0,
        clock=lambda: clock.now, sleep=clock.sleep, log=lines.append,
    )
    assert clock.now <= 100.0
    assert all(t <= probe_site.FETCH_TIMEOUT for t in clock.timeouts)
    assert clock.sleeps == [30.0]
    # The second round's first fetch hit the deadline; the rest were not checked.
    assert problems == [
        probe_site.Problem(HOME, 0, error="connection refused"),
        probe_site.Problem(RULE, 0, error=probe_site.DEADLINE_PASSED),
        probe_site.Problem(LLMS, 0, error=probe_site.DEADLINE_PASSED),
    ]
    assert len(lines) == 6


def test_no_fetch_waits_past_the_deadline() -> None:
    clock = _Clock(step=0.0)
    clock.now = 0.0
    items = [probe_site.Check(HOME)]
    probe_site.run(
        items, clock.fetch, attempts=1, wait=0.0, deadline=7.5,
        clock=lambda: clock.now, sleep=clock.sleep, log=lambda _: None,
    )
    assert clock.timeouts == [7.5]


class _Handler(BaseHTTPRequestHandler):
    """``/ok`` answers whole, ``/gone`` 404s, ``/short`` ends early, ``/slow`` trickles."""

    def log_message(self, format: str, *args: object) -> None:
        pass

    def do_GET(self) -> None:
        if self.path in ("/moved", "/moved-away"):
            self.send_response(301)
            self.send_header("Location", "/page" if self.path == "/moved" else "/elsewhere")
            self.send_header("Content-Length", "0")
            self.end_headers()
            return
        if self.path == "/refresh":
            body = b'<meta http-equiv="refresh" content="0; url=/page">'
            self.send_response(200)
            self.send_header("Content-Length", str(len(body)))
            self.end_headers()
            self.wfile.write(body)
            return
        if self.path == "/gone":
            self.send_error(404)
            return
        body = b"0123456789"
        self.send_response(200)
        self.send_header("Content-Length", str(100 if self.path == "/short" else len(body)))
        self.end_headers()
        if self.path != "/slow":
            self.wfile.write(body)
            return
        # Each byte arrives well inside one socket timeout, but the whole body does not
        # arrive inside the fetch's time.
        for byte in body:
            self.wfile.write(bytes([byte]))
            self.wfile.flush()
            time.sleep(0.02)


@pytest.fixture(scope="module")
def server() -> Iterator[str]:
    httpd = ThreadingHTTPServer(("127.0.0.1", 0), _Handler)
    httpd.daemon_threads = True
    thread = threading.Thread(target=httpd.serve_forever, args=(0.01,), daemon=True)
    thread.start()
    yield f"http://127.0.0.1:{httpd.server_address[1]}"
    httpd.shutdown()
    httpd.server_close()


def test_a_real_fetch_returns_the_status_and_body(server: str) -> None:
    ok = probe_site.fetch(f"{server}/ok", 5.0)
    assert (ok.status, ok.body, ok.url) == (200, b"0123456789", f"{server}/ok")
    assert probe_site.fetch(f"{server}/gone", 5.0) == probe_site.Response(404, b"")


def test_a_truncated_body_is_a_retryable_failure(server: str) -> None:
    response = probe_site.fetch(f"{server}/short", 5.0)
    assert (response.status, response.body) == (0, b"")
    assert response.error


def test_a_body_still_arriving_at_the_deadline_is_a_failure(server: str) -> None:
    # The body takes 0.2 s in all; the fetch has 0.05 s.
    response = probe_site.fetch(f"{server}/slow", 0.05)
    assert (response.status, response.body) == (0, b"")
    assert response.error == probe_site.FETCH_TIMED_OUT


def test_a_301_to_the_expected_page_passes(server: str) -> None:
    response = probe_site.fetch(f"{server}/moved", 5.0)
    check = probe_site.Check(f"{server}/moved", redirect_to=f"{server}/page")
    assert response.url == f"{server}/page"
    assert probe_site.problem(check, response) is None


def test_a_301_somewhere_else_names_the_destination(server: str) -> None:
    response = probe_site.fetch(f"{server}/moved-away", 5.0)
    check = probe_site.Check(f"{server}/moved-away", redirect_to=f"{server}/page")
    assert response.url == f"{server}/elsewhere"
    assert probe_site.problem(check, response) == probe_site.Problem(
        check.url, 200, moved_to=f"{server}/elsewhere"
    )


def test_a_meta_refresh_to_the_expected_page_passes(server: str) -> None:
    response = probe_site.fetch(f"{server}/refresh", 5.0)
    check = probe_site.Check(f"{server}/refresh", redirect_to="/page")
    assert response.url == f"{server}/refresh"
    assert probe_site.problem(check, response) is None


def test_the_scheme_of_the_final_page_is_ignored() -> None:
    check = probe_site.Check("https://a/old", redirect_to="https://b/new?q=1")
    assert probe_site.problem(check, probe_site.Response(200, b"", url="http://b/new?q=1")) is None
    assert probe_site.problem(check, probe_site.Response(200, b"", url="http://b/new")) is not None


def test_a_wrong_host_with_the_same_path_and_query_fails() -> None:
    check = probe_site.Check("https://a/old", redirect_to="https://b/new?q=1")
    response = probe_site.Response(200, b"", url="http://u:p@c/new?q=1#f")
    assert probe_site.problem(check, response) == probe_site.Problem(
        check.url, 200, moved_to="http://c/new"
    )


def test_a_refresh_to_another_page_fails_even_when_the_final_url_matches() -> None:
    check = probe_site.Check("https://a/old", redirect_to="https://b/new")
    body = pages_artifact.redirect_page("https://b/other").encode()
    response = probe_site.Response(200, body, url="https://b/new")
    assert probe_site.problem(check, response) == probe_site.Problem(
        check.url, 200, moved_to="https://b/other"
    )


def test_a_dependency_doc_link_that_resolves_to_nothing_points_at_docs_rs(
    dist: Path,
) -> None:
    # Rustdoc copies a dependency's doc comment into our impl pages, relative links and all.
    page = dist / "api/slopvac/struct.Thing.html"
    page.write_text(
        '<a href="dispatcher#setting-the-default-subscriber">a</a>'
        '<a href="index.html#command-api">b</a>'
        '<a href="index.html">c</a>'
        '<a href="tracing_core::Level">d</a>'
        '<a href="./trait.Command.html">f</a>'
        '<a href="no-such-page">e</a>'
    )
    page.chmod(0o644)
    pages_artifact.finish(dist, SITE)
    assert page.stat().st_mode & 0o777 == 0o644
    links = _Links()
    links.feed(page.read_text())
    assert links.hrefs == [
        "https://docs.rs/tracing/0.1/tracing/dispatcher/index.html#setting-the-default-subscriber",
        "https://docs.rs/crossterm/0.29/crossterm/index.html#command-api",
        "index.html",
        "https://docs.rs/tracing-core/0.1/tracing_core/struct.Level.html",
        "https://docs.rs/crossterm/0.29/crossterm/trait.Command.html",
        "no-such-page",  # unknown: left for the link check to report
    ]


def test_a_dependency_doc_link_that_resolves_here_is_kept(dist: Path) -> None:
    (dist / "api/slopvac/index.html").write_text('<h2 id="command-api">x</h2>')
    page = dist / "api/slopvac/struct.Thing.html"
    page.write_text('<a href="index.html#command-api">b</a>')
    pages_artifact.finish(dist, SITE)
    assert page.read_text() == '<a href="index.html#command-api">b</a>'


def test_a_failed_dependency_link_rewrite_leaves_the_page_whole(
    dist: Path, monkeypatch: pytest.MonkeyPatch
) -> None:
    page = dist / "api/slopvac/struct.Thing.html"
    page.write_text('<a href="trait.Command.html">a</a>')
    before = _files(dist)

    def full_disk(src: str, dst: str) -> None:
        raise OSError(errno.ENOSPC, os.strerror(errno.ENOSPC))

    monkeypatch.setattr(os, "replace", full_disk)
    with pytest.raises(OSError):
        pages_artifact.finish(dist, SITE)
    assert page.read_text() == '<a href="trait.Command.html">a</a>'
    assert _files(dist) - before == {"api/index.html"}


def test_the_api_index_holds_its_content_in_a_main_landmark(dist: Path) -> None:
    pages_artifact.finish(dist, SITE)
    page = (dist / "api/index.html").read_text()
    before, _, rest = page.partition("<main>")
    inside, closed, after = rest.partition("</main>")
    assert closed
    assert "<h1>" in inside and "<ul>" in inside
    assert "<h1>" not in before + after
