#!/usr/bin/env python3
"""Regenerate every committed generated file, then fail when git sees a difference.

Each entry in ENTRIES is one generator, with the files it writes (`outputs`), the paths it
reads (`inputs`) and the entries that must finish first (`needs`). The checkout is the
oracle: the generators run in place, in dependency layers, and `git status` over the
outputs says what changed. A deleted or an untracked output counts, so a file that no
generator writes any more shows up as a deletion, not as silent drift.

    python3 scripts/generated.py                  # regenerate and check; CI runs this
    python3 scripts/generated.py --write          # regenerate only (pre-commit hooks)
    python3 scripts/generated.py --only schemas   # one entry (repeat for more)
    python3 scripts/generated.py --changed        # entries touched since the last push
    python3 scripts/generated.py --group pre-release-once

The default run refuses to start while an output has uncommitted changes, because it could
not tell them from drift. `--write` has no such rule.

Groups: `recurring` runs in CI and the pre-push hook. `pre-release-once` holds the checks
against the 2.x implementation and Vale; they run once, by hand, before 3.0 ships, and
never in a workflow.

Needs `uv` and `cargo` on PATH. The pinned Python below must match mise.toml: the Unicode
tables depend on the interpreter's Unicode version, and their generator exits 77 on another.
"""

from __future__ import annotations

import argparse
import os
import subprocess
import sys
from concurrent.futures import ThreadPoolExecutor
from dataclasses import dataclass
from pathlib import Path

ROOT = Path(__file__).resolve().parents[1]
PYTHON = "3.14.8"  # keep in step with mise.toml
# Plain Python, then the project environment with its dev extra (`slopvac`, the SDK
# generator, pytest).
UV_PY = ["uv", "run", "--no-project", "--python", PYTHON, "python"]
UV_DEV = ["uv", "run", "--locked", "--extra", "dev", "python"]

RECURRING = "recurring"
PRE_RELEASE_ONCE = "pre-release-once"


@dataclass(frozen=True)
class Entry:
    name: str
    command: tuple[str, ...]
    inputs: tuple[str, ...]
    outputs: tuple[str, ...]
    needs: tuple[str, ...] = ()
    group: str = RECURRING


ENTRIES: tuple[Entry, ...] = (
    Entry(
        "schemas",
        ("cargo", "run", "--quiet", "--locked", "-p", "slopvac-schemas", "--", "write"),
        inputs=("crates", "Cargo.toml", "Cargo.lock", "rust-toolchain.toml"),
        outputs=(
            "schemas/v3",
            "docs/reference/plugin-protocol-codes.json",
            "docs/reference/error-codes.json",
            "docs/migrate-2-to-3.md",
        ),
        # The schema crate compiles the Rust that the table generators rewrite, and the
        # sanitize table feeds the `source` pattern of the lock schema.
        needs=("text-unicode-tables", "sanitize-tables"),
    ),
    Entry(
        "sdk-models",
        (*UV_DEV, "scripts/gen_sdk_models.py"),
        inputs=(
            "scripts/gen_sdk_models.py",
            "schemas/v3",
            "uv.lock",
            "pyproject.toml",
        ),
        outputs=("packages/slopvac-plugin/src/slopvac_plugin/_models.py",),
        needs=("schemas",),
    ),
    Entry(
        "text-unicode-tables",
        (*UV_PY, "crates/slopvac-text/tools/generate_unicode.py"),
        inputs=("crates/slopvac-text/tools", "mise.toml", "rust-toolchain.toml"),
        outputs=("crates/slopvac-text/src/unicode_data.rs",),
    ),
    Entry(
        "sanitize-tables",
        (*UV_PY, "crates/slopvac-sanitize/tools/gen_tables.py"),
        inputs=("crates/slopvac-sanitize/tools",),
        outputs=(
            "crates/slopvac-sanitize/src/tables.rs",
            "packages/slopvac-plugin/src/slopvac_plugin/conformance/_unsafe_ranges.py",
        ),
    ),
    Entry(
        "release-please",
        (*UV_PY, "scripts/sync_release_please_crates.py"),
        inputs=(
            "scripts/sync_release_please_crates.py",
            "Cargo.toml",
            "crates/*/Cargo.toml",
            "plugins",
            "fuzz/Cargo.lock",
            "crates/*/fuzz/Cargo.lock",
        ),
        outputs=("release-please-config.json", ".release-please-manifest.json"),
    ),
    Entry(
        "rst-fixtures",
        (
            "uv",
            "run",
            "--no-project",
            "--python",
            PYTHON,
            "--with-requirements",
            "crates/slopvac-engine/tests/fixtures/rst/requirements-docutils.pip",
            "python",
            "crates/slopvac-engine/tests/fixtures/rst/generate.py",
        ),
        inputs=(
            "crates/slopvac-engine/src/rst",
            "crates/slopvac-engine/tests/fixtures/rst",
        ),
        outputs=("crates/slopvac-engine/tests/fixtures/rst",),
    ),
)


def git(*args: str) -> str:
    done = subprocess.run(
        ["git", *args], cwd=ROOT, capture_output=True, text=True, check=False
    )
    if done.returncode != 0:
        sys.exit(f"git {' '.join(args)} failed:\n{done.stderr}")
    return done.stdout


def status(paths: tuple[str, ...]) -> str:
    return git("status", "--porcelain", "--untracked-files=all", "--", *paths)


def push_range() -> str:
    """The commits being pushed: the hook's own refs, else the upstream, else main."""
    old = os.environ.get("PRE_COMMIT_FROM_REF", "")
    new = os.environ.get("PRE_COMMIT_TO_REF", "")
    if new and old.strip("0"):
        return f"{old}...{new}"
    probe = subprocess.run(
        ["git", "rev-parse", "--verify", "--quiet", "@{push}"],
        cwd=ROOT,
        capture_output=True,
        check=False,
    )
    return f"{'@{push}' if probe.returncode == 0 else 'origin/main'}...{new or 'HEAD'}"


def changed_since_push(entry: Entry, commits: str) -> bool:
    """Whether the entry's inputs or outputs changed in `commits` or in the work tree."""
    paths = (*entry.inputs, *entry.outputs)
    return bool(git("diff", "--name-only", commits, "--", *paths).strip()) or bool(
        status(paths).strip()
    )


def with_dependents(chosen: list[Entry], group: str) -> list[Entry]:
    """`chosen` plus every entry of the group that needs one of them, directly or not."""
    names = {e.name for e in chosen}
    grew = True
    while grew:
        grew = False
        for e in ENTRIES:
            if e.group == group and e.name not in names and names & set(e.needs):
                names.add(e.name)
                grew = True
    return [e for e in ENTRIES if e.name in names]


def run(entry: Entry) -> tuple[Entry, int, str]:
    done = subprocess.run(
        entry.command,
        cwd=ROOT,
        stdout=subprocess.PIPE,
        stderr=subprocess.STDOUT,
        text=True,
        check=False,
    )
    return entry, done.returncode, done.stdout


def layers(entries: list[Entry]) -> list[list[Entry]]:
    names = {e.name for e in entries}
    done: set[str] = set()
    pending = list(entries)
    result: list[list[Entry]] = []
    while pending:
        ready = [e for e in pending if all(n in done or n not in names for n in e.needs)]
        if not ready:
            sys.exit("a cycle in the generator needs")
        result.append(ready)
        done.update(e.name for e in ready)
        pending = [e for e in pending if e not in ready]
    return result


def main(argv: list[str] | None = None) -> int:
    parser = argparse.ArgumentParser(description=(__doc__ or "").split("\n")[0])
    parser.add_argument("--write", action="store_true", help="regenerate, do not check")
    parser.add_argument("--only", action="append", default=[], metavar="NAME")
    parser.add_argument("--changed", action="store_true", help="skip untouched entries")
    parser.add_argument(
        "--group", default=RECURRING, choices=[RECURRING, PRE_RELEASE_ONCE]
    )
    args = parser.parse_args(argv)

    known = {e.name for e in ENTRIES}
    for name in args.only:
        if name not in known:
            sys.exit(f"unknown generator {name!r}; known: {', '.join(sorted(known))}")
    chosen = [
        e
        for e in ENTRIES
        if e.group == args.group and (not args.only or e.name in args.only)
    ]
    if args.changed:
        pushed = os.environ.get("PRE_COMMIT_TO_REF", "")
        if pushed and pushed != git("rev-parse", "HEAD").strip():
            print(
                "skipped: the pushed commit is not the checkout, so the work tree cannot "
                "stand for it. CI runs the check; run `just generated` here to see it first."
            )
            return 0
        commits = push_range()
        chosen = with_dependents(
            [e for e in chosen if changed_since_push(e, commits)], args.group
        )
    if not chosen:
        print("no generator to run")
        return 0
    outputs = tuple(sorted({o for e in chosen for o in e.outputs}))
    if not args.write:
        dirty = status(outputs)
        if dirty:
            sys.exit(
                "these generated files have uncommitted changes, so drift cannot be told "
                "from them; commit or stash them, or run with --write:\n" + dirty
            )

    failed = False
    for layer in layers(chosen):
        with ThreadPoolExecutor(max_workers=len(layer)) as pool:
            for entry, code, output in pool.map(run, layer):
                print(f"{'ok  ' if code == 0 else 'FAIL'} {entry.name}")
                if code != 0:
                    failed = True
                    print(output, end="")
        if failed:
            return 1
    if args.write:
        return 0

    drift = status(outputs)
    if drift:
        print(git("diff", "--stat", "--", *outputs), end="")
        print(drift, end="")
        names = " ".join(f"--only {e.name}" for e in chosen)
        print(
            "\nThe generated files above differ from what the generators write. They are "
            f"regenerated now: review them and commit. To rerun: python3 scripts/generated.py {names}",
            file=sys.stderr,
        )
        return 1
    return 0


if __name__ == "__main__":
    sys.exit(main())
