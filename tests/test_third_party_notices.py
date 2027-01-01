"""scripts/third_party_notices.py refuses notices that would name no copyright holder."""

from __future__ import annotations

import importlib.util
import tomllib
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

    text, _ = notices.render({"crates": [], "licenses": []}, sysroot, "1.0.0")

    assert "Copyright (c) Example Holders" in text
    assert "Example Apache text" in text
    assert notices.plain((LICENSES / "musl-1.2.5-COPYRIGHT.txt").read_text()) in text
    assert notices.plain((LICENSES / "UNICODE-LICENSE-V3.txt").read_text()) in text


def test_the_notices_carry_the_full_legal_code_of_the_models_licence(tmp_path):
    text, _ = notices.render({"crates": [], "licenses": []}, toolchain(tmp_path, "1.2.5"), "1")

    legalcode = notices.plain((LICENSES / "CC-BY-SA-4.0-legalcode.txt").read_text())
    assert legalcode.startswith("Attribution-ShareAlike 4.0 International")
    assert "Section 8 -- Interpretation." in legalcode
    assert legalcode in text


def crate_report(tmp_path: Path) -> dict:
    """A report of one third-party crate under ISC, whose root is ``tmp_path / "example"``."""
    root = tmp_path / "example"
    root.mkdir()
    package = {
        "id": "example 1.0.0",
        "name": "example",
        "version": "1.0.0",
        "manifest_path": str(root / "Cargo.toml"),
    }
    licence = {"name": "ISC License", "id": "ISC", "text": "ISC text\n"}
    return {
        "crates": [{"package": package, "license": "ISC"}],
        "licenses": [{**licence, "used_by": [{"crate": package}]}],
    }


def test_the_licence_expression_names_every_licence_that_the_notices_print(tmp_path):
    sysroot = toolchain(tmp_path / "sysroot", "1.2.5")

    _, expression = notices.render(crate_report(tmp_path), sysroot, "1.0.0")

    assert expression == (
        "Apache-2.0 AND BSD-2-Clause AND BSD-3-Clause AND CC-BY-SA-4.0 AND ISC AND MIT"
        " AND Unicode-3.0"
    )


def test_a_bundled_licence_names_its_licences_in_the_expression(tmp_path, monkeypatch):
    report = crate_report(tmp_path)
    (tmp_path / "example/icu").mkdir()
    (tmp_path / "example/icu/LICENSE").write_text("ICU text\n")
    monkeypatch.setattr(
        notices, "BUNDLED_LICENCES", {("example", "icu/LICENSE"): ("Unicode-DFS-2016", "ICU")}
    )

    text, expression = notices.render(report, toolchain(tmp_path / "sysroot", "1.2.5"), "1")

    assert "example 1.0.0: icu/LICENSE" in text
    assert " AND ICU AND " in expression and " AND Unicode-DFS-2016" in expression


def test_a_bundled_licence_without_its_spdx_ids_is_refused(tmp_path):
    report = crate_report(tmp_path)
    (tmp_path / "example/icu").mkdir()
    (tmp_path / "example/icu/LICENSE").write_text("ICU text\n")

    with pytest.raises(SystemExit, match="example: icu/LICENSE"):
        notices.render(report, toolchain(tmp_path / "sysroot", "1.2.5"), "1")


def test_the_wheel_and_the_crate_declare_the_computed_expression():
    from packaging.licenses import canonicalize_license_expression

    wheel = tomllib.loads((ROOT / "crates/slopvac/pyproject.toml").read_text())
    crate = tomllib.loads((ROOT / "crates/slopvac/Cargo.toml").read_text())
    expression = wheel["project"]["license"]

    assert crate["package"]["license"] == expression
    assert canonicalize_license_expression(expression) == expression
    assert {"Apache-2.0", "MIT", "CC-BY-SA-4.0"} <= set(expression.split(" AND "))


def test_a_manifest_without_one_licence_line_is_refused(tmp_path):
    manifest = tmp_path / "Cargo.toml"
    manifest.write_text('[package]\nname = "x"\n')

    with pytest.raises(SystemExit, match="Cargo.toml has no single licence line"):
        notices.write_licence(manifest, "MIT")


def test_the_crate_licence_replaces_the_workspace_one(tmp_path):
    manifest = tmp_path / "Cargo.toml"
    manifest.write_text('[package]\nlicense.workspace = true\n')

    notices.write_licence(manifest, "Apache-2.0 AND MIT")

    assert tomllib.loads(manifest.read_text())["package"]["license"] == "Apache-2.0 AND MIT"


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
