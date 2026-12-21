"""The docs scope: how much documentation the prose gate and the Markdown audit lint.

`scripts/ci/docs_scope.py` decides it from the event and the changed paths. These tests feed
it structured input and read the structured scope back. The workflow wiring is checked on the
parsed workflow files, not on their text.
"""

from __future__ import annotations

import importlib.util
import json
import os
import shutil
import subprocess
import sys
from pathlib import Path

import pytest
import yaml

ROOT = Path(__file__).resolve().parents[1]
_spec = importlib.util.spec_from_file_location("docs_scope", ROOT / "scripts" / "ci" / "docs_scope.py")
assert _spec and _spec.loader
docs_scope = importlib.util.module_from_spec(_spec)
# A dataclass looks its module up in sys.modules.
sys.modules[_spec.name] = docs_scope
_spec.loader.exec_module(docs_scope)

PROSE_PATHS = ["README.md", "packages/slopvac-lint/README.md", "docs/", "packages/slopvac-lint/docs/"]


@pytest.mark.parametrize("event", ["merge_group", "push", "schedule", "workflow_dispatch"])
def test_every_event_but_a_pull_request_lints_the_whole_tree(event):
    assert docs_scope.scope(event, ["docs/a.md"]).mode == "full"


def test_a_pull_request_lints_the_changed_documents_only():
    result = docs_scope.scope(
        "pull_request", ["docs/b.md", "docs/a.md", "crates/slopvac/src/main.rs", "docs/x.json"]
    )
    assert result == docs_scope.Scope("changed", ("docs/a.md", "docs/b.md"), template=False)


def test_the_prose_gate_keeps_only_the_documents_it_covers():
    result = docs_scope.scope(
        "pull_request",
        ["docs/a.md", "CHANGELOG.md", "packages/slopvac-lint/docs/g.md", "docsx/y.md", "README.md"],
        PROSE_PATHS,
    )
    assert result.files == ("README.md", "docs/a.md", "packages/slopvac-lint/docs/g.md")


def test_a_changed_starter_config_runs_its_own_gate_and_widens_nothing_else():
    # The starter config is a routing input of the whole tree, so it keeps the full scan.
    assert docs_scope.scope("pull_request", [docs_scope.TEMPLATE]).mode == "full"


@pytest.mark.parametrize(
    "path",
    [
        "slopvac.toml",
        "docs/slopvac.toml",
        ".slopvac-markdown-audit.toml",
        "crates/slopvac-plugin-loader/core/categories/ai-residue.json",
        ".github/workflows/markdown-audit.yml",
        ".github/workflows/lint.yml",
        "scripts/ci/markdown_audit_reports.py",
    ],
)
def test_a_change_to_routing_or_lint_config_keeps_the_whole_tree(path):
    assert docs_scope.scope("pull_request", ["docs/a.md", path]).mode == "full"


def test_a_diff_that_cannot_be_read_keeps_the_whole_tree():
    assert docs_scope.scope("pull_request", None).mode == "full"


def test_a_pull_request_without_documents_lints_nothing():
    assert docs_scope.scope("pull_request", ["crates/slopvac/src/main.rs"]).files == ()


def _load(name: str) -> dict:
    return yaml.safe_load((ROOT / ".github" / "workflows" / name).read_text(encoding="utf-8"))


def test_only_the_trusted_main_job_writes_the_cargo_cache():
    audit = _load("markdown-audit.yml")
    triggers = audit[True] if True in audit else audit["on"]  # YAML reads a bare `on` as true
    assert triggers["push"]["branches"] == ["main"]
    writers = {}
    for name, job in audit["jobs"].items():
        steps = [s for s in job["steps"] if str(s.get("uses", "")).startswith("Swatinem/rust-cache@")]
        writers[name] = [s["with"]["save-if"] for s in steps]
    assert writers == {"warm-cache": ["true"], "inventory-and-audit": ["false"]}
    assert audit["jobs"]["warm-cache"]["if"] == "${{ github.event_name == 'push' }}"
    assert audit["jobs"]["inventory-and-audit"]["if"] == "${{ github.event_name != 'push' }}"
    prose = [s for s in _load("lint.yml")["jobs"]["prose"]["steps"] if str(s.get("uses", "")).startswith("Swatinem/")]
    assert [s["with"]["save-if"] for s in prose] == ["false"]


def test_the_audit_and_the_prose_gate_restore_the_key_that_the_writer_saves():
    def key(job, uses):
        (step,) = [s for s in job["steps"] if str(s.get("uses", "")).startswith(uses)]
        return step["with"]["key"]

    audit = _load("markdown-audit.yml")["jobs"]
    saved = key(audit["warm-cache"], "actions/cache/save@")
    assert key(audit["warm-cache"], "actions/cache/restore@") == saved
    assert key(audit["inventory-and-audit"], "actions/cache/restore@") == saved
    assert key(_load("lint.yml")["jobs"]["prose"], "actions/cache/restore@") == saved


GATE = "Gate this repo's own docs"


def _gate_calls(tmp_path: Path, scope: dict | None) -> list[list[str]]:
    """Run the prose gate step against a stub that logs its arguments; return the calls."""
    steps = _load("lint.yml")["jobs"]["prose"]["steps"]
    (step,) = [s for s in steps if s.get("name") == GATE]
    stub = tmp_path / "target" / "debug" / "slopvac"
    stub.parent.mkdir(parents=True)
    stub.write_text(
        '#!/bin/sh\nprintf "%s\\n" "$*" >> calls.log\n', encoding="utf-8"
    )
    stub.chmod(0o755)
    env = {**os.environ}
    if scope is not None:
        scope_file = tmp_path / "scope.json"
        scope_file.write_text(json.dumps(scope), encoding="utf-8")
        env["PROSE_SCOPE_FILE"] = str(scope_file)
    done = subprocess.run(["bash", "-c", step["run"]], cwd=tmp_path, env=env, check=False)
    assert done.returncode == 0
    log = tmp_path / "calls.log"
    return [line.split(" ") for line in log.read_text(encoding="utf-8").splitlines()] if log.exists() else []


STARTER = ["lint", "--mode", "code-comments", "crates/slopvac/templates/slopvac.toml"]


@pytest.mark.skipif(shutil.which("jq") is None, reason="the step reads its scope with jq")
@pytest.mark.parametrize(
    ("scope", "docs"),
    [
        (None, ["lint", "README.md", "packages/slopvac-lint/README.md", "docs", "packages/slopvac-lint/docs"]),
        ({"mode": "full", "files": [], "template": True},
         ["lint", "README.md", "packages/slopvac-lint/README.md", "docs", "packages/slopvac-lint/docs"]),
        ({"mode": "changed", "files": ["docs/a.md", "README.md"], "template": False}, ["lint", "docs/a.md", "README.md"]),
    ],
    ids=["no-scope-file", "full", "changed"],
)
def test_the_prose_gate_lints_what_the_scope_names(tmp_path, scope, docs):
    calls = _gate_calls(tmp_path, scope)
    expected = [docs] if scope and not scope["template"] else [docs, STARTER]
    assert sorted(calls) == sorted(expected)


@pytest.mark.skipif(shutil.which("jq") is None, reason="the step reads its scope with jq")
def test_the_prose_gate_with_no_changed_document_lints_only_a_changed_starter_config(tmp_path):
    scope = {"mode": "changed", "files": [], "template": False}
    assert _gate_calls(tmp_path, scope) == []


def test_the_audit_of_a_pull_request_covers_only_the_changed_documents(tmp_path):
    from markdown_audit_harness import run_audit

    scope = tmp_path / "scope.json"
    scope.write_text(json.dumps({"mode": "changed", "files": ["docs/a.md"], "template": False}))
    done = run_audit(tmp_path, {"env": {"AUDIT_SCOPE_FILE": str(scope)}})
    assert done.returncode == 0, done.stdout
    entries = [json.loads(line.split(" ", 1)[1]) for line in done.stdout.splitlines() if line.startswith("FILE ")]
    assert [e["path"] for e in entries] == ["docs/a.md"]


def test_the_audit_with_no_changed_document_passes_without_a_linter_run(tmp_path):
    from markdown_audit_harness import run_audit

    scope = tmp_path / "scope.json"
    scope.write_text(json.dumps({"mode": "changed", "files": [], "template": False}))
    done = run_audit(tmp_path, {"env": {"AUDIT_SCOPE_FILE": str(scope)}})
    assert done.returncode == 0, done.stdout
    assert "COMMAND" not in done.stdout
