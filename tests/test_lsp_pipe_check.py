"""scripts/ci/lsp_pipe_check.py pipes a corpus into `slopvac lsp` and judges each exit.

A stub binary stands in for slopvac: the first line of the input picks what it does, so each
case of the contract (exit 0, exit 1, exit 2, a hang, a panic) is one input file. The stub
tests pass `--sandbox none`; the bubblewrap path runs through a fake `bwrap` that records its
command line and runs what follows `--`, so the built command line is checked on any host.
"""

from __future__ import annotations

import contextlib
import importlib.util
import json
import os
import shutil
import stat
import sys
import time
from pathlib import Path

import pytest

ROOT = Path(__file__).resolve().parents[1]
SCRIPT = ROOT / "scripts" / "ci" / "lsp_pipe_check.py"

STUB = """#!/usr/bin/env python3
import os, signal, sys, time
if sys.argv[1:] == ["--version"]:
    print("slopvac 0.0.0-stub")
    sys.exit(0)
assert sys.argv[1:] == ["lsp"], sys.argv
mode = sys.stdin.readline().strip()
if mode == "env":
    # Compare resolved paths: macOS maps /var to /private/var.
    from pathlib import Path
    home = Path(os.environ["HOME"]).resolve()
    ok = (
        Path.cwd().resolve() == home.parent
        and all(
            Path(os.environ[name]).resolve().is_relative_to(home)
            for name in ("XDG_CONFIG_HOME", "XDG_CACHE_HOME", "XDG_DATA_HOME", "XDG_STATE_HOME")
        )
        and os.environ["SLOPVAC_OFFLINE"] == "1"
    )
    sys.exit(0 if ok else 3)
if mode == "escape":
    # A descendant that leaves the process group and keeps standard output open.
    child = os.fork()
    if child == 0:
        os.setsid()
        time.sleep(60)
        sys.exit(0)
    with open(sys.argv[0] + ".child", "w") as out:
        out.write(str(child))
    time.sleep(60)
if mode == "hang":
    child = os.fork()
    if child == 0:
        time.sleep(60)
        open(sys.argv[0] + ".natural-exit", "w").close()
        sys.exit(0)
    with open(sys.argv[0] + ".child", "w") as out:
        out.write(str(child))
    time.sleep(60)
if mode == "signal":
    os.kill(os.getpid(), signal.SIGSEGV)
    time.sleep(5)
if mode == "panic-signal":
    sys.stderr.write("thread 'main' panicked at src/x.rs:1:1:\\nboom\\n")
    sys.stderr.flush()
    os.kill(os.getpid(), signal.SIGSEGV)
    time.sleep(5)
if mode == "panic":
    sys.stderr.write("thread 'main' panicked at src/x.rs:1:1:\\nboom\\n")
    sys.exit(int(sys.stdin.readline() or 0))
sys.exit(int(mode))
"""


@pytest.fixture(scope="module")
def script():
    spec = importlib.util.spec_from_file_location("lsp_pipe_check", SCRIPT)
    assert spec is not None
    assert spec.loader is not None
    module = importlib.util.module_from_spec(spec)
    sys.modules[spec.name] = module
    spec.loader.exec_module(module)
    return module


@pytest.fixture
def stub(tmp_path: Path) -> Path:
    path = tmp_path / "slopvac-stub"
    path.write_text(STUB, encoding="utf-8")
    path.chmod(path.stat().st_mode | stat.S_IXUSR)
    return path


def args(stub: Path, directory: Path, *extra: str) -> list[str]:
    """The command line of an unsandboxed stub run."""
    return [
        "--binary",
        str(stub),
        "--corpus",
        str(directory),
        "--sandbox",
        "none",
        *extra,
    ]


def corpus(tmp_path: Path, files: dict[str, str]) -> Path:
    directory = tmp_path / "corpus"
    directory.mkdir()
    for name, text in files.items():
        (directory / name).write_text(text, encoding="utf-8")
    return directory


def test_exit_zero_one_and_two_pass(script, stub, tmp_path):
    directory = corpus(tmp_path, {"a": "0\n", "b": "1\n", "c": "2\n"})
    assert script.main(args(stub, directory)) == 0


def test_exit_three_fails_with_its_record(script, stub, tmp_path, capsys):
    directory = corpus(tmp_path, {"ok": "2\n", "bad": "3\n"})
    out = tmp_path / "failures.jsonl"
    code = script.main(args(stub, directory, "--json", str(out)))
    assert code == 1
    records = [json.loads(line) for line in out.read_text().splitlines()]
    assert [(r["kind"], r["exit_code"]) for r in records] == [("exit", 3)]
    assert records[0]["input"].endswith("bad")
    assert len(records[0]["sha256"]) == 64
    assert "2 inputs, 1 failed" in capsys.readouterr().out


def test_a_signal_death_fails(script, stub, tmp_path):
    directory = corpus(tmp_path, {"sig": "signal\n"})
    out = tmp_path / "failures.jsonl"
    assert script.main(args(stub, directory, "--json", str(out))) == 1
    record = json.loads(out.read_text())
    assert (record["kind"], record["exit_code"]) == ("signal", -11)


def test_an_exit_code_of_nine_fails(script, stub, tmp_path):
    directory = corpus(tmp_path, {"nine": "9\n"})
    assert script.main(args(stub, directory)) == 1


def test_a_panic_fails_even_with_exit_one(script, stub, tmp_path):
    directory = corpus(tmp_path, {"p": "panic\n1\n"})
    out = tmp_path / "failures.jsonl"
    assert script.main(args(stub, directory, "--json", str(out))) == 1
    record = json.loads(out.read_text())
    assert record["kind"] == "panic"
    assert record["exit_code"] == 1
    assert "panicked at" in record["stderr"]


def test_a_hang_is_killed_with_its_group_at_the_timeout(script, stub, tmp_path):
    directory = corpus(tmp_path, {"h": "hang\n"})
    out = tmp_path / "failures.jsonl"
    code = script.main(args(stub, directory, "--timeout", "1", "--json", str(out)))
    assert code == 1
    record = json.loads(out.read_text())
    assert (record["kind"], record["exit_code"]) == ("timeout", None)
    child = int((stub.parent / "slopvac-stub.child").read_text())
    deadline = time.monotonic() + 5
    while time.monotonic() < deadline:
        try:
            os.kill(child, 0)
        except ProcessLookupError:
            break
        time.sleep(0.05)
    else:
        os.kill(child, 9)
        pytest.fail("the grandchild outlived the group kill")
    # It was killed, not left to run out its 60 s sleep.
    assert not (stub.parent / "slopvac-stub.natural-exit").exists()


def test_the_process_runs_in_a_scratch_home_and_cwd(script, stub, tmp_path):
    directory = corpus(tmp_path, {"e": "env\n"})
    assert script.main(args(stub, directory)) == 0


def test_the_real_home_is_not_passed_on(script, monkeypatch, tmp_path):
    monkeypatch.setenv("HOME", "/real/home")
    monkeypatch.setenv("XDG_CONFIG_HOME", "/real/config")
    env = script.scratch_env(tmp_path)
    assert env["HOME"] == str(tmp_path)
    assert env["XDG_CONFIG_HOME"].startswith(str(tmp_path))
    assert "/real" not in "".join(env.values())


def test_only_regular_files_are_inputs(script, tmp_path):
    directory = corpus(tmp_path, {"a": "0\n"})
    (directory / "sub").mkdir()
    (directory / "link").symlink_to(directory / "a")
    assert [p.name for p in script.inputs(directory)] == ["a"]


def test_an_empty_corpus_or_a_missing_binary_is_incomplete(
    script, stub, tmp_path, capsys
):
    empty = corpus(tmp_path, {})
    assert script.main(["--binary", str(stub), "--corpus", str(empty)]) == 2
    assert script.main(["--binary", str(tmp_path / "none"), "--corpus", str(empty)]) == 2
    assert script.main(["--binary", str(stub), "--corpus", str(tmp_path / "none")]) == 2
    assert "::error::" in capsys.readouterr().err


def test_ok_exit_codes_narrow_or_widen_the_contract(script, stub, tmp_path):
    directory = corpus(tmp_path, {"two": "2\n"})
    assert script.main(args(stub, directory)) == 0
    assert script.main(args(stub, directory, "--ok-exit-codes", "0,1")) == 1
    nine = corpus_in(tmp_path / "n", {"nine": "9\n"})
    assert script.main(args(stub, nine, "--ok-exit-codes", "0,1,2,9")) == 0
    # A panic still fails when its exit code passes.
    panic = corpus_in(tmp_path / "p", {"p": "panic\n2\n"})
    assert script.main(args(stub, panic, "--ok-exit-codes", "2")) == 1
    with pytest.raises(SystemExit):
        script.main(args(stub, directory, "--ok-exit-codes", "a"))


def test_a_signal_fails_even_when_its_status_is_listed(script, stub, tmp_path):
    directory = corpus(tmp_path, {"sig": "signal\n"})
    assert script.main(args(stub, directory, "--ok-exit-codes", "0,1,2,-11")) == 1


@pytest.mark.parametrize("status", ["126", "127", "139", "255", "0,1,2,126"])
def test_an_override_cannot_accept_a_reserved_status(
    script, stub, tmp_path, status, capsys
):
    directory = corpus(tmp_path, {"a": "0\n"})
    with pytest.raises(SystemExit) as exited:
        script.main(args(stub, directory, "--ok-exit-codes", status))
    assert exited.value.code == 2
    assert "reserved" in capsys.readouterr().err


def test_a_status_below_the_reserved_range_can_be_accepted(script, stub, tmp_path):
    directory = corpus(tmp_path, {"n": "125\n"})
    assert script.main(args(stub, directory, "--ok-exit-codes", "125")) == 0


@pytest.mark.parametrize(
    ("returncode", "sandbox", "kind"),
    [
        (-11, "none", "signal"),
        (-11, "bwrap", "signal"),
        (139, "bwrap", "signal"),
        (128, "bwrap", "signal"),
        (126, "bwrap", "exit"),
        (127, "bwrap", "exit"),
        (127, "none", "exit"),
        (139, "none", "exit"),
        (3, "bwrap", "exit"),
        (0, "none", "exit"),
    ],
)
def test_a_return_code_is_a_signal_or_an_exit(script, returncode, sandbox, kind):
    assert script.status_kind(returncode, sandbox) == kind


def test_a_descendant_outside_the_group_cannot_stall_the_drain(
    script, stub, tmp_path, monkeypatch
):
    monkeypatch.setattr(script, "DRAIN_WAIT", 1.0)
    directory = corpus(tmp_path, {"h": "escape\n"})
    out = tmp_path / "failures.jsonl"
    finished: list[bool] = []
    real_drain = script.drain

    def recording_drain(process):
        stderr, done = real_drain(process)
        finished.append(done)
        return stderr, done

    monkeypatch.setattr(script, "drain", recording_drain)
    try:
        code = script.main(args(stub, directory, "--timeout", "1", "--json", str(out)))
    finally:
        child = tmp_path / "slopvac-stub.child"
        if child.exists():
            with contextlib.suppress(ProcessLookupError):
                os.kill(int(child.read_text()), 9)
    assert code == 1
    # The descendant holds the pipe for 60 s. A drain that ended at the end of the stream
    # would have waited for it; this one gave up and closed the pipes.
    assert finished == [False], "the script waited for a pipe held by a descendant"
    record = json.loads(out.read_text())
    assert (record["kind"], record["exit_code"]) == ("timeout", None)


# The probe timeout the fake-bwrap tests pass: generous, so a loaded machine does not fail them.
PROBE = ("--probe-timeout", "60")

FAKE_BWRAP = """#!/usr/bin/env python3
import os, sys, time
with open("@LOG@", "a") as log:
    log.write(" ".join(sys.argv[1:]) + "\\n")
rest = sys.argv[sys.argv.index("--") + 1 :]
mode = open("@MODE@").read().strip() if os.path.exists("@MODE@") else ""
if mode.startswith("cannot-build:"):
    sys.stderr.write(mode.split(":", 1)[1] + "\\n")
    sys.exit(1)
if rest[-1] == "--version":
    if mode == "probe-exec-fails":
        # Bubblewrap's exec failure: exit 1, the command never ran.
        sys.stderr.write("bwrap: execvp " + rest[0] + ": No such file or directory\\n")
        sys.exit(1)
    if mode == "probe-slow":
        time.sleep(5)
    if mode == "probe-empty":
        sys.exit(0)
    if mode == "probe-wrong":
        print("something else 1.0")
        sys.exit(0)
    if mode == "probe-exit-one":
        print("slopvac 0.0.0-stub")
        sys.exit(1)
elif mode == "child-sigsegv":
    # The sandboxed child died by SIGSEGV after a panic message: bwrap reports 128 + 11.
    sys.stderr.write("thread 'main' panicked at src/x.rs:1:1:\\nboom\\n")
    sys.exit(139)
os.execv(rest[0], rest)
"""


@pytest.fixture
def fake_bwrap(tmp_path: Path, monkeypatch) -> Path:
    """A `bwrap` on PATH that logs its arguments and runs what follows `--`."""
    bin_dir = tmp_path / "bin"
    bin_dir.mkdir()
    fake = bin_dir / "bwrap"
    log = tmp_path / "bwrap.log"
    # The script passes only a few variables on, so the log and mode paths are written into the
    # fake, and a test picks the mode by writing `bwrap.mode` next to the log.
    text = FAKE_BWRAP.replace("@LOG@", str(log)).replace(
        "@MODE@", str(tmp_path / "bwrap.mode")
    )
    fake.write_text(text, encoding="utf-8")
    fake.chmod(fake.stat().st_mode | stat.S_IXUSR)
    monkeypatch.setenv("PATH", f"{bin_dir}{os.pathsep}{os.environ['PATH']}")
    return log


def test_the_bwrap_command_line_is_the_campaign_sandbox(script, tmp_path):
    case = tmp_path / "case"
    argv = script.bwrap_command(
        Path("/opt/slopvac"), case, Path("/home/real"), ["/opt/slopvac", "lsp"]
    )
    assert argv == [
        "bwrap",
        "--ro-bind",
        "/",
        "/",
        "--dev",
        "/dev",
        "--proc",
        "/proc",
        "--tmpfs",
        "/tmp",
        "--tmpfs",
        "/home/real",
        "--ro-bind",
        "/opt/slopvac",
        "/opt/slopvac",
        "--bind",
        str(case),
        str(case),
        "--unshare-net",
        "--unshare-pid",
        "--die-with-parent",
        "--chdir",
        str(case),
        "--",
        "/opt/slopvac",
        "lsp",
    ]


def test_each_input_runs_under_bwrap_by_default(script, stub, tmp_path, fake_bwrap):
    directory = corpus(tmp_path, {"a": "0\n", "b": "env\n"})
    code = script.main(["--binary", str(stub), "--corpus", str(directory), *PROBE])
    assert code == 0
    calls = fake_bwrap.read_text().splitlines()
    # One `--version` probe, then one call per input, each with its own case directory.
    assert len(calls) == 3
    assert calls[0].endswith(f" -- {stub.resolve()} --version")
    cases = [call.split("--bind ")[1].split()[0] for call in calls]
    assert len(set(cases)) == 3
    assert all("--unshare-net" in call and "--chdir" in call for call in calls)
    # Each input runs the binary directly, with no shell between bwrap and it.
    for call in calls[1:]:
        assert call.endswith(f" -- {stub.resolve()} lsp")
        assert "/bin/sh" not in call


@pytest.mark.parametrize(
    "mode", ["probe-exec-fails", "probe-exit-one", "probe-empty", "probe-wrong"]
)
def test_a_probe_that_does_not_print_a_version_exits_two_before_the_corpus(
    script, stub, tmp_path, fake_bwrap, capsys, mode
):
    (tmp_path / "bwrap.mode").write_text(mode)
    directory = corpus(tmp_path, {"a": "0\n", "b": "1\n"})
    out = tmp_path / "failures.jsonl"
    code = script.main(
        ["--binary", str(stub), "--corpus", str(directory), *PROBE, "--json", str(out)]
    )
    captured = capsys.readouterr()
    assert code == 2
    assert "the binary did not start in the sandbox" in captured.err
    assert "inputs," not in captured.out
    # Only the probe ran; no input did.
    assert len(fake_bwrap.read_text().splitlines()) == 1
    assert not out.exists()


def test_a_probe_error_quotes_the_exit_status_and_stderr(
    script, stub, tmp_path, fake_bwrap, capsys
):
    (tmp_path / "bwrap.mode").write_text("probe-exec-fails")
    directory = corpus(tmp_path, {"a": "0\n"})
    assert script.main(["--binary", str(stub), "--corpus", str(directory), *PROBE]) == 2
    err = capsys.readouterr().err
    assert "exit 1" in err
    assert "No such file or directory" in err


def test_a_bwrap_that_runs_the_command_passes_with_exit_codes_zero_to_two(
    script, stub, tmp_path, fake_bwrap, capsys
):
    directory = corpus(tmp_path, {"a": "0\n", "b": "1\n", "c": "2\n"})
    assert script.main(["--binary", str(stub), "--corpus", str(directory), *PROBE]) == 0
    assert "3 inputs, 0 failed" in capsys.readouterr().out


def test_a_sandboxed_child_killed_by_a_signal_after_a_panic_is_a_signal(
    script, stub, tmp_path, fake_bwrap, capsys
):
    (tmp_path / "bwrap.mode").write_text("child-sigsegv")
    directory = corpus(tmp_path, {"a": "0\n"})
    out = tmp_path / "failures.jsonl"
    assert (
        script.main(
            [
                "--binary",
                str(stub),
                "--corpus",
                str(directory),
                *PROBE,
                "--json",
                str(out),
            ]
        )
        == 1
    )
    record = json.loads(out.read_text())
    assert (record["kind"], record["exit_code"]) == ("signal", 139)
    assert "panicked at" in record["stderr"]
    assert "FAIL signal exit 139" in capsys.readouterr().out


def test_a_process_that_panics_then_dies_by_a_signal_is_a_signal(script, stub, tmp_path):
    directory = corpus(tmp_path, {"ps": "panic-signal\n"})
    out = tmp_path / "failures.jsonl"
    assert script.main(args(stub, directory, "--json", str(out))) == 1
    record = json.loads(out.read_text())
    assert (record["kind"], record["exit_code"]) == ("signal", -11)
    assert "panicked at" in record["stderr"]


def test_a_non_executable_binary_without_a_sandbox_exits_two(script, tmp_path, capsys):
    plain = tmp_path / "plain"
    plain.write_text("#!/bin/sh\necho slopvac 1\n", encoding="utf-8")
    plain.chmod(0o644)
    directory = corpus(tmp_path, {"a": "0\n"})
    assert script.main(args(plain, directory)) == 2
    assert "the binary did not start in the sandbox" in capsys.readouterr().err


def test_an_empty_executable_without_a_sandbox_exits_two(script, tmp_path, capsys):
    # sh runs a file without a header as an empty script: exit 0, no output.
    empty = tmp_path / "empty"
    empty.write_bytes(b"")
    empty.chmod(0o755)
    directory = corpus(tmp_path, {"a": "0\n"})
    assert script.main(args(empty, directory)) == 2
    captured = capsys.readouterr()
    assert "the binary did not start in the sandbox" in captured.err
    assert "inputs," not in captured.out


def test_a_bwrap_that_cannot_build_a_sandbox_exits_two_and_names_the_cause(
    script, stub, tmp_path, fake_bwrap, monkeypatch, capsys
):
    (tmp_path / "bwrap.mode").write_text(
        "cannot-build:bwrap: No permissions to create new namespace"
    )
    directory = corpus(tmp_path, {"a": "0\n"})
    assert script.main(["--binary", str(stub), "--corpus", str(directory), *PROBE]) == 2
    err = capsys.readouterr().err
    assert "::error::" in err
    assert "No permissions to create new namespace" in err
    # It does not fall back: the stub never ran.
    assert len(fake_bwrap.read_text().splitlines()) == 1


def test_a_missing_bwrap_exits_two_and_does_not_fall_back(
    script, stub, tmp_path, monkeypatch, capsys
):
    monkeypatch.setenv("PATH", str(tmp_path / "empty"))
    directory = corpus(tmp_path, {"a": "0\n"})
    assert script.main(["--binary", str(stub), "--corpus", str(directory)]) == 2
    assert "bwrap is not on PATH" in capsys.readouterr().err


def test_sandbox_none_warns_on_standard_error(script, stub, tmp_path, capsys):
    directory = corpus(tmp_path, {"a": "0\n"})
    assert script.main(args(stub, directory)) == 0
    assert "--sandbox none" in capsys.readouterr().err


@pytest.mark.skipif(shutil.which("bwrap") is None, reason="bubblewrap is not installed")
def test_the_real_bwrap_runs_the_stub_when_it_can_build_a_sandbox(script, stub, tmp_path):
    try:
        script.probe_launch(stub, "bwrap")
    except script.SandboxError as error:
        pytest.skip(str(error))
    directory = corpus(tmp_path, {"e": "env\n", "one": "1\n"})
    # The probe passes (`--version` prints a `slopvac ` line), then the corpus runs.
    assert script.main(["--binary", str(stub), "--corpus", str(directory), *PROBE]) == 0
    broken = tmp_path / "broken"
    broken.write_text("#!/nonexistent/interpreter\n", encoding="utf-8")
    broken.chmod(broken.stat().st_mode | stat.S_IXUSR)
    assert script.main(["--binary", str(broken), "--corpus", str(directory)]) == 2


def test_a_symlinked_tmpdir_passes_the_environment_check(
    script, stub, tmp_path, monkeypatch
):
    """macOS maps `/var` to `/private/var`: a symlinked temporary directory reproduces it."""
    real = tmp_path / "real"
    real.mkdir()
    link = tmp_path / "link"
    link.symlink_to(real)
    monkeypatch.setattr(script.tempfile, "tempdir", str(link))
    directory = corpus(tmp_path, {"e": "env\n"})
    assert script.main(args(stub, directory)) == 0


def corpus_in(directory: Path, files: dict[str, str]) -> Path:
    directory.mkdir()
    for name, text in files.items():
        (directory / name).write_text(text, encoding="utf-8")
    return directory


def test_the_probe_timeout_defaults_to_ten_seconds(script):
    assert script.PROBE_TIMEOUT == 10.0
    assert script.probe_launch.__defaults__ == (10.0,)


@pytest.mark.parametrize("value", ["0", "-1", "nan", "inf", "soon"])
def test_an_invalid_timeout_is_refused(script, stub, tmp_path, capsys, value):
    directory = corpus(tmp_path, {"a": "0\n"})
    with pytest.raises(SystemExit) as raised:
        script.main(args(stub, directory, "--timeout", value))
    assert raised.value.code == 2
    assert "--timeout" in capsys.readouterr().err


@pytest.mark.parametrize("value", ["0", "-1", "nan", "inf", "soon"])
def test_an_invalid_probe_timeout_is_refused(script, stub, tmp_path, capsys, value):
    directory = corpus(tmp_path, {"a": "0\n"})
    with pytest.raises(SystemExit) as raised:
        script.main(args(stub, directory, "--probe-timeout", value))
    assert raised.value.code == 2
    assert "--probe-timeout" in capsys.readouterr().err


def test_a_probe_slower_than_the_probe_timeout_exits_two(
    script, stub, tmp_path, fake_bwrap, capsys
):
    (tmp_path / "bwrap.mode").write_text("probe-slow")
    directory = corpus(tmp_path, {"a": "0\n"})
    code = script.main(
        ["--binary", str(stub), "--corpus", str(directory), "--probe-timeout", "0.5"]
    )
    assert code == 2
    captured = capsys.readouterr()
    assert "the binary did not start in the sandbox" in captured.err
    assert "timed out after 0.5" in captured.err
    assert "inputs," not in captured.out
    assert len(fake_bwrap.read_text().splitlines()) == 1
