#!/usr/bin/env python3
"""Write the third-party notices that every slopvac release file ships.

The binary embeds the CC BY-SA 4.0 tagger model, code ported from prose, PCRE2 and every
Rust dependency, and a redistributed binary must carry their notices. cargo-about reads the
licence of each crate that reaches a release target (about.toml); this script adds the
notices that no crate declares and writes crates/slopvac/THIRD-PARTY-NOTICES. The wheel
(`license-files` in crates/slopvac/pyproject.toml) and each cargo-dist archive (`include`
in dist-workspace.toml) ship that file.

    python3 scripts/third_party_notices.py

The file is committed, since maturin and `dist build` cannot generate it; the `notices`
entry of scripts/generated.py regenerates it and fails on a difference. A missing cargo-about
is installed under target/tools/ by scripts/install_cargo_about.sh.
"""

from __future__ import annotations

import json
import os
import shutil
import subprocess
import tempfile
from pathlib import Path

ROOT = Path(__file__).resolve().parents[1]
OUTPUT = ROOT / "crates/slopvac/THIRD-PARTY-NOTICES"
VERSION = "0.9.3"  # keep in step with scripts/install_cargo_about.sh
REPOSITORY = "https://github.com/slopvac/slopvac"

#: The notices of what no crate's licence field declares, each from its own file.
SECTIONS: tuple[tuple[str, str], ...] = (
    (
        "Part-of-speech model en.bin: CC BY-SA 4.0",
        "crates/slopvac-pos/model/LICENSE-MODEL.md",
    ),
    ("Tagger and tokenizer ported from prose: MIT", "crates/slopvac-pos/LICENSE-prose"),
    ("PCRE2 (vendored C library)", "crates/slopvac-pcre2/licenses/PCRE2.txt"),
    ("sljit (PCRE2's JIT compiler)", "crates/slopvac-pcre2/licenses/SLJIT.txt"),
)

#: Crates that publish no licence file, with the upstream file at the commit the published
#: crate names. cargo-about prints the licence's template for them, which names no holder.
UNPUBLISHED = {"tree-sitter-java": "crates/slopvac-comments/licenses/tree-sitter-java.txt"}
#: In a licence text, the sign that it is a template and not the crate's own file.
PLACEHOLDER = "<copyright holders>"

#: Names of licence and notice files that a crate carries beside code it bundles.
NOTICE_NAMES = ("license", "licence", "copying", "copyright", "notice")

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


def bundled_notices(report: dict, printed: str) -> str:
    """The licence and notice files that cargo-about does not read: those below a crate's
    root, beside bundled code, and NOTICE files. A text already in ``printed`` is left out."""
    seen = [" ".join(printed.split())]
    found = []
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
            where = f"{package['name']} {package['version']}: {path.relative_to(root).as_posix()}"
            found.append(f"{'-' * 80}\n{where}\n{'-' * 80}\n\n{text}")
    return "\n\n".join(found)


def is_bundled_notice(path: Path) -> bool:
    name = path.name.lower()
    if not name.startswith(NOTICE_NAMES) or path.suffix in (".rs", ".json"):
        return False
    # cargo-about reads the licence files at a crate's root, but no NOTICE file.
    return len(path.parts) > 1 or name.startswith("notice")


def render(report: dict) -> str:
    parts = [HEADER.rstrip("\n")]
    for title, path in SECTIONS:
        parts += [heading(title), plain((ROOT / path).read_text(encoding="utf-8"))]
    parts += [heading("Rust crates"), crate_list(report)]
    parts += [heading("Licence texts of the Rust crates"), licence_texts(report)]
    bundled = bundled_notices(report, "\n\n".join(parts))
    parts += [heading("Licences of code that the Rust crates bundle"), bundled]
    return "\n\n".join(parts) + "\n"


def main() -> int:
    OUTPUT.write_text(render(licence_report()), encoding="utf-8")
    return 0


if __name__ == "__main__":
    raise SystemExit(main())
