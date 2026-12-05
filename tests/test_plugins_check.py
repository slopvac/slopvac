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

ROOT = Path(__file__).resolve().parents[1]
TEST = yaml.safe_load((ROOT / ".github" / "workflows" / "test.yml").read_text())
CLASSES = yaml.safe_load((ROOT / ".github" / "ci-paths.yml").read_text())
JOBS = TEST["jobs"]
JOB = JOBS["plugins"]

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
    return {"EVENT_NAME": "pull_request", "PR_BASE_SHA": base, **extra}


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


@pytest.mark.parametrize("version", ["1.0", "01.0.0", "v1.0.0", "1.0.0-"])
def test_a_version_that_is_not_semver_fails(version):
    problems = pc.version_problems("alpha", pc.Manifest(version, 1), None)
    assert len(problems) == 1 and "is not SemVer" in problems[0]


def test_metadata_reads_the_plugin_files(repo):
    base = commit(repo, "base")
    write_plugin(repo, "alpha", version="0.2.0", changelog="## 0.1.0\n")
    commit(repo, "head")
    env = pr_env(base, DIRS='["alpha"]', BASE_SHA=base, PR_TITLE="feat(alpha): x")
    problems = pc.metadata(repo, env)
    assert len(problems) == 1 and "top version heading is 0.1.0" in problems[0]


def dirs_env(base: str, **extra: str) -> dict[str, str]:
    return pr_env(base, DIRS='["alpha"]', BASE_SHA=base, PR_TITLE="feat(alpha): x", **extra)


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


def test_a_raise_without_a_breaking_title_fails(repo):
    base = raise_api(repo)
    env = pr_env(base, DIRS='["alpha"]', BASE_SHA=base, PR_TITLE="feat(alpha): new api")
    problems = pc.metadata(repo, env)
    assert len(problems) == 1
    assert "slopvac_api goes from 1 to 2" in problems[0]


@pytest.mark.parametrize("title", ["feat(alpha)!: new api", "feat!: new api"])
def test_a_raise_with_a_breaking_title_passes(repo, title):
    base = raise_api(repo)
    env = pr_env(base, DIRS='["alpha"]', BASE_SHA=base, PR_TITLE=title)
    assert pc.metadata(repo, env) == []


@pytest.mark.parametrize("title", ["feat()!: new api", "feat(alpha): new api!", "feat!:new api"])
def test_a_title_that_is_not_a_breaking_form_fails_a_raise(repo, title):
    base = raise_api(repo)
    env = pr_env(base, DIRS='["alpha"]', BASE_SHA=base, PR_TITLE=title)
    assert len(pc.metadata(repo, env)) == 1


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
    monkeypatch.setattr(pc, "gh", lambda *args: "docs(alpha): readme\n")
    assert pc.metadata(repo, queue_env(base, 42)) == []


def test_the_merge_queue_fails_a_raise_in_this_entry(repo, monkeypatch):
    write_plugin(repo, "alpha", version="0.1.0", api=1)
    base = commit(repo, "base")
    (repo / "plugins" / "alpha" / "README.md").write_text("docs\n")
    commit(repo, "docs(alpha): readme (#41)")
    write_plugin(repo, "alpha", version="0.1.0", api=2)
    commit(repo, "feat(alpha): new api (#42)")
    monkeypatch.setattr(pc, "gh", lambda *args: "feat(alpha): new api\n")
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
    monkeypatch.setattr(pc, "gh", lambda *args: "feat(alpha)!: x\n")
    with pytest.raises(pc.CheckError, match="one parent"):
        pc.metadata(repo, queue_env(base, 42))


def test_a_raise_with_a_major_bump_passes(repo):
    base = raise_api(repo, head_version="1.0.0")
    env = pr_env(base, DIRS='["alpha"]', BASE_SHA=base, PR_TITLE="chore(main): release alpha 1.0.0")
    assert pc.metadata(repo, env) == []


def test_a_new_plugin_passes_the_api_check(repo):
    base = commit(repo, "base")
    write_plugin(repo, "alpha", api=5)
    commit(repo, "head")
    env = pr_env(base, DIRS='["alpha"]', BASE_SHA=base, PR_TITLE="feat(alpha): add")
    assert pc.metadata(repo, env) == []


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


def test_the_merge_queue_reads_the_title_from_the_api(repo, monkeypatch):
    base = raise_api(repo)
    calls = []

    def fake_gh(*args):
        calls.append(args)
        return "feat(alpha)!: new api\n"

    monkeypatch.setattr(pc, "gh", fake_gh)
    env = {
        "EVENT_NAME": "merge_group",
        "DIRS": '["alpha"]',
        "BASE_SHA": base,
        "QUEUE_REF": f"gh-readonly-queue/main/pr-42-{SHA}",
        "REPO": "slopvac/slopvac",
    }
    assert pc.metadata(repo, env) == []
    assert calls == [("api", "repos/slopvac/slopvac/pulls/42", "--jq", ".title")]


# --- the release leg --------------------------------------------------------------


def test_no_v3_release_skips_with_a_notice(monkeypatch, capsys, tmp_path):
    monkeypatch.setattr(pc, "gh", lambda *args: "v2.9.0\nplugin-alpha-v1.0.0\n")
    assert pc.release({"REPO": "slopvac/slopvac"}, tmp_path) == {"found": "false"}
    assert "::notice::slopvac/slopvac has no published v3 release" in capsys.readouterr().out


def test_the_newest_stable_v3_tag_wins(monkeypatch):
    monkeypatch.setattr(pc, "gh", lambda *args: "v3.2.0\nv3.10.1\nv3.9.0\nv2.9.9\nv3.11.0-rc.1\n")
    assert pc.latest_v3_tag("slopvac/slopvac") == "v3.10.1"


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
            return "v3.1.0\n"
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

    def fake_execute(argv):
        calls.append(argv)
        return codes[argv[2]]

    monkeypatch.setattr(pc, "execute", fake_execute)
    (tmp_path / "plugins" / "alpha").mkdir(parents=True)
    problems = pc.run_checks(tmp_path, {"DIRS": '["alpha"]'}, "/bin/slopvac", "HEAD")
    assert problems == expected
    target = str(tmp_path / "plugins" / "alpha")
    assert calls == [
        ["/bin/slopvac", "plugins", "validate", target],
        ["/bin/slopvac", "plugins", "test", target],
    ]


def test_tool_output_is_escaped_line_by_line(capsys):
    code = pc.execute(["sh", "-c", "echo ok; echo '::warning::pwned' >&2; exit 4"])
    assert code == 4
    assert capsys.readouterr().out.splitlines() == ["ok", "%3A%3Awarning%3A%3Apwned"]


def test_run_refuses_a_symlinked_plugin_directory(monkeypatch, tmp_path):
    monkeypatch.setattr(pc, "execute", lambda argv: 0)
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


def test_the_job_routes_on_its_class_and_skips_drafts_and_pushes():
    condition = " ".join(JOB["if"].split())
    assert JOB["needs"] == "changes"
    assert "github.event.pull_request.draft != true" in condition
    assert "github.event_name != 'push'" in condition
    assert "needs.changes.outputs.force_all == 'true'" in condition
    assert "needs.changes.outputs.plugins == 'true'" in condition


def test_the_gate_needs_and_expects_the_job():
    gate = JOBS["gate"]
    assert "plugins" in gate["needs"]
    step = gate["steps"][0]
    assert step["env"]["PLUGINS"] == "${{ needs.changes.outputs.plugins }}"
    assert '"plugins": force_all or plugins,' in step["run"]


def test_the_job_holds_read_only_permissions_and_no_other_secret():
    assert JOB["permissions"] == {"contents": "read", "pull-requests": "read"}
    text = yaml.safe_dump(JOB)
    assert set(re.findall(r"secrets\.(\w+)", text)) <= {"GITHUB_TOKEN"}


def test_the_required_check_names_are_unchanged():
    names = {job: spec.get("name") for job, spec in JOBS.items()}
    assert names["gate"] == "Tests gate"
    assert names["lint-gate-compat"] == "gate"
    assert names["security-gate-compat"] == "security-gate"
    assert JOB["name"] not in {"Tests gate", "gate", "security-gate", "license/cla"}


def test_the_job_pins_actions_and_drops_credentials():
    uses = [step["uses"] for step in JOB["steps"] if "uses" in step]
    assert uses and all(re.fullmatch(r"[\w./-]+@[0-9a-f]{40}", u) for u in uses)
    checkout = next(s for s in JOB["steps"] if s.get("uses", "").startswith("actions/checkout@"))
    assert checkout["with"]["persist-credentials"] is False
    assert checkout["with"]["fetch-depth"] == 0
    assert int(JOB["timeout-minutes"]) > 0


def test_no_event_text_is_inlined_into_a_run_script():
    assert all("${{" not in step.get("run", "") for step in JOB["steps"])


def test_the_build_and_release_steps_run_only_for_a_changed_plugin():
    gated = {
        step["name"]: step.get("if")
        for step in JOB["steps"]
        if step.get("name") not in {
            "Checkout",
            "Install the pinned toolchain",
            "Select the changed plugins",
        }
    }
    release_leg = "Validate and test with the release binary"
    assert gated.pop(release_leg) == "steps.release.outputs.found == 'true'"
    assert set(gated.values()) == {"steps.select.outputs.changed == 'true'"}

