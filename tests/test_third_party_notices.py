"""scripts/third_party_notices.py refuses notices that would name no copyright holder."""

from __future__ import annotations

import fcntl
import importlib.util
import os
import sys
import threading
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

#: The toolchain's inventory, shaped as COPYRIGHT-library.html: the library's holder, a
#: directory under its own licence whose exception names a file relative to it, one in-tree
#: file under its own licence, and out-of-tree crates: one with an author, one whose notice
#: has the same text under another file name, and one without notices.
INVENTORY = """\
<h2 id="in-tree-files">In-tree files</h2>
<div style="border:1px solid black; padding: 5px;">
    <p>
    <b>File/Directory:</b> <code>.</code>
    </p>
    <p><b>License:</b> Apache-2.0 OR MIT</p>
    <p><b>Copyright:</b> Example Holders</p>
    <p><b>Exceptions:</b></p>
<div style="border:1px solid black; padding: 5px;">
    <p>
    <b>File/Directory:</b> <code>library/core/src/unicode</code>
    </p>
    <p><b>License:</b> Unicode-3.0</p>
    <p><b>Copyright:</b> 1991-2024 Unicode, Inc</p>
    <p><b>Exceptions:</b></p>
<div style="border:1px solid black; padding: 5px;">
    <p>
    <b>File/Directory:</b> <code>mod.rs</code>
    </p>
    <p><b>License:</b> Apache-2.0 OR MIT</p>
    <p><b>Copyright:</b> The mod.rs Holders</p>
</div>
</div>
<div style="border:1px solid black; padding: 5px;">
    <p>
    <b>File/Directory:</b> <code>library/std/src/fuchsia.rs</code>
    </p>
    <p><b>License:</b> BSD-2-Clause AND (Apache-2.0 OR MIT)</p>
    <p><b>Copyright:</b> 2016 The Fuchsia Authors</p>
</div>
</div>
<h2 id="out-of-tree-dependencies">Out-of-tree dependencies</h2>
    <h3>\N{PACKAGE} gimli-0.34.0</h3>
    <p><b>URL:</b> <a href="https://crates.io/crates/gimli/0.34.0">x</a></p>
    <p><b>Authors:</b> The Gimli Developers &#60;gimli@example.com&#62;</p>
    <p><b>License:</b> Unlicense/MIT</p>
        <p><b>Notices:</b>
            <details>
                <summary><code>LICENSE-MIT</code></summary>
                <pre>
Copyright (c) 2015 The Gimli Developers &#34;quoted&#34;

                </pre>
            </details>
        </p>
    <h3>\N{PACKAGE} object-0.1.0</h3>
    <p><b>URL:</b> <a href="https://crates.io/crates/object/0.1.0">x</a></p>
    <p><b>Authors:</b> </p>
    <p><b>License:</b> MIT</p>
        <p><b>Notices:</b>
            <details>
                <summary><code>LICENSE</code></summary>
                <pre>
Copyright (c) 2015 The Gimli Developers &#34;quoted&#34;
                </pre>
            </details>
        </p>
    <h3>\N{PACKAGE} fortanix-sgx-abi-0.6.1</h3>
    <p><b>URL:</b> <a href="https://crates.io/crates/fortanix-sgx-abi/0.6.1">x</a></p>
    <p><b>License:</b> MPL-2.0</p>
</body>
"""


def toolchain(sysroot: Path, musl: str, inventory: str = INVENTORY) -> Path:
    """The files of a toolchain that the notices read, with a libc.a of musl ``musl``."""
    doc = sysroot / "share/doc/rust"
    (doc / "licenses").mkdir(parents=True)
    (doc / "COPYRIGHT-library.html").write_text(inventory)
    (doc / "licenses/MIT.txt").write_text(TEMPLATE["text"])
    (doc / "licenses/Apache-2.0.txt").write_text("Example Apache text\n")
    (doc / "licenses/BSD-2-Clause.txt").write_text("Example BSD-2-Clause text\n")
    (doc / "licenses/Unicode-3.0.txt").write_text("Example Unicode text\n")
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


def test_the_notices_carry_each_component_of_the_toolchain_inventory(tmp_path):
    text, expression = notices.render(
        {"crates": [], "licenses": []}, toolchain(tmp_path, "1.2.5"), "1.0.0"
    )

    # The crate's full notice, unescaped, and the licence that slopvac elects for it.
    assert 'Copyright (c) 2015 The Gimli Developers "quoted"' in text
    assert "gimli 0.34.0  Unlicense OR MIT  (elected: MIT)" in text
    assert "https://crates.io/crates/gimli/0.34.0" in text
    # An in-tree file under its own licence, with its holder and its licence's text.
    assert "library/std/src/fuchsia.rs" in text
    assert "2016 The Fuchsia Authors" in text
    assert "BSD-2-Clause AND (Apache-2.0 OR MIT)  (elected: Apache-2.0 AND BSD-2-Clause)" in text
    assert "Example BSD-2-Clause text" in text
    # A component with no accepted alternative names its own licence in the expression.
    assert "fortanix-sgx-abi 0.6.1  MPL-2.0  (elected: MPL-2.0)" in text
    assert {"BSD-2-Clause", "MIT", "MPL-2.0"} <= set(expression.split(" AND "))
    assert "Unlicense" not in expression.split(" AND ")


def test_a_nested_exception_names_its_full_path_and_scope(tmp_path):
    text, _ = notices.render(
        {"crates": [], "licenses": []}, toolchain(tmp_path, "1.2.5"), "1.0.0"
    )

    assert (
        "\n\nlibrary/core/src/unicode/mod.rs\n"
        "    Exception within library/core/src/unicode\n"
        "    Apache-2.0 OR MIT  (elected: Apache-2.0)\n"
        "    Copyright: The mod.rs Holders\n\n"
    ) in text
    assert (
        "\n\nlibrary/core/src/unicode\n"
        "    Exception within .\n"
        "    Unicode-3.0  (elected: Unicode-3.0)\n"
        "    Copyright: 1991-2024 Unicode, Inc\n\n"
    ) in text
    assert "\nmod.rs\n" not in text


def test_an_out_of_tree_crate_keeps_its_authors(tmp_path):
    text, _ = notices.render(
        {"crates": [], "licenses": []}, toolchain(tmp_path, "1.2.5"), "1.0.0"
    )

    assert (
        "gimli 0.34.0  Unlicense OR MIT  (elected: MIT)\n"
        "    https://crates.io/crates/gimli/0.34.0\n"
        "    Authors: The Gimli Developers <gimli@example.com>\n"
    ) in text
    assert "object 0.1.0  MIT  (elected: MIT)\n    https://crates.io/crates/object/0.1.0\n" in text
    assert "Authors: \n" not in text


def test_a_notice_text_under_two_file_names_is_printed_once_with_each_name(tmp_path):
    text, _ = notices.render(
        {"crates": [], "licenses": []}, toolchain(tmp_path, "1.2.5"), "1.0.0"
    )

    notice = 'Copyright (c) 2015 The Gimli Developers "quoted"'
    assert text.count(notice) == 1
    assert (
        f"{'-' * 80}\nUsed by:\n    LICENSE: object 0.1.0\n    LICENSE-MIT: gimli 0.34.0\n"
        f"{'-' * 80}\n\n{notice}"
    ) in text


@pytest.mark.parametrize(
    ("inventory", "diagnostic"),
    [
        pytest.param(
            INVENTORY.replace('<h2 id="out-of-tree-dependencies">Out-of-tree dependencies</h2>\n', ""),
            "out-of-tree-dependencies",
            id="no-out-of-tree-heading",
        ),
        pytest.param(
            INVENTORY.replace('<h2 id="in-tree-files">In-tree files</h2>\n', ""),
            "in-tree-files",
            id="no-in-tree-heading",
        ),
        pytest.param(
            INVENTORY.partition("<h3>")[0] + "</body>\n",
            "lists no out-of-tree crate",
            id="no-out-of-tree-crate",
        ),
        pytest.param(
            INVENTORY.replace(
                "<p><b>License:</b> MPL-2.0</p>",
                "<p><b>License:</b> MPL-2.0</p><p><b>Maintainers:</b> x</p>",
            ),
            "Maintainers",
            id="unknown-crate-field",
        ),
        pytest.param(
            INVENTORY.replace(
                "<p><b>Copyright:</b> 2016 The Fuchsia Authors</p>",
                "<p><b>Copyright:</b> 2016 The Fuchsia Authors</p><p><b>Notes:</b> x</p>",
            ),
            "Notes",
            id="unknown-in-tree-field",
        ),
        pytest.param(
            INVENTORY.replace("</div>\n</div>\n<h2", "</div>\n<h2"),
            "unbalanced",
            id="unclosed-entry",
        ),
    ],
)
def test_an_inventory_that_the_notices_cannot_copy_in_full_is_refused(
    tmp_path, inventory, diagnostic
):
    sysroot = toolchain(tmp_path, "1.2.5", inventory=inventory)

    with pytest.raises(SystemExit, match=diagnostic):
        notices.render({"crates": [], "licenses": []}, sysroot, "1")


@pytest.mark.parametrize(
    ("licence", "elected"),
    [
        ("MIT OR Apache-2.0", ["Apache-2.0"]),
        ("Unlicense/MIT", ["MIT"]),
        ("MIT OR Apache-2.0 OR LGPL-2.1-or-later", ["Apache-2.0"]),
        ("Apache-2.0 WITH LLVM-exception OR Apache-2.0 OR MIT", ["Apache-2.0"]),
        (
            "Apache-2.0 WITH LLVM-exception AND (Apache-2.0 OR MIT)",
            ["Apache-2.0 WITH LLVM-exception", "Apache-2.0"],
        ),
        ("(MIT OR Apache-2.0) AND Unicode-3.0", ["Apache-2.0", "Unicode-3.0"]),
        ("Apache-2.0 OR BSL-1.0", ["Apache-2.0"]),
    ],
)
def test_each_or_group_elects_the_first_accepted_licence(licence, elected):
    assert notices.elect(licence) == elected


def test_a_component_without_an_accepted_licence_is_refused():
    with pytest.raises(SystemExit, match="LGPL-2.1-or-later"):
        notices.elect("LGPL-2.1-or-later")


def test_an_inventory_without_the_library_s_holder_is_refused(tmp_path):
    inventory = INVENTORY.replace("    <p><b>Copyright:</b> Example Holders</p>\n", "")
    sysroot = toolchain(tmp_path, "1.2.5", inventory=inventory)

    with pytest.raises(SystemExit, match="names no holder"):
        notices.render({"crates": [], "licenses": []}, sysroot, "1")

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


def test_the_licence_expression_names_every_elected_licence(tmp_path):
    sysroot = toolchain(tmp_path / "sysroot", "1.2.5")

    _, expression = notices.render(crate_report(tmp_path), sysroot, "1.0.0")

    assert expression == (
        "Apache-2.0 AND BSD-2-Clause AND BSD-3-Clause AND CC-BY-SA-4.0 AND ISC AND MIT"
        " AND MPL-2.0 AND Unicode-3.0"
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


def generator_outputs() -> set[str]:
    return {path for dist in notices.DISTRIBUTIONS for path in (dist.output, *dist.licensed)}


def committed_outputs(root: Path) -> None:
    """A copy of the committed files that the generator writes, under ``root``."""
    for path in generator_outputs():
        (root / path).parent.mkdir(parents=True, exist_ok=True)
        (root / path).write_bytes((ROOT / path).read_bytes())


def committed_render() -> dict:
    """What the generator renders for the committed tree: notices and expression of each."""
    rendered = {}
    for dist in notices.DISTRIBUTIONS:
        wheel = tomllib.loads((ROOT / dist.licensed[-1]).read_text())
        rendered[dist] = (ROOT / dist.output).read_text(), wheel["project"]["license"]
    return rendered


def test_the_sdk_declares_one_expression_for_what_its_wheels_and_its_sdist_carry():
    from packaging.licenses import canonicalize_license_expression

    _, expression = committed_render()[notices.SDK]

    # The musllinux wheels' libgcc_s, and the sdist's vendor/: PCRE2, sljit, pcre2-sys (MIT
    # elected) and markdown. Spelled out, so that an id that the generator drops fails here.
    terms = set(expression.split(" AND "))
    assert {
        "GPL-3.0-or-later WITH GCC-exception-3.1",
        "BSD-3-Clause",
        "BSD-2-Clause",
        "MIT",
    } <= terms
    assert canonicalize_license_expression(expression) == expression


def sdk_toolchain(sysroot: Path) -> Path:
    """A toolchain that also ships the GCC texts that the SDK notices print for libgcc_s."""
    sysroot = toolchain(sysroot, "1.2.5")
    (sysroot / "share/doc/rust/licenses/GPL-3.0-or-later.txt").write_text("GPL\n")
    (sysroot / "share/doc/rust/licenses/GCC-exception-3.1.txt").write_text("GCC\n")
    return sysroot


def test_the_sdk_notices_name_the_crates_that_only_the_sdist_carries(tmp_path):
    vendored = crate_report(tmp_path)
    vendored["licenses"][0] |= {"name": "BSD 3-Clause", "id": "BSD-3-Clause", "text": "PCRE2\n"}
    sysroot = sdk_toolchain(tmp_path / "sysroot")

    text, expression = notices.render(
        {"crates": [], "licenses": []}, sysroot, "1.0.0", notices.SDK, vendored
    )

    section = text.split("Sources that only the sdist carries: the crates of vendor/")[1]
    assert "example 1.0.0  ISC" in section
    assert "\nPCRE2\n" in section
    assert " AND BSD-3-Clause AND " in expression


def test_a_crate_that_the_wheels_build_from_is_not_listed_as_sdist_only(tmp_path):
    report = crate_report(tmp_path)
    sysroot = sdk_toolchain(tmp_path / "sysroot")

    with pytest.raises(SystemExit, match="the wheels build from example of vendor/"):
        notices.render(report, sysroot, "1.0.0", notices.SDK, report)


def vendor_crate(name: str) -> dict:
    package = {
        "id": f"{name} 1.0.0",
        "name": name,
        "version": "1.0.0",
        "manifest_path": str(ROOT / "vendor" / name / "Cargo.toml"),
    }
    return {"package": package, "license": "MIT"}


def test_the_sdist_report_keeps_the_crates_of_vendor_and_their_licences(tmp_path):
    other = crate_report(tmp_path)
    crates = [vendor_crate("markdown"), vendor_crate("pcre2-sys"), *other["crates"]]
    used_by = [{"crate": entry["package"]} for entry in crates]
    report = {
        "crates": crates,
        "licenses": [
            {"name": "MIT License", "id": "MIT", "text": "MIT\n", "used_by": used_by},
            *other["licenses"],
        ],
    }

    vendored = notices.vendored_report(report)

    assert [e["package"]["name"] for e in vendored["crates"]] == ["markdown", "pcre2-sys"]
    (licence,) = vendored["licenses"]
    assert [u["crate"]["name"] for u in licence["used_by"]] == ["markdown", "pcre2-sys"]


def test_a_vendored_crate_that_no_report_names_is_refused():
    report = {"crates": [vendor_crate("markdown")], "licenses": []}

    with pytest.raises(SystemExit, match="vendor/ holds pcre2-sys"):
        notices.vendored_report(report)


def test_the_notices_pin_the_image_that_builds_the_musllinux_sdk_wheel():
    workflow = (ROOT / ".github/workflows/wheels.yml").read_text()

    assert workflow.count(f"MUSLLINUX_IMAGE: {notices.MUSLLINUX_IMAGE}\n") == 1
    assert sorted(p.name for p in (ROOT / notices.LIBGCC_PATCHES).iterdir()) == [
        "0001-ssp_nonshared.diff",
        "0002-posix_memalign.diff",
        "0003-j2.diff",
        "0004-static-pie.diff",
        "0005-m68k-sqrt.diff",
        "0006-cow-libstdc++v3.diff",
        "0007-fdpic-unwind.diff",
        "0008-fdpic-crtstuff-pr114158.diff",
        "0009-sh-fdpic-pr114641.diff",
    ]


def test_the_wheel_and_the_crate_declare_one_valid_expression():
    from packaging.licenses import canonicalize_license_expression

    _, expression = committed_render()[notices.CLI]
    crate = tomllib.loads((ROOT / "crates/slopvac/Cargo.toml").read_text())

    assert crate["package"]["license"] == expression
    assert canonicalize_license_expression(expression) == expression


def test_the_check_fails_on_stale_manifests_and_writes_nothing(tmp_path, capsys):
    committed_outputs(tmp_path)
    manifests = [path for dist in notices.DISTRIBUTIONS for path in dist.licensed]
    for manifest in manifests:
        path = tmp_path / manifest
        path.write_text(path.read_text().replace("Apache-2.0 AND ", ""))
    before = {p: p.read_bytes() for p in tmp_path.rglob("*") if p.is_file()}

    code = notices.generate(committed_render(), check=True, root=tmp_path)

    assert code == 1
    err = capsys.readouterr().err
    assert all(manifest in err for manifest in manifests)
    assert not [dist.output for dist in notices.DISTRIBUTIONS if dist.output in err]
    assert {p: p.read_bytes() for p in tmp_path.rglob("*") if p.is_file()} == before


def test_the_check_passes_the_committed_outputs(tmp_path):
    committed_outputs(tmp_path)

    assert notices.generate(committed_render(), check=True, root=tmp_path) == 0


def test_the_generated_entry_checks_every_file_that_the_generator_writes():
    spec = importlib.util.spec_from_file_location("generated", ROOT / "scripts/generated.py")
    assert spec is not None and spec.loader is not None
    generated = importlib.util.module_from_spec(spec)
    sys.modules[spec.name] = generated
    spec.loader.exec_module(generated)
    (entry,) = [e for e in generated.ENTRIES if e.name == "third-party-notices"]

    assert set(entry.outputs) == generator_outputs()
    assert entry.check_flag == "--check"
    # The generator reads the Unicode version from the headers these two entries write.
    assert {"text-unicode-tables", "sanitize-tables"} <= set(entry.needs)


def test_an_invalid_manifest_leaves_every_output_unchanged(tmp_path, monkeypatch):
    committed_outputs(tmp_path)
    second = tmp_path / notices.MANIFESTS[1]
    second.write_text(second.read_text().replace("\nlicense = ", "\nlicence = "))
    before = {p: p.read_bytes() for p in tmp_path.rglob("*") if p.is_file()}

    with pytest.raises(SystemExit, match="no single licence line"):
        notices.generate({notices.CLI: ("new notices\n", "MIT")}, check=False, root=tmp_path)

    assert {p: p.read_bytes() for p in tmp_path.rglob("*") if p.is_file()} == before


def test_a_file_changed_while_the_notices_render_is_not_overwritten(tmp_path):
    committed_outputs(tmp_path)
    inputs = notices.read_outputs(tmp_path)
    (tmp_path / notices.MANIFESTS[0]).write_text("edited meanwhile\n")

    with pytest.raises(SystemExit, match="changed while"):
        notices.generate({notices.CLI: ("new notices\n", "MIT")}, check=False, root=tmp_path, inputs=inputs)

    assert (tmp_path / notices.MANIFESTS[0]).read_text() == "edited meanwhile\n"
    assert (tmp_path / notices.OUTPUT_PATH).read_bytes() == (ROOT / notices.OUTPUT_PATH).read_bytes()


def test_the_write_replaces_every_file(tmp_path):
    committed_outputs(tmp_path)

    # Each file gets its own notices and expression, so a swapped output fails.
    rendered = {
        notices.CLI: ("new CLI notices\n", "Apache-2.0 AND MIT"),
        notices.SDK: ("new SDK notices\n", "Apache-2.0 AND ISC"),
    }

    assert notices.generate(rendered, check=False, root=tmp_path) == 0

    for dist, (text, expression) in rendered.items():
        assert (tmp_path / dist.output).read_text() == text
        for manifest in dist.licensed:
            assert f'license = "{expression}"' in (tmp_path / manifest).read_text()
    assert not [p for p in tmp_path.rglob("*") if p.name.endswith(".tmp")]


def test_the_write_leaves_another_writer_s_temporary_file_alone(tmp_path):
    committed_outputs(tmp_path)
    target = tmp_path / notices.OUTPUT_PATH
    other = target.with_name(f".{target.name}.tmp")
    other.write_text("another writer's half-written file\n")

    assert notices.generate({notices.CLI: ("new notices\n", "MIT")}, check=False, root=tmp_path) == 0

    assert target.read_text() == "new notices\n"
    assert other.read_text() == "another writer's half-written file\n"


def test_a_file_edited_after_the_first_replacement_is_not_overwritten(tmp_path, monkeypatch):
    committed_outputs(tmp_path)
    edited = tmp_path / notices.MANIFESTS[1]
    replace = os.replace

    def replace_then_edit(source, destination):
        replace(source, destination)
        if not edited.read_text().startswith("edited"):
            edited.write_text("edited meanwhile\n")

    monkeypatch.setattr(notices.os, "replace", replace_then_edit)

    with pytest.raises(SystemExit, match=notices.MANIFESTS[1]):
        notices.generate({notices.CLI: ("new notices\n", "MIT")}, check=False, root=tmp_path)

    assert edited.read_text() == "edited meanwhile\n"
    assert not [p for p in tmp_path.rglob("*") if p.name.endswith(".tmp")]


def test_a_write_waits_for_the_writer_that_holds_the_lock(tmp_path):
    committed_outputs(tmp_path)
    lock = tmp_path / notices.LOCK_PATH
    lock.parent.mkdir(parents=True, exist_ok=True)
    result: list[int] = []

    with lock.open("a") as held:
        fcntl.flock(held, fcntl.LOCK_EX)
        writer = threading.Thread(
            target=lambda: result.append(
                notices.generate({notices.CLI: ("new notices\n", "MIT")}, check=False, root=tmp_path)
            )
        )
        writer.start()
        writer.join(timeout=0.5)
        assert writer.is_alive()
        assert (tmp_path / notices.OUTPUT_PATH).read_bytes() == (ROOT / notices.OUTPUT_PATH).read_bytes()
    writer.join(timeout=10)

    assert result == [0]
    assert (tmp_path / notices.OUTPUT_PATH).read_text() == "new notices\n"


# PEP 639 deprecates licence classifiers beside a License-Expression.
@pytest.mark.parametrize(
    "manifest", ["crates/slopvac/pyproject.toml", "packages/slopvac-plugin/pyproject.toml"]
)
def test_the_wheel_declares_no_licence_classifier(manifest):
    wheel = tomllib.loads((ROOT / manifest).read_text())

    assert not [c for c in wheel["project"]["classifiers"] if c.startswith("License ::")]


def test_a_manifest_without_one_licence_line_is_refused(tmp_path):
    manifest = tmp_path / "Cargo.toml"
    manifest.write_text('[package]\nname = "x"\n')

    with pytest.raises(SystemExit, match="Cargo.toml has no single licence line"):
        notices.with_licence(manifest, manifest.read_text(), "MIT")


def test_the_crate_licence_replaces_the_workspace_one(tmp_path):
    manifest = tmp_path / "Cargo.toml"

    text = notices.with_licence(manifest, "[package]\nlicense.workspace = true\n", "Apache-2.0 AND MIT")

    assert tomllib.loads(text)["package"]["license"] == "Apache-2.0 AND MIT"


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


def test_the_sdk_notices_leave_out_what_only_the_binary_embeds(tmp_path):
    sysroot = sdk_toolchain(tmp_path)

    text, expression = notices.render(
        {"crates": [], "licenses": []}, sysroot, "1.0.0", notices.SDK
    )

    (section,) = [part for part in text.split("=" * 80 + "\n") if part.startswith("\nThe musl")]
    assert "Bundled library libgcc_s: GCC 12.4.0, " in text
    assert "https://ftpmirror.gnu.org/gnu/gcc/gcc-12.4.0/gcc-12.4.0.tar.xz" in section
    assert "rust-musl-cross:x86_64-musl@sha256:" in section
    assert "musl-cross-make/gcc-12.4.0/0004-static-pie.diff" in section
    assert section.endswith("toolchain ships them.\n\nGCC\n\nGPL\n\n")
    assert "CC BY-SA" not in text
    assert "PCRE2" not in text
    assert "musl libc 1.2.5" not in text
    assert notices.LIBGCC_SPDX in expression
    assert "CC-BY-SA-4.0" not in expression
