"""The `docs-released` item: user install surfaces pin no prerelease on a stable release."""

from __future__ import annotations

import importlib.util
import shutil
import subprocess
import sys
from pathlib import Path

import pytest

SCRIPT = Path(__file__).resolve().parents[1] / "scripts" / "release_gate.py"
SPEC = importlib.util.spec_from_file_location("release_gate", SCRIPT)
assert SPEC is not None and SPEC.loader is not None
gate = importlib.util.module_from_spec(SPEC)
sys.modules[SPEC.name] = gate
SPEC.loader.exec_module(gate)

ITEM = "docs-released"
STABLE, RC = "v3.0.0", "rc/v3.0.0-rc.14"
# Prerelease spellings that an earlier pattern missed: a version before a full stop or a
# comma, the PEP 440 aliases, separators and an implicit number, SemVer dotted numbers.
MISSED_FORMS = [
    "Install version 3.0.0rc14.",
    "Pin 3.0.0-rc.14, then upgrade.",
    "pip install slopvac==3.0.0c14",
    "pip install slopvac==3.0.0-rc14",
    "pip install slopvac==3.0.0.rc14",
    "pip install slopvac==3.0.0_rc14",
    "pip install slopvac==3.0.0rc",
    "pip install slopvac==3.0.0pre1",
    "pip install slopvac==3.0.0preview2",
    "pip install slopvac==3.1.0alpha1",
    "cargo install slopvac --version 3.1.0-alpha",
    "pip install slopvac==3.1.0-dev.3",
    "pip install slopvac==3.1.0dev",
    "cargo install slopvac --version 3.0.0-rc.1.2",
]


if shutil.which("git") is None:
    pytest.skip("git is not installed", allow_module_level=True)

# One clean file for each DOCS_SURFACES pattern, so an enforced run finds every surface.
CLEAN_SURFACES = {
    "README.md": "# slopvac\n\npip install slopvac==3.0.0\n",
    "crates/slopvac/PYPI.md": "# slopvac\n",
    "action.yml": "name: slopvac\n",
    "docs/ci/github.md": "uses: slopvac/slopvac@v3.0.0\n",
    "docs/hooks.md": "rev: v3.0.0\n",
    "docs/migrate-2-to-3.md": "# Migrate\n",
    "docs/guides/quick-start.md": "# Quick start\n",
    "plugins/terms/README.md": "# terms\n",
    "packages/slopvac-plugin/README.md": "# SDK\n",
}


def write(root: Path, files: dict[str, str | bytes]) -> None:
    for name, text in files.items():
        path = root / name
        path.parent.mkdir(parents=True, exist_ok=True)
        if isinstance(text, bytes):
            path.write_bytes(text)
        else:
            path.write_text(text, encoding="utf-8")


def git(root: Path, *args: str) -> str:
    done = subprocess.run(
        [
            "git", "-C", str(root), "-c", "user.name=t", "-c", "user.email=t@t",
            "-c", "commit.gpgsign=false", "-c", "tag.gpgsign=false", *args,
        ],
        capture_output=True, text=True, check=True, stdin=subprocess.DEVNULL,
    )
    return done.stdout.strip()


def tree(
    root: Path,
    files: dict[str, str | bytes],
    *,
    surfaces: dict[str, str] = CLEAN_SURFACES,
    tags: bool = True,
) -> Path:
    """`files` over a clean file for each surface, committed in a new repository. With
    `tags` the commit carries the stable tag and the annotated candidate tag."""
    write(root, {**surfaces, **files})
    git(root, "init", "-q")
    git(root, "add", "-A")
    git(root, "commit", "-q", "-m", "docs")
    if tags:
        git(root, "tag", STABLE)
        git(root, "tag", "-a", "-m", "candidate", RC)
    return root


def item(root: Path, tag: str | None, *, candidate: str | None = None, full: bool = False):
    return gate.check_docs_released(root, tag, candidate=candidate, full=full)


def readme_hits(text: str) -> list[str]:
    hits, unreadable = gate.docs_hits({"README.md": text.encode})
    assert unreadable == []
    return hits


@pytest.mark.parametrize(
    "line",
    [
        "pip install slopvac==3.0.0rc9",
        "uv tool install 'slopvac==3.0.0rc14'",
        "    version: 3.0.0-rc.14",
        "rev: rc/v3.0.0-rc.2",
        "pipx install slopvac==3.1.0b1",
        "pipx install slopvac==3.1.0a2",
        "cargo install slopvac --version 3.1.0-beta.1",
        "pip install slopvac==3.1.0.dev3",
        "Until 3.0.0 ships, install the Release Candidate.",
        "Release candidates are published to PyPI.",
        *MISSED_FORMS,
        # A Slopvac install pin's version, read with its own grammar: SemVer for cargo,
        # PEP 440 for the Python installers.
        "cargo install slopvac --version 3.1.0-nightly.1",
        "cargo install slopvac@3.1.0-nightly.1",
        "pip install slopvac==3.1rc1",
        "pip install 'slopvac[lsp]>=3.1b2'",
        "uv tool install slopvac==3!1.0a1",
        "- slopvac@3.1.0-beta",
        "uses: slopvac/slopvac@v3.1.0-nightly.1",
    ],
)
def test_a_prerelease_pin_or_candidate_wording_is_a_hit(line):
    assert [hit.split(":", 2)[1] for hit in readme_hits(f"# slopvac\n\n{line}\n")] == ["3"]


@pytest.mark.parametrize(
    "line",
    [
        "pip install slopvac==3.0.0",
        "uses: slopvac/slopvac@v3.0.0",
        "slopvac 3.0.0 reads slopvac.toml.",
        "Python 3.11.4 or later.",
        "Install version 3.0.0.",
        "pip install slopvac==3.0.0.post1",
        "image: python:3.13.1-alpine",
        "Released 3.0.0, 3.0.1 and 3.1.0.",
        "cargo install slopvac --version 3.1.0",
        "cargo install slopvac@3.1.0+build.5",
        "pip install slopvac==3.1",
        "pip install 'slopvac>=3.0,<4'",
        "pip install slopvac==",
        "- slopvac@3.0.0",
        "pip install other-tool==3.1rc1 && pip install slopvac==3.1",
    ],
)
def test_a_stable_pin_is_no_hit(line):
    assert readme_hits(f"{line}\n") == []


def test_a_prerelease_pin_fails_a_stable_tag(tmp_path):
    root = tree(tmp_path, {"README.md": "# slopvac\n\npip install slopvac==3.1rc1\n"})
    result = item(root, STABLE)
    assert result.status == gate.FAIL
    assert "README.md:3" in result.evidence


@pytest.mark.parametrize(
    "name",
    [
        "README.md",
        "crates/slopvac/PYPI.md",
        "action.yml",
        "docs/ci/gitlab.md",
        "docs/hooks.md",
        "docs/migrate-2-to-3.md",
        "docs/guides/quick-start.md",
        "docs/guides/nested/deep.toml",
        "plugins/terms/README.md",
        "packages/slopvac-plugin/README.md",
    ],
)
def test_every_surface_in_scope_is_read(tmp_path, name):
    root = tree(tmp_path, {name: "pip install slopvac==3.0.0rc1\n"})
    result = item(root, STABLE)
    assert result.status == gate.FAIL
    assert name in result.evidence


@pytest.mark.parametrize(
    "name",
    [
        "docs/release/candidates.md",
        "docs/ci/nested/notes.md",
        "docs/ci/notes.txt",
        "CHANGELOG.md",
        "plugins/terms/docs/usage.md",
        "crates/slopvac/README.md",
    ],
)
def test_files_outside_the_scope_are_not_read(tmp_path, name):
    root = tree(tmp_path, {name: "pip install slopvac==3.0.0rc1 (release candidate)\n"})
    assert item(root, STABLE).status == gate.PASS


def test_an_rc_run_only_reports_the_hits(tmp_path):
    root = tree(tmp_path, {"README.md": "pip install slopvac==3.0.0rc9\n"})
    result = item(root, RC)
    assert result.status == gate.PASS
    assert "README.md:1" in result.evidence


def test_an_untagged_commands_only_run_only_reports_the_hits(tmp_path):
    write(tmp_path, {**CLEAN_SURFACES, "README.md": "pip install slopvac==3.0.0rc9\n"})
    assert item(tmp_path, None).status == gate.PASS


def test_a_full_run_with_a_candidate_fails_on_a_hit(tmp_path):
    root = tree(tmp_path, {"README.md": "pip install slopvac==3.0.0rc9\n"})
    assert item(root, None, candidate=RC, full=True).status == gate.FAIL
    assert item(root, RC, candidate=RC, full=True).status == gate.FAIL


def test_a_candidate_without_full_mode_only_reports(tmp_path):
    write(tmp_path, {**CLEAN_SURFACES, "README.md": "pip install slopvac==3.0.0rc9\n"})
    assert item(tmp_path, None, candidate=RC, full=False).status == gate.PASS


def test_an_unreadable_surface_is_incomplete_when_enforced(tmp_path):
    root = tree(tmp_path, {"README.md": b"pip install slopvac\xff\n"})
    assert item(root, STABLE).status == gate.INCOMPLETE
    assert item(root, RC).status == gate.PASS


def test_a_tagged_symlinked_surface_is_incomplete_and_its_target_unread(tmp_path):
    root = tree(tmp_path, {"notes/pin.md": "pip install slopvac==3.0.0rc14\n"})
    (root / "README.md").unlink()
    (root / "README.md").symlink_to("notes/pin.md")
    git(root, "add", "-A")
    git(root, "commit", "-q", "-m", "link")
    git(root, "tag", "-f", STABLE)
    result = item(root, STABLE)
    assert result.status == gate.INCOMPLETE
    assert "README.md (a symlink)" in result.evidence
    assert "3.0.0rc14" not in result.evidence


def test_a_report_only_run_does_not_follow_a_symlinked_surface(tmp_path):
    outside, root = tmp_path / "outside", tmp_path / "checkout"
    write(outside, {"pin.md": "pip install slopvac==3.0.0rc14\n"})
    write(root, {**CLEAN_SURFACES})
    (root / "README.md").unlink()
    (root / "README.md").symlink_to(outside / "pin.md")
    shutil.rmtree(root / "docs" / "guides")
    (root / "docs" / "guides").symlink_to(outside, target_is_directory=True)
    result = item(root, RC)
    assert result.status == gate.PASS
    assert "README.md (a symlink)" in result.evidence
    assert "docs/guides/pin.md (a symlink)" in result.evidence
    assert "3.0.0rc14" not in result.evidence


def test_a_hit_outweighs_an_unreadable_surface(tmp_path):
    root = tree(
        tmp_path,
        {"README.md": b"\xff\n", "docs/hooks.md": "rev: v3.0.0-rc.1\n"},
    )
    assert item(root, STABLE).status == gate.FAIL


@pytest.mark.parametrize("absent", list(CLEAN_SURFACES))
def test_a_missing_surface_is_incomplete_when_enforced(tmp_path, absent):
    surfaces = {name: text for name, text in CLEAN_SURFACES.items() if name != absent}
    root = tree(tmp_path, {}, surfaces=surfaces)
    result = item(root, STABLE)
    assert result.status == gate.INCOMPLETE
    assert "no file for" in result.evidence
    assert item(root, None, candidate=RC, full=True).status == gate.INCOMPLETE
    assert item(root, RC).status == gate.PASS


def test_an_enforced_run_reads_the_tagged_commit_not_the_working_tree(tmp_path):
    root = tree(tmp_path, {"README.md": "pip install slopvac==3.0.0rc14\n"})
    # A clean-looking local edit, and a pinned surface removed from the checkout.
    write(root, {"README.md": "pip install slopvac==3.0.0\n"})
    result = item(root, None, candidate=RC, full=True)
    assert result.status == gate.FAIL
    assert "README.md:1" in result.evidence
    assert git(root, "rev-parse", "HEAD") in result.evidence
    assert item(root, STABLE).status == gate.FAIL
    assert item(root, RC).status == gate.PASS


def test_an_enforced_run_ignores_a_local_file_removal(tmp_path):
    root = tree(tmp_path, {"docs/hooks.md": "rev: v3.0.0-rc.14\n"})
    (root / "docs" / "hooks.md").unlink()
    assert item(root, None, candidate=RC, full=True).status == gate.FAIL


def test_an_enforced_run_ignores_a_local_pin_on_a_clean_candidate(tmp_path):
    root = tree(tmp_path, {})
    write(root, {"README.md": "pip install slopvac==3.0.0rc14\n"})
    assert item(root, None, candidate=RC, full=True).status == gate.PASS
    # A report-only run reads the working tree and lists the local pin.
    rc_run = item(root, RC)
    assert rc_run.status == gate.PASS
    assert "README.md:1" in rc_run.evidence


def test_an_enforced_run_whose_candidate_tag_does_not_resolve_is_incomplete(tmp_path):
    root = tree(tmp_path, {}, tags=False)
    result = item(root, None, candidate=RC, full=True)
    assert result.status == gate.INCOMPLETE
    assert "cannot read the install docs" in result.evidence


def test_a_stable_tag_not_created_yet_enforces_the_commit_it_will_tag(tmp_path):
    """The release creates the stable tag last, so its gate reads HEAD's committed files."""
    root = tree(tmp_path, {"README.md": "pip install slopvac==3.0.0rc9\n"}, tags=False)
    write(root, {"README.md": "pip install slopvac==3.0.0\n"})
    result = item(root, STABLE)
    assert result.status == gate.FAIL
    assert git(root, "rev-parse", "HEAD") in result.evidence
    assert "README.md:1" in result.evidence
    assert item(tree(tmp_path / "clean", {}, tags=False), STABLE).status == gate.PASS


def _refuse(argv):
    return subprocess.CompletedProcess(argv, 1, "", "not available in this test")


def test_run_gate_enforces_the_item_in_full_mode_and_on_a_stable_tag(tmp_path):
    root = tree(tmp_path, {"README.md": "pip install slopvac==3.0.0rc9\n"})
    write(root, {"README.md": "pip install slopvac==3.0.0\n"})
    evidence = tmp_path / "missing-evidence.toml"

    def docs_row(**kwargs):
        results = gate.run_gate({}, _refuse, evidence, docs_root=root, **kwargs)
        return {r.id: r.status for r in results}[ITEM]

    assert docs_row(candidate=RC) == gate.FAIL
    assert docs_row(commands_only=True, tag=STABLE) == gate.FAIL
    assert docs_row(commands_only=True, tag=RC, candidate=RC) == gate.PASS
    assert docs_row(commands_only=True, tag=RC) == gate.PASS
