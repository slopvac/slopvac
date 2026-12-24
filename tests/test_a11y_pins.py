"""The a11y workflow's Playwright image and the npm `playwright` pin stay on one version.

The workflow runs `tests/a11y/check-report.mjs` inside the official Playwright image, whose
browsers match the image's Playwright version. A script using another version would look for
a browser revision the image lacks. The image also carries the digest of its multi-arch index,
so the tag cannot be moved under the pin. Renovate groups the two (see renovate.json5).
"""

from __future__ import annotations

import json
import re
from pathlib import Path

import yaml

REPO = Path(__file__).resolve().parents[1]
WORKFLOWS = REPO / ".github" / "workflows"
IMAGE = re.compile(
    r"^mcr\.microsoft\.com/playwright:v(?P<version>\d+\.\d+\.\d+)-[a-z]+@sha256:[0-9a-f]{64}$"
)


def _job_image(workflow: str, job: str) -> str:
    doc = yaml.safe_load((WORKFLOWS / workflow).read_text(encoding="utf-8"))
    return doc["jobs"][job]["container"]["image"]


def _image() -> str:
    return _job_image("a11y.yml", "a11y")


def test_the_image_is_the_playwright_image_pinned_by_digest():
    assert IMAGE.match(_image()), _image()


def test_the_image_tag_equals_the_npm_playwright_pin():
    package = json.loads((REPO / "tests/a11y/package.json").read_text(encoding="utf-8"))
    pin = package["dependencies"]["playwright"]
    match = IMAGE.match(_image())
    assert match
    assert match["version"] == pin


def test_the_npm_pins_are_exact():
    package = json.loads((REPO / "tests/a11y/package.json").read_text(encoding="utf-8"))
    for name, version in package["dependencies"].items():
        assert re.fullmatch(r"\d+\.\d+\.\d+", version), (name, version)


def _calls(workflow: str, job: str) -> str:
    doc = yaml.safe_load((WORKFLOWS / workflow).read_text(encoding="utf-8"))
    return doc["jobs"][job].get("uses", "")


def test_the_pull_request_and_the_release_gate_both_call_the_a11y_workflow():
    assert _calls("test.yml", "a11y") == "./.github/workflows/a11y.yml"
    assert _calls("release-gate.yml", "a11y") == "./.github/workflows/a11y.yml"


def test_the_docs_theme_job_uses_the_same_image():
    assert _job_image("docs-site.yml", "theme") == _image()
