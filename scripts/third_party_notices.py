#!/usr/bin/env python3
"""Write the third-party notices that every slopvac release file ships.

The binary embeds the CC BY-SA 4.0 tagger model, code ported from prose, PCRE2 and every
Rust dependency, and a redistributed binary must carry their notices. cargo-about reads the
licence of each crate that reaches a release target (about.toml); this script adds the
notices that no crate declares and writes crates/slopvac/THIRD-PARTY-NOTICES. Those are
the model's and the ported code's, the Rust standard library's (from the toolchain of
rust-toolchain.toml), musl's (the version that toolchain links) and the Unicode licence for
slopvac's own tables. The wheel
(`license-files` in crates/slopvac/pyproject.toml) and each cargo-dist archive (`include`
in dist-workspace.toml) ship that file. The script also writes the SPDX expression of every
licence that the file prints, joined by AND, as the `license` of the wheel and of the
slopvac crate.

    python3 scripts/third_party_notices.py

The file is committed, since maturin and `dist build` cannot generate it; the
`third-party-notices` entry of scripts/generated.py regenerates it and the two manifests and
fails on a difference.
A missing cargo-about is installed under target/tools/ by scripts/install_cargo_about.sh, and
a missing musl target is added with rustup.
"""

from __future__ import annotations

import html
import json
import os
import re
import shutil
import subprocess
import tempfile
from pathlib import Path

ROOT = Path(__file__).resolve().parents[1]
OUTPUT = ROOT / "crates/slopvac/THIRD-PARTY-NOTICES"
VERSION = "0.9.3"  # keep in step with scripts/install_cargo_about.sh
REPOSITORY = "https://github.com/slopvac/slopvac"

#: The manifests whose `license` is the expression of what the binary ships.
MANIFESTS = ("crates/slopvac/Cargo.toml", "crates/slopvac/pyproject.toml")
#: slopvac's own licence (LICENSE), first in the expression.
OWN_LICENCE = "Apache-2.0"

#: The notices of what no crate's licence field declares, each from its own file, with the
#: SPDX id of each.
SECTIONS: tuple[tuple[str, str, str], ...] = (
    (
        "Part-of-speech model en.bin: CC BY-SA 4.0",
        "crates/slopvac-pos/model/LICENSE-MODEL.md",
        "CC-BY-SA-4.0",
    ),
    (
        "The legal code of CC BY-SA 4.0, from "
        "https://creativecommons.org/licenses/by-sa/4.0/legalcode.txt",
        "crates/slopvac/licenses/CC-BY-SA-4.0-legalcode.txt",
        "CC-BY-SA-4.0",
    ),
    (
        "Tagger and tokenizer ported from prose: MIT",
        "crates/slopvac-pos/LICENSE-prose",
        "MIT",
    ),
    (
        "PCRE2 (vendored C library)",
        "crates/slopvac-pcre2/licenses/PCRE2.txt",
        "BSD-3-Clause",
    ),
    (
        "sljit (PCRE2's JIT compiler)",
        "crates/slopvac-pcre2/licenses/SLJIT.txt",
        "BSD-2-Clause",
    ),
)

#: Crates that publish no licence file, with the upstream file at the commit the published
#: crate names. cargo-about prints the licence's template for them, which names no holder.
UNPUBLISHED = {"tree-sitter-java": "crates/slopvac-comments/licenses/tree-sitter-java.txt"}
#: In a licence text, the sign that it is a template and not the crate's own file.
PLACEHOLDER = "<copyright holders>"

#: The musl target of the releases, whose self-contained libc.a their binaries link.
MUSL_TARGET = "x86_64-unknown-linux-musl"
#: Upstream licence files that neither a crate nor the toolchain carries.
LICENSES = "crates/slopvac/licenses"
#: slopvac's own generated tables of Unicode data; each header names its Unicode version.
UNICODE_TABLES = (
    "crates/slopvac-pos/src/unicode_tables.rs",
    "crates/slopvac-sanitize/src/tables.rs",
    "crates/slopvac-text/src/unicode_data.rs",
)

#: Names of licence and notice files that a crate carries beside code it bundles.
NOTICE_NAMES = ("license", "licence", "copying", "copyright", "notice")
#: The SPDX ids of each bundled licence file that the notices print, by crate and path. The
#: ICU file of tree-sitter holds the ICU 58 notice (Unicode-DFS-2016) and, for its IBM
#: headers, the ICU 1.8.1 to 57.1 licence (ICU); deny.toml clarifies tree-sitter to match.
BUNDLED_LICENCES: dict[tuple[str, str], tuple[str, ...]] = {
    ("regex-syntax", "src/unicode_tables/LICENSE-UNICODE"): ("Unicode-DFS-2016",),
    ("ring", "src/polyfill/once_cell/LICENSE-MIT"): ("MIT",),
    ("ring", "third_party/fiat/LICENSE"): ("Apache-2.0",),
    ("tree-sitter", "src/unicode/LICENSE"): ("Unicode-DFS-2016", "ICU"),
    ("tree-sitter", "src/wasm-stdlib/libc/LICENSE"): ("MIT",),
}

HEADER = """\
Third-party notices for slopvac

slopvac is licensed under Apache-2.0 (see LICENSE). Its binary also contains the
third-party software and data named below, under their own licences.
scripts/third_party_notices.py writes this file; do not edit it.
"""

RULE = "=" * 80


def cargo_about() -> str:
    """The pinned cargo-about, installed under target/tools/ when PATH has no such one."""
    tools = ROOT / "target/tools" / f"cargo-about-{VERSION}"
    for candidate in (shutil.which("cargo-about"), tools / "bin/cargo-about"):
        if candidate and Path(candidate).is_file():
            done = subprocess.run(
                [str(candidate), "--version"],
                capture_output=True,
                text=True,
                check=False,
            )
            if done.stdout.split() == ["cargo-about", VERSION]:
                return str(candidate)
    with tempfile.TemporaryDirectory() as temp:
        github_path = Path(temp) / "github-path"
        github_path.touch()
        subprocess.run(
            ["bash", str(ROOT / "scripts/install_cargo_about.sh")],
            check=True,
            env={
                **os.environ,
                "CARGO_HOME": str(tools),
                "RUNNER_TEMP": temp,
                "GITHUB_PATH": str(github_path),
            },
        )
    return str(tools / "bin/cargo-about")


def licence_report() -> dict:
    """cargo-about's JSON for the crates of the slopvac binary."""
    tool = cargo_about()
    # Fetch first, so that cargo-about itself runs offline and reads only the locked sources.
    subprocess.run(["cargo", "fetch", "--quiet", "--locked"], cwd=ROOT, check=True)
    with tempfile.TemporaryDirectory() as temp:
        report = Path(temp) / "about.json"
        subprocess.run(
            [
                tool,
                "generate",
                "--format",
                "json",
                "--frozen",
                "--fail",
                "--manifest-path",
                "crates/slopvac/Cargo.toml",
                "--output-file",
                str(report),
            ],
            cwd=ROOT,
            check=True,
        )
        return json.loads(report.read_text(encoding="utf-8"))


def first_party(package: dict) -> bool:
    return Path(package["manifest_path"]).is_relative_to(ROOT / "crates")


def source(package: dict) -> str:
    """Where a recipient gets the crate's source, which MPL-2.0 section 3.2 needs."""
    url = f"https://crates.io/crates/{package['name']}"
    manifest = Path(package["manifest_path"])
    if not manifest.is_relative_to(ROOT / "vendor"):
        return f"{url}/{package['version']}"
    # A vendored copy adds build metadata that the published crate's version lacks.
    url = f"{url}/{package['version'].partition('+')[0]}"
    directory = manifest.parent.relative_to(ROOT).as_posix()
    return f"{url}, changed in {REPOSITORY}/tree/main/{directory}"


def plain(text: str) -> str:
    """The text with LF line ends and no trailing space, so that the output is stable."""
    return "\n".join(line.rstrip() for line in text.splitlines()).strip("\n")


def heading(title: str) -> str:
    return f"{RULE}\n{title}\n{RULE}"


def crate_list(report: dict) -> str:
    crates = sorted(
        (entry["package"]["name"], entry["package"]["version"], entry)
        for entry in report["crates"]
        if not first_party(entry["package"])
    )
    return "\n".join(
        f"{name} {version}  {entry['license']}\n    {source(entry['package'])}"
        for name, version, entry in crates
    )


def crate_licences(report: dict) -> set[str]:
    """The SPDX ids of the licence texts that the third-party crates get."""
    return {
        licence["id"]
        for licence in report["licenses"]
        if any(not first_party(u["crate"]) for u in licence["used_by"])
    }


def licence_texts(report: dict) -> str:
    """Each distinct licence text once, with the crates that it covers."""
    users: dict[tuple[str, str, str], set[str]] = {}
    covered: set[str] = set()
    for licence in report["licenses"]:
        packages = [u["crate"] for u in licence["used_by"] if not first_party(u["crate"])]
        covered.update(p["id"] for p in packages)
        for package in packages:
            key = (licence["name"], licence["id"], own_text(licence, package))
            users.setdefault(key, set()).add(f"{package['name']} {package['version']}")
    for entry in report["crates"]:
        if not first_party(entry["package"]) and entry["package"]["id"] not in covered:
            raise SystemExit(f"no licence text for {entry['package']['name']}")
    return "\n\n".join(
        f"{'-' * 80}\n{name} ({spdx})\nUsed by: {', '.join(sorted(used_by))}\n"
        f"{'-' * 80}\n\n{text}"
        for (name, spdx, text), used_by in sorted(
            users.items(), key=lambda item: (item[0][1], sorted(item[1]), item[0][2])
        )
    )


def own_text(licence: dict, package: dict) -> str:
    """The licence text that names the holders of ``package``."""
    text = plain(licence["text"])
    if PLACEHOLDER not in text:
        return text
    path = UNPUBLISHED.get(package["name"])
    if path is None:
        raise SystemExit(
            f"{package['name']} got the {licence['id']} template, which names no holder: "
            "add a clarification to about.toml, or its upstream file to UNPUBLISHED"
        )
    return plain((ROOT / path).read_text(encoding="utf-8"))


def bundled_notices(report: dict, printed: str) -> tuple[str, set[str]]:
    """The licence and notice files that cargo-about does not read: those below a crate's
    root, beside bundled code, and NOTICE files, with the SPDX ids of the ones printed. A
    text already in ``printed`` is left out."""
    seen = [" ".join(printed.split())]
    found = []
    ids: set[str] = set()
    for entry in sorted(
        report["crates"], key=lambda e: (e["package"]["name"], e["package"]["version"])
    ):
        package = entry["package"]
        if first_party(package):
            continue
        root = Path(package["manifest_path"]).parent
        for path in sorted(root.rglob("*")):
            if not is_bundled_notice(path.relative_to(root)) or not path.is_file():
                continue
            text = plain(path.read_text(encoding="utf-8", errors="replace"))
            words = " ".join(text.split())
            if any(words in earlier for earlier in seen):
                continue
            seen.append(words)
            relative = path.relative_to(root).as_posix()
            spdx = BUNDLED_LICENCES.get((package["name"], relative))
            if spdx is None:
                raise SystemExit(
                    f"{package['name']}: {relative} is a bundled licence without SPDX ids: "
                    "add them to BUNDLED_LICENCES"
                )
            ids.update(spdx)
            where = f"{package['name']} {package['version']}: {relative}"
            found.append(f"{'-' * 80}\n{where}\n{'-' * 80}\n\n{text}")
    return "\n\n".join(found), ids


def is_bundled_notice(path: Path) -> bool:
    name = path.name.lower()
    if not name.startswith(NOTICE_NAMES) or path.suffix in (".rs", ".json"):
        return False
    # cargo-about reads the licence files at a crate's root, but no NOTICE file.
    return len(path.parts) > 1 or name.startswith("notice")


def toolchain() -> tuple[Path, str]:
    """The sysroot and release of the toolchain that rust-toolchain.toml pins."""
    env = {k: v for k, v in os.environ.items() if k != "RUSTUP_TOOLCHAIN"}

    def run(*args: str) -> str:
        done = subprocess.run(
            args, cwd=ROOT, env=env, check=True, stdout=subprocess.PIPE, text=True
        )
        return done.stdout

    sysroot = Path(run("rustc", "--print", "sysroot").strip())
    if not (sysroot / "lib/rustlib" / MUSL_TARGET / "lib/self-contained").is_dir():
        run("rustup", "target", "add", MUSL_TARGET)
    return sysroot, run("rustc", "--version").split()[1]


def std_section(sysroot: Path, release: str) -> str:
    """The standard library's two licences, as the toolchain ships them."""
    doc = sysroot / "share/doc/rust"
    listing = (doc / "COPYRIGHT-library.html").read_text(encoding="utf-8")
    # The entry for the directory "." names the holders of the library as a whole.
    holder = re.search(
        r"<code>\.</code>.*?<b>Copyright:</b>([^<]+)<", listing, re.DOTALL
    )
    if holder is None:
        raise SystemExit("COPYRIGHT-library.html names no holder of the Rust standard library")
    mit = plain((doc / "licenses/MIT.txt").read_text(encoding="utf-8")).replace(
        "<year> <copyright holders>", html.unescape(holder[1].strip())
    )
    return "\n\n".join(
        [
            heading(f"Rust standard library {release}: MIT or Apache-2.0"),
            f"From share/doc/rust/ of the Rust {release} toolchain. Some of its files and\n"
            "dependencies carry other licences, which the toolchain lists in\n"
            "share/doc/rust/COPYRIGHT-library.html.",
            mit,
            plain((doc / "licenses/Apache-2.0.txt").read_text(encoding="utf-8")),
        ]
    )


def musl_section(sysroot: Path) -> str:
    """The COPYRIGHT file of the musl version that the toolchain's libc.a holds."""
    libc = sysroot / "lib/rustlib" / MUSL_TARGET / "lib/self-contained/libc.a"
    version = musl_version(libc.read_bytes())
    url = f"https://musl.libc.org/releases/musl-{version}.tar.gz"
    path = ROOT / LICENSES / f"musl-{version}-COPYRIGHT.txt"
    if not path.is_file():
        raise SystemExit(
            f"the toolchain links musl {version}: copy COPYRIGHT from {url} to "
            f"{path.relative_to(ROOT).as_posix()}"
        )
    return "\n\n".join(
        [
            heading(f"musl libc {version}, linked into the static musl binaries: MIT"),
            f"The file COPYRIGHT of {url}",
            plain(path.read_text(encoding="utf-8")),
        ]
    )


def musl_version(archive: bytes) -> str:
    """The release that musl's version.o holds in ``archive``, a GNU ar file."""
    offset = len(b"!<arch>\n")
    while offset + 60 <= len(archive):
        header = archive[offset : offset + 60]
        size = int(header[48:58])
        if header[:16].rstrip() == b"version.lo/":
            member = archive[offset + 60 : offset + 60 + size]
            found = re.search(rb"\x00(\d+\.\d+\.\d+)\x00", member)
            if found:
                return found[1].decode()
        offset += 60 + size + size % 2
    raise SystemExit("libc.a has no version.lo that names a musl release")


def unicode_version(table: Path) -> str:
    """The Unicode version that the header of a generated table names."""
    head = "\n".join(table.read_text(encoding="utf-8").splitlines()[:5])
    found = re.search(r"Unicode (?:Character Database )?(\d+\.\d+\.\d+)", head)
    if found is None:
        raise SystemExit(f"{table} names no Unicode version in its header")
    return found[1]


def unicode_section() -> str:
    tables = "\n".join(
        f"{table}: Unicode {unicode_version(ROOT / table)}" for table in UNICODE_TABLES
    )
    return "\n\n".join(
        [
            heading("Unicode data in slopvac's own tables: Unicode License V3"),
            "These generated tables are built from Unicode data:",
            tables,
            "The licence, from https://www.unicode.org/license.txt",
            plain((ROOT / LICENSES / "UNICODE-LICENSE-V3.txt").read_text(encoding="utf-8")),
        ]
    )


def render(report: dict, sysroot: Path, release: str) -> tuple[str, str]:
    """The notices, and the SPDX expression of every licence that they print: slopvac's
    own first, then the rest in order, joined by AND."""
    parts = [HEADER.rstrip("\n")]
    # The standard library's MIT and Apache-2.0, musl's MIT and the Unicode tables' licence.
    ids = {spdx for _, _, spdx in SECTIONS} | {"MIT", "Apache-2.0", "Unicode-3.0"}
    for title, path, _ in SECTIONS:
        parts += [heading(title), plain((ROOT / path).read_text(encoding="utf-8"))]
    parts += [heading("Rust crates"), crate_list(report)]
    parts += [heading("Licence texts of the Rust crates"), licence_texts(report)]
    bundled, bundled_ids = bundled_notices(report, "\n\n".join(parts))
    parts += [heading("Licences of code that the Rust crates bundle"), bundled]
    parts += [std_section(sysroot, release), musl_section(sysroot), unicode_section()]
    others = sorted((ids | bundled_ids | crate_licences(report)) - {OWN_LICENCE})
    return "\n\n".join(parts) + "\n", " AND ".join([OWN_LICENCE, *others])


def write_licence(manifest: Path, expression: str) -> None:
    """Set the `license` line of a Cargo.toml or pyproject.toml to ``expression``."""
    text = manifest.read_text(encoding="utf-8")
    line = re.compile(r'^license(?:\.workspace = true| = "[^"\n]*")$', re.MULTILINE)
    if len(line.findall(text)) != 1:
        raise SystemExit(f"{manifest} has no single licence line to write the expression to")
    updated = line.sub(lambda _: f'license = "{expression}"', text)
    if updated != text:
        manifest.write_text(updated, encoding="utf-8")


def main() -> int:
    text, expression = render(licence_report(), *toolchain())
    OUTPUT.write_text(text, encoding="utf-8")
    for manifest in MANIFESTS:
        write_licence(ROOT / manifest, expression)
    return 0


if __name__ == "__main__":
    raise SystemExit(main())
