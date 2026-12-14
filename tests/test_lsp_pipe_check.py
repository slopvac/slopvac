"""scripts/ci/lsp_pipe_check.py pipes a corpus into `slopvac lsp` and judges each exit.

A stub binary stands in for slopvac: the first line of the input picks what it does, so each
case of the contract (exit 0, exit 1, exit 2, a hang, a panic) is one input file.
"""

from __future__ import annotations

import importlib.util
import json
import os
import stat
import sys
import time
from pathlib import Path

import pytest

ROOT = Path(__file__).resolve().parents[1]
SCRIPT = ROOT / "scripts" / "ci" / "lsp_pipe_check.py"

STUB = """#!/usr/bin/env python3
import os, signal, sys, time
assert sys.argv[1:] == ["lsp"], sys.argv
mode = sys.stdin.readline().strip()
if mode == "env":
    home = os.environ["HOME"]
    ok = (
        os.getcwd().startswith(os.path.dirname(home))
        and os.environ["XDG_CONFIG_HOME"].startswith(home)
        and os.environ["XDG_CACHE_HOME"].startswith(home)
    )
    sys.exit(0 if ok else 3)
if mode == "hang":
    child = os.fork()
    if child == 0:
        time.sleep(60)
        sys.exit(0)
    with open(sys.argv[0] + ".child", "w") as out:
        out.write(str(child))
    time.sleep(60)
if mode == "signal":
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


def corpus(tmp_path: Path, files: dict[str, str]) -> Path:
    directory = tmp_path / "corpus"
    directory.mkdir()
    for name, text in files.items():
        (directory / name).write_text(text, encoding="utf-8")
    return directory


def test_exit_zero_and_one_pass(script, stub, tmp_path):
    directory = corpus(tmp_path, {"a": "0\n", "b": "1\n"})
    assert script.main(["--binary", str(stub), "--corpus", str(directory)]) == 0


def test_exit_two_fails_with_its_record(script, stub, tmp_path, capsys):
    directory = corpus(tmp_path, {"ok": "0\n", "bad": "2\n"})
    out = tmp_path / "failures.jsonl"
    code = script.main(["--binary", str(stub), "--corpus", str(directory), "--json", str(out)])
    assert code == 1
    records = [json.loads(line) for line in out.read_text().splitlines()]
    assert [(r["kind"], r["exit_code"]) for r in records] == [("exit", 2)]
    assert records[0]["input"].endswith("bad")
    assert len(records[0]["sha256"]) == 64
    assert "2 inputs, 1 failed" in capsys.readouterr().out


def test_a_signal_death_fails(script, stub, tmp_path):
    directory = corpus(tmp_path, {"sig": "signal\n"})
    out = tmp_path / "failures.jsonl"
    assert script.main(["--binary", str(stub), "--corpus", str(directory), "--json", str(out)]) == 1
    record = json.loads(out.read_text())
    assert (record["kind"], record["exit_code"]) == ("exit", -11)


def test_an_exit_code_of_nine_fails(script, stub, tmp_path):
    directory = corpus(tmp_path, {"nine": "9\n"})
    assert script.main(["--binary", str(stub), "--corpus", str(directory)]) == 1


def test_a_panic_fails_even_with_exit_one(script, stub, tmp_path):
    directory = corpus(tmp_path, {"p": "panic\n1\n"})
    out = tmp_path / "failures.jsonl"
    assert script.main(["--binary", str(stub), "--corpus", str(directory), "--json", str(out)]) == 1
    record = json.loads(out.read_text())
    assert record["kind"] == "panic"
    assert record["exit_code"] == 1
    assert "panicked at" in record["stderr"]


def test_a_hang_is_killed_with_its_group_at_the_timeout(script, stub, tmp_path):
    directory = corpus(tmp_path, {"h": "hang\n"})
    out = tmp_path / "failures.jsonl"
    started = time.monotonic()
    code = script.main(
        ["--binary", str(stub), "--corpus", str(directory), "--timeout", "1", "--json", str(out)]
    )
    assert time.monotonic() - started < 20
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


def test_the_process_runs_in_a_scratch_home_and_cwd(script, stub, tmp_path):
    directory = corpus(tmp_path, {"e": "env\n"})
    assert script.main(["--binary", str(stub), "--corpus", str(directory)]) == 0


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


def test_an_empty_corpus_or_a_missing_binary_is_incomplete(script, stub, tmp_path, capsys):
    empty = corpus(tmp_path, {})
    assert script.main(["--binary", str(stub), "--corpus", str(empty)]) == 2
    assert script.main(["--binary", str(tmp_path / "none"), "--corpus", str(empty)]) == 2
    assert script.main(["--binary", str(stub), "--corpus", str(tmp_path / "none")]) == 2
    assert "::error::" in capsys.readouterr().err


def test_ok_exit_codes_widen_the_contract(script, stub, tmp_path):
    directory = corpus(tmp_path, {"two": "2\n"})
    args = ["--binary", str(stub), "--corpus", str(directory)]
    assert script.main(args) == 1
    assert script.main([*args, "--ok-exit-codes", "0,1,2"]) == 0
    # A panic still fails when its exit code passes.
    panic = corpus_in(tmp_path / "p", {"p": "panic\n2\n"})
    assert script.main(["--binary", str(stub), "--corpus", str(panic), "--ok-exit-codes", "2"]) == 1
    with pytest.raises(SystemExit):
        script.main([*args, "--ok-exit-codes", "a"])


def corpus_in(directory: Path, files: dict[str, str]) -> Path:
    directory.mkdir()
    for name, text in files.items():
        (directory / name).write_text(text, encoding="utf-8")
    return directory
