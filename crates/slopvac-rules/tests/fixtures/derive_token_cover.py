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
3. A `tokens` rule can declare a token that no corpus text matches. Each such token gets one
   probe text, `Probe: <token>.`, so a dropped token changes the snapshot.

Texts keep corpus order; the probes follow, in category file, rule and token order.
"""

from __future__ import annotations

import json
from pathlib import Path

HERE = Path(__file__).resolve().parent
ROOT = HERE.parents[3]
PARITY = HERE / "pattern-parity.json"
CORE = ROOT / "crates/slopvac-plugin-loader/core/categories"
OUT = HERE / "token-cover.json"


def main() -> None:
    parity = json.loads(PARITY.read_text(encoding="utf-8"))
    texts: list[str] = parity["texts"]
    pairs: dict[tuple[str, str], set[int]] = {}
    for rule, hits in parity["spans"].items():
        for index, spans in hits.items():
            for start, end in spans:
                form = texts[int(index)][start:end].casefold()
                pairs.setdefault((rule, form), set()).add(int(index))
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
    probes: list[str] = []
    for path in sorted(CORE.glob("*.json")):
        category = json.loads(path.read_text(encoding="utf-8"))
        for rule in category["rules"]:
            matcher = rule.get("match") or {}
            if matcher.get("kind") != "tokens":
                continue
            qualified = f"{category['id']}.{rule['id']}"
            for token in matcher["tokens"]:
                if (qualified, token.casefold()) not in pairs:
                    probes.append(f"Probe: {token}.")
    out = {"texts": [texts[i] for i in sorted(chosen)] + list(dict.fromkeys(probes))}
    dump = json.dumps(out, ensure_ascii=False, indent=0)
    OUT.write_text(dump + "\n", encoding="utf-8")
    print(f"{len(chosen)} corpus texts, {len(out['texts']) - len(chosen)} probes")


if __name__ == "__main__":
    main()
