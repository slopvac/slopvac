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

REPO_ROOT = Path(__file__).resolve().parents[1]
README = REPO_ROOT / "docs" / "journeys" / "README.md"
MOVED_DIRS = (
    "HOME",
    "XDG_CONFIG_HOME",
    "XDG_CACHE_HOME",
    "XDG_DATA_HOME",
    "XDG_STATE_HOME",
)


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


def test_recipe_makes_its_scratch_directory_from_an_explicit_template():
    lines = recipe_lines()
    assert 'JROOT="$(mktemp -d "${TMPDIR:-/tmp}/journey.XXXXXX")"' in lines


def deny_wrapper() -> str:
    text = "\n".join(recipe_lines())
    match = re.search(
        r"cat > \"\$JROOT/bin/deny\" <<'EOF'\n(.*?)\nEOF\n", text, re.DOTALL
    )
    assert match, "the recipe writes no $JROOT/bin/deny wrapper"
    return match.group(1) + "\n"


def test_recipe_installs_a_deny_wrapper_and_proves_it_before_any_step():
    lines = recipe_lines()
    assert first_index(lines, 'chmod +x "$JROOT/bin/deny"') < first_index(
        lines, 'cd "$JROOT/work"'
    )
    assert first_index(lines, 'export DENY="$JROOT/bin/deny"') < first_index(
        lines, 'cd "$JROOT/work"'
    )
    probe = first_index(lines, 'if ! "$VENV/bin/python" "$JROOT/bin/probe.py" "$DENY"')
    assert probe < first_index(lines, 'cd "$JROOT/work"')
    assert "exit 125" in lines[probe + 1]
    assert first_index(lines, "uv pip install") < first_index(lines, "export DENY=")


CONNECT = (
    "import socket, sys\n"
    "socket.create_connection(('127.0.0.1', int(sys.argv[1])), 2).close()\n"
)


def _can_unshare_net() -> bool:
    return (
        sys.platform.startswith("linux")
        and shutil.which("unshare") is not None
        and subprocess.run(
            ["unshare", "--map-root-user", "--net", "true"], check=False
        ).returncode
        == 0
    )


def _script(recipe_text: str, name: str) -> str:
    match = re.search(
        rf"cat > \"\$JROOT/bin/{name}\" <<'EOF'\n(.*?)\nEOF\n", recipe_text, re.DOTALL
    )
    assert match, f"the recipe writes no $JROOT/bin/{name}"
    return match.group(1) + "\n"


def probe_script() -> str:
    return _script("\n".join(recipe_lines()), "probe.py")


def run_probe(tmp_path: Path, wrapper: str) -> int:
    """Run the recipe's probe against a wrapper script, as the recipe does."""
    probe = tmp_path / "probe.py"
    probe.write_text(probe_script(), encoding="utf-8")
    deny = tmp_path / "deny"
    deny.write_text(wrapper, encoding="utf-8")
    deny.chmod(0o755)
    return subprocess.run([sys.executable, str(probe), str(deny)], check=False).returncode


def test_probe_accepts_the_real_wrapper_on_linux(tmp_path):
    if not _can_unshare_net():
        pytest.skip("needs Linux unshare with user and network namespaces")
    assert run_probe(tmp_path, deny_wrapper()) == 0


def test_probe_rejects_a_pass_through_wrapper(tmp_path):
    assert run_probe(tmp_path, '#!/bin/sh\nexec "$@"\n') != 0


def test_probe_rejects_a_wrapper_that_never_runs_the_probe(tmp_path):
    assert run_probe(tmp_path, "#!/bin/sh\nexit 0\n") != 0


def test_probe_rejects_a_wrapper_whose_probe_fails_to_start(tmp_path):
    assert run_probe(tmp_path, "#!/bin/sh\nexit 1\n") != 0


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


def _stub_env(tmp_path: Path, unshare_body: str) -> dict[str, str]:
    stub = tmp_path / "bin"
    stub.mkdir(exist_ok=True)
    # `id` reports root so the wrapper takes its unshare path, which the stub replaces,
    # whatever user and systemd --user manager the host test run has.
    for name, body in (("uname", "echo Linux"), ("id", "echo 0"), ("unshare", unshare_body)):
        tool = stub / name
        tool.write_text(f"#!/bin/sh\n{body}\n", encoding="utf-8")
        tool.chmod(0o755)
    return {"PATH": f"{stub}:/usr/bin:/bin", "TMPDIR": str(tmp_path)}


def _write_deny(tmp_path: Path) -> Path:
    deny = tmp_path / "deny"
    deny.write_text(deny_wrapper(), encoding="utf-8")
    deny.chmod(0o755)
    return deny


def test_deny_wrapper_maps_a_failed_sandbox_setup_to_125_and_skips_the_payload(tmp_path):
    deny = _write_deny(tmp_path)
    env = _stub_env(tmp_path, "exit 1")
    marker = tmp_path / "payload-ran"
    result = subprocess.run(
        [str(deny), "touch", str(marker)], env=env, capture_output=True, check=False
    )
    assert result.returncode == 125
    assert not marker.exists()


def test_deny_wrapper_passes_the_payload_status_through_after_a_good_setup(tmp_path):
    deny = _write_deny(tmp_path)
    # A fake unshare that drops its own flags and runs the rest, so setup succeeds.
    env = _stub_env(tmp_path, 'shift; exec "$@"')
    for status in (1, 3):
        result = subprocess.run(
            [str(deny), "sh", "-c", f"exit {status}"],
            env=env,
            capture_output=True,
            check=False,
        )
        assert result.returncode == status


def test_deny_wrapper_uses_one_sandbox_invocation(tmp_path):
    deny = _write_deny(tmp_path)
    calls = tmp_path / "calls"
    env = _stub_env(tmp_path, f'echo x >> "{calls}"; shift; exec "$@"')
    subprocess.run([str(deny), "true"], env=env, capture_output=True, check=False)
    assert calls.read_text(encoding="utf-8").count("x") == 1


def test_recipe_creates_home_xdg_and_tmpdir_under_jroot_before_the_first_uv_call(
    tmp_path,
):
    lines = recipe_lines()
    script = "\n".join(lines[: first_index(lines, "uv ") + 1])
    stub = tmp_path / "bin"
    stub.mkdir()
    record = tmp_path / "record"
    uv = stub / "uv"
    uv.write_text(
        "#!/bin/sh\n"
        'if [ ! -e "$RECORD" ]; then\n'
        "  for name in HOME XDG_CONFIG_HOME XDG_CACHE_HOME XDG_DATA_HOME XDG_STATE_HOME TMPDIR; do\n"
        '    eval "value=\\${$name-}"\n'
        '    printf "%s=%s\\n" "$name" "$value" >> "$RECORD"\n'
        '    [ -d "$value" ] && printf "%s exists\\n" "$name" >> "$RECORD"\n'
        "  done\n"
        "fi\n"
        "exit 0\n",
        encoding="utf-8",
    )
    uv.chmod(0o755)
    outer = tmp_path / "outer"
    outer.mkdir()
    result = subprocess.run(
        ["sh", "-eu", "-c", script],
        env={
            "PATH": f"{stub}:/usr/bin:/bin",
            "TMPDIR": str(outer),
            "RECORD": str(record),
            "REPO": str(REPO_ROOT),
        },
        capture_output=True,
        text=True,
        check=False,
    )
    assert result.returncode == 0, result.stderr
    (jroot,) = outer.iterdir()
    seen = record.read_text(encoding="utf-8").splitlines()
    for name in MOVED_DIRS + ("TMPDIR",):
        value = next(
            (line.split("=", 1)[1] for line in seen if line.startswith(f"{name}=")), ""
        )
        assert value.startswith(f"{jroot}/"), f"{name}={value!r} is not under {jroot}"
        assert f"{name} exists" in seen, f"{name} does not exist at the first uv call"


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


def test_reset_then_relaunch_from_the_original_environment_starts_a_new_scratch_directory(
    tmp_path,
):
    lines = recipe_lines()
    launch = "\n".join(lines[: first_index(lines, "uv ")])
    stub = tmp_path / "bin"
    stub.mkdir()
    outer = tmp_path / "outer"
    outer.mkdir()
    env = {"PATH": f"{stub}:/usr/bin:/bin", "TMPDIR": str(outer), "REPO": str(REPO_ROOT)}
    reset = launch + '\nprintf "%s\\n" "$JROOT"\nrm -rf "$JROOT"\nexit 0\n'
    roots = []
    for _ in range(2):
        result = subprocess.run(
            ["sh", "-eu", "-c", reset],
            env=env,
            capture_output=True,
            text=True,
            check=False,
        )
        assert result.returncode == 0, result.stderr
        roots.append(result.stdout.strip())
    assert roots[0] != roots[1]
    assert all(Path(root).parent == outer for root in roots)
    assert list(outer.iterdir()) == []

    stale = launch + '\nrm -rf "$JROOT"\n' + launch + "\n"
    result = subprocess.run(
        ["sh", "-eu", "-c", stale], env=env, capture_output=True, check=False
    )
    assert result.returncode != 0
