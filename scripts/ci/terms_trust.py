#!/usr/bin/env python3
"""Lock the repository's own `terms` plugin again and write the CI trust pin.

The prose gate of test.yml and the assembled-guide lint run in a fresh state directory that
records no trust, so they name the plugin in `SLOPVAC_TRUST` (docs/contract/policies.md,
section 1.6). `plugins/terms` is a project directory, so the value is its portable hash: it
covers the id and the path text, never the files, and an edit under `plugins/terms`, such as
the one release-please makes on each release, leaves it unchanged. This script derives it and
`scripts/generated.py` keeps it in step, instead of a hand-kept value in the workflow.

It runs the documented re-lock sequence (docs/contract/plugins.md, section 8) in a scratch
project that holds a copy of `plugins/terms` and an empty config, so the real config and its
lock are never moved by a failed run: `plugins add terms --source ./plugins/terms` writes the
lock, and the script copies it to `.slopvac/plugins.lock`. The pin is then the portable
hash of the directory plugin: the digest of the canonical JSON document
`{"kind": "data", "name": "terms", "tree": <path stand-in>, "v": 3}`, where the stand-in is
`sha256:` and the hex SHA-256 of `slopvac-path-source:plugins/terms` (`data_trust_hash`,
crates/slopvac-plugins/src/trust.rs). It is not the location hash that `plugins trust terms`
records in the user's trust store, and no lock digest enters it. That hash is public, not a
secret.

Usage: python3 scripts/ci/terms_trust.py [--check]
       python3 scripts/ci/terms_trust.py --print-validated [FILE]

`--print-validated` is the one reader of the pin. The binary parses `SLOPVAC_TRUST` as a list,
so the file must hold exactly one `sha256:<64 lowercase hex>` line: a split, a comma-separated
or a second digest fails here, before any lint runs. That line must also be the trust hash the
binary computes for the directory plugin (`portable_pin`), so a stale pin fails here as well.
The gate step of test.yml, the composite Markdown audit and `scripts/docs/lint_guides.py` all
read the pin through it.
"""

from __future__ import annotations

import argparse
import hashlib
import json
import os
import re
import shutil
import subprocess
import sys
import tempfile
import tomllib
from pathlib import Path

ROOT = Path(__file__).resolve().parents[2]
PLUGIN = "terms"
SOURCE = "plugins/terms"
REQUIREMENT = "^0.1.0"
LOCK = ROOT / ".slopvac" / "plugins.lock"
PIN = ROOT / ".slopvac" / "ci-trust.txt"
DIGEST = re.compile(r"sha256:[0-9a-f]{64}")


def read_pin(path: Path = PIN) -> str:
    """The digest in the pin file, which must hold exactly one digest line and nothing else."""
    try:
        data = path.read_bytes()
    except OSError as error:
        sys.exit(f"cannot read the trust pin {path.name}: {error.__class__.__name__}")
    return parse_pin(data, path.name)


def parse_pin(data: bytes, name: str = PIN.name) -> str:
    """The digest in the bytes of a pin file named `name`; exits on any other content."""
    try:
        text = data.decode("utf-8")
    except UnicodeDecodeError as error:
        sys.exit(f"cannot read the trust pin {name}: {error.__class__.__name__}")
    line = text.removesuffix("\n")
    if not DIGEST.fullmatch(line):
        sys.exit(f"{name} must hold exactly one sha256:<64 lowercase hex> line")
    return line


def trust_hash(tree: str) -> str:
    """The `SLOPVAC_TRUST` value of the data plugin `terms` whose tree digest is `tree`."""
    document = {"v": 3, "kind": "data", "name": PLUGIN, "tree": tree}
    canonical = json.dumps(document, sort_keys=True, separators=(",", ":"))
    return "sha256:" + hashlib.sha256(canonical.encode()).hexdigest()


def build() -> str:
    """Build the CLI from the checkout, under its pinned toolchain, and return its path."""
    done = subprocess.run(
        ["cargo", "build", "--quiet", "--locked", "--offline", "-p", "slopvac", "--message-format=json"],
        cwd=ROOT, capture_output=True, text=True, check=False,
    )
    if done.returncode != 0:
        sys.exit(f"cargo build -p slopvac failed ({done.returncode}):\n{done.stderr}")
    for line in done.stdout.splitlines():
        message = json.loads(line) if line.startswith("{") else {}
        if message.get("reason") == "compiler-artifact" and message.get("executable"):
            if message["target"]["name"] == "slopvac":
                return message["executable"]
    sys.exit("cargo build -p slopvac named no slopvac executable")


def reject_links(source: Path) -> None:
    """Stop when the plugin tree holds a link: the binary rejects one (`extract.rs`)."""
    for path in [source, *source.rglob("*")]:
        if path.is_symlink():
            sys.exit(f"the plugin tree holds a link, which the binary rejects: {path.relative_to(source)}")


def relock(binary: list[str], scratch: Path, source: Path = ROOT / SOURCE) -> str:
    """The lockfile text that `plugins add` writes for the plugin tree of the repository."""
    reject_links(source)
    project = scratch / "project"
    shutil.copytree(source, project / SOURCE, symlinks=True)
    (project / "slopvac.toml").write_text("schema_version = 3\n", encoding="utf-8")
    state = scratch / "state"
    env = {
        "PATH": os.environ.get("PATH", ""),
        "HOME": str(state),
        "XDG_DATA_HOME": str(state / "data"),
        "XDG_STATE_HOME": str(state / "state"),
        "XDG_CONFIG_HOME": str(state / "config"),
        "XDG_CACHE_HOME": str(state / "cache"),
        "SLOPVAC_NO_UPDATE_CHECK": "1",
        "SLOPVAC_OFFLINE": "1",
    }
    for name in ("CARGO_HOME", "RUSTUP_HOME", "CARGO_TARGET_DIR", "CARGO_BUILD_JOBS"):
        if name in os.environ:
            env[name] = os.environ[name]
    done = subprocess.run(
        [*binary, "plugins", "add", PLUGIN, "--source", f"./{SOURCE}", "--version", REQUIREMENT],
        cwd=project, env=env, capture_output=True, text=True, check=False,
    )
    if done.returncode != 0:
        sys.exit(f"plugins add {PLUGIN} failed ({done.returncode}):\n{done.stdout}{done.stderr}")
    return (project / ".slopvac" / "plugins.lock").read_text(encoding="utf-8")


def path_digest(source: str) -> str:
    """The digest that stands for a path source, which the lock pins by its path alone."""
    return "sha256:" + hashlib.sha256(f"slopvac-path-source:{source}".encode()).hexdigest()


def portable_pin() -> str:
    """The `SLOPVAC_TRUST` value of the directory plugin `terms` at `plugins/terms`.

    The binary reads `plugins/terms` in place and never reads a lock digest for it, so the pin
    hashes the path text alone, whatever digest a lock written by an older version still holds.
    """
    return trust_hash(path_digest(SOURCE))


def tree_digest(lock_text: str) -> str:
    """The tree value of the pin: the stand-in of the path source; a lock digest is ignored."""
    (entry,) = tomllib.loads(lock_text)["plugins"]
    if entry["id"] != PLUGIN or entry.get("source") != SOURCE:
        sys.exit(f"the lock does not hold one entry for {PLUGIN!r} from {SOURCE}")
    return path_digest(SOURCE)


def main(argv: list[str] | None = None) -> int:
    parser = argparse.ArgumentParser(description=(__doc__ or "").split("\n")[0])
    parser.add_argument("--check", action="store_true", help="write nothing; exit 1 on drift")
    parser.add_argument(
        "--print-validated", nargs="?", const=".slopvac/ci-trust.txt", metavar="FILE",
        help="print the validated digest of FILE (default .slopvac/ci-trust.txt), then stop",
    )
    args = parser.parse_args(argv)
    if args.print_validated is not None:
        pin = read_pin(Path(args.print_validated))
        if pin != portable_pin():
            sys.exit(
                f"{Path(args.print_validated).name} does not hold the trust hash the binary computes "
                "for plugins/terms; run python3 scripts/ci/terms_trust.py"
            )
        print(pin)
        return 0
    binary = [os.environ.get("SLOPVAC_BIN") or build()]
    with tempfile.TemporaryDirectory() as scratch:
        lock_text = relock(binary, Path(scratch))
    pin = trust_hash(tree_digest(lock_text)) + "\n"
    stale = [
        path.relative_to(ROOT).as_posix()
        for path, text in ((LOCK, lock_text), (PIN, pin))
        if not path.is_file() or path.read_text(encoding="utf-8") != text
    ]
    if args.check:
        if stale:
            print("stale: " + ", ".join(stale) + "; run python3 scripts/ci/terms_trust.py")
        return 1 if stale else 0
    LOCK.parent.mkdir(exist_ok=True)
    LOCK.write_text(lock_text, encoding="utf-8")
    PIN.write_text(pin, encoding="utf-8")
    return 0


if __name__ == "__main__":
    sys.exit(main())
