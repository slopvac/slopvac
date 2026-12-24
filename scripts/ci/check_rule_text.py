#!/usr/bin/env python3
"""Check the text of every shipped rule: no semicolon in `what`, `why` or the message.

Rule 32 of the house style bans semicolons. The rule data is the category files of the core
plugin and of the validation plugins. A message that held one when the check landed is listed
in `tests/contract/fixtures/semicolon-messages.txt` until the bulk rule-text PR rewrites it.

The list only shrinks. A listed id whose message no longer holds a semicolon fails, and so
does an offending message outside the list. Comparing the list with itself cannot catch a
change that adds an offender and its id together, or that swaps one id for another. So the
list must also stay within the list at a base ref, and within `INITIAL`, the 37 ids it held
when it landed.

The base is `--base REF`, else `RULE_TEXT_BASE`, else prek's `PRE_COMMIT_FROM_REF`, else
`HEAD`, which a local commit compares with. CI sets `RULE_TEXT_BASE` to the pull request base
or the merge queue base, because the queue runs prek over all files and sets no
`PRE_COMMIT_FROM_REF`. A set `RULE_TEXT_BASE` is used as given, so an empty one fails. A base
without the list compares with `INITIAL`. A base that is not a commit in this checkout fails.

Exit 0 when the data passes, 1 when it fails, 2 when git fails.
"""

from __future__ import annotations

import argparse
import json
import os
import subprocess
import sys
from collections.abc import Iterable, Sequence
from pathlib import Path
from typing import Any

ROOT = Path(__file__).resolve().parents[2]
FROZEN = Path("tests/contract/fixtures/semicolon-messages.txt")

# The list when it landed. It never grows: the bulk rule-text PR empties it.
INITIAL: frozenset[str] = frozenset(
    (
        "core:ai-tells-content-shape.elegant-variation",
        "core:ai-tells-content-shape.one-point-dilution",
        "core:ai-tells-content-shape.over-writing-remainder",
        "core:ai-tells-formatting.cross-reference-signposting",
        "core:ai-tells-formatting.emoji-list-markers",
        "core:ai-tells-formatting.heading-hierarchy",
        "core:ai-tells-formatting.italicised-copula",
        "core:ai-tells-register.corporate-analytic-filler-core",
        "core:ai-tells-register.faux-candor-core",
        "core:ai-tells-register.hedged-symmetry",
        "core:ai-tells-register.intensifier-tics-core",
        "core:ai-tells-structure.anaphora-abuse",
        "core:ai-tells-structure.cataphoric-lead-in-core",
        "core:ai-tells-structure.contrastive-appositive",
        "core:ai-tells-structure.contrastive-inversion-frames",
        "core:ai-tells-structure.contrastive-inversion-remainder",
        "core:ai-tells-structure.definitional-negation-pair",
        "core:ai-tells-structure.false-suspense-frames",
        "core:ai-tells-structure.false-suspense-remainder",
        "core:ai-tells-structure.invented-concept-label",
        "core:ai-tells-structure.meta-narration-frames",
        "core:ai-tells-structure.meta-narration-remainder",
        "core:ai-tells-structure.negative-guarantee-core",
        "core:ai-tells-structure.rhetorical-question-transition",
        "core:ai-tells-structure.think-of-it-as-core",
        "core:ai-tells-structure.tricolon-abuse-core",
        "core:docs-discipline.history-internal-reference",
        "core:docs-discipline.no-longer-change",
        "core:prose-craft.politeness",
        "core:prose-craft.self-reference",
        "core:prose-discipline.run-on",
        "core:prose-inflation.document-preamble",
        "core:prose-inflation.hedge-stack",
        "core:prose-inflation.uncomparables",
        "core:prose-scope.epigram",
        "core:prose-scope.implementation-leak",
        "core:prose-scope.rejected-alternative",
    )
)

Rule = tuple[str, dict[str, Any]]


def category_files(root: Path) -> list[tuple[str, Path]]:
    """The category files with the plugin that ships each: core first, then the examples."""
    core = root / "crates" / "slopvac-plugin-loader" / "core" / "categories"
    plugins = root / "examples" / "validation-plugins"
    return [("core", path) for path in sorted(core.glob("*.json"))] + [
        (path.parents[1].name, path)
        for path in sorted(plugins.glob("*/*/categories/*.json"))
    ]


def rules(root: Path) -> tuple[Rule, ...]:
    """Every shipped rule as its qualified id, `<plugin>:<category>.<rule>`, and its data."""
    found: list[Rule] = []
    for plugin, path in category_files(root):
        category = json.loads(path.read_text(encoding="utf-8"))
        found += [(f"{plugin}:{category['id']}.{r['id']}", r) for r in category["rules"]]
    return tuple(found)


def frozen_ids(text: str) -> list[str]:
    """The ids of a frozen list: every line that is not blank or a `#` comment."""
    return [line for line in text.splitlines() if line and not line.startswith("#")]


def problems(
    corpus: Iterable[Rule], frozen: Sequence[str], base: Sequence[str] | None
) -> list[str]:
    """What is wrong with `corpus` and its frozen list. `base` is the list at the base ref."""
    corpus = tuple(corpus)
    found = [
        f"{rule_id}: `{field}` holds a semicolon"
        for rule_id, rule in corpus
        for field in ("what", "why")
        if ";" in rule.get(field, "")
    ]
    offenders = {rule_id for rule_id, rule in corpus if ";" in rule["message"]}
    listed = set(frozen)
    found += [
        f"{i}: the message holds a semicolon and is not listed"
        for i in sorted(offenders - listed)
    ]
    found += [
        f"{i}: listed, but the message no longer holds a semicolon"
        for i in sorted(listed - offenders)
    ]
    if list(frozen) != sorted(listed):
        found.append("the list is not sorted, or repeats an id")
    # The list may hold only ids that both INITIAL and the base list hold.
    allowed = INITIAL if base is None else INITIAL & set(base)
    found += [
        f"{i}: added to the list, which only shrinks" for i in sorted(listed - allowed)
    ]
    return found


def base_list(root: Path, ref: str) -> list[str] | None:
    """The frozen list at `ref`, or None when `ref` has none. Raises when `ref` is no commit."""
    git = ["git", "-C", str(root)]
    commit = subprocess.run(
        [*git, "cat-file", "-e", f"{ref}^{{commit}}"], capture_output=True, check=False
    )
    if commit.returncode != 0:
        raise RuntimeError(
            f"base {ref!r} is not a commit in this checkout; fetch it first"
        )
    shown = subprocess.run(
        [*git, "show", f"{ref}:{FROZEN.as_posix()}"],
        capture_output=True,
        text=True,
        check=False,
    )
    return frozen_ids(shown.stdout) if shown.returncode == 0 else None


def main(argv: Sequence[str] | None = None) -> int:
    parser = argparse.ArgumentParser(description="Check the text of every shipped rule.")
    _ = parser.add_argument("--base", help="compare the list with the list at this ref")
    args = parser.parse_args(argv)
    ref = args.base
    if ref is None:
        ref = os.environ.get("RULE_TEXT_BASE")
    if ref is None:
        ref = os.environ.get("PRE_COMMIT_FROM_REF") or "HEAD"
    try:
        base = base_list(ROOT, ref)
    except (RuntimeError, OSError) as err:
        print(f"check_rule_text: {err}", file=sys.stderr)
        return 2
    frozen = frozen_ids((ROOT / FROZEN).read_text(encoding="utf-8"))
    found = problems(rules(ROOT), frozen, base)
    for line in found:
        print(f"check_rule_text: {line}", file=sys.stderr)
    return 1 if found else 0


if __name__ == "__main__":
    sys.exit(main())
