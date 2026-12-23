"""scripts/ci/plugins_check.py, and its wiring into the `plugins` job of test.yml.

The helper runs against throwaway git repositories with fixture plugin directories: a base
commit, then a head commit. GitHub, minisign and the slopvac binary are replaced at the
helper's process boundaries (`gh`, `execute`, `subprocess.run`), so nothing here uses the
network.
"""

from __future__ import annotations

import hashlib
import io
import json
import os
import re
import shutil
import subprocess
import tarfile
from pathlib import Path

import pytest
import yaml

from scripts.ci import plugins_check as pc
from tests.workflow_expr import evaluate as evaluate_expr

ROOT = Path(__file__).resolve().parents[1]
TEST = yaml.safe_load((ROOT / ".github" / "workflows" / "test.yml").read_text())
CLASSES = yaml.safe_load((ROOT / ".github" / "ci-paths.yml").read_text())
JOBS = TEST["jobs"]
# The plugin checks are steps of fast-checks (Fast checks), found by what they run, so
# relabelling a step cannot drop it from the assertions below.
JOB = JOBS["fast-checks"]


def _step(*fragments: str) -> dict:
    """The one fast-checks step whose command or action holds every fragment."""
    found = [
        s
        for s in JOB["steps"]
        if all(f in f"{s.get('run', '')} {s.get('uses', '')} {s.get('with', '')}" for f in fragments)
    ]
    assert len(found) == 1, (fragments, found)
    return found[0]


FETCH = _step("git fetch --no-tags --unshallow origin")
TITLE = _step("check_plugin_title.py")
SELECT = _step("plugins_check.py select")
METADATA = _step("plugins_check.py metadata")
# The plugin checks' own cargo cache; the generated part has another (key `generated`).
CACHE = _step("Swatinem/rust-cache", "'key': 'plugins'")
BUILD = _step("cargo build --release --locked -p slopvac")
HEAD_LEG = _step("plugins_check.py run", "--label HEAD")
MINISIGN = _step("install_minisign.sh")
DOWNLOAD = _step("plugins_check.py release")
RELEASE_LEG = _step("plugins_check.py run", "--release")
ROUTED = [TITLE, SELECT]
CHANGED = [METADATA, BUILD, HEAD_LEG, MINISIGN, DOWNLOAD]
STEPS = [*ROUTED, *CHANGED, RELEASE_LEG]
# The setup steps of the job that the plugin steps read, all passed. Each part's steps run
# unless the run was cancelled, so a failed earlier part does not stop them.
SETUP_OK = {
    f"steps.{name}.outcome": "success" for name in ("history", "rust", "plugins-build", "minisign")
}

MANIFEST = """schema_version = 3
id = "{name}"
version = "{version}"
slopvac_api = {api}
kind = "data"
description = "Rules for {name}."
"""


# --- fixture repositories -------------------------------------------------------


def git(root: Path, *args: str) -> str:
    return subprocess.run(
        ["git", *args], cwd=root, capture_output=True, text=True, check=True
    ).stdout.strip()


def write_plugin(
    root: Path,
    name: str,
    version: str = "0.1.0",
    api: int = 1,
    changelog: str | None = None,
) -> None:
    directory = root / "plugins" / name
    directory.mkdir(parents=True, exist_ok=True)
    (directory / "slopvac-plugin.toml").write_text(
        MANIFEST.format(name=name, version=version, api=api)
    )
    if changelog is not None:
        (directory / "CHANGELOG.md").write_text(changelog)


def commit(root: Path, message: str) -> str:
    git(root, "add", "-A")
    git(root, "commit", "-q", "--allow-empty", "-m", message)
    return git(root, "rev-parse", "HEAD")


@pytest.fixture
def repo(tmp_path: Path) -> Path:
    git(tmp_path, "init", "-q", "-b", "main")
    git(tmp_path, "config", "user.email", "ci@example.com")
    git(tmp_path, "config", "user.name", "CI")
    git(tmp_path, "config", "commit.gpgsign", "false")
    (tmp_path / "README.md").write_text("fixture\n")
    return tmp_path


def pr_env(base: str, **extra: str) -> dict[str, str]:
    return {
        "EVENT_NAME": "pull_request",
        "PR_BASE_SHA": base,
        "PR_NUMBER": "7",
        "REPO": "slopvac/slopvac",
        **extra,
    }


def serve_title(monkeypatch, title: object) -> list[tuple[str, ...]]:
    """Answer the pulls API with this PR title; the list records each gh call."""
    return serve_pull(monkeypatch, json.dumps({"title": title}))


def serve_pull(monkeypatch, text: str) -> list[tuple[str, ...]]:
    """Answer the pulls API with this text; the list records each gh call."""
    calls: list[tuple[str, ...]] = []

    def fake_gh(*args: str) -> str:
        calls.append(args)
        return text

    monkeypatch.setattr(pc, "gh", fake_gh)
    return calls


# --- select ---------------------------------------------------------------------


def test_no_changed_plugin_selects_nothing(repo, capsys):
    write_plugin(repo, "alpha")
    base = commit(repo, "base")
    (repo / "README.md").write_text("changed\n")
    commit(repo, "head")
    out = pc.select(repo, pr_env(base))
    assert out == {"changed": "false", "dirs": "[]", "base": base}
    assert "No plugin under plugins/ changed" in capsys.readouterr().out


def test_a_changed_plugin_is_selected_and_an_untouched_one_is_not(repo):
    write_plugin(repo, "alpha")
    write_plugin(repo, "beta")
    base = commit(repo, "base")
    (repo / "plugins" / "alpha" / "README.md").write_text("new file\n")
    commit(repo, "head")
    out = pc.select(repo, pr_env(base))
    assert out["changed"] == "true"
    assert json.loads(out["dirs"]) == ["alpha"]


def test_a_deleted_plugin_is_not_checked(repo):
    write_plugin(repo, "alpha")
    write_plugin(repo, "beta")
    base = commit(repo, "base")
    git(repo, "rm", "-r", "-q", "plugins/beta")
    commit(repo, "head")
    assert pc.select(repo, pr_env(base))["changed"] == "false"


def test_removing_only_the_manifest_fails(repo):
    write_plugin(repo, "alpha")
    (repo / "plugins" / "alpha" / "README.md").write_text("kept\n")
    base = commit(repo, "base")
    git(repo, "rm", "-q", "plugins/alpha/slopvac-plugin.toml")
    commit(repo, "head")
    with pytest.raises(pc.CheckError, match="plugins/alpha/ has no regular slopvac-plugin.toml"):
        pc.select(repo, pr_env(base))


def test_a_symlinked_plugin_directory_fails(repo):
    (repo / "outside").mkdir()
    (repo / "outside" / "slopvac-plugin.toml").write_text(
        MANIFEST.format(name="alpha", version="0.1.0", api=1)
    )
    base = commit(repo, "base")
    (repo / "plugins").mkdir()
    (repo / "plugins" / "alpha").symlink_to("../outside")
    commit(repo, "head")
    with pytest.raises(pc.CheckError, match="plugins/alpha is a symlink"):
        pc.select(repo, pr_env(base))


def test_a_symlinked_manifest_fails_selection(repo):
    write_plugin(repo, "alpha")
    base = commit(repo, "base")
    manifest = repo / "plugins" / "alpha" / "slopvac-plugin.toml"
    (repo / "real.toml").write_text(manifest.read_text())
    manifest.unlink()
    manifest.symlink_to("../../real.toml")
    commit(repo, "head")
    with pytest.raises(pc.CheckError, match="no regular slopvac-plugin.toml"):
        pc.select(repo, pr_env(base))


@pytest.mark.parametrize("name", ["caf\u00e9", "my plugin", "tab\tname"])
def test_a_changed_plugin_with_an_unusual_name_is_not_hidden(repo, name):
    base = commit(repo, "base")
    write_plugin(repo, name)
    commit(repo, "head")
    with pytest.raises(pc.CheckError, match="does not fit the plugin name rule"):
        pc.select(repo, pr_env(base))


def test_a_full_run_fails_on_a_symlinked_plugin_directory(repo):
    write_plugin(repo, "alpha")
    (repo / "plugins" / "beta").symlink_to("alpha")
    commit(repo, "head")
    with pytest.raises(pc.CheckError, match="plugins/beta is a symlink"):
        pc.select(repo, {"EVENT_NAME": "schedule"})


def test_the_merge_queue_diffs_against_its_base_sha(repo):
    base = commit(repo, "base")
    write_plugin(repo, "alpha")
    commit(repo, "head")
    env = {"EVENT_NAME": "merge_group", "QUEUE_BASE_SHA": base}
    assert json.loads(pc.select(repo, env)["dirs"]) == ["alpha"]


@pytest.mark.parametrize("event", ["schedule", "workflow_dispatch"])
def test_a_full_run_checks_every_plugin(repo, event):
    write_plugin(repo, "alpha")
    write_plugin(repo, "beta")
    commit(repo, "head")
    out = pc.select(repo, {"EVENT_NAME": event})
    assert json.loads(out["dirs"]) == ["alpha", "beta"]
    assert out["base"] == ""


@pytest.mark.parametrize(
    "env",
    [
        {"EVENT_NAME": "pull_request", "PR_BASE_SHA": ""},
        {"EVENT_NAME": "pull_request", "PR_BASE_SHA": "main; rm -rf /"},
        {"EVENT_NAME": "push"},
    ],
)
def test_a_missing_base_or_an_unknown_event_fails(repo, env):
    with pytest.raises(pc.CheckError):
        pc.select(repo, env)


def test_select_writes_its_outputs(repo, tmp_path_factory, monkeypatch):
    write_plugin(repo, "alpha")
    commit(repo, "head")
    output = tmp_path_factory.mktemp("out") / "github_output"
    monkeypatch.setenv("GITHUB_OUTPUT", str(output))
    monkeypatch.setenv("EVENT_NAME", "schedule")
    assert pc.main(["--root", str(repo), "select"]) == 0
    assert output.read_text() == 'changed=true\ndirs=["alpha"]\nbase=\n'


# --- versions and the CHANGELOG ---------------------------------------------------


def test_a_changelog_whose_top_heading_matches_passes():
    log = "# Changelog\n\n## [0.2.0](https://x) (2026-12-01)\n\n## 0.1.0\n"
    assert pc.version_problems("alpha", pc.Manifest("0.2.0", 1), log) == []


def test_a_changelog_whose_top_heading_differs_fails():
    log = "# Changelog\n\n## 0.1.0\n\n- First version.\n"
    problems = pc.version_problems("alpha", pc.Manifest("0.2.0", 1), log)
    assert problems == [
        (
            "plugins/alpha/CHANGELOG.md: the top version heading is 0.1.0, "
            "but the manifest version is 0.2.0"
        )
    ]


@pytest.mark.parametrize("log", [None, "# Changelog\n\nNothing released yet.\n"])
def test_no_changelog_or_no_version_heading_passes(log):
    assert pc.version_problems("alpha", pc.Manifest("0.2.0", 1), log) == []


@pytest.mark.parametrize("fence", ["```", "~~~", "````"])
def test_a_version_heading_in_a_fenced_block_is_not_the_top_heading(fence):
    log = f"# Changelog\n\n{fence}md\n## 0.2.0\n{fence}\n\n## 0.1.0\n"
    problems = pc.version_problems("alpha", pc.Manifest("0.2.0", 1), log)
    assert len(problems) == 1 and "top version heading is 0.1.0" in problems[0]


def test_a_shorter_or_other_fence_does_not_close_a_fenced_block():
    log = "````\n```\n~~~~\n## 0.2.0\n````\n## 0.1.0\n"
    assert pc.top_changelog_version(log) == "0.1.0"


def test_a_fence_line_with_an_info_string_does_not_close_a_fenced_block():
    log = "```\n```md\n## 0.2.0\n```\n## 0.1.0\n"
    assert pc.top_changelog_version(log) == "0.1.0"


def test_a_heading_after_a_closed_fence_is_the_top_heading():
    assert pc.top_changelog_version("```\ncode\n```\n## [0.2.0](https://x)\n") == "0.2.0"


@pytest.mark.parametrize("version", ["1.0", "01.0.0", "v1.0.0", "1.0.0-"])
def test_a_version_that_is_not_semver_fails(version):
    problems = pc.version_problems("alpha", pc.Manifest(version, 1), None)
    assert len(problems) == 1 and "is not SemVer" in problems[0]


def test_metadata_reads_the_plugin_files(repo):
    base = commit(repo, "base")
    write_plugin(repo, "alpha", version="0.2.0", changelog="## 0.1.0\n")
    commit(repo, "head")
    env = pr_env(base, DIRS='["alpha"]', BASE_SHA=base)
    problems = pc.metadata(repo, env)
    assert len(problems) == 1 and "top version heading is 0.1.0" in problems[0]


def dirs_env(base: str, **extra: str) -> dict[str, str]:
    return pr_env(base, DIRS='["alpha"]', BASE_SHA=base, **extra)


def test_metadata_refuses_a_symlinked_manifest(repo):
    base = commit(repo, "base")
    write_plugin(repo, "alpha")
    manifest = repo / "plugins" / "alpha" / "slopvac-plugin.toml"
    (repo / "real.toml").write_text(manifest.read_text())
    manifest.unlink()
    manifest.symlink_to("../../real.toml")
    with pytest.raises(pc.CheckError, match="slopvac-plugin.toml is not a regular file"):
        pc.metadata(repo, dirs_env(base))


def test_metadata_refuses_a_symlinked_changelog(repo):
    base = commit(repo, "base")
    write_plugin(repo, "alpha")
    (repo / "log.md").write_text("## 0.1.0\n")
    (repo / "plugins" / "alpha" / "CHANGELOG.md").symlink_to("../../log.md")
    with pytest.raises(pc.CheckError, match="CHANGELOG.md is not a regular file"):
        pc.metadata(repo, dirs_env(base))


def test_metadata_refuses_a_symlinked_plugin_directory(repo):
    base = commit(repo, "base")
    write_plugin(repo, "outside")
    (repo / "plugins" / "alpha").symlink_to("outside")
    with pytest.raises(pc.CheckError, match="plugins/alpha is not a directory"):
        pc.metadata(repo, dirs_env(base))


@pytest.mark.parametrize("dirs", ['["../alpha"]', '["alpha/../../x"]', '[""]', "[1]", '"alpha"'])
def test_metadata_refuses_a_directory_outside_plugins(repo, dirs):
    base = commit(repo, "base")
    env = {**dirs_env(base), "DIRS": dirs}
    with pytest.raises(pc.CheckError):
        pc.metadata(repo, env)


def test_a_manifest_value_cannot_inject_a_workflow_command(repo, monkeypatch, capsys):
    base = commit(repo, "base")
    write_plugin(repo, "alpha", version="1.0.0\\n::warning::pwned")
    commit(repo, "head")
    for key, value in dirs_env(base).items():
        monkeypatch.setenv(key, value)
    assert pc.main(["--root", str(repo), "metadata"]) == 1
    lines = capsys.readouterr().out.splitlines()
    assert not [line for line in lines if line.startswith("::warning")]
    assert any(line.startswith("::error::") for line in lines)


# --- slopvac_api ------------------------------------------------------------------


def raise_api(repo: Path, head_version: str = "0.2.0") -> str:
    write_plugin(repo, "alpha", version="0.1.0", api=1)
    base = commit(repo, "base")
    write_plugin(repo, "alpha", version=head_version, api=2)
    commit(repo, "head")
    return base


def test_a_raise_without_a_breaking_title_fails(repo, monkeypatch):
    base = raise_api(repo)
    serve_title(monkeypatch, "feat(alpha): new api")
    problems = pc.metadata(repo, dirs_env(base))
    assert len(problems) == 1
    assert "slopvac_api goes from 1 to 2" in problems[0]


@pytest.mark.parametrize("title", ["feat(alpha)!: new api", "feat!: new api"])
def test_a_raise_with_a_breaking_title_passes(repo, monkeypatch, title):
    base = raise_api(repo)
    serve_title(monkeypatch, title)
    assert pc.metadata(repo, dirs_env(base)) == []


@pytest.mark.parametrize("title", ["feat()!: new api", "feat(alpha): new api!", "feat!:new api"])
def test_a_title_that_is_not_a_breaking_form_fails_a_raise(repo, monkeypatch, title):
    base = raise_api(repo)
    serve_title(monkeypatch, title)
    assert len(pc.metadata(repo, dirs_env(base))) == 1


def test_a_pull_request_reads_the_current_title_not_the_event_snapshot(repo, monkeypatch):
    # A re-run sees the title as it is now, so a stale breaking title in the event is ignored.
    base = raise_api(repo)
    serve_title(monkeypatch, "feat(alpha): new api")
    env = dirs_env(base, PR_TITLE="feat(alpha)!: new api")
    assert len(pc.metadata(repo, env)) == 1


@pytest.mark.parametrize("number", ["", "0", "07", "7; x", "abc"])
def test_a_pull_request_number_that_is_not_a_number_fails(repo, monkeypatch, number):
    base = raise_api(repo)
    serve_title(monkeypatch, "feat(alpha)!: new api")
    with pytest.raises(pc.CheckError, match="PR_NUMBER"):
        pc.metadata(repo, dirs_env(base, PR_NUMBER=number))


def queue_env(base: str, number: int) -> dict[str, str]:
    return {
        "EVENT_NAME": "merge_group",
        "DIRS": '["alpha"]',
        "BASE_SHA": base,
        "QUEUE_REF": f"gh-readonly-queue/main/pr-{number}-{SHA}",
        "REPO": "slopvac/slopvac",
    }


def test_the_merge_queue_checks_the_raise_of_this_entry_only(repo, monkeypatch):
    # Entry 1 (PR 41) raises the API; entry 2 (PR 42), queued on top, only edits a file.
    write_plugin(repo, "alpha", version="0.1.0", api=1)
    base = commit(repo, "base")
    write_plugin(repo, "alpha", version="0.1.0", api=2)
    commit(repo, "feat(alpha)!: new api (#41)")
    (repo / "plugins" / "alpha" / "README.md").write_text("docs\n")
    commit(repo, "docs(alpha): readme (#42)")
    serve_title(monkeypatch, "docs(alpha): readme")
    assert pc.metadata(repo, queue_env(base, 42)) == []


def test_the_merge_queue_fails_a_raise_in_this_entry(repo, monkeypatch):
    write_plugin(repo, "alpha", version="0.1.0", api=1)
    base = commit(repo, "base")
    (repo / "plugins" / "alpha" / "README.md").write_text("docs\n")
    commit(repo, "docs(alpha): readme (#41)")
    write_plugin(repo, "alpha", version="0.1.0", api=2)
    commit(repo, "feat(alpha): new api (#42)")
    serve_title(monkeypatch, "feat(alpha): new api")
    problems = pc.metadata(repo, queue_env(base, 42))
    assert len(problems) == 1 and "slopvac_api goes from 1 to 2" in problems[0]


def test_the_merge_queue_refuses_a_merge_commit(repo, monkeypatch):
    write_plugin(repo, "alpha", version="0.1.0", api=1)
    base = commit(repo, "base")
    git(repo, "checkout", "-q", "-b", "side")
    write_plugin(repo, "alpha", version="0.1.0", api=2)
    commit(repo, "side")
    git(repo, "checkout", "-q", "main")
    (repo / "README.md").write_text("other\n")
    commit(repo, "main")
    git(repo, "merge", "-q", "--no-ff", "-m", "merge", "side")
    serve_title(monkeypatch, "feat(alpha)!: x")
    with pytest.raises(pc.CheckError, match="one parent"):
        pc.metadata(repo, queue_env(base, 42))


def test_a_raise_with_a_major_bump_passes(repo):
    base = raise_api(repo, head_version="1.0.0")
    env = dirs_env(base)
    assert pc.metadata(repo, env) == []


def test_a_new_plugin_passes_the_api_check(repo):
    base = commit(repo, "base")
    write_plugin(repo, "alpha", api=5)
    commit(repo, "head")
    assert pc.metadata(repo, dirs_env(base)) == []


def test_no_raise_never_reads_the_title(repo, monkeypatch):
    write_plugin(repo, "alpha", api=2)
    base = commit(repo, "base")
    write_plugin(repo, "alpha", version="0.1.1", api=2)
    commit(repo, "head")

    def refuse(*args):
        raise AssertionError("the title was fetched")

    monkeypatch.setattr(pc, "gh", refuse)
    env = {"EVENT_NAME": "merge_group", "DIRS": '["alpha"]', "BASE_SHA": base}
    assert pc.metadata(repo, env) == []


SHA = "0123456789abcdef0123456789abcdef01234567"


@pytest.mark.parametrize(
    ("ref", "number"),
    [
        (f"gh-readonly-queue/main/pr-42-{SHA}", 42),
        (f"refs/heads/gh-readonly-queue/main/pr-7-{SHA}", 7),
    ],
)
def test_the_merge_queue_ref_gives_the_pr_number(ref, number):
    assert pc.queue_pr_number(ref) == number


@pytest.mark.parametrize(
    "ref", ["", "main", f"gh-readonly-queue/main/pr-0-{SHA}", "gh-readonly-queue/main/pr-4-abc"]
)
def test_a_ref_that_is_not_a_queue_ref_fails(ref):
    with pytest.raises(pc.CheckError):
        pc.queue_pr_number(ref)


@pytest.mark.parametrize(
    ("event", "number"),
    [("pull_request", 7), ("merge_group", 42)],
)
def test_both_events_read_the_title_from_the_api(repo, monkeypatch, event, number):
    base = raise_api(repo)
    calls = serve_title(monkeypatch, "feat(alpha)!: new api")
    env = dirs_env(base) if event == "pull_request" else queue_env(base, number)
    assert pc.metadata(repo, env) == []
    assert calls == [("api", f"repos/slopvac/slopvac/pulls/{number}")]


def run_metadata(repo: Path, monkeypatch, env: dict[str, str]) -> int:
    for key, value in env.items():
        monkeypatch.setenv(key, value)
    return pc.main(["--root", str(repo), "metadata"])


@pytest.mark.parametrize("event", ["pull_request", "merge_group"])
@pytest.mark.parametrize(
    ("text", "error"),
    [
        pytest.param(json.dumps({"number": 7}), "has no string title", id="missing-title"),
        pytest.param(json.dumps({"title": None}), "has no string title", id="null-title"),
        pytest.param(json.dumps({"title": ["feat!: x"]}), "has no string title", id="list-title"),
        pytest.param(json.dumps(["feat!: x"]), "has no string title", id="not-an-object"),
        pytest.param("feat(alpha)!: new api\n", "is not JSON", id="not-json"),
    ],
)
def test_a_pull_request_without_a_string_title_fails_the_job(
    repo, monkeypatch, capsys, event, text, error
):
    base = raise_api(repo)
    serve_pull(monkeypatch, text)
    env = dirs_env(base) if event == "pull_request" else queue_env(base, 7)
    assert run_metadata(repo, monkeypatch, env) == 1
    out = capsys.readouterr().out
    assert f"::error::pull request 7 {error}" in out


@pytest.mark.parametrize("event", ["pull_request", "merge_group"])
def test_a_pulls_api_failure_fails_the_job(repo, monkeypatch, capsys, event):
    base = raise_api(repo)

    def fail(*args: str) -> str:
        raise pc.CheckError("gh api repos/slopvac/slopvac/pulls/7 failed: HTTP 502")

    monkeypatch.setattr(pc, "gh", fail)
    env = dirs_env(base) if event == "pull_request" else queue_env(base, 7)
    assert run_metadata(repo, monkeypatch, env) == 1
    assert "::error::gh api repos/slopvac/slopvac/pulls/7 failed" in capsys.readouterr().out


# --- the release leg --------------------------------------------------------------


def release_listing(*pages: list[object]) -> str:
    """What `gh api --paginate --slurp` prints: a JSON list of the pages."""
    return json.dumps(list(pages))


def rel(tag: object, draft: object = False, prerelease: object = False) -> dict[str, object]:
    return {"tag_name": tag, "draft": draft, "prerelease": prerelease, "assets": []}


def serve_listing(monkeypatch, text: str) -> list[tuple[str, ...]]:
    calls: list[tuple[str, ...]] = []

    def fake_gh(*args: str) -> str:
        calls.append(args)
        return text

    monkeypatch.setattr(pc, "gh", fake_gh)
    return calls


@pytest.mark.parametrize(
    "text",
    [
        release_listing([]),
        release_listing(
            [rel("v2.9.0"), rel("plugin-alpha-v1.0.0")],
            [rel("v3.1.0", draft=True), rel("v3.2.0", prerelease=True)],
        ),
    ],
)
def test_no_v3_release_skips_with_a_notice(monkeypatch, capsys, tmp_path, text):
    serve_listing(monkeypatch, text)
    assert pc.release({"REPO": "slopvac/slopvac"}, tmp_path) == {"found": "false"}
    assert "::notice::slopvac/slopvac has no published v3 release" in capsys.readouterr().out


def test_the_newest_stable_v3_tag_wins(monkeypatch):
    calls = serve_listing(
        monkeypatch,
        release_listing(
            [rel("v3.2.0"), rel("v3.10.1")],
            [rel("v3.9.0"), rel("v2.9.9"), rel("v3.11.0-rc.1"), rel("v3.12.0", draft=True)],
        ),
    )
    assert pc.latest_v3_tag("slopvac/slopvac") == "v3.10.1"
    assert calls == [("api", "--paginate", "--slurp", "repos/slopvac/slopvac/releases")]


@pytest.mark.parametrize(
    "text",
    [
        pytest.param("v3.1.0\n", id="not-json"),
        pytest.param("[]", id="no-page"),
        pytest.param('{"message": "Not Found"}', id="not-a-list"),
        pytest.param(json.dumps([rel("v3.1.0")]), id="page-not-a-list"),
        pytest.param(release_listing(["v3.1.0"]), id="record-not-an-object"),
        pytest.param(
            release_listing([{"draft": False, "prerelease": False}]), id="missing-tag-name"
        ),
        pytest.param(release_listing([rel(310)]), id="tag-name-not-a-string"),
        pytest.param(
            release_listing([{"tag_name": "v3.1.0", "prerelease": False}]), id="missing-draft"
        ),
        pytest.param(release_listing([rel("v3.1.0", draft="false")]), id="draft-not-a-bool"),
        pytest.param(
            release_listing([rel("v3.1.0", prerelease=None)]), id="prerelease-not-a-bool"
        ),
        pytest.param(
            release_listing([{"tag_name": "v3.1.0", "draft": False, "prerelease": False}]),
            id="missing-assets",
        ),
        pytest.param(
            release_listing([{**rel("v3.1.0"), "assets": {}}]), id="assets-not-a-list"
        ),
        pytest.param(
            release_listing([rel("v3.1.0")], [rel("v3.0.0", draft=0)]), id="bad-later-page"
        ),
    ],
)
def test_a_malformed_release_listing_fails_the_job(monkeypatch, capsys, tmp_path, text):
    serve_listing(monkeypatch, text)
    monkeypatch.setenv("REPO", "slopvac/slopvac")
    assert pc.main(["release", "--dest", str(tmp_path)]) == 1
    out = capsys.readouterr().out
    assert "::error::the release listing" in out
    assert "::notice::" not in out


def test_an_api_error_fails_the_job(monkeypatch, capsys, tmp_path):
    def broken(argv, **kwargs):
        return subprocess.CompletedProcess(argv, 1, "", "HTTP 502: Bad Gateway")

    monkeypatch.setattr(pc.subprocess, "run", broken)
    monkeypatch.setenv("REPO", "slopvac/slopvac")
    assert pc.main(["release", "--dest", str(tmp_path)]) == 1
    assert "::error::gh api --paginate failed: HTTP 502" in capsys.readouterr().out


def fake_release(
    monkeypatch, tmp_path: Path, digest: str | None = None, exit_code: int = 0
) -> None:
    """Serve a v3.1.0 archive whose binary prints its version."""
    name = "slopvac-aarch64-unknown-linux-gnu.tar.gz"
    buffer = io.BytesIO()
    script = f"#!/bin/sh\necho slopvac 3.1.0\nexit {exit_code}\n".encode()
    with tarfile.open(fileobj=buffer, mode="w:gz") as tar:
        info = tarfile.TarInfo("slopvac-aarch64-unknown-linux-gnu/slopvac")
        info.size = len(script)
        info.mode = 0o755
        tar.addfile(info, io.BytesIO(script))
    archive = buffer.getvalue()

    def fake_gh(*args):
        if args[0] == "api":
            return release_listing([rel("v3.1.0")])
        dest = Path(args[args.index("--dir") + 1])
        (dest / name).write_bytes(archive)
        sha = digest or hashlib.sha256(archive).hexdigest()
        (dest / f"{name}.sha256").write_text(f"{sha}  {name}\n")
        (dest / f"{name}.minisig").write_text("signature\n")
        return ""

    monkeypatch.setattr(pc, "gh", fake_gh)
    monkeypatch.setattr(pc, "runner_target", lambda: "aarch64-unknown-linux-gnu")


def test_a_verified_release_gives_its_binary(monkeypatch, tmp_path):
    fake_release(monkeypatch, tmp_path)
    checked = []
    monkeypatch.setattr(pc, "verify_signature", lambda a, v: checked.append((a.name, v)))
    out = pc.release({"REPO": "slopvac/slopvac"}, tmp_path)
    assert out["found"] == "true" and out["tag"] == "v3.1.0"
    assert Path(out["bin"]).name == "slopvac"
    assert checked == [("slopvac-aarch64-unknown-linux-gnu.tar.gz", "3.1.0")]


def test_a_checksum_mismatch_fails(monkeypatch, tmp_path):
    fake_release(monkeypatch, tmp_path, digest="0" * 64)
    monkeypatch.setattr(pc, "verify_signature", lambda a, v: None)
    with pytest.raises(pc.CheckError, match="does not match"):
        pc.release({"REPO": "slopvac/slopvac"}, tmp_path)


def test_a_release_binary_whose_version_exits_non_zero_fails(monkeypatch, tmp_path):
    fake_release(monkeypatch, tmp_path, exit_code=3)
    monkeypatch.setattr(pc, "verify_signature", lambda a, v: None)
    with pytest.raises(pc.CheckError, match="exited 3"):
        pc.release({"REPO": "slopvac/slopvac"}, tmp_path)


MINISIGN = shutil.which(os.environ.get("MINISIGN_REAL", "minisign"))
# The archive, signature and key that crates/slopvac-update verifies; see its README.md.
UPDATE_FIXTURES = ROOT / "crates" / "slopvac-update" / "tests" / "fixtures"


@pytest.fixture
def minisign(monkeypatch):
    """The real minisign CLI for release_signing; CI fails without it instead of skipping."""
    if MINISIGN is None:
        message = "minisign is not installed (mise install provides it)"
        if os.environ.get("CI"):
            pytest.fail(message)
        pytest.skip(message)
    monkeypatch.setenv("MINISIGN", MINISIGN)
    return MINISIGN


@pytest.fixture
def signed(monkeypatch, tmp_path, minisign):
    """A release archive signed for v3.1.0 with a throwaway key, as test_release_signing does."""
    monkeypatch.setenv("RUNNER_TEMP", str(tmp_path))
    pub, sec = tmp_path / "gen.pub", tmp_path / "gen.key"
    subprocess.run(
        [minisign, "-G", "-W", "-f", "-p", str(pub), "-s", str(sec)],
        check=True,
        capture_output=True,
        stdin=subprocess.DEVNULL,
    )
    directory = tmp_path / "artifacts"
    directory.mkdir()
    archive = directory / "slopvac-aarch64-unknown-linux-gnu.tar.gz"
    archive.write_bytes(b"archive")
    pc.release_signing.sign(directory, pub, {"MINISIGN_SECRET_KEY": sec.read_text()}, "3.1.0")
    monkeypatch.setattr(pc.release_signing, "PUBKEY", pub)
    return archive


def test_a_signed_archive_with_its_trusted_comment_passes(signed):
    pc.verify_signature(signed, "3.1.0")


def test_a_trusted_comment_for_another_release_fails(signed):
    with pytest.raises(pc.release_signing.SigningError, match="trusted comment"):
        pc.verify_signature(signed, "3.2.0")


def test_a_tampered_archive_fails_the_signature(signed):
    signed.write_bytes(b"evil")
    with pytest.raises(pc.release_signing.SigningError, match="signature check failed"):
        pc.verify_signature(signed, "3.1.0")


def test_the_checked_in_signed_fixture_passes_for_its_release(monkeypatch, minisign):
    monkeypatch.setattr(pc.release_signing, "PUBKEY", UPDATE_FIXTURES / "test-only.pub")
    pc.verify_signature(UPDATE_FIXTURES / "slopvac-x86_64-unknown-linux-gnu.tar.gz", "3.1.0")


@pytest.mark.parametrize("version", ["3.2.0", "3.1.1", "3.1.0-rc.1"])
def test_the_checked_in_signed_fixture_fails_for_another_release(
    monkeypatch, minisign, version
):
    monkeypatch.setattr(pc.release_signing, "PUBKEY", UPDATE_FIXTURES / "test-only.pub")
    archive = UPDATE_FIXTURES / "slopvac-x86_64-unknown-linux-gnu.tar.gz"
    with pytest.raises(pc.release_signing.SigningError, match="trusted comment"):
        pc.verify_signature(archive, version)


def test_the_checked_in_signed_fixture_fails_under_another_key(monkeypatch, minisign):
    # keys/slopvac-release.pub did not sign the test fixture.
    archive = UPDATE_FIXTURES / "slopvac-x86_64-unknown-linux-gnu.tar.gz"
    with pytest.raises(pc.release_signing.SigningError, match="signature check failed"):
        pc.verify_signature(archive, "3.1.0")


def test_a_signature_error_fails_the_release_leg(monkeypatch, tmp_path):
    fake_release(monkeypatch, tmp_path)

    def refuse(archive, version):
        raise pc.release_signing.SigningError("signature check failed for x")

    monkeypatch.setattr(pc, "verify_signature", refuse)
    with pytest.raises(pc.CheckError, match="v3.1.0: signature check failed"):
        pc.release({"REPO": "slopvac/slopvac"}, tmp_path)


# --- running the binary -----------------------------------------------------------


@pytest.mark.parametrize(
    ("codes", "expected"),
    [
        ({"validate": 0, "test": 0}, []),
        ({"validate": 1, "test": 0}, ["plugins/alpha: `plugins validate` failed with the HEAD binary (exit 1)"]),
        ({"validate": 0, "test": 2}, ["plugins/alpha: `plugins test` incomplete with the HEAD binary (exit 2)"]),
    ],
)
def test_any_exit_but_zero_fails(monkeypatch, tmp_path, codes, expected):
    calls = []

    def fake_execute(argv, env=None):
        calls.append(argv)
        return codes.get(argv[2], 0)

    monkeypatch.setattr(pc, "execute", fake_execute)
    monkeypatch.setattr(pc, "layout_digest", lambda layout: "sha256:same")
    (tmp_path / "plugins" / "alpha").mkdir(parents=True)
    problems = pc.run_checks(tmp_path, {"DIRS": '["alpha"]'}, "/bin/slopvac", "HEAD")
    assert problems == expected
    target = str(tmp_path / "plugins" / "alpha")
    assert calls[:2] == [
        ["/bin/slopvac", "plugins", "validate", target],
        ["/bin/slopvac", "plugins", "test", target],
    ]


def _run_builds(
    monkeypatch, tmp_path, digests, build_codes=(0, 0), probe=(0, ""), release=False
):
    """Run the checks with build mocked; return the problems and the build calls."""
    builds = []
    probes = []
    codes = iter(build_codes)
    reads = iter(digests)

    def fake_execute(argv, env=None):
        if argv[2] == "build":
            builds.append((argv, env))
            return next(codes)
        return 0

    def fake_probe(argv):
        probes.append(argv)
        return probe

    def fake_digest(layout):
        try:
            return next(reads)
        except StopIteration:
            raise pc.CheckError(f"{layout}: cannot read a manifest digest from index.json") from None

    monkeypatch.setattr(pc, "execute", fake_execute)
    monkeypatch.setattr(pc, "probe", fake_probe)
    monkeypatch.setattr(pc, "layout_digest", fake_digest)
    plugin = tmp_path / "plugins" / "alpha"
    plugin.mkdir(parents=True)
    (plugin / "slopvac-plugin.toml").write_text("x\n")
    problems = pc.run_checks(
        tmp_path, {"DIRS": '["alpha"]'}, "/bin/slopvac", "v3.1.0", release=release
    )
    if not release:
        assert probes == []
    return problems, builds


def test_equal_layout_digests_pass(monkeypatch, tmp_path):
    problems, builds = _run_builds(monkeypatch, tmp_path, ["sha256:aa", "sha256:aa"])
    assert problems == []
    assert len(builds) == 2
    # Each build runs in its own copy, so the second cannot reuse the first's layout.
    assert builds[0][0][3] != builds[1][0][3]
    argv, env = builds[0]
    assert argv[:3] == ["/bin/slopvac", "plugins", "build"]
    assert "--to" in argv and "--key-id" in argv
    assert argv[argv.index("--to") + 1].startswith("oci://")
    assert re.fullmatch(r"[0-9A-F]{16}", argv[argv.index("--key-id") + 1])
    assert env["SOURCE_DATE_EPOCH"] == pc.BUILD_EPOCH


def test_differing_layout_digests_name_plugin_label_and_both(monkeypatch, tmp_path):
    problems, _ = _run_builds(monkeypatch, tmp_path, ["sha256:aa", "sha256:bb"])
    assert len(problems) == 1
    for part in ("plugins/alpha", "v3.1.0", "sha256:aa", "sha256:bb"):
        assert part in problems[0]


def test_a_failing_build_is_a_problem(monkeypatch, tmp_path):
    problems, builds = _run_builds(monkeypatch, tmp_path, [], build_codes=(1,))
    assert len(problems) == 1
    for part in ("plugins/alpha", "v3.1.0", "attempt 1", "exit 1", "unavailable"):
        assert part in problems[0]
    assert len(builds) == 1


def test_second_attempt_failure_keeps_first_digest(monkeypatch, tmp_path):
    problems, builds = _run_builds(monkeypatch, tmp_path, ["sha256:aa"], build_codes=(0, 1))
    assert len(builds) == 2
    assert len(problems) == 1
    for part in ("attempt 2", "first sha256:aa", "second unavailable", "exit 1"):
        assert part in problems[0]


def test_missing_index_keeps_other_plugins_problems(monkeypatch, tmp_path):
    def fake_execute(argv, env=None):
        return 1 if argv[2] == "validate" and argv[3].endswith("alpha") else 0

    def fake_digest(layout):
        raise pc.CheckError(f"{layout}: cannot read a manifest digest from index.json: gone")

    monkeypatch.setattr(pc, "execute", fake_execute)
    monkeypatch.setattr(pc, "layout_digest", fake_digest)
    for name in ("alpha", "beta"):
        (tmp_path / "plugins" / name).mkdir(parents=True)
    problems = pc.run_checks(tmp_path, {"DIRS": '["alpha", "beta"]'}, "/bin/slopvac", "HEAD")
    assert any("alpha" in p and "`plugins validate`" in p for p in problems)
    assert any("alpha" in p and "attempt 1" in p and "index.json" in p for p in problems)
    assert any("beta" in p and "attempt 1" in p and "index.json" in p for p in problems)


UNKNOWN = (2, "error[usage]: unrecognized subcommand 'build'\n")


def test_release_without_plugins_build_is_skipped_with_notice(monkeypatch, tmp_path, capsys):
    problems, builds = _run_builds(monkeypatch, tmp_path, [], probe=UNKNOWN, release=True)
    assert problems == []
    assert builds == []
    assert "::notice::" in capsys.readouterr().out


def test_head_binary_always_builds_and_is_never_probed(monkeypatch, tmp_path):
    # A HEAD binary that lost `plugins build` must fail the job, not skip with a notice.
    problems, builds = _run_builds(
        monkeypatch, tmp_path, [], build_codes=(2,), probe=UNKNOWN, release=False
    )
    assert len(builds) == 1
    assert len(problems) == 1 and "attempt 1" in problems[0]


def test_release_probe_failing_otherwise_is_a_problem(monkeypatch, tmp_path):
    problems, builds = _run_builds(
        monkeypatch, tmp_path, [], probe=(101, "thread 'main' panicked\n"), release=True
    )
    assert builds == []
    assert len(problems) == 1
    for part in ("plugins/alpha", "v3.1.0", "exit 101"):
        assert part in problems[0]


@pytest.mark.parametrize(
    "probe",
    [
        # A panic that merely mentions the phrase is not clap's usage answer.
        (101, "thread 'main' panicked: unrecognized subcommand 'build'\n"),
        # The usage exit about another subcommand does not mean `build` is missing.
        (2, "error[usage]: unrecognized subcommand 'plugins'\n"),
        # The phrase outside an error line does not count.
        (2, "note: unrecognized subcommand 'build'\n"),
    ],
)
def test_incidental_unknown_subcommand_text_is_a_problem(monkeypatch, tmp_path, probe):
    problems, builds = _run_builds(monkeypatch, tmp_path, [], probe=probe, release=True)
    assert builds == []
    assert len(problems) == 1


def test_supported_release_build_that_fails_still_blocks(monkeypatch, tmp_path):
    problems, _ = _run_builds(
        monkeypatch, tmp_path, [], build_codes=(1,), probe=(0, "Usage"), release=True
    )
    assert len(problems) == 1


def test_top_level_target_that_is_not_a_directory_is_refused(tmp_path):
    for make in (
        lambda p: p.write_text("file"),
        lambda p: p.symlink_to(tmp_path),
    ):
        src = tmp_path / f"src{make.__code__.co_firstlineno}{id(make)}"
        src.mkdir()
        make(src / "target")
        with pytest.raises(pc.BuildFailed, match="not a directory"):
            pc.copy_inputs(src, tmp_path / f"dst-{src.name}")


def test_nested_target_is_copied_and_top_level_target_is_not(tmp_path):
    src = tmp_path / "src"
    (src / "src" / "target").mkdir(parents=True)
    (src / "src" / "target" / "x").write_text("keep")
    (src / "target" / "plugin").mkdir(parents=True)
    (src / "target" / "plugin" / "old").write_text("drop")
    dst = tmp_path / "dst"
    pc.copy_inputs(src, dst)
    assert (dst / "src" / "target" / "x").read_text() == "keep"
    assert not (dst / "target").exists()


def test_symlinks_are_preserved_not_followed(tmp_path):
    src = tmp_path / "src"
    src.mkdir()
    (src / "dangling").symlink_to(tmp_path / "nowhere")
    (src / "out").symlink_to(tmp_path)
    dst = tmp_path / "dst"
    pc.copy_inputs(src, dst)
    assert (dst / "dangling").is_symlink()
    assert (dst / "out").is_symlink()


def test_layout_digest_reads_the_index_manifest(tmp_path):
    good = "sha256:" + "ab" * 32
    (tmp_path / "index.json").write_text(json.dumps({"manifests": [{"digest": good}]}))
    assert pc.layout_digest(tmp_path) == good
    (tmp_path / "index.json").write_text("{}")
    with pytest.raises(pc.CheckError, match="index.json"):
        pc.layout_digest(tmp_path)


@pytest.mark.parametrize("digest", ["", "sha256:ab", "sha512:" + "ab" * 64, 7])
def test_layout_digest_refuses_a_malformed_digest(tmp_path, digest):
    # Two builds that write the same malformed digest must not pass as equal.
    (tmp_path / "index.json").write_text(json.dumps({"manifests": [{"digest": digest}]}))
    with pytest.raises(pc.CheckError, match="sha256 OCI digest"):
        pc.layout_digest(tmp_path)


def test_tool_output_is_escaped_line_by_line(capsys):
    code = pc.execute(["sh", "-c", "echo ok; echo '::warning::pwned' >&2; exit 4"])
    assert code == 4
    assert capsys.readouterr().out.splitlines() == ["ok", "%3A%3Awarning%3A%3Apwned"]


def test_run_refuses_a_symlinked_plugin_directory(monkeypatch, tmp_path):
    monkeypatch.setattr(pc, "execute", lambda argv, env=None: 0)
    (tmp_path / "plugins" / "real").mkdir(parents=True)
    (tmp_path / "plugins" / "alpha").symlink_to("real")
    with pytest.raises(pc.CheckError, match="plugins/alpha is not a directory"):
        pc.run_checks(tmp_path, {"DIRS": '["alpha"]'}, "/bin/slopvac", "HEAD")


# --- wiring into test.yml ---------------------------------------------------------


def test_the_plugins_class_covers_the_plugin_tree_and_the_helper():
    assert {"plugins/**", "scripts/ci/plugins_check.py", "tests/test_plugins_check.py"} <= set(
        CLASSES["plugins"]
    )
    assert JOBS["changes"]["outputs"]["plugins"] == "${{ steps.filter.outputs.plugins }}"


def test_the_steps_route_on_their_class_and_the_job_skips_drafts_and_pushes():
    assert JOB["needs"] == "changes"

    def job_runs(event: str, draft: bool) -> bool:
        return evaluate_expr(
            JOB["if"],
            {"github.event_name": event, "github.event.pull_request.draft": draft},
        )

    assert job_runs("pull_request", False)
    assert job_runs("merge_group", False)
    assert not job_runs("pull_request", True)
    assert not job_runs("push", False)
    for step in ROUTED:
        for force_all, plugins, runs in [
            ("false", "false", False),
            ("true", "false", True),
            ("false", "true", True),
        ]:
            context = {
                **SETUP_OK,
                "needs.changes.outputs.force_all": force_all,
                "needs.changes.outputs.plugins": plugins,
            }
            assert evaluate_expr(step["if"], context) is runs, (step["run"], context)
            # A failed earlier step of another part does not stop them.
            assert evaluate_expr(step["if"], context, status="failure") is runs


def test_the_cargo_cache_follows_the_selection_and_saves_only_on_main():
    for changed, runs in [("true", True), ("false", False)]:
        context = {"steps.select.outputs.changed": changed}
        assert evaluate_expr(CACHE["if"], context) is runs
    # nightly.yml (plugins-check) saves the same key on main; tests/test_nightly_cache_writers.py
    # checks that both sides agree.
    assert CACHE["with"]["save-if"] == "${{ github.ref == 'refs/heads/main' }}"
    order = JOB["steps"]
    assert order.index(CACHE) < order.index(BUILD)


def test_the_gate_needs_the_job_that_holds_the_checks():
    assert "fast-checks" in JOBS["ci-gate"]["needs"]
    assert "plugins" not in JOBS
    plan_step = next(s for s in JOBS["changes"]["steps"] if s.get("id") == "plan")
    assert plan_step["env"]["PLUGINS"] == "${{ steps.filter.outputs.plugins }}"
    from tests.test_ci_routing import selected

    assert "fast-checks" in selected({"plugins"})
    assert "fast-checks" in selected({"docs"})
    assert "fast-checks" in selected({"force_all"}, "merge_group")


def test_the_job_holds_read_only_permissions_and_no_other_secret():
    # fast-checks sets no permissions of its own, so it holds the workflow's read-only grant.
    assert "permissions" not in JOB
    assert TEST["permissions"] == {"contents": "read", "pull-requests": "read"}
    text = yaml.safe_dump(JOB)
    assert set(re.findall(r"secrets\.(\w+)", text)) <= {"GITHUB_TOKEN"}


def test_the_job_name_is_no_required_context():
    # The main ruleset requires `ci-gate / verdict` and `license/cla`. This job reports
    # through ci-gate, so its own name must not shadow either.
    assert JOB["name"] not in {"ci-gate / verdict", "license/cla"}


def test_the_steps_pin_actions_drop_credentials_and_fetch_the_history():
    uses = [step["uses"] for step in [*STEPS, CACHE] if "uses" in step]
    assert uses and all(re.fullmatch(r"[\w./-]+@[0-9a-f]{40}", u) for u in uses)
    checkout = next(s for s in JOB["steps"] if s.get("uses", "").startswith("actions/checkout@"))
    assert checkout["with"]["persist-credentials"] is False
    # The title check and the selection read the base commit: the fetch deepens the shallow
    # checkout after it and before them, in the job's own step order.
    order = JOB["steps"]
    at = {name: next(i for i, s in enumerate(order) if s is step) for name, step in
          (("checkout", checkout), ("fetch", FETCH), ("title", TITLE), ("select", SELECT))}
    assert at["checkout"] < at["fetch"] < at["title"]
    assert at["fetch"] < at["select"]
    assert int(JOB["timeout-minutes"]) > 0


def test_no_event_text_is_inlined_into_a_run_script():
    assert all("${{" not in step.get("run", "") for step in STEPS)


def test_the_metadata_step_passes_the_pr_number_and_no_title():
    # The helper reads the title through the API, so a re-run sees a corrected title.
    env = METADATA["env"]
    assert env["PR_NUMBER"] == "${{ github.event.pull_request.number }}"
    assert env["QUEUE_REF"] == "${{ github.event.merge_group.head_ref }}"
    assert "PR_TITLE" not in env
    assert not [value for value in env.values() if "title" in value]


def test_the_build_and_release_steps_run_only_for_a_changed_plugin():
    for step in CHANGED:
        for changed, runs in [("true", True), ("false", False), ("", False)]:
            context = {**SETUP_OK, "steps.select.outputs.changed": changed}
            assert evaluate_expr(step["if"], context) is runs, (step, changed)
    for found, runs in [("true", True), ("false", False), ("", False)]:
        context = {**SETUP_OK, "steps.release.outputs.found": found}
        assert evaluate_expr(RELEASE_LEG["if"], context) is runs
    # The step ids that the conditions read are the ones the steps carry.
    assert SELECT["id"] == "select"
    assert DOWNLOAD["id"] == "release"
