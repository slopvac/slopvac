"""Row C5 of docs/contract/policies.md section 4, through a real terminal.

A piped stdout never reaches the `TERM` check in `crates/slopvac/src/color.rs`, so these tests
give the binary a pseudo-terminal as stdout. `TERM=dumb` must give output with no escape byte and
nothing outside ASCII. The control runs the same command under a normal `TERM` and must colour.
"""

from __future__ import annotations

import os
import select
import subprocess
import sys
from pathlib import Path

import pytest
from tests.real_binary import slopvac_binary  # noqa: F401  (fixture)

ESC = b"\x1b"
SLOPPY = "It is worth noting that we delve into a rich tapestry.\n"


def run_on_terminal(binary: Path, project: Path, term: str) -> tuple[int, bytes]:
    """Run `slopvac lint a.md` with a pseudo-terminal as stdout; return (exit code, bytes)."""
    if sys.platform == "win32":
        pytest.skip("the pty module does not exist on Windows")
    import pty

    primary, secondary = pty.openpty()
    env = {"PATH": os.environ.get("PATH", ""), "TERM": term, "HOME": str(project)}
    try:
        with subprocess.Popen(
            [str(binary), "lint", "a.md"],
            stdin=subprocess.DEVNULL,
            stdout=secondary,
            stderr=subprocess.DEVNULL,
            env=env,
            cwd=project,
        ) as proc:
            os.close(secondary)
            secondary = -1
            chunks: list[bytes] = []
            while True:
                # A dead child closes the secondary end; the guard only stops a hang.
                if not select.select([primary], [], [], 30)[0]:
                    proc.kill()
                    pytest.fail("no output or hangup from the binary on the terminal")
                try:
                    chunk = os.read(primary, 4096)
                except OSError:  # Linux reports the hangup as EIO
                    break
                if not chunk:
                    break
                chunks.append(chunk)
            return proc.wait(), b"".join(chunks)
    finally:
        os.close(primary)
        if secondary >= 0:
            os.close(secondary)


@pytest.fixture
def project(tmp_path: Path) -> Path:
    (tmp_path / "slopvac.toml").write_text('schema_version = 3\nprofile = "normal"\n', "utf-8")
    (tmp_path / "a.md").write_text(SLOPPY, "utf-8")
    return tmp_path


@pytest.mark.conformance("C5")
def test_term_dumb_on_a_terminal_has_no_escape_bytes_and_is_ascii(slopvac_binary, project):  # noqa: F811
    code, out = run_on_terminal(slopvac_binary, project, "dumb")
    assert code == 1  # the document fails, so the run reached the report
    assert out, "the report is empty"
    assert ESC not in out
    assert out.isascii()


def test_normal_term_on_a_terminal_colours(slopvac_binary, project):  # noqa: F811
    code, out = run_on_terminal(slopvac_binary, project, "xterm-256color")
    assert code == 1
    assert ESC + b"[" in out
