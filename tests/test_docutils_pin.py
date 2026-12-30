"""One docutils version, with hashes, in every place that runs it.

The Rust and release jobs once used 0.21.2 from a hashed file while the pytest job
installed 0.23 unhashed, and the locked dev environment resolved 0.23, so the RST
goldens and fixtures could pass in one job and fail in another.
"""

from __future__ import annotations

import re

import yaml

from tests.test_ci_routing import ROOT

RST = ROOT / "crates/slopvac-engine/tests/fixtures/rst"
# Each job that runs docutils must install the hashed pin file.
# The one install of the pin file for the jobs that run the accuracy ratchet: it also names
# the interpreter in SLOPVAC_RST_CONVERTER, which the ratchet needs to read the corpus's
# RST entries (crates/slopvac-engine/tests/it/accuracy.rs).
PINNED_DOCUTILS = ".github/actions/pinned-docutils"
# Each job that runs the ratchet, and the step that runs it.
RATCHET_STEPS = {
    ("accuracy.yml", "accuracy"): "Accuracy gate",
    ("publish-pypi.yml", "evals"): "Offline accuracy gate",
    # The `nightly` nextest profile holds the ratchet.
    ("heavy.yml", "rust"): "Test (nightly tier)",
    ("rust-coverage.yml", "coverage"): "Run the nightly tier with coverage",
    # The release gate's `accuracy` item.
    ("release-gate.yml", "release-gate"): "Run the release gate (command items)",
}


def pin_file_version(text: str) -> str | None:
    match = re.search(r"^docutils==(\S+)", text, re.M)
    return match.group(1) if match else None


PIN_TEXT = (RST / "requirements-docutils.pip").read_text()
def test_the_generator_requires_the_pinned_version():
    version = pin_file_version(PIN_TEXT)
    source = (RST / "generate.py").read_text()
    assert f'DOCUTILS_VERSION = "{version}"' in source


def test_the_zizmor_line_waivers_name_the_pinned_docutils_lines():
    """zizmor waives the action's calls and its environment-file writes by line; an edit that
    moves a line must move its waiver."""
    config = yaml.safe_load((ROOT / ".github/zizmor.yml").read_text())["rules"]
    waived = config["self-repository"]["ignore"] + config["github-env"]["ignore"]
    files = {
        "action.yml": ROOT / PINNED_DOCUTILS / "action.yml",
        **{name: ROOT / ".github/workflows" / name for name, _ in RATCHET_STEPS},
    }
    lines = {}
    for entry in waived:
        name, _, line = entry.partition(":")
        if line and name in files:
            lines[name] = files[name].read_text().splitlines()[int(line) - 1]
    # zizmor reports the environment-file writes at the `run:` key of the install step.
    assert lines.pop("action.yml").strip() == "run: |"
    assert set(lines) == {"accuracy.yml", "heavy.yml", "rust-coverage.yml"}
    for name, text in lines.items():
        assert text.strip() == f"uses: ./{PINNED_DOCUTILS}", name
