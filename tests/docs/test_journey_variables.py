"""Journey Preconditions name variables that the `cli-rc-wheel` recipe must set (R0J-003)."""

from __future__ import annotations

import re
import subprocess
from pathlib import Path

import pytest

JOURNEYS = Path(__file__).resolve().parents[2] / "docs" / "journeys"
SH_BLOCK = re.compile(r"^```(?:sh|bash)\n(.*?)^```$", re.S | re.M)
ASSIGN = re.compile(r"(?:^|[\s;(])(?:export\s+|local\s+)?([A-Za-z_][A-Za-z0-9_]*)=", re.M)
FOR_VAR = re.compile(r"\bfor (\w+) in")
# `: "${NAME:?why}"` declares an operator-supplied input and fails closed when it is unset;
# `: "${NAME:=default}"` sets a default. Both make the name known to later lines.
DECLARED = re.compile(r"\$\{([A-Za-z_][A-Za-z0-9_]*):[?=]")
USE = re.compile(r"\$\{?([A-Z_][A-Z0-9_]*)")
ENVIRONMENT = {"HOME", "PATH", "PWD", "TMPDIR", "OPTIND"}


def recipe() -> str:
    text = (JOURNEYS / "README.md").read_text()
    match = re.search(r"### `cli-rc-wheel`.*?^```sh\n(.*?)^```$", text, re.S | re.M)
    assert match, "cli-rc-wheel recipe not found"
    return match.group(1)


def assigned(text: str) -> set[str]:
    return set(ASSIGN.findall(text)) | set(FOR_VAR.findall(text)) | set(DECLARED.findall(text))


# Only a top-level source line counts: one indented under a branch may never run.
SOURCES_HELPER = re.compile(r'^\.\s+"\$JLIB"\s*$')


def uncommented(text: str) -> str:
    return "\n".join(line for line in text.splitlines() if not line.lstrip().startswith("#"))


def unset_variables(code: str, recipe_set: set[str], helper: str) -> set[str]:
    """Variables `code` reads that neither it, the recipe, nor an earlier-sourced helper sets."""
    # The journey text is not comment-stripped: a `#` line inside a heredoc is data.
    known = assigned(code) | recipe_set
    from_helper = assigned(uncommented(helper))
    unset: set[str] = set()
    sourced = False
    for line in code.splitlines():
        unset |= set(USE.findall(line)) - known - (from_helper if sourced else set())
        sourced = sourced or bool(SOURCES_HELPER.match(line))
    return unset


def test_every_uppercase_variable_a_journey_uses_is_set_by_recipe_or_journey() -> None:
    recipe_set = assigned(recipe()) | ENVIRONMENT
    helper = (JOURNEYS / "lib" / "sv.sh").read_text()
    missing: dict[str, list[str]] = {}
    for journey in sorted(JOURNEYS.glob("J*/journey.md")):
        code = "\n".join(SH_BLOCK.findall(journey.read_text()))
        unset = unset_variables(code, recipe_set, helper)
        if unset:
            missing[journey.parent.name] = sorted(unset)
    assert missing == {}


@pytest.mark.parametrize(
    ("code", "helper", "expected"),
    [
        ('. "$JLIB"\necho "$SV_PTY"', "SV_PTY=/x/pty.sh\n", set()),
        ('echo "$SV_PTY"', "SV_PTY=/x/pty.sh\n", {"SV_PTY"}),
        ('. "$JLIB"\necho "$VAR"', "# run as: VAR=value cmd\n", {"VAR"}),
        ('echo "$SV_PTY"\n. "$JLIB"', "SV_PTY=/x/pty.sh\n", {"SV_PTY"}),
        ('if false; then\n  . "$JLIB"\nfi\necho "$SV_PTY"', "SV_PTY=/x/pty.sh\n", {"SV_PTY"}),
        ('cat <<EOF\n# generated for $UNDECLARED\nEOF', "", {"UNDECLARED"}),
    ],
    ids=[
        "sourced-helper-sets-it",
        "helper-not-sourced",
        "helper-comment-only",
        "read-before-source",
        "source-in-a-branch",
        "heredoc-hash-line-read",
    ],
)
def test_only_a_sourced_helper_and_real_assignments_set_a_variable(code: str, helper: str, expected: set[str]) -> None:
    assert unset_variables(code, {"JLIB"}, helper) == expected


def guard() -> str:
    """The recipe up to the scratch directory: variables and file checks, before any install."""
    return recipe().split("JROOT=")[0]


def run_guard(repo: str, tail: str = "", cwd: Path | None = None, **env: str) -> subprocess.CompletedProcess[str]:
    script = guard() + tail
    return subprocess.run(["sh", "-c", script], env={"PATH": "/usr/bin:/bin", "REPO": repo, **env}, capture_output=True, text=True, check=False, cwd=cwd)


@pytest.mark.parametrize("name", ["REPO", "JLIB", "JFIX", "JDIR"])
def test_recipe_derives_path_variables_from_the_checkout(name: str) -> None:
    repo = JOURNEYS.parents[1]
    done = run_guard(str(repo), f'printf %s "${name}"\n')
    assert done.returncode == 0, done.stderr
    expected = {
        "REPO": repo,
        "JLIB": repo / "docs/journeys/lib/sv.sh",
        "JFIX": repo / "docs/journeys/lib/jfixtures.py",
        "JDIR": repo / "docs/journeys/J09-lsp",
    }[name]
    assert Path(done.stdout) == expected.resolve()


def test_recipe_stops_when_repo_is_unset() -> None:
    script = "\n".join(ln for ln in recipe().splitlines() if ln.startswith(("set -eu", "case ", "REPO=")))
    done = subprocess.run(["sh", "-c", script], env={"PATH": "/usr/bin:/bin"}, capture_output=True, text=True, check=False)
    assert done.returncode != 0
    assert "REPO: set REPO to the slopvac checkout that holds docs/journeys" in done.stderr


LIB_FILES = ["docs/journeys/lib/sv.sh", "docs/journeys/lib/jfixtures.py", "docs/journeys/J09-lsp/lsp_client.py"]


@pytest.mark.parametrize("absent", LIB_FILES)
def test_recipe_stops_before_install_when_a_file_is_missing(tmp_path: Path, absent: str) -> None:
    for rel in LIB_FILES:
        if rel != absent:
            (tmp_path / rel).parent.mkdir(parents=True, exist_ok=True)
            (tmp_path / rel).write_text("")
    done = run_guard(str(tmp_path), "\necho REACHED_INSTALL\n")
    assert done.returncode == 1
    assert "REACHED_INSTALL" not in done.stdout
    assert f"missing: {tmp_path.resolve()}/{absent}" in done.stderr


def test_recipe_accepts_a_checkout_named_dash(tmp_path: Path) -> None:
    repo = JOURNEYS.parents[1].resolve()
    (tmp_path / "-").symlink_to(repo)
    done = run_guard("-", '\nprintf "%s" "$REPO"\n', cwd=tmp_path)
    assert done.returncode == 0, done.stderr
    assert done.stdout == str(repo)


def test_recipe_repo_is_one_line_with_relative_checkout_and_cdpath(tmp_path: Path) -> None:
    repo = JOURNEYS.parents[1].resolve()
    (tmp_path / "decoy" / "checkout").mkdir(parents=True)
    (tmp_path / "work").mkdir()
    (tmp_path / "work" / "checkout").symlink_to(repo)
    done = run_guard("checkout", '\nprintf "%s" "$REPO"\n', cwd=tmp_path / "work", CDPATH=str(tmp_path / "decoy"))
    assert done.returncode == 0, done.stderr
    assert done.stdout == str(repo)


def test_recipe_resolves_a_symlink_before_a_parent_step(tmp_path: Path) -> None:
    repo = JOURNEYS.parents[1].resolve()
    (tmp_path / "links").mkdir()
    (tmp_path / "links" / "docs").symlink_to(repo / "docs")
    done = run_guard(str(tmp_path / "links" / "docs" / ".."), '\nprintf "%s" "$REPO"\n')
    assert done.returncode == 0, done.stderr
    assert done.stdout == str(repo)


def test_shell_block_pattern_ignores_backticks_inside_a_block() -> None:
    text = "```sh\necho '```'\nX=1\n```\nprose\n```sh\nY=2\n```\n"
    assert SH_BLOCK.findall(text) == ["echo '```'\nX=1\n", "Y=2\n"]
