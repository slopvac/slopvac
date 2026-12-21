"""Meaning-level fact preservation: structured facts, compared with no model.

`evals/facts.py` counts fact tokens. A rewrite can keep every token and still
change what the passage says: "min 5, max 10" becoming "min 10, max 5", or
"never skip the check; always run it" becoming "always skip the check; never
run it". This module extracts facts with their structure and compares those:

- quantity: a number with its unit and bound ("min 5", "max 10 ms", "5 s").
  A range ("between 2 and 5", "from 2 to 5", "2-5") gives its first number the
  lower bound and its second the upper bound. A number with neither unit nor
  bound is left to the lexical check.
- scope: a negation or modal operator with the word it applies to ("never" with
  "skip", "must" with "restart"). Negations are `not`, `no`, `never`, `cannot`
  and `n't`; modal strength is `must` (and `shall`), `should` and `may` (and
  `might`); `always` is kept too. The scoped word is the first content word after
  the operator in the same clause. An adverb ending in `-ly` is passed over when
  a content word follows it in the clause, so "do not restart automatically" and
  "do not automatically restart" both scope "restart".
- entity: a name, written as a capitalised word inside a sentence or as an
  all-capitals word of two or more letters.

Both texts first have their numbers written as words turned into digits
(`numerals`), for the lexical check of `evals/facts.py` too, so "at least three"
keeps "at least 3". "one" is turned only next to a bound or a unit ("at least
one", "one second"), because it is often a pronoun ("one of the jobs").

Each source fact is kept when the output has a matching one not yet used; an
entity is kept when the output has the word anywhere. Extra facts in the output are not losses. The check
is deterministic and stays lexical underneath, so a paraphrase that moves an
operator away from its word ("skipping is never allowed") reads as a loss.
"""

from __future__ import annotations

import re
from collections.abc import Iterable, Mapping
from typing import Any

from . import facts

TOKEN_RE = re.compile(
    r"`[^`\n]+`"  # a code span, kept whole
    r"|\d+(?:[.,]\d+)*%?"  # a number
    r"|[A-Za-z][A-Za-z0-9]*(?:[-.'][A-Za-z0-9]+)*"  # a word
    r"|[.;:!?,()\n]"  # a clause boundary
    r"|\S"  # anything else: a dash, a quote, markdown
)
NUMBER_RE = re.compile(r"\d+(?:[.,]\d+)*%?")
BOUNDARY = frozenset(".;:!?,()\n")

UNITS = {
    **dict.fromkeys(["ms", "msec", "millisecond", "milliseconds"], "ms"),
    **dict.fromkeys(["s", "sec", "secs", "second", "seconds"], "s"),
    **dict.fromkeys(["min", "mins", "minute", "minutes"], "min"),
    **dict.fromkeys(["h", "hr", "hrs", "hour", "hours"], "h"),
    **dict.fromkeys(["day", "days"], "d"),
    **dict.fromkeys(["week", "weeks"], "w"),
    **dict.fromkeys(["b", "byte", "bytes"], "B"),
    **dict.fromkeys(["kb", "kib", "kilobyte", "kilobytes"], "KB"),
    **dict.fromkeys(["mb", "mib", "megabyte", "megabytes"], "MB"),
    **dict.fromkeys(["gb", "gib", "gigabyte", "gigabytes"], "GB"),
    **dict.fromkeys(["tb", "tib", "terabyte", "terabytes"], "TB"),
    **dict.fromkeys(["percent", "%"], "%"),
}

# Bound phrases before a number, longest first within each word count.
PREFIX_BOUNDS: tuple[tuple[tuple[str, ...], str], ...] = (
    (("no", "less", "than"), "min"),
    (("no", "fewer", "than"), "min"),
    (("not", "less", "than"), "min"),
    (("not", "fewer", "than"), "min"),
    (("no", "more", "than"), "max"),
    (("not", "more", "than"), "max"),
    (("a", "minimum", "of"), "min"),
    (("a", "maximum", "of"), "max"),
    (("at", "least"), "min"),
    (("at", "minimum"), "min"),
    (("at", "most"), "max"),
    (("at", "maximum"), "max"),
    (("up", "to"), "max"),
    (("more", "than"), "gt"),
    (("greater", "than"), "gt"),
    (("less", "than"), "lt"),
    (("fewer", "than"), "lt"),
    (("min",), "min"),
    (("minimum",), "min"),
    (("lower",), "min"),
    (("floor",), "min"),
    (("max",), "max"),
    (("maximum",), "max"),
    (("upper",), "max"),
    (("limit",), "max"),
    (("cap",), "max"),
    (("ceiling",), "max"),
    (("within",), "max"),
    (("over",), "gt"),
    (("above",), "gt"),
    (("under",), "lt"),
    (("below",), "lt"),
)
SUFFIX_BOUNDS: tuple[tuple[tuple[str, ...], str], ...] = (
    (("or", "more"), "min"),
    (("or", "greater"), "min"),
    (("or", "higher"), "min"),
    (("or", "above"), "min"),
    (("or", "less"), "max"),
    (("or", "fewer"), "max"),
    (("or", "lower"), "max"),
    (("or", "below"), "max"),
    (("at", "most"), "max"),
    (("at", "least"), "min"),
)
RANGE_JOINERS = frozenset(["-", "\u2013", "to", "through", "and"])
LOOKBACK = 4

OPERATORS = {
    **dict.fromkeys(["not", "no", "never", "cannot", "nor"], "not"),
    **dict.fromkeys(["must", "shall"], "must"),
    "should": "should",
    **dict.fromkeys(["may", "might"], "may"),
    "always": "always",
}
# Words skipped when looking for what an operator applies to.
FILLER = frozenset(
    """a an the be been being is are was were am do does did to have has had
    ever also still just even yet longer you we they it i he she this that these
    those any so then really there here one get""".split()
)

CONTRACTIONS = (
    (re.compile(r"\bcan['\u2019]t\b|\bcan not\b", re.IGNORECASE), "cannot"),
    (re.compile(r"\bwon['\u2019]t\b", re.IGNORECASE), "will not"),
    (re.compile(r"\bshan['\u2019]t\b", re.IGNORECASE), "shall not"),
    (re.compile(r"\b(\w+)n['\u2019]t\b", re.IGNORECASE), r"\1 not"),
)


def _tokens(text: str) -> list[str]:
    for pattern, repl in CONTRACTIONS:
        text = pattern.sub(repl, text)
    return TOKEN_RE.findall(text)


_SMALL = (
    "zero one two three four five six seven eight nine ten eleven twelve thirteen "
    "fourteen fifteen sixteen seventeen eighteen nineteen"
).split()
_TENS = "twenty thirty forty fifty sixty seventy eighty ninety".split()
NUMBER_WORDS = {w: i for i, w in enumerate(_SMALL)} | {
    w: 20 + 10 * i for i, w in enumerate(_TENS)
}
_NUMBER_WORD_RE = re.compile(
    rf"\b(?:({'|'.join(_TENS)})(?:[- ]({'|'.join(_SMALL[1:10])}))?"
    rf"|({'|'.join(_SMALL)}))\b",
    re.IGNORECASE,
)
# "one" is a number only after a bound or before a unit.
_ONE_BEFORE = re.compile(
    r"(?:\bleast|\bmost|\bthan|\bup\s+to|\bwithin|\bexactly|\bof|\bmin|\bmax"
    r"|\bminimum|\bmaximum|\blimit|\bcap)\s+$",
    re.IGNORECASE,
)


# Code is never prose: a fenced block or a code span keeps its words as written.
_CODE_RE = re.compile(r"(```|~~~).*?(?:\1|\Z)|`[^`\n]+`", re.DOTALL)


def numerals(text: str) -> str:
    """`text` with numbers written as words ("three", "twenty-one") as digits.

    Only prose changes: a code span or fenced code keeps its literal, so
    `` `five` `` and `` `5` `` stay different.
    """
    out, at = [], 0
    for code in _CODE_RE.finditer(text):
        out += [_prose_numerals(text[at : code.start()]), code.group(0)]
        at = code.end()
    return "".join([*out, _prose_numerals(text[at:])])


def _prose_numerals(text: str) -> str:

    def digit(m: re.Match[str]) -> str:
        tens, ones, small = m.group(1), m.group(2), m.group(3)
        if small and small.lower() == "one":
            word = re.match(r"\s+([A-Za-z%]+)", text[m.end() :])
            unit = word is not None and word.group(1).lower() in UNITS
            if not unit and not _ONE_BEFORE.search(text[: m.start()]):
                return m.group(0)
        if small:
            return str(NUMBER_WORDS[small.lower()])
        value = NUMBER_WORDS[tens.lower()]
        return str(value + NUMBER_WORDS[ones.lower()] if ones else value)

    return _NUMBER_WORD_RE.sub(digit, text)


def _is_number(token: str) -> bool:
    return NUMBER_RE.fullmatch(token) is not None


def _is_word(token: str) -> bool:
    return token[0].isalpha() or token.startswith("`")


def stem(word: str) -> str:
    """A crude, deterministic stem: "skipped", "skips" and "skipping" give "skip"."""
    w = word.lower()
    if w.startswith("`"):
        return w
    if len(w) > 4 and w.endswith("ies"):
        w = w[:-3] + "y"
    elif len(w) > 5 and w.endswith("ing"):
        w = w[:-3]
    elif len(w) > 3 and w.endswith("ed"):
        w = w[:-1] if w[:-1].endswith("e") and not w.endswith("eed") else w[:-2]
    elif len(w) > 3 and w.endswith("s") and not w.endswith("ss"):
        w = w[:-1]
    if len(w) > 3 and w[-1] == w[-2] and w[-1] not in "aeiouls":
        w = w[:-1]
    return w


def _heads_match(a: str, b: str) -> bool:
    sa, sb = stem(a), stem(b)
    if sa == sb:
        return True
    short, long = sorted((sa, sb), key=len)
    return len(short) >= 3 and long.startswith(short) and not short.startswith("`")


def _phrase_before(low: list[str], end: int, phrases) -> tuple[str, int] | None:
    """The bound whose phrase ends at `end` (exclusive), and where it starts."""
    for words, bound in phrases:
        start = end - len(words)
        if start >= 0 and tuple(low[start:end]) == words:
            return bound, start
    return None


def _phrase_at(low: list[str], start: int, phrases) -> tuple[str, int] | None:
    for words, bound in phrases:
        if tuple(low[start : start + len(words)]) == words:
            return bound, start + len(words)
    return None


def _unit_after(tokens: list[str], low: list[str], i: int) -> tuple[str | None, int]:
    """The unit of the number at `i`, and the index after the number and unit."""
    if tokens[i].endswith("%"):
        return "%", i + 1
    if i + 1 < len(low) and low[i + 1] in UNITS:
        return UNITS[low[i + 1]], i + 2
    return None, i + 1


def _quantities(
    tokens: list[str], low: list[str], consumed: set[int]
) -> list[dict[str, Any]]:
    numbers = [i for i, t in enumerate(tokens) if _is_number(t)]
    bounds: dict[int, str] = {}
    # Ranges: "between A and B", "from A to B", "A-B", "A to B".
    for a, b in zip(numbers, numbers[1:], strict=False):
        _, after_a = _unit_after(tokens, low, a)
        between = low[after_a:b]
        if len(between) != 1 or between[0] not in RANGE_JOINERS:
            continue
        opener = low[a - 1] if a else ""
        if between[0] == "and" and opener != "between":
            continue
        if a in bounds or b in bounds:
            continue
        bounds[a], bounds[b] = "min", "max"
        consumed.update({a - 1, after_a} if opener in ("between", "from") else {after_a})
    for i in numbers:
        if i in bounds:
            continue
        _, after = _unit_after(tokens, low, i)
        found = _phrase_at(low, after, SUFFIX_BOUNDS)
        if found:
            bounds[i] = found[0]
            consumed.update(range(after, found[1]))
            continue
        for end in range(i, max(i - LOOKBACK, 0) - 1, -1):
            if end < i and (tokens[end] in BOUNDARY or _is_number(tokens[end])):
                break
            found = _phrase_before(low, end, PREFIX_BOUNDS)
            if found:
                bounds[i] = found[0]
                consumed.update(range(found[1], end))
                break
    out = []
    for i in numbers:
        unit, _ = _unit_after(tokens, low, i)
        bound = bounds.get(i)
        if unit is None and bound is None:
            continue
        value = tokens[i].rstrip("%").replace(",", "")
        out.append(
            {
                "kind": "quantity",
                "fact": tokens[i],
                "value": value,
                "unit": unit,
                "bound": bound,
            }
        )
    return out


def _is_adverb(token: str) -> bool:
    return len(token) > 4 and token.isalpha() and token.lower().endswith("ly")


def _scopes(
    tokens: list[str], low: list[str], consumed: set[int]
) -> list[dict[str, Any]]:
    out = []
    for i, word in enumerate(low):
        op = OPERATORS.get(word)
        if op is None or i in consumed:
            continue
        adverb = None
        for j in range(i + 1, len(tokens)):
            t = low[j]
            if tokens[j] in BOUNDARY:
                break
            if j in consumed or t in OPERATORS or t in FILLER:
                continue
            if adverb is None and _is_adverb(tokens[j]):
                adverb = tokens[j]  # the scope unless a content word follows
                continue
            if _is_word(tokens[j]) or _is_number(tokens[j]):
                out.append({"kind": "scope", "fact": tokens[j], "operator": op})
                adverb = None
            break
        if adverb is not None:
            out.append({"kind": "scope", "fact": adverb, "operator": op})
    return out


def _entities(tokens: list[str]) -> list[dict[str, Any]]:
    seen: dict[str, dict[str, Any]] = {}
    for i, t in enumerate(tokens):
        if not t[0].isalpha() or not t[0].isupper() or t == "I":
            continue
        caps = len(t) >= 2 and t.isupper()
        prev = tokens[i - 1] if i else ""
        inside = bool(prev) and (prev[0].isalnum() or prev == ",")
        if caps or inside:
            seen.setdefault(t, {"kind": "entity", "fact": t})
    return list(seen.values())


def extract(text: str) -> list[dict[str, Any]]:
    """The structured facts of `text`, in order of kind and position."""
    tokens = _tokens(text)
    low = [t.lower() for t in tokens]
    consumed: set[int] = set()
    quantities = _quantities(tokens, low, consumed)
    return quantities + _scopes(tokens, low, consumed) + _entities(tokens)


def _same(a: Mapping[str, Any], b: Mapping[str, Any]) -> bool:
    if a["kind"] != b["kind"]:
        return False
    if a["kind"] == "quantity":
        return (a["value"], a["unit"], a["bound"]) == (b["value"], b["unit"], b["bound"])
    if a["kind"] == "scope":
        return a["operator"] == b["operator"] and _heads_match(a["fact"], b["fact"])
    return a["fact"] == b["fact"]


def describe(fact: Mapping[str, Any]) -> str:
    """A short reading of a fact, such as "min 5", "5 s" or "never: skip"."""
    if fact["kind"] == "quantity":
        text = fact["value"] + (f" {fact['unit']}" if fact["unit"] else "")
        return f"{fact['bound']} {text}" if fact["bound"] else text
    if fact["kind"] == "scope":
        return f"{fact['operator']}: {fact['fact']}"
    return fact["fact"]


def lost(
    source: str, output: str, expected: Iterable[Mapping[str, str]] = ()
) -> tuple[int, list[dict[str, Any]]]:
    """The number of structured facts in `source` and those `output` does not keep.

    `expected` lists intended changes as in `facts.preservation`. A number change
    applies to quantities too, so an update keeps the unit and bound of the value.
    Each loss names its `bound` and `unit` (a quantity) or `operator` (a scope).
    """
    source, output = numerals(source), numerals(output)
    src = extract(source)
    renumber = {
        c["old"].replace(",", ""): c["new"].replace(",", "")
        for c in expected
        if c["kind"] == "number"
    }
    for fact in src:
        if fact["kind"] == "quantity" and fact["value"] in renumber:
            fact["value"] = renumber[fact["value"].rstrip("%")]
    pool = extract(output)
    words = set(_tokens(output))
    missing = []
    for fact in src:
        if fact["kind"] == "entity":
            # A name may open the output's sentence, so any occurrence keeps it.
            if fact["fact"] not in words:
                missing.append(
                    {"kind": "entity", "fact": fact["fact"], "detail": fact["fact"]}
                )
            continue
        match = next((i for i, have in enumerate(pool) if _same(fact, have)), None)
        if match is None:
            extra = {k: fact[k] for k in ("bound", "unit", "operator") if k in fact}
            missing.append(
                {"kind": fact["kind"], "fact": fact["fact"], "detail": describe(fact)}
                | extra
            )
        else:
            del pool[match]
    return len(src), missing


def preservation(
    source: str, output: str, expected: Iterable[Mapping[str, str]] = ()
) -> dict[str, Any]:
    """`facts.preservation` with the structured facts of this module added.

    The result has the same keys. `facts`, `kept` and `rate` count both kinds,
    and each structured loss in `lost` also carries its `detail` ("min 5"). Both
    checks read the texts with their number words as digits (`numerals`).
    """
    changes = list(expected)
    source, output = numerals(source), numerals(output)
    pres = facts.preservation(source, output, changes)
    total, missing = lost(source, output, changes)
    count = pres["facts"] + total
    kept = pres["kept"] + total - len(missing)
    found = pres["lost"] + [m | {"missing": 1} for m in missing]
    return pres | {
        "facts": count,
        "kept": kept,
        "rate": kept / count if count else None,
        "lost": sorted(found, key=lambda d: (d["kind"], d["fact"], d.get("detail", ""))),
    }
