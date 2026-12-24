"""The docs site's first visit is light; an explicit switcher choice is kept."""

from __future__ import annotations

import json
import shutil
import subprocess
from pathlib import Path

import pytest

ROOT = Path(__file__).resolve().parents[2]
COMPONENT = ROOT / "site" / "src" / "components" / "ThemeProvider.astro"
RUNNER = Path(__file__).with_name("theme_default.mjs")
CONFIG = ROOT / "site" / "astro.config.mjs"

pytestmark = pytest.mark.skipif(shutil.which("node") is None, reason="node is not installed")


def _run(stored: str | None, os_light: bool, blocked: bool = False) -> dict:
    state = {"stored": stored, "osLight": os_light, "blocked": blocked}
    done = subprocess.run(
        ["node", str(RUNNER), str(COMPONENT), json.dumps(state)],
        capture_output=True, text=True, check=True, timeout=30,
    )
    return json.loads(done.stdout)


@pytest.mark.parametrize("os_light", [True, False])
def test_no_stored_choice_is_light_whatever_the_os_prefers(os_light: bool) -> None:
    assert _run(None, os_light) == {"theme": "light", "stored": "light"}


@pytest.mark.parametrize("os_light", [True, False])
def test_blocked_storage_is_light(os_light: bool) -> None:
    assert _run(None, os_light, blocked=True)["theme"] == "light"


@pytest.mark.parametrize("choice", ["light", "dark"])
def test_an_explicit_choice_is_kept(choice: str) -> None:
    assert _run(choice, os_light=choice == "dark") == {"theme": choice, "stored": choice}


@pytest.mark.parametrize(("os_light", "theme"), [(True, "light"), (False, "dark")])
def test_an_explicit_auto_follows_the_os(os_light: bool, theme: str) -> None:
    # The switcher stores "Auto" as the empty string.
    assert _run("", os_light) == {"theme": theme, "stored": ""}


def test_the_site_registers_the_provider() -> None:
    assert "ThemeProvider: './src/components/ThemeProvider.astro'" in CONFIG.read_text()
