"""The built docs site in a real browser: the first visit is light, and the keyboard reaches
what scrolls.

A dark OS preference and no stored choice must give Light on the page and in the theme
switcher, whether or not the browser lets the page use storage. An explicit choice is kept.
The switcher then has to work: choosing Auto follows the OS.

The tests need the built site (`SLOPVAC_THEME_SITE`, default `site/dist`), Node, and the
Playwright package from `tests/a11y` with Chromium installed. `SLOPVAC_REQUIRE_NODE=1` turns a
missing Node into a failure; CI sets it.
"""

from __future__ import annotations

import functools
import json
import os
import shutil
import subprocess
import threading
from http.server import SimpleHTTPRequestHandler, ThreadingHTTPServer
from pathlib import Path

import pytest

ROOT = Path(__file__).resolve().parents[2]
RUNNER = Path(__file__).with_name("theme_browser.mjs")
A11Y_RUNNER = Path(__file__).with_name("a11y_browser.mjs")
# One page with code blocks and one with a table.
A11Y_ROUTES = ("v3/guides/quick-start/", "v3/cli/lint/")
PLAYWRIGHT = ROOT / "tests" / "a11y"
ROUTE = "v3/cli/doctor/"
LIGHT = {"theme": "light", "selector": "light"}
DARK = {"theme": "dark", "selector": "auto"}
LIGHT_AUTO = {"theme": "light", "selector": "auto"}


class _Quiet(SimpleHTTPRequestHandler):
    def log_message(self, format: str, *args: object) -> None:
        pass


def _browse(runner: Path, path: str, *args: str) -> dict[str, dict]:
    """Runs a Node runner against a local server of the build and reads its JSON."""
    node = shutil.which("node")
    if node is None:
        if os.environ.get("SLOPVAC_REQUIRE_NODE"):
            pytest.fail("node is not on PATH and SLOPVAC_REQUIRE_NODE is set")
        pytest.skip("node is not on PATH (CI sets SLOPVAC_REQUIRE_NODE)")
    site = Path(os.environ.get("SLOPVAC_THEME_SITE", ROOT / "site" / "dist"))
    page = site / path / "index.html"
    if not page.is_file() or not (PLAYWRIGHT / "node_modules" / "playwright").is_dir():
        message = f"needs the built site ({page}) and `npm ci --prefix tests/a11y`"
        if os.environ.get("SLOPVAC_REQUIRE_NODE"):
            pytest.fail(message)
        pytest.skip(message)
    handler = functools.partial(_Quiet, directory=str(site))
    with ThreadingHTTPServer(("127.0.0.1", 0), handler) as server:
        threading.Thread(target=server.serve_forever, daemon=True).start()
        url = f"http://127.0.0.1:{server.server_address[1]}/{path}"
        try:
            done = subprocess.run(
                [node, str(runner), str(PLAYWRIGHT), url, *args],
                capture_output=True,
                text=True,
                timeout=180,
                check=False,
            )
        finally:
            server.shutdown()
    assert done.returncode == 0, done.stderr
    return json.loads(done.stdout)


@pytest.fixture(scope="module")
def results() -> dict[str, dict]:
    """Runs every theme scenario once, in one Node process."""
    return _browse(RUNNER, ROUTE)


def test_what_scrolls_is_a_named_tab_stop_and_the_rest_is_not() -> None:
    """PR-justified: about 1.3 s. It resizes one live page, so a tab stop that stays after its
    block stops scrolling fails here. The axe step loads each viewport in a context of its own
    and cannot see that.
    """
    pages = _browse(A11Y_RUNNER, "", *A11Y_ROUTES)
    narrow = [b for page in pages.values() for b in page["narrow"]]
    wide = [b for page in pages.values() for b in page["wide"]]
    assert {b["tag"] for b in narrow if b["scrolls"]} == {"pre", "table"}
    # Widening releases a block: the same one scrolled before and has no tab stop after.
    assert any(
        before["scrolls"] and not after["scrolls"]
        for page in pages.values()
        for before, after in zip(page["narrow"], page["wide"], strict=True)
    )
    for block in narrow + wide:
        if block["scrolls"]:
            assert block["tabindex"] == "0" and block["name"], block
            assert block["role"] == ("group" if block["tag"] == "pre" else None), block
        else:
            assert block["tabindex"] is None and block["name"] is None, block
            assert block["role"] != "region", block
    for page in pages.values():
        keys = page["search"]["keys"]
        assert keys and page["search"]["name"] == " ".join(["Search", *keys])


@pytest.mark.parametrize(
    "scenario", ["first_visit", "first_visit_os_light", "writes_denied", "reads_and_writes_denied"]
)
def test_a_first_visit_is_light_and_the_switcher_shows_it(results: dict, scenario: str) -> None:
    assert results[scenario]["initial"] == LIGHT
    # The head script alone, before the switcher upgrades and reads storage.
    assert results[scenario]["beforeUpgrade"] == "light"
    assert results[scenario]["storedInitial"] == "light"
    assert results[scenario]["errors"] == []


@pytest.mark.parametrize(
    ("scenario", "after_auto", "after_os_change"),
    [
        # Dark OS: Auto is dark, then the OS turns light and the page follows.
        ("first_visit", DARK, LIGHT_AUTO),
        ("writes_denied", DARK, LIGHT_AUTO),
        ("reads_and_writes_denied", DARK, LIGHT_AUTO),
        # Light OS: Auto is light, then the OS turns dark.
        ("first_visit_os_light", LIGHT_AUTO, DARK),
    ],
)
def test_choosing_auto_follows_the_os(
    results: dict, scenario: str, after_auto: dict, after_os_change: dict
) -> None:
    assert results[scenario]["auto"] == after_auto
    assert results[scenario]["afterOsChange"] == after_os_change
    assert results[scenario]["storedAfterAuto"] == ""
    assert results[scenario]["errors"] == []


@pytest.mark.parametrize(
    ("scenario", "initial"),
    [
        ("stored_dark", {"theme": "dark", "selector": "dark"}),
        ("stored_light", LIGHT),
        ("stored_auto_os_dark", DARK),
        ("stored_auto_os_light", LIGHT_AUTO),
    ],
)
def test_an_explicit_choice_is_kept(results: dict, scenario: str, initial: dict) -> None:
    assert results[scenario]["initial"] == initial
    assert results[scenario]["beforeUpgrade"] == initial["theme"]
    assert results[scenario]["errors"] == []


def test_a_dark_choice_survives_a_reload_without_reseeding(results: dict) -> None:
    result = results["choice_survives_reload"]
    assert result["initial"] == LIGHT
    assert result["reloaded"] == {"theme": "dark", "selector": "dark"}
    assert result["reloadedBeforeUpgrade"] == "dark"
    assert result["storedReloaded"] == "dark"
    assert result["errors"] == []
