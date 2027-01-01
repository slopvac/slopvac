"""vendor/pcre2-sys/update-pcre2 replaces `upstream/` only with a complete, patched tree.

Each test runs a copy of the script offline: a fake `curl` on `PATH` prints a small release
archive with the file list of the script, and a fake `mv` can stop the update between the two
moves of its publication.
"""

from __future__ import annotations

import io
import os
import re
import shutil
import stat
import subprocess
import tarfile
from pathlib import Path

import pytest

ROOT = Path(__file__).resolve().parents[1]
SCRIPT = ROOT / "vendor" / "pcre2-sys" / "update-pcre2"
SOURCE = SCRIPT.read_text(encoding="utf-8")


def script_value(pattern: str) -> str:
    """The first group of `pattern` in the script."""
    found = re.search(pattern, SOURCE, re.MULTILINE | re.DOTALL)
    assert found is not None, pattern
    return found.group(1)


VERSION = script_value(r'^version="([^"]+)"$')
NEEDED = script_value(r"^needed=\((.*?)^\)$").split()
REAL_MV = shutil.which("mv") or "/bin/mv"

RELEASE_MATCH_C = "line 1\nline 2\nline 3\n"
PATCHED_MATCH_C = "line 1\npatched\nline 3\n"
OLD_TREE = {"src/pcre2_match.c": "old\n", "LICENCE.md": "old licence\n"}

APPLYING_PATCH = """\
--- a/src/pcre2_match.c
+++ b/src/pcre2_match.c
@@ -1,3 +1,3 @@
 line 1
-line 2
+patched
 line 3
"""
REJECTED_PATCH = APPLYING_PATCH.replace(" line 3", " not in the release")

# `mv` that, when FAKE_MV_STOP is set, sends that signal to the update as it moves the stage to
# `upstream/` and fails, as if the update were stopped between its two moves.
FAKE_MV = """\
#!/usr/bin/env bash
if [[ -n "${FAKE_MV_STOP:-}" && "$1" == */stage && "$2" == upstream ]]; then
  kill -"$FAKE_MV_STOP" "$PPID"
  exit 1
fi
exec "$REAL_MV" "$@"
"""
FAKE_CURL = '#!/usr/bin/env bash\ncat "$FAKE_PCRE2_ARCHIVE"\n'


def release_archive(path: Path) -> None:
    """A PCRE2 release archive with every file that the script copies."""
    top = f"pcre2-{VERSION}"
    files = {f"{top}/src/{name}": f"{name}\n" for name in NEEDED}
    files[f"{top}/src/pcre2_match.c"] = RELEASE_MATCH_C
    for name in ("pcre2_chartables.c.dist", "config.h.generic", "pcre2.h.generic"):
        files[f"{top}/src/{name}"] = f"{name}\n"
    files[f"{top}/deps/sljit/sljit_src/sljitLir.c"] = "sljit\n"
    files[f"{top}/LICENCE.md"] = "licence\n"
    with tarfile.open(path, "w:gz") as archive:
        for name, text in files.items():
            data = text.encode()
            info = tarfile.TarInfo(name)
            info.size = len(data)
            archive.addfile(info, io.BytesIO(data))


def tree(path: Path) -> dict[str, str]:
    return {
        str(file.relative_to(path)): file.read_text(encoding="utf-8")
        for file in sorted(path.rglob("*"))
        if file.is_file()
    }


def executable(path: Path, text: str) -> None:
    path.write_text(text, encoding="utf-8")
    path.chmod(path.stat().st_mode | stat.S_IXUSR)


@pytest.fixture
def crate(tmp_path: Path) -> Path:
    """A copy of the script beside an `upstream/` of OLD_TREE, and the fake tools."""
    crate = tmp_path / "pcre2-sys"
    (crate / "patches").mkdir(parents=True)
    shutil.copy2(SCRIPT, crate / "update-pcre2")
    for name, text in OLD_TREE.items():
        (crate / "upstream" / name).parent.mkdir(parents=True, exist_ok=True)
        (crate / "upstream" / name).write_text(text, encoding="utf-8")
    bin_dir = tmp_path / "bin"
    bin_dir.mkdir()
    executable(bin_dir / "curl", FAKE_CURL)
    executable(bin_dir / "mv", FAKE_MV)
    release_archive(tmp_path / "release.tar.gz")
    return crate


def update(crate: Path, stop: str = "") -> subprocess.CompletedProcess[str]:
    env = {
        **os.environ,
        "PATH": f"{crate.parent / 'bin'}{os.pathsep}{os.environ['PATH']}",
        "REAL_MV": REAL_MV,
        "FAKE_PCRE2_ARCHIVE": str(crate.parent / "release.tar.gz"),
        "FAKE_MV_STOP": stop,
    }
    return subprocess.run(
        ["bash", str(crate / "update-pcre2")],
        env=env,
        capture_output=True,
        text=True,
        check=False,
    )


def released_tree(match_c: str) -> dict[str, str]:
    expected = {f"src/{name}": f"{name}\n" for name in NEEDED}
    expected["src/pcre2_match.c"] = match_c
    expected["src/pcre2_chartables.c"] = "pcre2_chartables.c.dist\n"
    expected["include/config.h"] = "config.h.generic\n"
    expected["include/pcre2.h"] = "pcre2.h.generic\n"
    expected["deps/sljit/sljit_src/sljitLir.c"] = "sljit\n"
    expected["LICENCE.md"] = "licence\n"
    return expected


def assert_no_update_left(crate: Path) -> None:
    """No stage, lock or previous tree is left under tmp/updates."""
    assert list((crate / "tmp" / "updates").iterdir()) == []


@pytest.mark.parametrize(
    ("patches", "match_c"),
    [
        pytest.param({"0001-fix.patch": APPLYING_PATCH}, PATCHED_MATCH_C, id="a_patch"),
        pytest.param({}, RELEASE_MATCH_C, id="no_patches"),
    ],
)
def test_an_update_publishes_the_patched_release(
    crate: Path, patches: dict[str, str], match_c: str
) -> None:
    for name, text in patches.items():
        (crate / "patches" / name).write_text(text, encoding="utf-8")
    result = update(crate)
    assert result.returncode == 0, result.stderr
    assert tree(crate / "upstream") == released_tree(match_c)
    assert_no_update_left(crate)


def test_a_patch_that_does_not_apply_leaves_upstream_unchanged(crate: Path) -> None:
    (crate / "patches" / "0001-fix.patch").write_text(REJECTED_PATCH, encoding="utf-8")
    result = update(crate)
    assert result.returncode == 1
    assert "0001-fix.patch does not apply" in result.stderr
    assert tree(crate / "upstream") == OLD_TREE
    assert_no_update_left(crate)


def test_an_update_stopped_between_its_moves_restores_upstream(crate: Path) -> None:
    result = update(crate, stop="TERM")
    assert result.returncode != 0
    assert tree(crate / "upstream") == OLD_TREE
    assert_no_update_left(crate)


def test_the_next_update_recovers_from_one_killed_between_its_moves(crate: Path) -> None:
    killed = update(crate, stop="KILL")
    assert killed.returncode != 0
    # The killed update had no chance to restore the old tree, which it left under tmp/.
    assert not (crate / "upstream").exists()
    assert tree(crate / "tmp" / "updates" / "previous-upstream") == OLD_TREE
    # The next update takes over the dead update's lock and restores the old tree first, so
    # that it stays even when this update fails too.
    (crate / "patches" / "0001-fix.patch").write_text(REJECTED_PATCH, encoding="utf-8")
    failed = update(crate)
    assert failed.returncode == 1
    assert "restored upstream" in failed.stderr
    assert tree(crate / "upstream") == OLD_TREE
    assert_no_update_left(crate)


def test_an_update_does_not_run_while_another_holds_the_lock(crate: Path) -> None:
    lock = crate / "tmp" / "updates" / "publish.lock"
    lock.mkdir(parents=True)
    # This process is alive, so the lock is not stale.
    (lock / "pid").write_text(f"{os.getpid()}\n", encoding="utf-8")
    result = update(crate)
    assert result.returncode == 1
    assert "another update holds" in result.stderr
    assert tree(crate / "upstream") == OLD_TREE
    assert (lock / "pid").read_text(encoding="utf-8") == f"{os.getpid()}\n"
