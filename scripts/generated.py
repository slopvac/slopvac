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

The default run refuses to start while an output has uncommitted changes, because it could
not tell them from drift. `--write` has no such rule.

Every entry is in the `recurring` group: it runs in CI and the pre-push hook. The checks against
the 2.x implementation are gone with the package; its recorded data is fixed.

Needs `uv`, `cargo` and `node` on PATH, and `npm ci` run in packages/slopvac-plugin-ts. The pinned Python below must match mise.toml: the Unicode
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
PYTHON = "3.14.11"  # keep in step with mise.toml
# Plain Python, then the project environment with its dev extra (`slopvac`, the SDK
# generator, pytest).
UV_PY = ["uv", "run", "--no-project", "--python", PYTHON, "python"]
UV_DEV = ["uv", "run", "--locked", "--extra", "dev", "--python", PYTHON, "python"]

RECURRING = "recurring"


@dataclass(frozen=True)
class Entry:
    name: str
    command: tuple[str, ...]
    inputs: tuple[str, ...]
    outputs: tuple[str, ...]
    needs: tuple[str, ...] = ()
    group: str = RECURRING
    # A generator that re-seeds its inputs from the repository's prose (README, docs) in write
    # mode drifts on every doc edit. Its own check mode recomputes only the expected values for
    # the stored inputs, so the check run passes this flag and a nonzero exit means drift.
    check_flag: str = ""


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
            # The TypeScript SDK's messages, from the catalog in slopvac-plugins.
            "packages/slopvac-plugin-ts/src/messages.ts",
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
        outputs=(
            "packages/slopvac-plugin/src/slopvac_plugin/_models.py",
            "packages/slopvac-plugin/src/slopvac_plugin/_values.py",
            "packages/slopvac-plugin/src/slopvac_plugin/schemas",
        ),
        needs=("schemas",),
    ),
    # The TypeScript SDK's wire types. The generator is the package's pinned
    # json-schema-to-typescript, so `npm ci` in packages/slopvac-plugin-ts comes first.
    Entry(
        "ts-sdk-types",
        ("node", "packages/slopvac-plugin-ts/scripts/gen-types.mjs"),
        inputs=(
            "packages/slopvac-plugin-ts/scripts/gen-types.mjs",
            "packages/slopvac-plugin-ts/package-lock.json",
            "schemas/v3",
        ),
        outputs=("packages/slopvac-plugin-ts/src/protocol.ts",),
        needs=("schemas",),
    ),
    # The TypeScript SDK's declaration files, which the docs site shows. The script emits with
    # the package's pinned TypeScript into a clean directory and replaces api/, so a declaration
    # whose source is gone is deleted. `npm ci` in packages/slopvac-plugin-ts comes first.
    Entry(
        "ts-sdk-dts",
        ("node", "packages/slopvac-plugin-ts/scripts/gen-dts.mjs"),
        inputs=(
            "packages/slopvac-plugin-ts/scripts/gen-dts.mjs",
            "packages/slopvac-plugin-ts/src",
            "packages/slopvac-plugin-ts/package.json",
            "packages/slopvac-plugin-ts/tsconfig.json",
            "packages/slopvac-plugin-ts/tsconfig.dts.json",
            "packages/slopvac-plugin-ts/package-lock.json",
        ),
        outputs=("packages/slopvac-plugin-ts/api",),
        needs=("schemas", "ts-sdk-types"),
    ),
    # The Python SDK's stub for the native module. `stub_gen` builds the binding's cdylib with
    # the `stub-gen` feature (pyo3's `experimental-inspect`), and pyo3-introspection writes the
    # stub from the description embedded in it. Only this entry turns that feature on.
    Entry(
        "py-sdk-stub",
        (
            "cargo",
            "run",
            "--quiet",
            "--locked",
            "-p",
            "slopvac-plugin-py",
            "--features",
            "stub-gen",
            "--bin",
            "stub_gen",
        ),
        inputs=(
            "crates/slopvac-plugin-py",
            "Cargo.toml",
            "Cargo.lock",
            "rust-toolchain.toml",
        ),
        outputs=("packages/slopvac-plugin/src/slopvac_plugin/_core.pyi",),
    ),
    # The core category JSON that the plugin loader embeds. `--prune` deletes a category file
    # the converter no longer writes, so an obsolete one shows up as a deletion. The check run
    # passes `--check`: the converter writes into a temporary directory and compares, so the
    # check never truncates or deletes a file in the checkout.
    Entry(
        "core-categories",
        (
            *UV_DEV,
            "scripts/contract/convert_rules_v2_to_v3.py",
            "crates/slopvac-plugin-loader/core/categories",
            "--prune",
        ),
        inputs=(
            "scripts/contract/convert_rules_v2_to_v3.py",
            "scripts/contract/v3_rule_overrides.json",
            "scripts/contract/v3_added_rules.json",
            "docs/contract/compat/removed-rules.toml",
            "tests/fixtures/rules-2x",
        ),
        outputs=("crates/slopvac-plugin-loader/core/categories",),
        check_flag="--check",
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
    # The third-party notices that the wheel and the archives ship: every crate's licence from
    # cargo-about, and the notices of the model, prose, PCRE2, sljit, the Rust standard
    # library, musl and the Unicode data in the generated tables. The same for the Python SDK's
    # wheels and sdist, with libgcc_s and its GCC patches and the crates of vendor/. The generator also writes the licence expression of their manifests. The check run
    # passes `--check`, which compares every output and writes none, so a stale manifest fails
    # instead of being repaired.
    Entry(
        "third-party-notices",
        (*UV_PY, "scripts/third_party_notices.py"),
        inputs=(
            "scripts/third_party_notices.py",
            "scripts/install_cargo_about.sh",
            "scripts/install_release_archive.sh",
            "about.toml",
            "Cargo.toml",
            "Cargo.lock",
            "rust-toolchain.toml",
            "crates",
            "vendor",
            "packages/slopvac-plugin/pyproject.toml",
            "packages/slopvac-plugin/src/slopvac_plugin/conformance/_unsafe_ranges.py",
            "packages/slopvac-plugin/licenses",
        ),
        outputs=(
            "crates/slopvac/THIRD-PARTY-NOTICES",
            "crates/slopvac/Cargo.toml",
            "crates/slopvac/pyproject.toml",
            "packages/slopvac-plugin/THIRD-PARTY-NOTICES",
            "packages/slopvac-plugin/pyproject.toml",
        ),
        check_flag="--check",
        # The notices name the Unicode version from the headers of the two tables these write.
        needs=("text-unicode-tables", "sanitize-tables"),
    ),
    # The facts the landing page states about the code: the hook kinds by wire name and what
    # each agent harness supports. The example reads `HookKind::ALL` and `HARNESSES`.
    Entry(
        "landing-facts",
        (
            "cargo", "run", "--quiet", "--locked", "-p", "slopvac",
            "--example", "landing-facts", "--", "scripts/docs/landing-facts.json",
        ),
        inputs=("crates", "Cargo.toml", "Cargo.lock", "rust-toolchain.toml"),
        outputs=("scripts/docs/landing-facts.json",),
    ),
    # The lock of the repository's own `terms` plugin and the trust hash that CI names for it in
    # SLOPVAC_TRUST. Both follow from the plugin tree, which release-please edits on each
    # release, so a tree change shows up here as drift.
    Entry(
        "terms-trust",
        (*UV_PY, "scripts/ci/terms_trust.py"),
        inputs=(
            "scripts/ci/terms_trust.py",
            "plugins/terms",
            "crates",
            "Cargo.toml",
            "Cargo.lock",
            "rust-toolchain.toml",
        ),
        outputs=(".slopvac/plugins.lock", ".slopvac/ci-trust.txt"),
        needs=("text-unicode-tables", "sanitize-tables"),
    ),
    Entry(
        "ci-workspace",
        (*UV_PY, "scripts/ci/rust_test_filter.py", "--write-fixture", "tests/fixtures/ci-workspace.json"),
        inputs=("scripts/ci/rust_test_filter.py", "Cargo.toml", "crates/*/Cargo.toml"),
        outputs=("tests/fixtures/ci-workspace.json",),
    ),
    # The parity corpus: frozen texts and the spans the shipped matcher finds in them. The
    # recorder re-seeds new texts from the repository prose in write mode (`--refresh` keeps
    # every stored text), so the check run passes `--check`, which records only the spans of
    # the stored texts again.
    Entry(
        "parity-corpus",
        (*UV_DEV, "crates/slopvac-rules/tests/fixtures/record_parity.py", "--refresh"),
        inputs=(
            "crates/slopvac-rules",
            "crates/slopvac-text",
            "crates/slopvac-pcre2",
            "crates/slopvac-plugin-loader/core/categories",
            "Cargo.lock",
        ),
        outputs=("crates/slopvac-rules/tests/fixtures/pattern-parity.json",),
        check_flag="--check",
        # The matcher compiles the Unicode tables, and `schemas` rewrites
        # docs/migrate-2-to-3.md, whose paragraphs seed the corpus.
        needs=("text-unicode-tables", "schemas"),
    ),
    Entry(
        "token-cover",
        (*UV_PY, "crates/slopvac-rules/tests/fixtures/derive_token_cover.py"),
        inputs=(
            "crates/slopvac-rules/tests/fixtures",
            "crates/slopvac-plugin-loader/core/categories",
        ),
        outputs=("crates/slopvac-rules/tests/fixtures/token-cover.json",),
        needs=("parity-corpus",),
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
    # The 2.x generators that imported the `slopvac` package are gone with it. Their output is
    # recorded data that Rust tests read; to record it again, check out the 2.x oracle commit
    # (see tests/golden/v3/README.md).
    *(
        Entry(
            name,
            (*UV_DEV, script, *extra),
            inputs=(script, "uv.lock"),
            outputs=outputs,
            check_flag="--check",
        )
        for name, script, extra, outputs in (
            (
                "engine-exclude-parity",
                "scripts/discover_exclude_parity.py",
                (),
                ("crates/slopvac-engine/tests/fixtures/exclude_parity.tsv",),
            ),
            (
                "text-word-class",
                "crates/slopvac-text/tests/fixtures/generate_word_class.py",
                (),
                ("crates/slopvac-text/tests/fixtures/word_class_differential.json",),
            ),
        )
    ),
    # The matrix reads the 2.x sources and dispositions under docs/contract/compat, the compat
    # tags of the Rust tests and of the pytest testpaths, the Action and hook manifests, and the
    # release gate's pending-list reader.
    Entry(
        "compat-matrix",
        (*UV_DEV, "scripts/contract/compat_matrix.py"),
        inputs=(
            "scripts/contract/compat_matrix.py",
            "scripts/contract/rust_markers.py",
            "scripts/release_gate.py",
            "docs/contract/compat",
            "action.yml",
            ".pre-commit-hooks.yaml",
            "pyproject.toml",
            "crates",
            "tests",
            "uv.lock",
        ),
        outputs=("docs/contract/compat/matrix.json", "docs/contract/compat/matrix.md"),
        check_flag="--check",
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


def run(entry: Entry, write: bool) -> tuple[Entry, int, str]:
    command = entry.command
    if entry.check_flag and not write:
        command = (*command, entry.check_flag)
    done = subprocess.run(
        command,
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
        "--group", default=RECURRING, choices=[RECURRING]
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
                "stand for it. CI runs the check; run `task generated` here to see it first."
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
            for entry, code, output in pool.map(lambda e: run(e, args.write), layer):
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
