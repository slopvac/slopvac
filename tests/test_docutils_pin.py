"""Every CI job installs the one hash-pinned docutils.

The Rust and release jobs once used 0.21.2 from a hashed file while the pytest job
installed 0.23 unhashed, so the RST goldens and fixtures could pass in one job and
fail in another.
"""

from __future__ import annotations

import re

from tests.test_ci_routing import ROOT, WORKFLOWS

RST = ROOT / "crates/slopvac-engine/tests/fixtures/rst"
PIN_FILE = "crates/slopvac-engine/tests/fixtures/rst/requirements-docutils.pip"
PIN = re.search(r"^docutils==(\S+)", (RST / "requirements-docutils.pip").read_text(), re.M)
WORKFLOW_TEXT = {p.name: p.read_text() for p in sorted(WORKFLOWS.glob("*.y*ml"))}


def test_the_pin_file_names_one_version_with_hashes():
    text = (RST / "requirements-docutils.pip").read_text()
    assert PIN is not None
    assert len(re.findall(r"^docutils==", text, re.M)) == 1
    assert len(re.findall(r"--hash=sha256:[0-9a-f]{64}", text)) >= 1


def test_the_generator_requires_the_pinned_version():
    assert PIN is not None
    source = (RST / "generate.py").read_text()
    assert f'DOCUTILS_VERSION = "{PIN.group(1)}"' in source
    assert source.count(f"docutils=={PIN.group(1)}") >= 2


def test_no_workflow_installs_docutils_outside_the_pin_file():
    for name, text in WORKFLOW_TEXT.items():
        assert not re.search(r"docutils\s*[=<>~]=?", text.replace(PIN_FILE, "")), name


def test_every_docutils_install_step_uses_the_hashed_pin_file():
    users = [n for n, t in WORKFLOW_TEXT.items() if PIN_FILE in t]
    assert {"test.yml", "release-gate.yml"} <= set(users)
    for name in users:
        text = WORKFLOW_TEXT[name]
        for match in re.finditer(re.escape(PIN_FILE), text):
            line_start = text.rfind("\n", 0, match.start())
            context = text[max(0, line_start - 200) : match.end()]
            assert "--require-hashes" in context, name
    # The pytest job (RST sample of the golden suite) is one of them.
    pytest_job = WORKFLOW_TEXT["test.yml"].split("Install package and test dependencies")[1]
    assert PIN_FILE in pytest_job.split("Install the hook runners")[0]
