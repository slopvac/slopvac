"""scripts/third_party_notices.py refuses notices that would name no copyright holder."""

from __future__ import annotations

import importlib.util
from pathlib import Path

import pytest

ROOT = Path(__file__).resolve().parents[1]
SPEC = importlib.util.spec_from_file_location(
    "third_party_notices", ROOT / "scripts" / "third_party_notices.py"
)
assert SPEC is not None and SPEC.loader is not None
notices = importlib.util.module_from_spec(SPEC)
SPEC.loader.exec_module(notices)

TEMPLATE = {"id": "MIT", "text": "Copyright (c) <year> <copyright holders>\n"}
LICENSES = ROOT / "crates/slopvac/licenses"


def toolchain(sysroot: Path, musl: str) -> Path:
    """The files of a toolchain that the notices read, with a libc.a of musl ``musl``."""
    doc = sysroot / "share/doc/rust"
    (doc / "licenses").mkdir(parents=True)
    (doc / "COPYRIGHT-library.html").write_text(
        "<b>File/Directory:</b> <code>.</code>\n<p><b>Copyright:</b> Example Holders</p>\n"
    )
    (doc / "licenses/MIT.txt").write_text(TEMPLATE["text"])
    (doc / "licenses/Apache-2.0.txt").write_text("Example Apache text\n")
    body = b"\x7fELF\0" + musl.encode() + b"\0"
    header = f"{'version.lo/':<16}{0:<12}{0:<6}{0:<6}{644:<8}{len(body):<10}`\n"
    libc = sysroot / "lib/rustlib" / notices.MUSL_TARGET / "lib/self-contained/libc.a"
    libc.parent.mkdir(parents=True)
    libc.write_bytes(b"!<arch>\n" + header.encode() + body)
    return sysroot


def test_the_notices_carry_the_toolchain_and_unicode_licences(tmp_path):
    sysroot = toolchain(tmp_path, "1.2.5")

    text = notices.render({"crates": [], "licenses": []}, sysroot, "1.0.0")

    assert "Copyright (c) Example Holders" in text
    assert "Example Apache text" in text
    assert notices.plain((LICENSES / "musl-1.2.5-COPYRIGHT.txt").read_text()) in text
    assert notices.plain((LICENSES / "UNICODE-LICENSE-V3.txt").read_text()) in text


def test_a_musl_without_its_copyright_file_is_refused(tmp_path):
    with pytest.raises(SystemExit, match="musl-9.9.9.tar.gz"):
        notices.musl_section(toolchain(tmp_path, "9.9.9"))


def test_a_unicode_table_that_names_no_version_is_refused(tmp_path):
    table = tmp_path / "tables.rs"
    table.write_text("// @generated. Do not edit.\n")

    with pytest.raises(SystemExit, match="names no Unicode version"):
        notices.unicode_version(table)


def test_a_licence_template_for_a_crate_without_its_upstream_file_is_refused():
    with pytest.raises(SystemExit, match="example got the MIT template"):
        notices.own_text(TEMPLATE, {"name": "example"})


def test_a_crate_that_publishes_no_licence_file_gets_its_upstream_one():
    assert "Ayman Nadeem" in notices.own_text(TEMPLATE, {"name": "tree-sitter-java"})
