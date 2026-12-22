"""scripts/ci/check_plugin_title.py and its wiring into the Quick checks job of test.yml."""

from __future__ import annotations

import os
import subprocess
from pathlib import Path

import pytest
import yaml

from scripts.ci import check_plugin_title as cpt

ROOT = Path(__file__).resolve().parents[1]
WORKFLOW = yaml.safe_load((ROOT / ".github" / "workflows" / "test.yml").read_text())


def git(root: Path, *args: str) -> str:
    return subprocess.run(
        ["git", "-c", "user.email=t@example.test", "-c", "user.name=t", *args],
        cwd=root,
        capture_output=True,
        text=True,
        check=True,
    ).stdout.strip()


@pytest.fixture
def repo(tmp_path: Path) -> Path:
    git(tmp_path, "init", "-q", "-b", "main")
    (tmp_path / "plugins" / "old").mkdir(parents=True)
    (tmp_path / "plugins" / "old" / "slopvac-plugin.toml").write_text("a\n")
    (tmp_path / "plugins" / "README.md").write_text("not a plugin\n")
    git(tmp_path, "add", ".")
    git(tmp_path, "commit", "-q", "-m", "base")
    return tmp_path


def run(repo: Path, monkeypatch, title: str, event: str = "pull_request") -> int:
    base = git(repo, "rev-parse", "HEAD~1")
    monkeypatch.chdir(repo)
    monkeypatch.setenv("EVENT_NAME", event)
    monkeypatch.setenv("PR_TITLE", title)
    monkeypatch.setenv("BASE_SHA", base)
    return cpt.main([])


def commit(
    repo: Path, add: dict[str, str] | None = None, remove: str | None = None
) -> None:
    for name, text in (add or {}).items():
        path = repo / name
        path.parent.mkdir(parents=True, exist_ok=True)
        path.write_text(text)
    if remove:
        git(repo, "rm", "-rq", remove)
    git(repo, "add", ".")
    git(repo, "commit", "-q", "-m", "head")


@pytest.mark.parametrize(
    "title",
    ["feat: add x", "fix(plugins): y", "feat(x)!: z", "perf: q", "chore!: breaking"],
)
def test_releasing_title_fails_when_a_plugin_is_added(repo, monkeypatch, capsys, title):
    commit(repo, {"plugins/new/slopvac-plugin.toml": "b\n"})
    assert run(repo, monkeypatch, title) == 1
    out = capsys.readouterr().out
    assert "plugins/new" in out
    assert "Add a plugin without a binary release" in out
    assert "docs/release/distribution.md" in out


def test_fix_title_fails_when_a_plugin_is_removed(repo, monkeypatch, capsys):
    commit(repo, remove="plugins/old")
    assert run(repo, monkeypatch, "fix: drop old") == 1
    assert "plugins/old" in capsys.readouterr().out


@pytest.mark.parametrize(
    "title", ["chore: add x", "chore(plugins): add x", "test: x", "ci: x"]
)
def test_chore_title_passes_when_a_plugin_is_added(repo, monkeypatch, title):
    commit(repo, {"plugins/new/slopvac-plugin.toml": "b\n"})
    assert run(repo, monkeypatch, title) == 0


def test_chore_title_passes_when_a_plugin_is_removed(repo, monkeypatch):
    commit(repo, remove="plugins/old")
    assert run(repo, monkeypatch, "chore: drop old") == 0


def test_change_inside_an_existing_plugin_does_not_trigger(repo, monkeypatch):
    commit(repo, {"plugins/old/CHANGELOG.md": "x\n", "plugins/old/sub/f": "y\n"})
    assert run(repo, monkeypatch, "feat(old): more") == 0


def test_removing_one_file_of_a_plugin_does_not_trigger(repo, monkeypatch):
    commit(repo, {"plugins/old/extra": "z\n"})
    commit(repo, remove="plugins/old/extra")
    assert run(repo, monkeypatch, "feat: x") == 0


def test_a_file_directly_under_plugins_is_not_a_plugin(repo, monkeypatch):
    commit(repo, {"plugins/NOTES.md": "n\n"})
    assert run(repo, monkeypatch, "feat: notes") == 0


@pytest.mark.parametrize("event", ["push", "workflow_dispatch", "schedule"])
def test_non_pull_request_events_skip(repo, monkeypatch, capsys, event):
    commit(repo, {"plugins/new/slopvac-plugin.toml": "b\n"})
    assert run(repo, monkeypatch, "feat: x", event) == 0
    assert "skip" in capsys.readouterr().out.lower()


def test_missing_environment_is_an_error(monkeypatch):
    monkeypatch.setenv("EVENT_NAME", "pull_request")
    monkeypatch.delenv("PR_TITLE", raising=False)
    monkeypatch.delenv("BASE_SHA", raising=False)
    assert cpt.main([]) == 2


def test_bad_base_is_an_error(repo, monkeypatch):
    commit(repo, {"plugins/new/f": "b\n"})
    monkeypatch.chdir(repo)
    monkeypatch.setenv("EVENT_NAME", "pull_request")
    monkeypatch.setenv("PR_TITLE", "feat: x")
    monkeypatch.setenv("BASE_SHA", "0" * 40)
    assert cpt.main([]) == 2


def test_title_with_control_characters_is_not_echoed(repo, monkeypatch, capsys):
    commit(repo, {"plugins/new/f": "b\n"})
    assert run(repo, monkeypatch, "feat: x\n::error::forged") == 1
    assert "forged" not in capsys.readouterr().out


def test_the_heading_the_message_names_exists_in_the_docs():
    docs = (ROOT / "docs" / "release" / "distribution.md").read_text()
    assert f"#### {cpt.DOC_HEADING}\n" in docs


def test_quick_checks_run_the_check_with_title_through_env():
    steps = [
        s
        for s in WORKFLOW["jobs"]["quick-lint"]["steps"]
        if "check_plugin_title" in s.get("run", "")
    ]
    assert len(steps) == 1
    step = steps[0]
    assert step["env"]["PR_TITLE"] == "${{ github.event.pull_request.title }}"
    assert "${{" not in step["run"]
    assert step["env"]["BASE_SHA"] == "${{ github.event.pull_request.base.sha }}"
    assert step["env"]["PR_NUMBER"] == "${{ github.event.pull_request.number }}"


@pytest.mark.parametrize("title", ["docs: add plugin", "refactor(x): move", "perf: y"])
def test_visible_changelog_types_are_releasing(repo, monkeypatch, title):
    commit(repo, {"plugins/new/slopvac-plugin.toml": "b\n"})
    assert run(repo, monkeypatch, title) == 1


def test_hidden_changelog_types_are_not_releasing():
    assert not {"chore", "test", "ci"} & cpt.releasing_types()
    assert {"feat", "fix"} <= cpt.releasing_types()


def test_the_merge_queue_checks_the_squash_subject(repo, monkeypatch):
    (repo / "plugins" / "new").mkdir()
    (repo / "plugins" / "new" / "f").write_text("b\n")
    git(repo, "add", ".")
    git(repo, "commit", "-q", "-m", "feat: retitled after the PR check (#9)")
    assert run(repo, monkeypatch, "", event="merge_group") == 1


def test_the_merge_queue_passes_a_chore_squash_subject(repo, monkeypatch):
    (repo / "plugins" / "new").mkdir()
    (repo / "plugins" / "new" / "f").write_text("b\n")
    git(repo, "add", ".")
    git(repo, "commit", "-q", "-m", "chore: add the new plugin (#9)")
    assert run(repo, monkeypatch, "feat: stale event title", event="merge_group") == 0


def test_a_queue_entry_behind_a_plugin_change_checks_only_its_own_commit(
    repo, monkeypatch
):
    (repo / "plugins" / "new").mkdir()
    (repo / "plugins" / "new" / "f").write_text("b\n")
    git(repo, "add", ".")
    git(repo, "commit", "-q", "-m", "chore: add the new plugin (#8)")
    (repo / "src.txt").write_text("x\n")
    git(repo, "add", ".")
    git(repo, "commit", "-q", "-m", "feat: an unrelated feature (#9)")
    monkeypatch.setenv("BASE_SHA", git(repo, "rev-parse", "HEAD~2"))
    monkeypatch.chdir(repo)
    monkeypatch.setenv("EVENT_NAME", "merge_group")
    assert cpt.main([]) == 0


def test_a_failed_title_lookup_is_an_error(repo, monkeypatch, tmp_path_factory):
    commit(repo, {"plugins/new/f": "b\n"})
    bin_dir = tmp_path_factory.mktemp("bin")
    gh = bin_dir / "gh"
    gh.write_text("#!/bin/sh\nexit 1\n")
    gh.chmod(0o755)
    monkeypatch.setenv("PATH", f"{bin_dir}{os.pathsep}{os.environ['PATH']}")
    monkeypatch.setenv("PR_NUMBER", "1")
    monkeypatch.setenv("REPO", "slopvac/slopvac")
    assert run(repo, monkeypatch, "chore: x") == 2


def test_the_current_title_wins_over_the_event_title(
    repo, monkeypatch, tmp_path_factory
):
    commit(repo, {"plugins/new/f": "b\n"})
    bin_dir = tmp_path_factory.mktemp("bin")
    gh = bin_dir / "gh"
    gh.write_text("#!/bin/sh\necho 'chore: add the plugin'\n")
    gh.chmod(0o755)
    monkeypatch.setenv("PATH", f"{bin_dir}{os.pathsep}{os.environ['PATH']}")
    monkeypatch.setenv("PR_NUMBER", "1")
    monkeypatch.setenv("REPO", "slopvac/slopvac")
    assert run(repo, monkeypatch, "feat: the stale event title") == 0
