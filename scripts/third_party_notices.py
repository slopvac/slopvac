#!/usr/bin/env python3
"""Write the third-party notices that every slopvac release file and SDK wheel ships.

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

The Python plugin SDK's wheel (packages/slopvac-plugin) has its own file, for the crates of
its extension module: the Rust standard library's, the libgcc_s that the musllinux wheel
bundles, the Unicode data of the conformance suite's table and the crates of vendor/ that its
sdist carries. The script writes the SDK's
`license` in its pyproject.toml in the same way.

    python3 scripts/third_party_notices.py          # write the notices and the manifests
    python3 scripts/third_party_notices.py --check  # exit 1 when any of those files differs

Each file is committed, since maturin and `dist build` cannot generate it; the
`third-party-notices` entry of scripts/generated.py runs the check. A write prepares all
the files first and replaces none when one cannot be written. It holds
target/third-party-notices.lock, so concurrent writes replace the files one run at a time,
and it refuses a file that changed while the notices were rendered or written. Each file is
replaced atomically from a temporary file of its own, but the replacements are not one
transaction.
A missing cargo-about is installed under target/tools/ by scripts/install_cargo_about.sh, and
a missing musl target is added with rustup.
"""

from __future__ import annotations

import argparse
import fcntl
import html
import json
import os
import posixpath
import re
import shutil
import stat
import subprocess
import sys
import tempfile
import tomllib
from collections.abc import Iterator, Mapping
from contextlib import contextmanager
from pathlib import Path
from typing import NamedTuple

ROOT = Path(__file__).resolve().parents[1]
OUTPUT_PATH = "crates/slopvac/THIRD-PARTY-NOTICES"
#: The lock that a write holds while it replaces the outputs, under the ignored target/.
LOCK_PATH = "target/third-party-notices.lock"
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
    ("pyo3", "pyo3-runtime/LICENSE-APACHE"): ("Apache-2.0",),
    # The other half of pyo3's "MIT OR Apache-2.0"; slopvac elects Apache-2.0.
    ("pyo3", "pyo3-runtime/LICENSE-MIT"): ("Apache-2.0",),
    # PCRE2's and sljit's files in the SDK sdist. PCRE2's adds an exemption for binary
    # library-like packages to BSD-3-Clause; about.toml names it BSD-3-Clause for the binary too.
    ("pcre2-sys", "upstream/LICENCE.md"): ("BSD-3-Clause",),
    ("pcre2-sys", "upstream/deps/sljit/LICENSE"): ("BSD-2-Clause",),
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

SDK_HEADER = """\
Third-party notices for slopvac-plugin

slopvac-plugin, the Python plugin SDK, is licensed under Apache-2.0 (see LICENSE). Its wheels
and its sdist also contain the third-party software and data named below, under their own
licences. Only the musllinux wheels carry libgcc_s, and only the sdist carries the sources of
the last section.
scripts/third_party_notices.py writes this file; do not edit it.
"""

#: GCC's runtime library, which maturin's wheel repair copies into the musllinux SDK wheel.
LIBGCC_SPDX = "GPL-3.0-or-later WITH GCC-exception-3.1"
#: The image that builds the musllinux SDK wheel, as .github/workflows/wheels.yml pins it. Its
#: libgcc_s is the build of LIBGCC_VERSION by musl-cross-make, from LIBGCC_SOURCE with the
#: patches in LIBGCC_PATCHES, copied from musl-cross-make at MUSL_CROSS_MAKE_COMMIT. A new
#: image digest needs all four checked again.
MUSLLINUX_IMAGE = (
    "ghcr.io/rust-cross/rust-musl-cross:x86_64-musl"
    "@sha256:3f1010eb48311dfde5d51f011163451940af34bd317355c4a8652ce6b4b61051"
)
LIBGCC_VERSION = "12.4.0"
LIBGCC_SOURCE = (
    f"https://ftpmirror.gnu.org/gnu/gcc/gcc-{LIBGCC_VERSION}/gcc-{LIBGCC_VERSION}.tar.xz"
)
LIBGCC_PATCHES = f"packages/slopvac-plugin/licenses/musl-cross-make/gcc-{LIBGCC_VERSION}"
MUSL_CROSS_MAKE_COMMIT = "227df8b99103f9c59f6570babf892978e293082f"
#: The crates of [patch.crates-io], which the SDK sdist packs whole (pyproject.toml `include`).
VENDOR = "vendor"

RULE = "=" * 80


class Distribution(NamedTuple):
    """A release file with compiled code, and what its notices hold beside the crates'."""

    manifest: str  # the crate whose dependencies cargo-about reads
    output: str
    licensed: tuple[str, ...]  # the manifests whose `license` is the expression
    header: str
    sections: tuple[tuple[str, str, str], ...]
    tables: tuple[str, ...]  # own generated tables of Unicode data
    musl: bool  # the musl release links musl statically
    libgcc: bool  # the musllinux wheel bundles libgcc_s
    vendor: bool  # the sdist carries VENDOR, crates that the wheels do not build from


CLI = Distribution(
    manifest="crates/slopvac/Cargo.toml",
    output=OUTPUT_PATH,
    licensed=MANIFESTS,
    header=HEADER,
    sections=SECTIONS,
    tables=UNICODE_TABLES,
    musl=True,
    libgcc=False,
    vendor=False,
)
# An extension module links musl dynamically, and the SDK's wheels embed no model and no C
# library. Its sdist carries VENDOR, PCRE2 included, for the [patch.crates-io] paths.
SDK = Distribution(
    manifest="crates/slopvac-plugin-py/Cargo.toml",
    output="packages/slopvac-plugin/THIRD-PARTY-NOTICES",
    licensed=("packages/slopvac-plugin/pyproject.toml",),
    header=SDK_HEADER,
    sections=(),
    tables=("packages/slopvac-plugin/src/slopvac_plugin/conformance/_unsafe_ranges.py",),
    musl=False,
    libgcc=True,
    vendor=True,
)
DISTRIBUTIONS = (CLI, SDK)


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


def licence_report(manifest: str) -> dict:
    """cargo-about's JSON for the crates that the crate of ``manifest`` builds from."""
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
                manifest,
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


IN_TREE_HEADING = '<h2 id="in-tree-files">'
OUT_OF_TREE_HEADING = '<h2 id="out-of-tree-dependencies">'
#: The fields of an in-tree entry and of an out-of-tree crate in the inventory. The notices
#: copy each of them, so a field outside these sets stops the run instead of being dropped.
IN_TREE_FIELDS = {"File/Directory", "License", "Copyright", "Exceptions"}
OUT_OF_TREE_FIELDS = {"URL", "Authors", "License", "Notices"}


class InTreeEntry(NamedTuple):
    """An in-tree entry of the inventory, with its paths from the root of the library."""

    paths: list[str]
    licence: str
    holders: list[str]
    #: The path of the entry that lists this one among its exceptions.
    within: str | None


class OutOfTreeCrate(NamedTuple):
    name: str
    version: str
    licence: str
    authors: str
    #: Each notice file as (file name, text).
    notices: list[tuple[str, str]]


def inventory_field(chunk: str, name: str) -> list[str]:
    return [
        html.unescape(value.strip())
        for value in re.findall(rf"<b>{name}:</b>([^<]*)</p>", chunk)
    ]


def check_fields(chunk: str, known: set[str], what: str) -> set[str]:
    """The field names of ``chunk``; a name outside ``known`` stops the run."""
    fields = set(re.findall(r"<b>([^<]*):</b>", chunk))
    if fields - known:
        raise SystemExit(
            f"{what} of the Rust inventory has fields that the notices do not copy: "
            + ", ".join(sorted(fields - known))
        )
    return fields


def inventory_sections(listing: str) -> tuple[str, str]:
    """The in-tree and the out-of-tree section of the inventory."""
    for found in (IN_TREE_HEADING, OUT_OF_TREE_HEADING):
        if listing.count(found) != 1:
            raise SystemExit(
                f"COPYRIGHT-library.html has {listing.count(found)} headings {found}, not one"
            )
    in_tree, _, out_of_tree = listing.partition(IN_TREE_HEADING)[2].partition(
        OUT_OF_TREE_HEADING
    )
    if not out_of_tree:
        raise SystemExit(f"COPYRIGHT-library.html has {OUT_OF_TREE_HEADING} before {IN_TREE_HEADING}")
    return in_tree, out_of_tree


class InventoryDiv(NamedTuple):
    """A <div> of the in-tree section: its own markup, and the <div>s nested in it."""

    text: list[str]
    children: list[InventoryDiv]


def inventory_divs(section: str) -> InventoryDiv:
    """The in-tree section as a tree of its <div>s, under a root that holds the rest."""
    stack = [InventoryDiv([], [])]
    for part in re.split(r"(<div\b[^>]*>|</div>)", section):
        if part.startswith("<div"):
            stack[-1].children.append(InventoryDiv([], []))
            stack.append(stack[-1].children[-1])
        elif part != "</div>":
            stack[-1].text.append(part)
        elif len(stack) > 1:
            stack.pop()
        else:
            stack = []
            break
    if len(stack) != 1:
        raise SystemExit("the in-tree files of the Rust inventory have unbalanced <div>s")
    return stack[0]


def in_tree_entry(div: InventoryDiv, within: str | None) -> InTreeEntry:
    """The entry of ``div``, whose files are relative to ``within``, the path of the entry
    that lists it among its exceptions."""
    chunk = "".join(div.text)
    fields = check_fields(chunk, IN_TREE_FIELDS, "an in-tree entry")
    listed = re.search(r"<b>File/Directory:</b>(.*?)</p>", chunk, re.DOTALL)
    licence = inventory_field(chunk, "License")
    if listed is None or len(licence) != 1:
        raise SystemExit("an in-tree entry of the Rust inventory has no files or no single licence")
    if bool(div.children) != ("Exceptions" in fields):
        raise SystemExit("an in-tree entry of the Rust inventory lists exceptions it does not hold")
    names = [html.unescape(f) for f in re.findall(r"<code>([^<]*)</code>", listed[1])]
    paths = [
        name if within is None else posixpath.normpath(posixpath.join(within, name))
        for name in names
    ]
    if div.children and len(paths) != 1:
        raise SystemExit("an in-tree entry of the Rust inventory has exceptions but no single path")
    return InTreeEntry(paths, licence[0], inventory_field(chunk, "Copyright"), within)


def in_tree_entries(section: str) -> list[InTreeEntry]:
    """Each in-tree entry of the inventory, a directory's exceptions after it. An exception
    names its files relative to the directory that it is an exception of."""
    root = inventory_divs(section)
    if "<b>" in "".join(root.text):
        raise SystemExit("the in-tree files of the Rust inventory have a field outside an entry")
    entries: list[InTreeEntry] = []
    pending: list[tuple[InventoryDiv, str | None]] = [(div, None) for div in root.children]
    while pending:
        div, within = pending.pop(0)
        entry = in_tree_entry(div, within)
        entries.append(entry)
        pending[:0] = [(child, entry.paths[0]) for child in div.children]
    if not entries:
        raise SystemExit("the Rust inventory lists no in-tree file")
    return entries


def out_of_tree_crates(section: str) -> list[OutOfTreeCrate]:
    """Each out-of-tree crate of the inventory, with its authors and notice texts."""
    preface, *chunks = section.split("<h3>")
    if "<b>" in preface:
        raise SystemExit("the out-of-tree crates of the Rust inventory have a field outside a crate")
    if not chunks:
        raise SystemExit("the Rust inventory lists no out-of-tree crate")
    crates = []
    for chunk in chunks:
        what = f"the Rust inventory entry {chunk.partition('<')[0].strip()!r}"
        fields = check_fields(chunk, OUT_OF_TREE_FIELDS, what)
        url = re.findall(r'href="https://crates\.io/crates/([^/"]+)/([^"]+)"', chunk)
        licence = inventory_field(chunk, "License")
        authors = inventory_field(chunk, "Authors")
        if len(url) != 1 or len(licence) != 1 or len(authors) > 1:
            raise SystemExit(f"cannot read {what}")
        texts = [
            (html.unescape(name), plain(html.unescape(text)))
            for name, text in re.findall(
                r"<summary><code>([^<]*)</code></summary>\s*<pre>(.*?)</pre>", chunk, re.DOTALL
            )
        ]
        if len(texts) != chunk.count("<details>") or bool(texts) != ("Notices" in fields):
            raise SystemExit(f"cannot read the notices of {what}")
        crates.append(OutOfTreeCrate(url[0][0], url[0][1], licence[0], "".join(authors), texts))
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
    in_tree_section, out_of_tree_section = inventory_sections(listing)
    in_tree = in_tree_entries(in_tree_section)
    # The entry for the directory "." names the holders of the library as a whole.
    holders = [entry.holders for entry in in_tree if entry.paths == ["."]]
    if not holders or not holders[0]:
        raise SystemExit("COPYRIGHT-library.html names no holder of the Rust standard library")
    mit = plain((doc / "licenses/MIT.txt").read_text(encoding="utf-8")).replace(
        "<year> <copyright holders>", holders[0][0]
    )
    ids: set[str] = set()
    files = []
    texts: dict[str, None] = {}
    for entry in in_tree:
        elected = elect(entry.licence)
        ids.update(elected)
        texts.update(dict.fromkeys(elected))
        named = ", ".join(entry.paths) or "(files that the inventory does not name)"
        files.append(
            "\n".join(
                [
                    named,
                    *([f"    Exception within {entry.within}"] if entry.within else []),
                    f"    {election(entry.licence, elected)}",
                    *(f"    Copyright: {owner}" for owner in entry.holders),
                ]
            )
        )
    crates = []
    # Each distinct notice text, with the crates that carry it under each file name.
    users: dict[str, dict[str, set[str]]] = {}
    for crate in out_of_tree_crates(out_of_tree_section):
        elected = elect(crate.licence)
        ids.update(elected)
        listed = [
            f"{crate.name} {crate.version}  {election(crate.licence, elected)}",
            f"    https://crates.io/crates/{crate.name}/{crate.version}",
        ]
        if crate.authors:
            listed.append(f"    Authors: {crate.authors}")
        if not crate.notices:
            listed.append("    The inventory carries no notice file for this crate.")
        crates.append("\n".join(listed))
        for file, text in crate.notices:
            users.setdefault(text, {}).setdefault(file, set()).add(f"{crate.name} {crate.version}")
    notice_texts = "\n\n".join(
        f"{'-' * 80}\nUsed by:\n"
        + "".join(f"    {file}: {', '.join(sorted(used))}\n" for file, used in sorted(by_file.items()))
        + f"{'-' * 80}\n\n{text}"
        for text, by_file in sorted(
            users.items(),
            key=lambda item: (sorted(c for used in item[1].values() for c in used), item[0]),
        )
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


def libgcc_section(sysroot: Path, release: str) -> str:
    """The libgcc_s in the musllinux wheel: its build, its corresponding source, and its
    licences as the toolchain ships them."""
    licences = sysroot / "share/doc/rust/licenses"
    patches = "\n".join(
        f"    {REPOSITORY}/blob/main/{LIBGCC_PATCHES}/{path.name}"
        for path in sorted((ROOT / LIBGCC_PATCHES).iterdir())
    )
    upstream = "https://github.com/richfelker/musl-cross-make/tree"
    return "\n\n".join(
        [
            heading(f"Bundled library libgcc_s: GCC {LIBGCC_VERSION}, {LIBGCC_SPDX}"),
            "The musllinux wheels carry a renamed copy of GCC's runtime library libgcc_s, in\n"
            "slopvac_plugin.libs/. Copyright (C) Free Software Foundation, Inc. It is the\n"
            f"libgcc_s of GCC {LIBGCC_VERSION} that musl-cross-make built in the image\n"
            f"{MUSLLINUX_IMAGE}.",
            f"Its corresponding source is the GCC {LIBGCC_VERSION} source archive\n"
            f"    {LIBGCC_SOURCE}\n"
            "with the patches that musl-cross-make applies to it, as at\n"
            f"    {upstream}/{MUSL_CROSS_MAKE_COMMIT}/patches/gcc-{LIBGCC_VERSION}\n"
            "and copied unchanged to\n"
            f"{patches}",
            f"The exception and the licence follow, as the Rust {release} toolchain ships them.",
            plain((licences / "GCC-exception-3.1.txt").read_text(encoding="utf-8")),
            plain((licences / "GPL-3.0-or-later.txt").read_text(encoding="utf-8")),
        ]
    )


def vendored_report(report: dict) -> dict:
    """The part of ``report`` for the crates under VENDOR; each directory there must be one."""
    vendor = ROOT / VENDOR
    crates = [
        entry
        for entry in report["crates"]
        if Path(entry["package"]["manifest_path"]).is_relative_to(vendor)
    ]
    found = {Path(entry["package"]["manifest_path"]).parent for entry in crates}
    missing = sorted(path.name for path in vendor.iterdir() if path.is_dir() and path not in found)
    if missing:
        raise SystemExit(f"{VENDOR}/ holds {', '.join(missing)}, which no licence report names")
    ids = {entry["package"]["id"] for entry in crates}
    licences = [
        licence | {"used_by": [u for u in licence["used_by"] if u["crate"]["id"] in ids]}
        for licence in report["licenses"]
    ]
    return {"crates": crates, "licenses": [licence for licence in licences if licence["used_by"]]}


def vendor_section(vendored: dict, report: dict, printed: str) -> tuple[str, set[str]]:
    """The crates that only the sdist carries, and the SPDX ids of their licences."""
    built = {entry["package"]["id"] for entry in report["crates"]}
    both = sorted(e["package"]["name"] for e in vendored["crates"] if e["package"]["id"] in built)
    if both:
        raise SystemExit(f"the wheels build from {', '.join(both)} of {VENDOR}/")
    bundled, ids = bundled_notices(vendored, printed)
    parts = [
        heading(f"Sources that only the sdist carries: the crates of {VENDOR}/"),
        f"The sdist packs {VENDOR}/ whole, for the [patch.crates-io] paths of Cargo.toml. The\n"
        "wheels do not build from these crates.",
        crate_list(vendored),
        licence_texts(vendored),
    ]
    if bundled:
        parts.append(bundled)
    return "\n\n".join(parts), ids | crate_licences(vendored)


def unicode_section(paths: tuple[str, ...]) -> str:
    tables = "\n".join(f"{table}: Unicode {unicode_version(ROOT / table)}" for table in paths)
    return "\n\n".join(
        [
            heading("Unicode data in slopvac's own tables: Unicode License V3"),
            "These generated tables are built from Unicode data:",
            tables,
            "The licence, from https://www.unicode.org/license.txt",
            plain((ROOT / LICENSES / "UNICODE-LICENSE-V3.txt").read_text(encoding="utf-8")),
        ]
    )


def render(
    report: dict,
    sysroot: Path,
    release: str,
    dist: Distribution = CLI,
    vendored: dict | None = None,
) -> tuple[str, str]:
    """The notices, and the SPDX expression of their licences: slopvac's own first, then
    the rest in order, joined by AND. ``vendored`` is the report of the crates that only the
    sdist carries, for a distribution with ``vendor``."""
    parts = [dist.header.rstrip("\n")]
    # The standard library's MIT text (printed beside the elected licence, and the licence of
    # musl) and the Unicode tables' licence.
    ids = {spdx for _, _, spdx in dist.sections} | {"MIT", "Unicode-3.0"}
    for title, path, _ in dist.sections:
        parts += [heading(title), plain((ROOT / path).read_text(encoding="utf-8"))]
    parts += [heading("Rust crates"), crate_list(report)]
    parts += [heading("Licence texts of the Rust crates"), licence_texts(report)]
    bundled, bundled_ids = bundled_notices(report, "\n\n".join(parts))
    parts += [heading("Licences of code that the Rust crates bundle"), bundled]
    std, std_ids = std_section(sysroot, release)
    parts.append(std)
    if dist.musl:
        parts.append(musl_section(sysroot))
    if dist.libgcc:
        parts.append(libgcc_section(sysroot, release))
        ids.add(LIBGCC_SPDX)
    parts.append(unicode_section(dist.tables))
    if vendored is not None:
        section, vendor_ids = vendor_section(vendored, report, "\n\n".join(parts))
        parts.append(section)
        ids |= vendor_ids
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
        for dist in DISTRIBUTIONS
        for path in (dist.output, *dist.licensed)
    }


@contextmanager
def writer_lock(root: Path) -> Iterator[None]:
    """Hold LOCK_PATH under ``root``, so that one generator at a time replaces the outputs."""
    lock = root / LOCK_PATH
    lock.parent.mkdir(parents=True, exist_ok=True)
    with lock.open("a") as stream:
        fcntl.flock(stream, fcntl.LOCK_EX)
        yield


def generate(
    rendered: Mapping[Distribution, tuple[str, str]],
    *,
    check: bool,
    root: Path = ROOT,
    inputs: dict[str, str] | None = None,
) -> int:
    """Compare (``check``) or replace the notices and manifests of ``rendered`` under ``root``.

    Every file is prepared before any is replaced, so an invalid manifest changes none.
    ``inputs`` are the files as read before the notices were rendered; a file that differs
    from them changed meanwhile and is not overwritten. A write holds LOCK_PATH, writes
    each file to a temporary file of its own beside it, and compares the file with ``inputs``
    again just before it replaces it. Each replacement is atomic, but together they are not one
    transaction: a file that changes after an earlier one was replaced stops the run with
    the earlier ones replaced.
    """
    before = read_outputs(root) if inputs is None else inputs
    planned: dict[str, str] = {}
    for dist, (text, expression) in rendered.items():
        planned[dist.output] = text
        for path in dist.licensed:
            planned[path] = with_licence(root / path, before[path], expression)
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
    with writer_lock(root):
        changed = [path for path, content in read_outputs(root).items() if before[path] != content]
        if changed:
            raise SystemExit(
                "changed while the notices were rendered, so not overwritten: " + ", ".join(changed)
            )
        temporaries: dict[str, Path] = {}
        try:
            for path in stale:
                target = root / path
                handle, name = tempfile.mkstemp(
                    dir=target.parent, prefix=f".{target.name}.", suffix=".tmp"
                )
                temporaries[path] = Path(name)
                with os.fdopen(handle, "w", encoding="utf-8") as stream:
                    stream.write(planned[path])
                os.chmod(name, stat.S_IMODE(target.stat().st_mode))
            for path in stale:
                if (root / path).read_text(encoding="utf-8") != before[path]:
                    raise SystemExit(
                        f"{path} changed while the notices were written, so not overwritten"
                    )
                os.replace(temporaries.pop(path), root / path)
        finally:
            for temporary in temporaries.values():
                temporary.unlink(missing_ok=True)
    return 0


def main(argv: list[str] | None = None) -> int:
    parser = argparse.ArgumentParser(description=(__doc__ or "").split("\n")[0])
    parser.add_argument("--check", action="store_true", help="compare, do not write")
    args = parser.parse_args(argv)
    inputs = read_outputs(ROOT)
    sysroot, release = toolchain()
    reports = {dist: licence_report(dist.manifest) for dist in DISTRIBUTIONS}
    # The workspace patches the crates of VENDOR for the binary, so its report names them.
    vendored = vendored_report(reports[CLI])
    rendered = {
        dist: render(reports[dist], sysroot, release, dist, vendored if dist.vendor else None)
        for dist in DISTRIBUTIONS
    }
    return generate(rendered, check=args.check, inputs=inputs)


if __name__ == "__main__":
    raise SystemExit(main())
