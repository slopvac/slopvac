"""scripts/ci/check_release_docs_base.py passes only a packaged binary that links the
published docs and ships beside its third-party notices."""

from __future__ import annotations

import io
import subprocess
import sys
import tarfile
from pathlib import Path

import pytest

ROOT = Path(__file__).resolve().parents[1]
SCRIPT = ROOT / "scripts" / "ci" / "check_release_docs_base.py"
GOOD = "https://slopvac.dev/v3/rules/ai-residue/chat-leakage/"
#: The notices that the release checkout commits, which every archive must ship as is.
NOTICES = (ROOT / "crates/slopvac/THIRD-PARTY-NOTICES").read_bytes()


def _add(tar: tarfile.TarFile, name: str, data: bytes, kind: bytes = tarfile.REGTYPE, link: str = "") -> None:
    info = tarfile.TarInfo(name)
    info.type = kind
    info.linkname = link
    info.mode = 0o644
    if kind == tarfile.REGTYPE:
        info.size = len(data)
        tar.addfile(info, io.BytesIO(data))
    else:
        tar.addfile(info)


def _archive(tmp_path: Path, notices: bytes | None = NOTICES, *, kind: str = "file") -> Path:
    """An archive as cargo-dist lays it out, with the binary of ``_fake_binary`` at
    ``slopvac`` and the notices beside it, held as ``kind`` says."""
    archive = tmp_path / "slopvac.tar.gz"
    with tarfile.open(archive, "w:gz") as tar:
        _add(tar, "slopvac", b"binary")
        if kind == "file" and notices is not None:
            _add(tar, "THIRD-PARTY-NOTICES", notices)
        elif kind == "symlink":
            _add(tar, "elsewhere", NOTICES)
            _add(tar, "THIRD-PARTY-NOTICES", b"", tarfile.SYMTYPE, "elsewhere")
        elif kind == "hardlink":
            _add(tar, "elsewhere", NOTICES)
            _add(tar, "THIRD-PARTY-NOTICES", b"", tarfile.LNKTYPE, "elsewhere")
        elif kind == "duplicate":
            # The good payload comes last, so an extraction leaves the committed bytes.
            _add(tar, "THIRD-PARTY-NOTICES", b"MIT only.\n")
            _add(tar, "./THIRD-PARTY-NOTICES", NOTICES)
    return archive


def _fake_binary(tmp_path: Path, stdout: str, exit_code: int = 0) -> Path:
    binary = tmp_path / "slopvac"
    binary.write_text(
        "#!/usr/bin/env python3\n"
        "import sys\n"
        "assert sys.argv[1:] == ['explain', 'core:ai-residue.chat-leakage', '--format', 'json']\n"
        f"sys.stdout.write({stdout!r})\n"
        f"sys.exit({exit_code})\n"
    )
    binary.chmod(0o755)
    return binary


def _check(binary: Path, archive: Path | None = None) -> int:
    archive = _archive(binary.parent) if archive is None else archive
    return subprocess.run(
        [sys.executable, str(SCRIPT), str(binary), str(archive)],
        capture_output=True,
        text=True,
        check=False,
    ).returncode


@pytest.mark.parametrize(
    ("stdout", "exit_code", "expected"),
    [
        (f'{{"url": "{GOOD}"}}', 0, 0),
        ('{"url": "https://example.com/v3/rules/ai-residue/chat-leakage/"}', 0, 1),
        (f'{{"url": "{GOOD}x"}}', 0, 1),
        ("{}", 0, 1),
        ('{"url": null}', 0, 1),
        ("[]", 0, 2),
        ("not json", 0, 2),
        (f'{{"url": "{GOOD}"}}', 3, 2),
    ],
)
def test_only_the_exact_published_address_passes(tmp_path, stdout, exit_code, expected):
    assert _check(_fake_binary(tmp_path, stdout, exit_code)) == expected


@pytest.mark.parametrize(
    "text",
    [None, b"MIT only.\n", b"The tagger model is licensed CC BY-SA 4.0.\n", NOTICES[:-1]],
    ids=["absent", "no-model-licence", "model-licence-only", "truncated"],
)
def test_a_binary_without_its_third_party_notices_fails(tmp_path, text):
    binary = _fake_binary(tmp_path, f'{{"url": "{GOOD}"}}')
    assert _check(binary, _archive(tmp_path, text)) == 1


@pytest.mark.parametrize("kind", ["symlink", "hardlink", "duplicate"])
def test_notices_that_are_not_one_regular_member_fail(tmp_path, kind):
    """The check reads the archive's member, not the extracted file: a link to a copy of the
    committed notices, or a second member that an extraction writes last, does not pass."""
    binary = _fake_binary(tmp_path, f'{{"url": "{GOOD}"}}')
    # An extraction would leave the committed bytes beside the binary.
    (tmp_path / "THIRD-PARTY-NOTICES").write_bytes(NOTICES)
    assert _check(binary, _archive(tmp_path, kind=kind)) == 1


def test_an_archive_without_the_binary_that_ran_fails(tmp_path):
    binary = _fake_binary(tmp_path, f'{{"url": "{GOOD}"}}')
    archive = tmp_path / "nested.tar.gz"
    with tarfile.open(archive, "w:gz") as tar:
        _add(tar, "top/slopvac", b"binary")
        _add(tar, "THIRD-PARTY-NOTICES", NOTICES)
    assert _check(binary, archive) == 1


def test_a_missing_binary_is_incomplete(tmp_path):
    assert _check(tmp_path / "absent") == 2


def test_the_binary_runs_outside_the_caller_s_project(tmp_path):
    """The release build calls the check from the checkout root, whose slopvac.toml names a plugin
    that a clean runner does not trust; read there, `explain` fails before it reports the link."""
    project = tmp_path / "checkout"
    project.mkdir()
    (project / "slopvac.toml").write_text("")
    binary = tmp_path / "slopvac"
    binary.write_text(
        "#!/usr/bin/env python3\n"
        "import json, pathlib, sys\n"
        "cwd = pathlib.Path.cwd()\n"
        "if any((d / 'slopvac.toml').exists() for d in (cwd, *cwd.parents)):\n"
        "    sys.exit(2)\n"
        f"print(json.dumps({{'url': {GOOD!r}}}))\n"
    )
    binary.chmod(0o755)
    done = subprocess.run(
        [sys.executable, str(SCRIPT), str(binary), str(_archive(tmp_path))],
        cwd=project,
        capture_output=True,
        text=True,
        check=False,
    )
    assert done.returncode == 0, done.stdout + done.stderr
