"""The CI trust pin of the `terms` plugin: one validated reader, and a safe re-lock.

`scripts/ci/terms_trust.py` holds the only reader of `.slopvac/ci-trust.txt`. The binary
parses `SLOPVAC_TRUST` as a list, so a comma-separated or split value would be accepted
there, and the reader must refuse both before any lint runs.
"""

from __future__ import annotations

import importlib.util
import subprocess
import sys
from pathlib import Path

import pytest

ROOT = Path(__file__).resolve().parents[1]
SCRIPT = ROOT / "scripts" / "ci" / "terms_trust.py"
_spec = importlib.util.spec_from_file_location("terms_trust", SCRIPT)
assert _spec and _spec.loader
terms_trust = importlib.util.module_from_spec(_spec)
sys.modules["terms_trust"] = terms_trust
_spec.loader.exec_module(terms_trust)

GOOD = "sha256:" + "ab12" * 16
OTHER = "sha256:" + "cd34" * 16
# The trust hash of the directory plugin at `plugins/terms`: the binary reads it in place and
# hashes the path text alone (portable_pin).
PORTABLE = "sha256:47885372da813087c48609ec5bd04d950d7540cf6abe2d14e7e648efdcca69e1"


@pytest.mark.parametrize(
    "text",
    [
        "",
        "\n",
        GOOD[:-1] + "\n",
        GOOD + "x\n",
        "sha256:" + "AB12" * 16 + "\n",
        GOOD[:20] + "\n" + GOOD[20:] + "\n",
        GOOD[:20] + " " + GOOD[20:] + "\n",
        GOOD + "," + OTHER + "\n",
        GOOD + "\n" + OTHER + "\n",
        GOOD + "\n" + GOOD + "\n",
        GOOD + "\n\n",
        " " + GOOD + "\n",
        GOOD + "\r\n",
        "# note\n" + GOOD + "\n",
    ],
    ids=[
        "empty", "blank", "short", "trailing-text", "uppercase", "split-by-newline",
        "split-by-space", "comma-list", "two-lines", "same-digest-twice", "blank-line",
        "leading-space", "crlf", "comment",
    ],
)
def test_the_reader_refuses_anything_but_one_digest_line(tmp_path, text):
    pin = tmp_path / "ci-trust.txt"
    pin.write_text(text, encoding="utf-8")
    with pytest.raises(SystemExit):
        terms_trust.read_pin(pin)


def test_the_reader_refuses_a_missing_file(tmp_path):
    with pytest.raises(SystemExit):
        terms_trust.read_pin(tmp_path / "absent.txt")


@pytest.mark.parametrize("text", [GOOD + "\n", GOOD])
def test_the_reader_returns_the_one_digest(tmp_path, text):
    pin = tmp_path / "ci-trust.txt"
    pin.write_text(text, encoding="utf-8")
    assert terms_trust.read_pin(pin) == GOOD


def _print_validated(cwd: Path, *extra: str) -> subprocess.CompletedProcess[str]:
    return subprocess.run(
        [sys.executable, str(SCRIPT), "--print-validated", *extra],
        cwd=cwd, capture_output=True, text=True, check=False,
    )


def test_print_validated_reads_the_pin_of_the_working_directory(tmp_path):
    (tmp_path / ".slopvac").mkdir()
    (tmp_path / ".slopvac" / "ci-trust.txt").write_text(PORTABLE + "\n", encoding="utf-8")
    done = _print_validated(tmp_path)
    assert (done.returncode, done.stdout) == (0, PORTABLE + "\n")


def test_print_validated_refuses_a_well_formed_pin_that_the_binary_does_not_accept(tmp_path):
    # A pin that hashes a lock digest, as before the directory was read in place, is one
    # well-formed line, but the binary never computes it, so no lint may run with it.
    (tmp_path / ".slopvac").mkdir()
    (tmp_path / ".slopvac" / "ci-trust.txt").write_text(GOOD + "\n", encoding="utf-8")
    done = _print_validated(tmp_path)
    assert done.returncode != 0
    assert done.stdout == ""
    assert "run python3 scripts/ci/terms_trust.py" in done.stderr


@pytest.mark.parametrize("text", [None, GOOD + "," + OTHER + "\n", GOOD[:30] + "\n" + GOOD[30:] + "\n"])
def test_print_validated_fails_without_output_for_a_bad_pin(tmp_path, text):
    (tmp_path / ".slopvac").mkdir()
    if text is not None:
        (tmp_path / ".slopvac" / "ci-trust.txt").write_text(text, encoding="utf-8")
    done = _print_validated(tmp_path)
    assert done.returncode != 0
    assert done.stdout == ""
    assert done.stderr


def test_the_committed_pin_is_valid():
    assert terms_trust.read_pin(terms_trust.PIN).startswith("sha256:")


def test_the_relock_refuses_a_plugin_tree_that_holds_a_link(tmp_path):
    # The binary rejects links in a plugin tree (crates/slopvac-plugins/src/extract.rs), so a
    # dereferencing copy would pin a tree that the checkout cannot load, and could read
    # outside the source tree.
    source = tmp_path / "plugin"
    source.mkdir()
    (source / "slopvac-plugin.toml").write_text("x = 1\n", encoding="utf-8")
    outside = tmp_path / "outside.txt"
    outside.write_text("secret\n", encoding="utf-8")
    (source / "link.txt").symlink_to(outside)
    scratch = tmp_path / "scratch"
    scratch.mkdir()
    with pytest.raises(SystemExit) as stop:
        terms_trust.relock(["/nonexistent/slopvac"], scratch, source)
    assert "link" in str(stop.value)
    assert not (scratch / "project").exists()


def test_the_build_runs_offline_and_locked(monkeypatch):
    seen = []

    def fake(args, **kwargs):
        seen.append(args)
        return subprocess.CompletedProcess(args, 1, "", "stop")

    monkeypatch.setattr(terms_trust.subprocess, "run", fake)
    with pytest.raises(SystemExit):
        terms_trust.build()
    (args,) = seen
    assert "--offline" in args and "--locked" in args
