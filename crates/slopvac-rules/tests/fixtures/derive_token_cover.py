"""Derive `token-cover.json`, the span snapshot corpus of `tests/token_spans.rs`.

Run from the repository root:

    python3 crates/slopvac-rules/tests/fixtures/derive_token_cover.py

The output is a fixed input: the derivation runs once, and the Rust snapshot then pins what
the 3.0 matcher finds in each text. It reads only committed JSON, and the selection is
deterministic:

1. A pair is a lexical rule and one matched form, case-folded, of that rule in the
   `pattern-parity.json` corpus. A greedy cover keeps the fewest texts that hold every pair:
   it takes the text that adds the most uncovered pairs, the lower index on a tie.
2. Every corpus text with U+0130 (İ) or U+0131 (ı) is added, because the two characters
   fold differently across regex engines (`divergences.md`).
3. Every corpus text in which a combining mark (Unicode category M) follows a letter is added,
   because the mark is its own code point and the byte conversion of a span next to it is a
   boundary case (`docs/contract/positions.md`). The greedy cover alone keeps such a text
   only while some rule pair needs it.
4. Every corpus text in `SEEDS` is added. A seed is a text that the greedy cover once kept
   for a pair that a rule change removed, so the other rules' spans on it stay pinned. The
   plain and CRLF forms of `Caching the manifest is an easy win.` keep their
   `figurative-wins` spans after `gerund-heading` went silent on them (slopvac-8l4.24.93).
5. A `tokens` rule can declare a token that no corpus text matches. Each such token gets one
   probe text, `Probe: <token>.`, so a dropped token changes the snapshot. A corpus text
   covers a token only when one of the rule's matched forms equals it under simple
   lowercasing (`str.lower`), not full case folding: PCRE2's caseless matching does not
   treat `ß` as `ss`, so a token that equals a matched form only after full folding, such as
   `seamleß` next to `seamless`, gets its own probe.

Texts keep corpus order; the probes follow, in category file, rule and token order.

`--check` changes nothing: it derives the file in memory, exits 1 if `token-cover.json`
differs, and exits 1 if a declared token has neither a covering corpus text nor a probe.
`tests/contract/test_rules_fixtures.py` runs it.
"""

from __future__ import annotations

import json
import sys
import unicodedata
from pathlib import Path

HERE = Path(__file__).resolve().parent
ROOT = HERE.parents[3]
PARITY = HERE / "pattern-parity.json"
CORE = ROOT / "crates/slopvac-plugin-loader/core/categories"
OUT = HERE / "token-cover.json"
# Texts kept whatever the greedy cover picks; see step 4 of the module docstring.
SEEDS = frozenset(
    {
        "Caching the manifest is an easy win.",
        "Caching\r\nthe manifest is an easy win.\r\n",
    }
)


def derive() -> tuple[list[str], int, list[tuple[str, str, bool]]]:
    """The cover texts, the count of corpus texts, and each declared token with its coverage."""
    parity = json.loads(PARITY.read_text(encoding="utf-8"))
    texts: list[str] = parity["texts"]
    pairs: dict[tuple[str, str], set[int]] = {}
    # The literal witnesses of token coverage: matched forms under simple lowercasing.
    witnessed: set[tuple[str, str]] = set()
    for rule, hits in parity["spans"].items():
        for index, spans in hits.items():
            for start, end in spans:
                matched = texts[int(index)][start:end]
                pairs.setdefault((rule, matched.casefold()), set()).add(int(index))
                witnessed.add((rule, matched.lower()))
    by_text: dict[int, set[tuple[str, str]]] = {}
    for pair, indexes in pairs.items():
        for index in indexes:
            by_text.setdefault(index, set()).add(pair)
    uncovered = set(pairs)
    chosen: set[int] = set()
    while uncovered:
        best = max(by_text, key=lambda i: (len(by_text[i] & uncovered), -i))
        chosen.add(best)
        uncovered -= by_text[best]
    chosen |= {i for i, t in enumerate(texts) if "\u0130" in t or "\u0131" in t}
    chosen |= {i for i, t in enumerate(texts) if _mark_after_letter(t)}
    chosen |= {i for i, t in enumerate(texts) if t in SEEDS}
    probes: list[str] = []
    declared: list[tuple[str, str, bool]] = []
    for path in sorted(CORE.glob("*.json")):
        category = json.loads(path.read_text(encoding="utf-8"))
        for rule in category["rules"]:
            matcher = rule.get("match") or {}
            if matcher.get("kind") != "tokens":
                continue
            qualified = f"{category['id']}.{rule['id']}"
            for token in matcher["tokens"]:
                covered = (qualified, token.lower()) in witnessed
                declared.append((qualified, token, covered))
                if not covered:
                    probes.append(f"Probe: {token}.")
    cover = [texts[i] for i in sorted(chosen)] + list(dict.fromkeys(probes))
    return cover, len(chosen), declared


def _mark_after_letter(text: str) -> bool:
    """Whether a combining mark follows a letter somewhere in ``text``."""
    return any(
        unicodedata.category(mark).startswith("M") and unicodedata.category(base).startswith("L")
        for base, mark in zip(text, text[1:])
    )


def uncovered_tokens(cover: list[str], declared: list[tuple[str, str, bool]]) -> list[str]:
    """Declared tokens with no covering corpus text and no probe in ``cover``."""
    return [
        f"{rule}: {token!r}"
        for rule, token, covered in declared
        if not covered and f"Probe: {token}." not in cover
    ]


def render(cover: list[str]) -> str:
    return json.dumps({"texts": cover}, ensure_ascii=False, indent=0) + "\n"


def main() -> int:
    cover, corpus_texts, declared = derive()
    check = "--check" in sys.argv[1:]
    # A check reads the committed file, so a token it lacks fails even before the diff.
    held = json.loads(OUT.read_text(encoding="utf-8"))["texts"] if check and OUT.exists() else cover
    missing = uncovered_tokens(held, declared)
    if missing:
        print("tokens with no covering text and no probe:", *missing, sep="\n  ", file=sys.stderr)
        return 1
    if check:
        if not OUT.exists() or OUT.read_text(encoding="utf-8") != render(cover):
            print(f"{OUT.name} is stale: run {Path(__file__).name} and commit it", file=sys.stderr)
            return 1
        return 0
    OUT.write_text(render(cover), encoding="utf-8")
    print(f"{corpus_texts} corpus texts, {len(cover) - corpus_texts} probes")
    return 0


if __name__ == "__main__":
    sys.exit(main())
