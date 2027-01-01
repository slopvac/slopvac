#!/usr/bin/env python3
"""Write the third-party notices that every slopvac release file ships.

The binary embeds the CC BY-SA 4.0 tagger model, code ported from prose, PCRE2 and every
Rust dependency, and a redistributed binary must carry their notices. cargo-about reads the
licence of each crate that reaches a release target (about.toml); this script adds the
notices that no crate declares and writes crates/slopvac/THIRD-PARTY-NOTICES. Those are
the model's and the ported code's, the Rust standard library's, musl's (the version that the
toolchain links) and the Unicode licence for slopvac's own tables. The standard library's
come from the inventory of the toolchain of rust-toolchain.toml
(share/doc/rust/COPYRIGHT-library.html): every in-tree file and out-of-tree crate it lists,
with every notice text it carries. The wheel (`license-files` in
crates/slopvac/pyproject.toml) and each cargo-dist archive (`include` in
dist-workspace.toml) ship that file. The script also writes the SPDX expression of the
file's licences, joined by AND, as the `license` of the wheel and of the slopvac crate. For
a licence choice (OR) it takes the alternative that comes first in the `accepted` list of
about.toml, and the notices record each such election.

    python3 scripts/third_party_notices.py          # write the notices and both manifests
    python3 scripts/third_party_notices.py --check  # exit 1 when any of the three differs

The file is committed, since maturin and `dist build` cannot generate it; the
`third-party-notices` entry of scripts/generated.py runs the check. A write prepares all
three files first and replaces none when one cannot be written; it replaces each file
atomically, and refuses one that changed while the notices were rendered.
A missing cargo-about is installed under target/tools/ by scripts/install_cargo_about.sh, and
a missing musl target is added with rustup.
"""

from __future__ import annotations

import argparse
import html
import json
import os
import re
import shutil
import subprocess
import sys
import tempfile
import tomllib
from pathlib import Path

ROOT = Path(__file__).resolve().parents[1]
OUTPUT_PATH = "crates/slopvac/THIRD-PARTY-NOTICES"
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


def accepted_licences() -> list[str]:
    """The `accepted` list of about.toml, in its order of preference."""
    return tomllib.loads((ROOT / "about.toml").read_text(encoding="utf-8"))["accepted"]


class LicenceElection:
    """A reader of one SPDX expression that elects the licences which satisfy it: every
    term of an AND, and of an OR the alternative whose licences come first in ``accepted``.
    Each method returns None for a part that no accepted licence satisfies."""

    def __init__(self, expression: str, accepted: list[str]) -> None:
        self.expression = expression
        self.accepted = accepted
        self.tokens = re.findall(r"\(|\)|[^\s()]+", expression.replace("/", " OR "))
        self.position = 0

    def peek(self) -> str | None:
        return self.tokens[self.position] if self.position < len(self.tokens) else None

    def take(self) -> str:
        if self.peek() is None:
            raise SystemExit(f"cannot read the licence expression: {self.expression}")
        self.position += 1
        return self.tokens[self.position - 1]

    def term(self) -> list[str] | None:
        if self.peek() == "(":
            self.take()
            inner = self.any_of()
            if self.take() != ")":
                raise SystemExit(f"unbalanced licence expression: {self.expression}")
            return inner
        licence = self.take()
        if self.peek() == "WITH":
            self.take()
            licence = f"{licence} WITH {self.take()}"
        return [licence] if licence in self.accepted else None

    def all_of(self) -> list[str] | None:
        terms = [self.term()]
        while self.peek() == "AND":
            self.take()
            terms.append(self.term())
        if None in terms:
            return None
        return [licence for t in terms if t is not None for licence in t]

    def any_of(self) -> list[str] | None:
        options = [self.all_of()]
        while self.peek() == "OR":
            self.take()
            options.append(self.all_of())
        found = [o for o in options if o is not None]
        return min(found, key=self.rank) if found else None

    def rank(self, licences: list[str]) -> list[int]:
        return sorted(self.accepted.index(licence) for licence in licences)


def elect(expression: str) -> list[str]:
    """The licences that satisfy an SPDX ``expression``, by about.toml's `accepted` list.
    Cargo's legacy ``A/B`` reads as ``A OR B``."""
    reader = LicenceElection(expression, accepted_licences())
    elected = reader.any_of()
    if reader.peek() is not None:
        raise SystemExit(f"cannot read the licence expression: {expression}")
    if elected is None:
        raise SystemExit(f"no licence of about.toml's `accepted` list satisfies {expression}")
    return list(dict.fromkeys(elected))


def election(expression: str, elected: list[str]) -> str:
    """``expression`` as SPDX writes it, and the licences that slopvac elects from it."""
    spdx = " ".join(expression.replace("/", " OR ").split())
    return f"{spdx}  (elected: {' AND '.join(sorted(elected))})"


def inventory_field(chunk: str, name: str) -> list[str]:
    return [
        html.unescape(value.strip())
        for value in re.findall(rf"<b>{name}:</b>([^<]*)</p>", chunk)
    ]


def in_tree_entries(listing: str) -> list[tuple[list[str], str, list[str]]]:
    """Each in-tree entry of the inventory: its files, its licence and its holders."""
    section = listing.partition('<h2 id="in-tree-files">')[2].partition(
        '<h2 id="out-of-tree-dependencies">'
    )[0]
    entries = []
    # An entry's exceptions nest inside it, so each entry runs to the next entry's start.
    for chunk in section.split("<b>File/Directory:</b>")[1:]:
        files = re.findall(r"<code>([^<]*)</code>", chunk.partition("</p>")[0])
        licence = inventory_field(chunk, "License")
        if len(licence) != 1:
            raise SystemExit(f"an in-tree entry of the Rust inventory has {len(licence)} licences")
        entries.append(([html.unescape(f) for f in files], licence[0], inventory_field(chunk, "Copyright")))
    return entries


def out_of_tree_crates(listing: str) -> list[tuple[str, str, str, list[tuple[str, str]]]]:
    """Each out-of-tree crate of the inventory: name, version, licence and notice texts."""
    section = listing.partition('<h2 id="out-of-tree-dependencies">')[2]
    crates = []
    for chunk in section.split("<h3>")[1:]:
        url = re.search(r'href="https://crates\.io/crates/([^/"]+)/([^"]+)"', chunk)
        licence = inventory_field(chunk, "License")
        if url is None or len(licence) != 1:
            raise SystemExit(f"cannot read the Rust inventory entry {chunk.partition('<')[0]!r}")
        texts = [
            (html.unescape(name), plain(html.unescape(text)))
            for name, text in re.findall(
                r"<summary><code>([^<]*)</code></summary>\s*<pre>(.*?)</pre>", chunk, re.DOTALL
            )
        ]
        crates.append((url[1], url[2], licence[0], texts))
    return crates


def toolchain_licence(doc: Path, licence: str) -> str:
    """The toolchain's text of ``licence``, with its exception's text after it."""
    names = licence.split(" WITH ")
    paths = [doc / "licenses" / f"{name}.txt" for name in names]
    for path in paths:
        if not path.is_file():
            raise SystemExit(f"the Rust toolchain has no licences/{path.name} for {licence}")
    return "\n\n".join(plain(path.read_text(encoding="utf-8")) for path in paths)


def std_section(sysroot: Path, release: str) -> tuple[str, set[str]]:
    """The standard library's notices from the toolchain's inventory, and the licences that
    slopvac elects for them."""
    doc = sysroot / "share/doc/rust"
    listing = (doc / "COPYRIGHT-library.html").read_text(encoding="utf-8")
    in_tree = in_tree_entries(listing)
    # The entry for the directory "." names the holders of the library as a whole.
    holders = [holders for files, _, holders in in_tree if files == ["."]]
    if not holders or not holders[0]:
        raise SystemExit("COPYRIGHT-library.html names no holder of the Rust standard library")
    mit = plain((doc / "licenses/MIT.txt").read_text(encoding="utf-8")).replace(
        "<year> <copyright holders>", holders[0][0]
    )
    ids: set[str] = set()
    files = []
    texts: dict[str, None] = {}
    for paths, licence, owners in in_tree:
        elected = elect(licence)
        ids.update(elected)
        texts.update(dict.fromkeys(elected))
        files.append(
            "\n".join(
                [
                    ", ".join(paths) or "(files that the inventory does not name)",
                    f"    {election(licence, elected)}",
                    *(f"    Copyright: {owner}" for owner in owners),
                ]
            )
        )
    crates = []
    users: dict[tuple[str, str], set[str]] = {}
    for name, version, licence, notices in out_of_tree_crates(listing):
        elected = elect(licence)
        ids.update(elected)
        listed = f"{name} {version}  {election(licence, elected)}\n    https://crates.io/crates/{name}/{version}"
        if not notices:
            listed += "\n    The inventory carries no notice file for this crate."
        crates.append(listed)
        for file, text in notices:
            users.setdefault((file, text), set()).add(f"{name} {version}")
    notice_texts = "\n\n".join(
        f"{'-' * 80}\n{file}\nUsed by: {', '.join(sorted(used_by))}\n{'-' * 80}\n\n{text}"
        for (file, text), used_by in sorted(users.items(), key=lambda item: (sorted(item[1]), item[0]))
    )
    section = [
        heading(f"Rust standard library {release}"),
        f"From share/doc/rust/ of the Rust {release} toolchain: its inventory\n"
        "COPYRIGHT-library.html, with the licence that slopvac elects where a component\n"
        "offers a choice.",
        heading("Rust standard library: in-tree files"),
        "\n\n".join(files),
        heading("Rust standard library: licence texts of the in-tree files"),
        mit,
        *(toolchain_licence(doc, licence) for licence in sorted(texts)),
        heading("Rust standard library: out-of-tree crates"),
        "\n".join(crates),
        heading("Rust standard library: notices of the out-of-tree crates"),
        notice_texts,
    ]
    return "\n\n".join(part for part in section if part), ids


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
    """The notices, and the SPDX expression of their licences: slopvac's own first, then
    the rest in order, joined by AND."""
    parts = [HEADER.rstrip("\n")]
    # The standard library's MIT text (printed beside the elected licence), musl's MIT and
    # the Unicode tables' licence.
    ids = {spdx for _, _, spdx in SECTIONS} | {"MIT", "Unicode-3.0"}
    for title, path, _ in SECTIONS:
        parts += [heading(title), plain((ROOT / path).read_text(encoding="utf-8"))]
    parts += [heading("Rust crates"), crate_list(report)]
    parts += [heading("Licence texts of the Rust crates"), licence_texts(report)]
    bundled, bundled_ids = bundled_notices(report, "\n\n".join(parts))
    parts += [heading("Licences of code that the Rust crates bundle"), bundled]
    std, std_ids = std_section(sysroot, release)
    parts += [std, musl_section(sysroot), unicode_section()]
    others = sorted((ids | bundled_ids | std_ids | crate_licences(report)) - {OWN_LICENCE})
    return "\n\n".join(parts) + "\n", " AND ".join([OWN_LICENCE, *others])


def with_licence(manifest: Path, text: str, expression: str) -> str:
    """``text``, a Cargo.toml or pyproject.toml, with its `license` line set to ``expression``."""
    line = re.compile(r'^license(?:\.workspace = true| = "[^"\n]*")$', re.MULTILINE)
    if len(line.findall(text)) != 1:
        raise SystemExit(f"{manifest} has no single licence line to write the expression to")
    return line.sub(lambda _: f'license = "{expression}"', text)


def read_outputs(root: Path) -> dict[str, str]:
    """The files that the generator writes, by path under ``root``."""
    return {
        path: (root / path).read_text(encoding="utf-8")
        for path in (OUTPUT_PATH, *MANIFESTS)
    }


def generate(
    rendered: tuple[str, str],
    *,
    check: bool,
    root: Path = ROOT,
    inputs: dict[str, str] | None = None,
) -> int:
    """Compare (``check``) or replace the notices and both manifests under ``root``.

    Every file is prepared before any is replaced, so an invalid manifest changes none.
    ``inputs`` are the files as read before the notices were rendered; a file that differs
    from them changed meanwhile and is not overwritten.
    """
    text, expression = rendered
    before = read_outputs(root) if inputs is None else inputs
    planned = {OUTPUT_PATH: text} | {
        path: with_licence(root / path, before[path], expression) for path in MANIFESTS
    }
    stale = [path for path, content in planned.items() if before[path] != content]
    if check:
        if stale:
            print(
                "these files differ from what scripts/third_party_notices.py writes; run it "
                "and commit the result:\n" + "\n".join(f"  {path}" for path in stale),
                file=sys.stderr,
            )
            return 1
        return 0
    changed = [path for path, content in read_outputs(root).items() if before[path] != content]
    if changed:
        raise SystemExit(
            "changed while the notices were rendered, so not overwritten: " + ", ".join(changed)
        )
    for path in stale:
        target = root / path
        temporary = target.with_name(f".{target.name}.tmp")
        temporary.write_text(planned[path], encoding="utf-8")
        os.replace(temporary, target)
    return 0


def main(argv: list[str] | None = None) -> int:
    parser = argparse.ArgumentParser(description=(__doc__ or "").split("\n")[0])
    parser.add_argument("--check", action="store_true", help="compare, do not write")
    args = parser.parse_args(argv)
    inputs = read_outputs(ROOT)
    rendered = render(licence_report(), *toolchain())
    return generate(rendered, check=args.check, inputs=inputs)


if __name__ == "__main__":
    raise SystemExit(main())
