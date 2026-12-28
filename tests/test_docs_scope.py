"""The docs scope: how much documentation the prose gate and the Markdown audit lint.

`scripts/ci/docs_scope.py` decides it from the event and the changed paths. These tests feed
it structured input and read the structured scope back. The workflow wiring is checked on the
parsed workflow files, not on their text.
"""

from __future__ import annotations

import importlib.util
import json
import os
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

FILE_SET = ["README.md", "CONTRIBUTING.md", "SECURITY.md", "THREAT_MODEL.md", "AGENTS.md", "SUPPORT.md", "docs"]
PROSE_PATHS = ["README.md", "CONTRIBUTING.md", "SECURITY.md", "THREAT_MODEL.md", "AGENTS.md", "SUPPORT.md", "docs/"]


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
        ["docs/a.md", "CHANGELOG.md", "tests/golden/v3/inputs/g.md", "docsx/y.md", "README.md", "SECURITY.md"],
        PROSE_PATHS,
    )
    assert result.files == ("README.md", "SECURITY.md", "docs/a.md")


def test_the_prose_gate_covers_every_suffix_the_cli_walk_lints():
    changed = ["docs/notes.txt", "docs/a.RST", "docs/p.html", "docs/b.md", "docs/x.json"]
    result = docs_scope.scope(
        "pull_request", changed, PROSE_PATHS, suffixes=docs_scope.PROSE_SUFFIXES
    )
    assert result.files == ("docs/a.RST", "docs/b.md", "docs/notes.txt", "docs/p.html")
    # The Markdown audit keeps the default and reads Markdown only.
    assert docs_scope.scope("pull_request", changed, PROSE_PATHS).files == ("docs/b.md",)


def test_the_prose_gate_asks_for_the_prose_suffixes():
    step = next(s for s in _fast_steps() if s.get("name") == "prose: scope the prose gate")
    assert "--prose" in step["run"]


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
        ".github/actions/markdown-audit/action.yml",
        ".github/workflows/test.yml",
        "scripts/ci/markdown_audit_reports.py",
    ],
)
def test_a_change_to_routing_or_lint_config_keeps_the_whole_tree(path):
    assert docs_scope.scope("pull_request", ["docs/a.md", path]).mode == "full"


@pytest.mark.parametrize(
    "path", ["plugins/terms/slopvac-plugin.toml", "plugins/terms/data/terms.json"]
)
def test_a_change_to_the_terms_plugin_lints_the_whole_tree(path):
    # The plugin changes findings in documents the diff does not touch, and the diff holds
    # no document of its own, so a changed scope would lint nothing.
    assert docs_scope.scope("pull_request", [path], PROSE_PATHS).mode == "full"


def test_a_diff_that_cannot_be_read_keeps_the_whole_tree():
    assert docs_scope.scope("pull_request", None).mode == "full"


def test_a_pull_request_without_documents_lints_nothing():
    assert docs_scope.scope("pull_request", ["crates/slopvac/src/main.rs"]).files == ()


def _load(name: str) -> dict:
    return yaml.safe_load((ROOT / ".github" / "workflows" / name).read_text(encoding="utf-8"))


def _fast_steps() -> list[dict]:
    """The steps of test.yml's `fast-checks` job, which holds the prose gate and the audit."""
    return _load("test.yml")["jobs"]["fast-checks"]["steps"]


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
    # The fast-checks job saves no docs-debug entry: its caches use the standalone keys that
    # nightly.yml writes (tests/test_nightly_cache_writers.py).
    fast = [s for s in _fast_steps() if str(s.get("uses", "")).startswith("Swatinem/")]
    assert [s["with"]["key"] for s in fast] == ["generated", "plugins"]


def test_the_audit_and_the_prose_gate_restore_the_key_that_the_writer_saves():
    def key(job, uses):
        (step,) = [s for s in job["steps"] if str(s.get("uses", "")).startswith(uses)]
        return step["with"]["key"]

    audit = _load("markdown-audit.yml")["jobs"]
    saved = key(audit["warm-cache"], "actions/cache/save@")
    assert key(audit["warm-cache"], "actions/cache/restore@") == saved
    assert key(audit["inventory-and-audit"], "actions/cache/restore@") == saved
    # The job's other restore is pinact's aqua registry (tests/test_aqua_registry_cache.py).
    fast = _load("test.yml")["jobs"]["fast-checks"]
    (binary,) = [
        s
        for s in fast["steps"]
        if str(s.get("uses", "")).startswith("actions/cache/restore@")
        and "slopvac-bin" in s["with"]["path"]
    ]
    assert binary["with"]["key"] == saved


# Budget: the Bash, jq and Python tests below run the real step scripts, about 140 to 270 ms
# in all. No cheaper static check shows which commands a step actually runs, so they stay.
GATE = "prose: gate this repo's own docs"


# The committed pin: the reader accepts only the trust hash that the binary computes.
PIN = (Path(__file__).resolve().parents[1] / ".slopvac" / "ci-trust.txt").read_text(encoding="utf-8").strip()


def _gate_run(tmp_path: Path, scope: dict | None, pin: str | None = PIN) -> subprocess.CompletedProcess:
    """Run the prose gate step against a stub that logs its arguments and its trust pin."""
    (step,) = [s for s in _fast_steps() if s.get("name") == GATE]
    stub = tmp_path / "slopvac-bin" / "slopvac"
    stub.parent.mkdir(parents=True)
    stub.write_text(
        '#!/bin/sh\nprintf "%s\\n" "$*" >> calls.log\n'
        'printf "%s\\n" "${SLOPVAC_TRUST-unset}" >> trust.log\n',
        encoding="utf-8",
    )
    stub.chmod(0o755)
    # The gate reads the pin through the repository's one reader.
    (tmp_path / "scripts").symlink_to(ROOT / "scripts")
    if pin is not None:
        (tmp_path / ".slopvac").mkdir()
        (tmp_path / ".slopvac" / "ci-trust.txt").write_text(pin, encoding="utf-8")
    env = {**os.environ, "SLOPVAC_BIN": str(stub)}
    env.pop("SLOPVAC_TRUST", None)
    if scope is not None:
        scope_file = tmp_path / "scope.json"
        scope_file.write_text(json.dumps(scope), encoding="utf-8")
        env["PROSE_SCOPE_FILE"] = str(scope_file)
    return subprocess.run(
        ["bash", "-c", step["run"]], cwd=tmp_path, env=env, check=False, capture_output=True, text=True
    )


def _gate_calls(tmp_path: Path, scope: dict | None) -> list[list[str]]:
    """Run the prose gate; return the calls, and check that every one received the pin."""
    done = _gate_run(tmp_path, scope)
    assert done.returncode == 0, done.stdout + done.stderr
    log = tmp_path / "calls.log"
    calls = [line.split(" ") for line in log.read_text(encoding="utf-8").splitlines()] if log.exists() else []
    trust = (tmp_path / "trust.log").read_text(encoding="utf-8").splitlines() if calls else []
    assert trust == [PIN] * len(calls)
    return calls


@pytest.mark.parametrize(
    "pin",
    [
        None,
        "",
        PIN + "," + PIN + "\n",
        PIN + "\n" + PIN + "\n",
        PIN[:30] + "\n" + PIN[30:] + "\n",
        PIN[:30] + " " + PIN[30:] + "\n",
        "sha256:" + "ab12" * 16 + "\n",
    ],
    ids=["missing", "empty", "comma-list", "two-lines", "split-newline", "split-space", "stale"],
)
def test_the_prose_gate_fails_before_linting_on_a_bad_pin(tmp_path, pin):
    done = _gate_run(tmp_path, None, pin)
    assert done.returncode != 0
    assert not (tmp_path / "calls.log").exists()


STARTER = ["lint", "--mode", "code-comments", "crates/slopvac/templates/slopvac.toml"]


@pytest.mark.parametrize(
    ("scope", "docs"),
    [
        (None, ["lint", *FILE_SET]),
        ({"mode": "full", "files": [], "template": True},
         ["lint", *FILE_SET]),
        ({"mode": "changed", "files": ["docs/a.md", "README.md"], "template": False}, ["lint", "docs/a.md", "README.md"]),
    ],
    ids=["no-scope-file", "full", "changed"],
)
def test_the_prose_gate_lints_what_the_scope_names(tmp_path, scope, docs):
    calls = _gate_calls(tmp_path, scope)
    expected = [docs] if scope and not scope["template"] else [docs, STARTER]
    assert sorted(calls) == sorted(expected)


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


def test_the_audit_of_generated_documents_only_skips_the_authored_calls(tmp_path):
    from markdown_audit_harness import run_audit

    # `docs/journeys/INDEX.md` is generated, so the diff has no authored document and the
    # CLI would reject the authored scan and the routing call, which have no targets.
    scope = tmp_path / "scope.json"
    scope.write_text(
        json.dumps({"mode": "changed", "files": ["docs/journeys/INDEX.md"], "template": False})
    )
    done = run_audit(
        tmp_path,
        {"files": {"docs/journeys/INDEX.md": "# Index\n"}, "env": {"AUDIT_SCOPE_FILE": str(scope)}},
    )
    assert done.returncode == 0, done.stdout
    commands = [line.split()[1] for line in done.stdout.splitlines() if line.startswith("COMMAND ")]
    assert commands == ["configured", "all-files"]
    assert "ROUTING skipped" in done.stdout
    entries = [json.loads(line.split(" ", 1)[1]) for line in done.stdout.splitlines() if line.startswith("FILE ")]
    assert [(e["path"], e["class"]) for e in entries] == [("docs/journeys/INDEX.md", "generated")]


def test_a_changed_document_is_checked_against_the_headings_of_an_unchanged_one(tmp_path):
    from markdown_audit_harness import run_audit

    scope = tmp_path / "scope.json"
    scope.write_text(json.dumps({"mode": "changed", "files": ["docs/a.md"], "template": False}))
    files = {
        "docs/a.md": "# A\n\n[ok](b.md#present) [gone](b.md#absent)\n",
        "docs/b.md": "# Present\n",
    }
    done = run_audit(tmp_path, {"files": files, "env": {"AUDIT_SCOPE_FILE": str(scope)}})
    assert done.returncode == 0, done.stdout
    (line,) = [x for x in done.stdout.splitlines() if x.startswith("LOCAL_LINK_AUDIT ")]
    report = json.loads(line.split(" ", 1)[1])
    assert report["broken"] == [
        {"path": "docs/a.md", "link": "b.md#absent", "reason": "missing heading or anchor"}
    ]


def _commit(repo: Path, message: str) -> None:
    git = ["git", "-c", "user.email=a@b.c", "-c", "user.name=t"]
    subprocess.run([*git, "add", "-A"], cwd=repo, check=True)
    subprocess.run([*git, "commit", "-q", "-m", message], cwd=repo, check=True)


def _scope_of_the_last_commit(repo: Path) -> dict:
    out = repo / "scope.json"
    env = {**os.environ, "EVENT_NAME": "pull_request", "BASE_REV": "HEAD^1"}
    script = ROOT / "scripts" / "ci" / "docs_scope.py"
    subprocess.run(
        [sys.executable, str(script), "--out", str(out)],
        cwd=repo,
        env=env,
        check=True,
        capture_output=True,
    )
    return json.loads(out.read_text(encoding="utf-8"))


@pytest.fixture
def repo(tmp_path: Path) -> Path:
    # The scope is read from a real `git diff`, the boundary that a mocked path list skips.
    subprocess.run(["git", "init", "-q"], cwd=tmp_path, check=True)
    (tmp_path / "docs" / "nested").mkdir(parents=True)
    (tmp_path / "docs" / "nested" / "slopvac.toml").write_text("x = 1\n", encoding="utf-8")
    (tmp_path / "docs" / "old.md").write_text("# Old\n", encoding="utf-8")
    (tmp_path / "docs" / "gone.md").write_text("# Gone\n", encoding="utf-8")
    (tmp_path / "docs" / "edit.md").write_text("# Edit\n", encoding="utf-8")
    _commit(tmp_path, "base")
    return tmp_path


def test_a_deleted_nested_config_with_a_docs_edit_keeps_the_whole_tree(repo):
    (repo / "docs" / "nested" / "slopvac.toml").unlink()
    (repo / "docs" / "edit.md").write_text("# Edit\n\nmore\n", encoding="utf-8")
    _commit(repo, "change")
    assert _scope_of_the_last_commit(repo)["mode"] == "full"


def test_a_rename_and_a_deletion_lint_only_the_documents_that_survive(repo):
    (repo / "docs" / "old.md").rename(repo / "docs" / "new.md")
    (repo / "docs" / "gone.md").unlink()
    _commit(repo, "change")
    scope = _scope_of_the_last_commit(repo)
    assert (scope["mode"], scope["files"]) == ("changed", ["docs/new.md"])


def test_the_changed_paths_hold_both_sides_of_a_rename_and_a_deletion(repo):
    (repo / "docs" / "old.md").rename(repo / "docs" / "new.md")
    (repo / "docs" / "gone.md").unlink()
    _commit(repo, "change")
    code = (
        f"import sys, json; sys.path.insert(0, {str(ROOT / 'scripts' / 'ci')!r}); "
        "import docs_scope; print(json.dumps(docs_scope.changed_paths('HEAD^1')))"
    )
    done = subprocess.run(
        [sys.executable, "-c", code], cwd=repo, check=True, capture_output=True, text=True
    )
    assert sorted(json.loads(done.stdout)) == ["docs/gone.md", "docs/new.md", "docs/old.md"]


def test_a_document_that_does_not_survive_is_never_linted():
    result = docs_scope.scope(
        "pull_request", ["docs/gone.md", "docs/kept.md"], exists=lambda p: p != "docs/gone.md"
    )
    assert result.files == ("docs/kept.md",)
