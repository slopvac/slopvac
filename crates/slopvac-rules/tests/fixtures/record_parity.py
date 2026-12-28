"""Record the parity corpus, `pattern-parity.json`, with the shipped matcher.

Run from the repository root:

    mise exec -- uv run --locked --extra dev python crates/slopvac-rules/tests/fixtures/record_parity.py [--refresh | --check]

The file holds a frozen corpus of texts and, for every lexical core rule, the spans the
shipped matcher (PCRE2) finds in each text: the 3.0 regression record. Spans are code point
offsets. The corpus texts come from the core category files in
`crates/slopvac-plugin-loader/core/categories/` (each lexical rule's examples, and Unicode
transforms of its first two bad examples), from paragraphs of the repository prose below
and from the probes below. The spans come from the `record-parity` example of
`slopvac-rules` (`cargo run -p slopvac-rules --example record-parity`).

Without a flag the corpus is rebuilt from those sources, which drops every stored text that no
source produces any more. ``--refresh`` keeps every stored text in its order and appends
each text of the full rebuild that is not stored yet. ``--check`` writes nothing: it records
the spans of the stored texts again and exits 1 when they differ from the stored ones. It
never reads the prose sources, so editing a doc does not fail it; a rule change that moves a
span does. ``scripts/generated.py`` runs ``--refresh`` to write and ``--refresh --check`` to check,
and ``--check`` wins. ``--out FILE`` writes the corpus to FILE instead, and ``--refresh`` then reads the
stored corpus from there.
"""

from __future__ import annotations

import argparse
import json
import re
import subprocess
import sys
import tempfile
import unicodedata
from pathlib import Path

import regex

HERE = Path(__file__).resolve().parent
ROOT = HERE.parents[3]
CORE = ROOT / "crates/slopvac-plugin-loader/core/categories"
PARITY = HERE / "pattern-parity.json"
LEXICAL_KINDS = frozenset({"tokens", "pattern", "substitution"})
RECORDER = (
    "cargo",
    "run",
    "--quiet",
    "--locked",
    "-p",
    "slopvac-rules",
    "--example",
    "record-parity",
    "--",
)

# The repository prose that seeds the corpus. The corpus keeps copies of these paragraphs by
# design: they are test inputs, not documentation. A plain run takes a new copy, and
# ``--check`` never reads these files.
PROSE_SOURCES = [
    "README.md",
    "CONTRIBUTING.md",
    "docs/design/slopvac-3.md",
    "docs/design/0001-slopvac-3-architecture.md",
    "docs/contract/README.md",
    "docs/contract/policies.md",
    "docs/contract/positions.md",
    "docs/contract/lint-report.md",
    "docs/contract/config.md",
    "docs/migrate-2-to-3.md",
]

# Characters where regex engines can disagree: marks and joiners inside words, superscripts,
# dotted capital I, sharp s, Turkish dotless i, CJK, emoji and non-breaking spaces. Each
# sentence also carries a phrase the rules look for.
PROBES = [
    "It is robust\u00b9 and also robust\u00b2, which is fine.",
    "The Utilize\u200dr and the utilize\u200d are inside words.",
    "Please leverage\u0903 this, then leverage this.",
    "The \u0130stanbul office will utilize the tool.",
    "Stra\u00dfe is a street; we utilize it. STRASSE too.",
    "I\u0307 will leverage it; \u0131 is dotless.",
    "In order to start, press the button. \u65e5\u672c\u8a9e in order to.",
    "We will leverage \U0001f600 emoji and utilize them.",
    "Do\u00a0not\u00a0leverage non-breaking spaces; do not utilize them.",
    "Click here\u2026 and then\u2014without delay\u2014utilize it.",
    "As an AI language model, I cannot help; feel free to ask.",
    "Wait\u200c, ZWNJ inside: ut\u200cilize and leverage.",
    "The café is a good place to leverage naïve ideas.",
    "e.g. this, i.e. that, etc. and so on; whitelist, whitelisted, anti-whitelist.",
    "A. B. C. D. is a long initialism; U.S.A. is shorter.",
    "x" * 300 + " leverage " + "y" * 300,
    "",
    " ",
    "\n\n",
    "Line one.\nLine two with leverage.\r\nLine three.",
]

# Each transform rewrites a rule's bad example so the corpus covers the Unicode cases.
TRANSFORMS = {
    "nfd": lambda t: unicodedata.normalize("NFD", t),
    "upper": str.upper,
    "title": str.title,
    "swapcase": str.swapcase,
    "nbsp": lambda t: t.replace(" ", "\u00a0"),
    "ideographic-space": lambda t: t.replace(" ", "\u3000"),
    "zwsp": lambda t: t.replace(" ", " \u200b"),
    "zwj-between-letters": lambda t: t.replace(" ", "\u200d"),
    "dotted-i": lambda t: t.replace("i", "\u0130"),
    "dotless-i": lambda t: t.replace("I", "\u0131"),
    "superscript": lambda t: regex.sub(r"(\p{L}+)", "\\1\u00b9", t),
    "long-s": lambda t: t.replace("s", "\u017f"),
    "kelvin": lambda t: t.replace("k", "\u212a"),
    "crlf": lambda t: t.replace(" ", "\r\n", 1) + "\r\n",
    "emoji": lambda t: "\U0001f600 " + t + " \U0001f44d\U0001f3fd",
    "cjk": lambda t: "\u65e5\u672c\u8a9e " + t + "\u3002",
}


def lexical_examples(core: Path = CORE) -> list[list[dict[str, str]]]:
    """The examples of each lexical core rule, in qualified-id order."""
    rules = []
    for path in core.glob("*.json"):
        category = json.loads(path.read_text(encoding="utf-8"))
        for rule in category["rules"]:
            if (rule.get("match") or {}).get("kind") in LEXICAL_KINDS:
                rules.append((f"{category['id']}.{rule['id']}", rule.get("examples", [])))
    return [examples for _, examples in sorted(rules, key=lambda r: r[0])]


def paragraphs(path: Path) -> list[str]:
    text = path.read_text(encoding="utf-8")
    text = regex.sub(r"```.*?```", "", text, flags=regex.S)
    out = []
    for block in re.split(r"\n\s*\n", text):
        block = block.strip()
        if block and not block.startswith(("#", "|", "---", "<")):
            out.append(block)
    return out


def build_corpus(rules: list[list[dict[str, str]]], prose: bool = True) -> list[str]:
    seen: set[str] = set()
    texts: list[str] = []

    def add(text: str) -> None:
        if text not in seen:
            seen.add(text)
            texts.append(text)

    for examples in rules:
        for example in examples:
            add(example["bad"])
            if example.get("good"):
                add(example["good"])
    for examples in rules:
        for example in examples[:2]:
            for transform in TRANSFORMS.values():
                add(transform(example["bad"]))
    for name in PROSE_SOURCES if prose else []:
        for block in paragraphs(ROOT / name):
            add(block)
    for probe in PROBES:
        add(probe)
    return texts


def merge_corpus(stored: list[str], built: list[str]) -> list[str]:
    """The stored texts in their order, then each built text that is not stored yet.

    A text never leaves the corpus, so a rule change cannot drop the cases of other rules.
    """
    seen = set(stored)
    return stored + [t for t in dict.fromkeys(built) if t not in seen]


def record_spans(texts: list[str]) -> dict[str, dict[str, list[list[int]]]]:
    """Rule id -> text index -> code point spans, from the shipped matcher."""
    with tempfile.TemporaryDirectory() as scratch:
        corpus = Path(scratch) / "texts.json"
        _ = corpus.write_text(
            json.dumps({"texts": texts}, ensure_ascii=False), encoding="utf-8"
        )
        done = subprocess.run(
            (*RECORDER, str(corpus)),
            cwd=ROOT,
            capture_output=True,
            text=True,
            check=False,
        )
    if done.returncode != 0:
        raise SystemExit(f"record-parity failed ({done.returncode}):\n{done.stderr}")
    return {
        rule: {str(index): spans for index, spans in hits}
        for rule, hits in json.loads(done.stdout)
    }


def parity_text(texts: list[str], spans: dict[str, dict[str, list[list[int]]]]) -> str:
    """One text per line and one rule per line, so a change reviews as a small diff."""
    dump = lambda value: json.dumps(value, ensure_ascii=False, separators=(",", ":"))  # noqa: E731
    lines = ["{", '"texts":[', ",\n".join(dump(t) for t in texts), "],", '"spans":{']
    lines.append(",\n".join(f"{dump(k)}:{dump(v)}" for k, v in spans.items()))
    lines += ["}", "}"]
    return "\n".join(lines) + "\n"


def _out_file(value: str) -> Path:
    """An --out value: any path but the empty string."""
    if not value:
        raise argparse.ArgumentTypeError("needs a file, not an empty value")
    return Path(value)


def parse_args(argv: list[str] | None) -> argparse.Namespace:
    parser = argparse.ArgumentParser(description=(__doc__ or "").split("\n\n")[0])
    _ = parser.add_argument(
        "--check",
        action="store_true",
        help="write nothing; exit 1 when the stored spans are stale (overrides --refresh)",
    )
    _ = parser.add_argument(
        "--refresh",
        action="store_true",
        help="keep every stored text in order and append each new text of a full rebuild",
    )
    _ = parser.add_argument(
        "--out", type=_out_file, metavar="FILE", help="write the corpus to FILE instead"
    )
    return parser.parse_args(argv)


def main(argv: list[str] | None = None) -> int:
    args = parse_args(argv)
    if args.check:
        stored = json.loads(PARITY.read_text(encoding="utf-8"))
        if record_spans(stored["texts"]) != stored["spans"]:
            print(
                f"{PARITY.name} spans are stale: run {Path(__file__).name} --refresh and commit it",
                file=sys.stderr,
            )
            return 1
        return 0
    out = args.out or PARITY
    built = build_corpus(lexical_examples())
    if args.refresh:
        stored = json.loads(out.read_text(encoding="utf-8"))["texts"]
        texts = merge_corpus(stored, built)
    else:
        texts = built
    _ = out.write_text(parity_text(texts, record_spans(texts)), encoding="utf-8")
    print(f"{len(texts)} texts")
    return 0


if __name__ == "__main__":
    sys.exit(main())
