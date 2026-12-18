"""The `cli-rc-wheel` launch recipe in docs/journeys/README.md keeps its isolation promises.

The recipe is documentation that a validator runs verbatim, so these tests read its shell block
and check the order of its commands.
"""

from __future__ import annotations

import re
import shutil
import socket
import subprocess
import sys
from pathlib import Path

import pytest

README = Path(__file__).resolve().parents[1] / "docs" / "journeys" / "README.md"
MOVED_DIRS = ("HOME", "XDG_CONFIG_HOME", "XDG_CACHE_HOME", "XDG_DATA_HOME", "XDG_STATE_HOME")


def recipe_lines() -> list[str]:
    text = README.read_text(encoding="utf-8")
    section = text.split("### `cli-rc-wheel`", 1)[1]
    block = re.search(r"```sh\n(.*?)\n```", section, re.DOTALL)
    assert block, "cli-rc-wheel has no sh block"
    return block.group(1).splitlines()


def first_index(lines: list[str], prefix: str) -> int:
    for number, line in enumerate(lines):
        if line.startswith(prefix):
            return number
    raise AssertionError(f"recipe has no line starting with {prefix!r}")


def test_home_and_xdg_move_into_scratch_before_the_first_uv_call():
    lines = recipe_lines()
    first_uv = first_index(lines, "uv ")
    for name in MOVED_DIRS:
        assert first_index(lines, f"export {name}=") < first_uv, name
    assert first_index(lines, "export TMPDIR=") < first_uv
    mkdir = first_index(lines, "mkdir -p")
    assert mkdir < first_uv
    assert all(f'"${name}"' in lines[mkdir] for name in MOVED_DIRS + ("TMPDIR",))


def deny_wrapper() -> str:
    text = "\n".join(recipe_lines())
    match = re.search(r"cat > \"\$JROOT/bin/deny\" <<'EOF'\n(.*?)\nEOF\n", text, re.DOTALL)
    assert match, "the recipe writes no $JROOT/bin/deny wrapper"
    return match.group(1) + "\n"


def test_recipe_installs_a_deny_wrapper_and_proves_it_before_any_step():
    lines = recipe_lines()
    assert first_index(lines, 'chmod +x "$JROOT/bin/deny"') < first_index(lines, 'cd "$JROOT/work"')
    assert first_index(lines, 'export DENY="$JROOT/bin/deny"') < first_index(lines, 'cd "$JROOT/work"')
    probe = first_index(lines, 'if "$DENY"')
    assert probe < first_index(lines, 'cd "$JROOT/work"')
    assert first_index(lines, "uv pip install") < first_index(lines, 'export DENY=')


def _can_unshare_net() -> bool:
    return (
        sys.platform.startswith("linux")
        and shutil.which("unshare") is not None
        and subprocess.run(["unshare", "--map-root-user", "--net", "true"], check=False).returncode
        == 0
    )


CONNECT = (
    "import socket, sys\n"
    "socket.create_connection(('127.0.0.1', int(sys.argv[1])), 2).close()\n"
)


def test_deny_wrapper_blocks_a_connection_that_the_host_allows(tmp_path):
    if not _can_unshare_net():
        pytest.skip("needs Linux unshare with user and network namespaces")
    deny = tmp_path / "deny"
    deny.write_text(deny_wrapper(), encoding="utf-8")
    deny.chmod(0o755)
    with socket.socket() as server:
        server.bind(("127.0.0.1", 0))
        server.listen(1)
        port = str(server.getsockname()[1])
        command = [sys.executable, "-c", CONNECT, port]
        assert subprocess.run(command, check=False).returncode == 0
        assert subprocess.run([str(deny), *command], check=False).returncode != 0
        assert subprocess.run([str(deny), "true"], check=False).returncode == 0


def test_deny_wrapper_fails_closed_on_an_unknown_platform(tmp_path):
    deny = tmp_path / "deny"
    deny.write_text(deny_wrapper(), encoding="utf-8")
    deny.chmod(0o755)
    stub = tmp_path / "bin"
    stub.mkdir()
    uname = stub / "uname"
    uname.write_text("#!/bin/sh\necho Plan9\n", encoding="utf-8")
    uname.chmod(0o755)
    result = subprocess.run(
        [str(deny), "true"],
        env={"PATH": f"{stub}:/usr/bin:/bin"},
        capture_output=True,
        check=False,
    )
    assert result.returncode == 125
