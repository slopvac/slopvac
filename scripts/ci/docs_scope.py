#!/usr/bin/env python3
"""Decide how much of the documentation a docs gate lints on this event.

The prose gate and the Markdown audit (both parts of test.yml's `fast-checks` job) lint
the whole tree. On a pull request that costs minutes for a diff of a few files, so they
lint the changed documents there. Anything else keeps the whole tree: the merge queue, a
push, a schedule and a manual run are the checks that cover what a pull request leaves out.
A change to routing or lint config also keeps the whole tree, because it moves findings in
documents that the diff does not touch. The impact decision sees both sides of a deletion or a
rename, so removing a nested `slopvac.toml` widens the scope; only a document that survives
the change reaches the linter. Any doubt, such as a diff that cannot be read,
widens the scope to the whole tree: this script never lints less than it can prove safe.

Inputs, from the environment or the flags:
  EVENT_NAME   the GitHub event; only `pull_request` is ever narrowed
  BASE_REV     the pull request's base: `HEAD^1`, the first parent of the merge commit
  --prose      keep every suffix the CLI lints (.txt, .rst, .html too), not Markdown only
  --under P    keep only changed documents under the path P (a file or a directory/); repeatable
  --out FILE   the JSON that the gate reads: {"mode": "full"|"changed", "files": [...],
               "template": bool}

Outputs on GITHUB_OUTPUT: `mode`.
"""

from __future__ import annotations

import argparse
import json
import os
import subprocess
import sys
from collections.abc import Callable, Iterable, Sequence
from dataclasses import dataclass
from pathlib import Path

DOCUMENT_SUFFIXES = (".md", ".markdown", ".mdx")
# The suffixes the CLI's directory walk lints (crates/slopvac-fs/src/walk.rs, `PROSE`). The
# prose gate lints all of them; the Markdown audit reads Markdown only.
PROSE_SUFFIXES = (*DOCUMENT_SUFFIXES, ".txt", ".rst", ".html")
# The starter config, which the prose gate lints in code-comments mode.
TEMPLATE = "crates/slopvac/templates/slopvac.toml"
# Paths whose change moves findings in documents the diff does not touch: the routing and
# lint config, the core rules, the audit and its checks.
WHOLE_TREE_PREFIXES = (
    ".slopvac",
    # The plugin changes findings in documents the diff does not touch.
    "plugins/terms/",
    "crates/slopvac-plugin-loader/core/",
    ".github/workflows/markdown-audit.yml",
    ".github/actions/markdown-audit/",
    ".github/workflows/test.yml",
    "scripts/ci/markdown_audit_reports.py",
    "scripts/ci/docs_scope.py",
    TEMPLATE,
)


@dataclass(frozen=True)
class Scope:
    """`mode` is `full` (the caller lints the whole tree) or `changed` (only `files`)."""

    mode: str
    files: tuple[str, ...] = ()
    template: bool = True

    def as_json(self) -> dict[str, object]:
        return {"mode": self.mode, "files": list(self.files), "template": self.template}


def is_whole_tree_change(path: str) -> bool:
    return path == "slopvac.toml" or path.endswith("/slopvac.toml") or path.startswith(
        WHOLE_TREE_PREFIXES
    )


def _under(path: str, prefixes: Sequence[str]) -> bool:
    return not prefixes or any(
        path == p or (p.endswith("/") and path.startswith(p)) or path.startswith(p + "/")
        for p in prefixes
    )


def scope(
    event: str,
    changed: Iterable[str] | None,
    under: Sequence[str] = (),
    exists: Callable[[str], bool] | None = None,
    suffixes: tuple[str, ...] = DOCUMENT_SUFFIXES,
) -> Scope:
    """The scope for `event`, given the changed paths (None when the diff is unknown).

    `changed` holds every path the diff touches, a deleted path and a rename's source
    included. `exists` says which of them survive; None keeps them all.
    """
    if event != "pull_request" or changed is None:
        return Scope("full")
    paths = sorted(set(changed))
    if any(is_whole_tree_change(p) for p in paths):
        return Scope("full")
    documents = tuple(
        p
        for p in paths
        if p.lower().endswith(suffixes)
        and _under(p, under)
        and (exists is None or exists(p))
    )
    return Scope("changed", documents, template=TEMPLATE in paths)


def changed_paths(base: str) -> list[str] | None:
    """Every path that differs between `base` and HEAD, or None.

    A rename is a deletion of its source and an addition of its target, so both sides show.
    """
    if not base:
        return None
    try:
        out = subprocess.run(
            ["git", "diff", "--name-only", "-z", "--no-renames", base, "HEAD"],
            check=True,
            capture_output=True,
        ).stdout.decode()
    except (subprocess.CalledProcessError, OSError):
        return None
    return [p for p in out.split("\0") if p]


def main(argv: Sequence[str] | None = None) -> int:
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("--under", action="append", default=[])
    parser.add_argument("--prose", action="store_true")
    parser.add_argument("--out", required=True)
    args = parser.parse_args(argv)
    event = os.environ.get("EVENT_NAME", "")
    result = scope(
        event,
        changed_paths(os.environ.get("BASE_REV", "")),
        args.under,
        exists=lambda path: Path(path).is_file(),
        suffixes=PROSE_SUFFIXES if args.prose else DOCUMENT_SUFFIXES,
    )
    Path(args.out).write_text(json.dumps(result.as_json()), encoding="utf-8")
    print(f"docs scope: {result.mode} ({len(result.files)} documents)")
    output = os.environ.get("GITHUB_OUTPUT")
    if output:
        with open(output, "a", encoding="utf-8") as out:
            out.write(f"mode={result.mode}\n")
    return 0


if __name__ == "__main__":
    sys.exit(main())
