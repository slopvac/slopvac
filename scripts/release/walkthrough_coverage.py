#!/usr/bin/env python3
"""Check which parts of the CLI the GA walk-through cards cover.

The inventory comes from the code: the built binary (`cli-reference`, `rules --format json`,
`setup --list`, `<command> --help` for `--format` values) and the registries in the sources
and schemas (file-kind tables, the plugin-protocol schema, the message-code locks). A card
lists what it exercises on a `covers:` line. The script compares the two and reports the
inventory no card covers, the card tokens that match nothing, and the covered share per kind.

Limits: a flag is one inventory item named by its spelling, so a card that names `--json`
covers it for every command that has it. Prose `covers:` lines are read only inside backtick
spans; a bare comma list is read whole. A free word in a span that is not an inventory name
is not reported as unmatched, only flags, qualified rule IDs and bare-list tokens are.
"""

from __future__ import annotations

import argparse
import json
import re
import subprocess
import sys
from pathlib import Path

ROOT = Path(__file__).resolve().parents[2]

# Kinds that no wave-1 card exercises yet.
WAVE_2_KINDS = frozenset({"hook-kind", "sdk"})

_HEADING = re.compile(r"^(#{2,6}) `slopvac((?: [a-z][a-z-]*)*)`\s*$")
_FLAG_ROW = re.compile(r"^\| `(--[a-z0-9][a-z0-9-]*)` \|")
_POSSIBLE = re.compile(r"\[possible values: ([^\]]+)\]")
_RULE_ID = re.compile(r"^[a-z0-9-]+:[a-z0-9-]+\.[a-z0-9._-]+$")
_FOR = re.compile(r"\bfor\s+\$?(\w+)\s+in\s+([^;\n]+?);\s*(.*?);?\s*\bend\b", re.DOTALL)
_WORD = re.compile(r"[^\s`'\"|,;()\[\]{}$<>]+(?:\$\w+)?")


def _item(kind: str, name: str, keys: list[str] | None = None, **extra: object) -> dict:
    return {
        "kind": kind,
        "name": name,
        "keys": keys if keys is not None else [name],
        **extra,
    }


def _run(binary: Path, *args: str) -> str:
    done = subprocess.run(
        [str(binary), *args], capture_output=True, text=True, check=False, timeout=30
    )
    if done.returncode != 0:
        raise SystemExit(
            f"error: {binary.name} {' '.join(args)} exited {done.returncode}"
        )
    return done.stdout


def _command_tree(reference: str) -> tuple[list[tuple[str, ...]], set[str]]:
    """Command paths and flags from the generated `slopvac cli-reference` Markdown."""
    paths: list[tuple[str, ...]] = []
    flags: set[str] = set()
    for line in reference.splitlines():
        heading = _HEADING.match(line)
        if heading and heading.group(2):
            paths.append(tuple(heading.group(2).split()))
        elif flag := _FLAG_ROW.match(line):
            flags.add(flag.group(1))
    return paths, flags


def _format_values(help_text: str) -> list[str]:
    """The `[possible values: ...]` of the `--format` option in clap help output."""
    block: list[str] = []
    inside = False
    for line in help_text.splitlines():
        if re.match(r"\s+(-\w, )?--format\b", line):
            inside = True
        elif inside and re.match(r"\s+(-\w, )?--[a-z]", line):
            break
        if inside:
            block.append(line.strip())
    found = _POSSIBLE.search(" ".join(block))
    return [v.strip() for v in found.group(1).split(",")] if found else []


_HELP_OPTION = re.compile(r"^\s+(?:(-[A-Za-z]), )?(--[a-z0-9][a-z0-9-]*)")
_HELP_COMMAND = re.compile(r"^  ([a-z][a-z-]*)\s{2,}\S")


def _help_tree(
    binary: Path, path: tuple[str, ...] = ()
) -> list[tuple[tuple[str, ...], str]]:
    """Walk `--help` from `path` down: every command path with its help text."""
    text = _run(binary, *path, "--help")
    found = [(path, text)]
    inside = False
    for line in text.splitlines():
        if line.startswith("Commands:"):
            inside = True
        elif inside and not line.startswith(" "):
            inside = False
        elif (
            inside
            and (command := _HELP_COMMAND.match(line))
            and command.group(1) != "help"
        ):
            found += _help_tree(binary, (*path, command.group(1)))
    return found


def _quoted(source: str, start: str) -> list[str]:
    """Quoted `".suffix"` literals of the table that begins at `start`."""
    begin = source.index(start)
    table = source[begin : source.index("];", begin)]
    return re.findall(r'\(\s*"(\.[a-z0-9.]+)"', table)


def _walk_codes(value: object) -> set[str]:
    out: set[str] = set()
    if isinstance(value, dict):
        for key, item in value.items():
            if key in {"slopvac_code", "code"} and isinstance(item, str):
                out.add(item)
            out |= _walk_codes(item)
    elif isinstance(value, list):
        for item in value:
            out |= _walk_codes(item)
    return out


def build_inventory(binary: Path, root: Path = ROOT) -> list[dict]:
    """Every inventory item, built from the binary, the registries and the locks."""
    items: list[dict] = []
    paths, flags = _command_tree(_run(binary, "cli-reference"))
    # `--help` adds what the reference leaves out: hidden commands, short flags, `help`.
    tree = _help_tree(binary)
    shorts: dict[str, str] = {}
    for path, text in tree:
        paths.append(path) if path and path not in paths else None
        for line in text.splitlines():
            if option := _HELP_OPTION.match(line):
                flags.add(option.group(2))
                if option.group(1):
                    shorts[option.group(2)] = option.group(1)
    paths.append(("help",))
    for path in sorted(set(paths)):
        items.append(_item("command", " ".join(path), [" ".join(path)]))
    for flag in sorted(flags):
        items.append(
            _item("flag", flag, [flag, *([shorts[flag]] if flag in shorts else [])])
        )
    values: dict[str, list[str]] = {}
    for path, text in tree:
        for value in _format_values(text):
            values.setdefault(value, []).append(" ".join(path) or "slopvac")
    for value, where in sorted(values.items()):
        items.append(_item("format", value, commands=where))

    rules = json.loads(_run(binary, "rules", "--format", "json"))["rules"]
    for rule in sorted(rules, key=lambda r: r["id"]):
        items.append(_item("rule", rule["id"]))

    for line in _run(binary, "setup", "--list").splitlines():
        if line.strip():
            items.append(_item("harness", line.split()[0]))

    suffixes: dict[str, str] = {}
    registries = (
        ("crates/slopvac-fs/src/walk.rs", "const PROSE", "prose"),
        (
            "crates/slopvac-engine/src/discover/kind.rs",
            "const SOURCE_EXTENSIONS",
            "source",
        ),
        ("crates/slopvac-extract/src/detect.rs", "const SUFFIXES", "binary"),
    )
    for rel, start, tag in registries:
        for suffix in _quoted((root / rel).read_text(encoding="utf-8"), start):
            suffixes.setdefault(suffix, tag)
    schema = json.loads(
        (root / "schemas/v3/plugin-protocol.schema.json").read_text("utf-8")
    )
    for fmt in schema["$defs"]["BinaryFormat"]["enum"]:
        items.append(_item("binary-format", fmt))
    for suffix, tag in sorted(suffixes.items()):
        items.append(_item("suffix", suffix, [suffix, suffix.lstrip(".")], registry=tag))

    # The hook kind is an open string in the schema; its description names the v1 kinds.
    kinds = re.search(r"v1 kinds are (.+?)\.", schema["$defs"]["HookKind"]["description"])
    for kind in re.split(r",\s*(?:and\s+)?|\s+and\s+", kinds.group(1)) if kinds else []:
        items.append(_item("hook-kind", kind.strip()))

    codes: set[str] = set()
    lock = (root / "docs/reference/error-codes.lock").read_text(encoding="utf-8")
    for line in lock.splitlines():
        if line.strip() and not line.startswith("#"):
            codes.add(line.split()[0])
    codes_json = root / "docs/reference/plugin-protocol-codes.json"
    codes |= _walk_codes(json.loads(codes_json.read_text(encoding="utf-8")))
    for code in sorted(codes):
        items.append(_item("message-code", code))
    return items


def _aliases(text: str) -> dict[str, list[str]]:
    """Shell aliases a card file declares, over the defaults of the walk-through."""
    found = {"s": ["slopvac"], "p": ["slopvac", "plugins"], "l": ["slopvac", "lint"]}
    for name, body in re.findall(r"alias (\w+) '([^']+)'", text):
        found[name] = body.split()
    for name, body in re.findall(r"function (\w+); (slopvac[^;$]*?)\s*\$argv", text):
        found[name] = body.split()
    return found


def _expand_loops(text: str) -> str:
    """Rewrite `for v in a b c; body; end` as the body once per value."""

    def expand(match: re.Match[str]) -> str:
        name, values, body = match.group(1), match.group(2).split(), match.group(3)
        return "; ".join(body.replace(f"${name}", value) for value in values)

    previous = None
    while previous != text:
        previous, text = text, _FOR.sub(expand, text)
    return text


def parse_cards(path: Path) -> list[dict]:
    """Cards of one file: id, raw `covers:` line and the normalised tokens."""
    text = path.read_text(encoding="utf-8")
    aliases = _aliases(text)
    cards: list[dict] = []
    heading = "?"
    for line in text.splitlines():
        found = re.match(r"^(?:#{2,4}\s+|\*\*)(S\d+[a-z]?\.\d+)", line)
        if found:
            heading = found.group(1)
        if not line.startswith("covers:"):
            continue
        raw = line[len("covers:") :].strip()
        cards.append(
            {"id": heading, "file": path.name, "covers": raw, **_tokens(raw, aliases)}
        )
    return cards


def _tokens(raw: str, aliases: dict[str, list[str]]) -> dict:
    raw = re.sub(r"\s+\(`[^`]*`\)\s*$", "", raw)
    spans = re.findall(r"`([^`]*)`", raw)
    bare_list = not spans
    # A qualified rule ID stays whole wherever it stands on the line.
    rule_ids = re.findall(
        r"[a-z0-9-]+:[a-z0-9-]+\.[a-z0-9._-]+", re.sub(r"`[^`]*`", " ", raw)
    )
    outside = (
        re.sub(r"[a-z0-9-]+:[a-z0-9-]+\.[a-z0-9._-]+", " ", raw) if bare_list else ""
    )
    text = outside if bare_list else "; ".join(spans)
    if bare_list:
        text = text.replace("/", " ").replace(":", " ").replace(",", " ")
        words = [*_WORD.findall(text), *rule_ids]
    else:
        text = _expand_loops(text).replace("=", " ")
        words = []
        for word in _WORD.findall(text):
            words.extend(aliases.get(word, [word]))
        words.extend(rule_ids)
    words = [w for w in words if w != "slopvac" and "$" not in w]
    return {"words": words, "bare_list": bare_list}


def _matches(item: dict, cards: list[dict]) -> list[str]:
    """Ids of the cards that cover one inventory item."""
    hits = []
    for card in cards:
        words = card["words"]
        if item["kind"] == "command":
            path = item["name"].split()
            seq = any(words[i : i + len(path)] == path for i in range(len(words)))
            # A bare list writes `terms/add,list`: the parent once, then its children.
            grouped = card["bare_list"] and all(part in words for part in path)
            if seq or grouped:
                hits.append(card["id"])
        elif any(key in words for key in item["keys"]):
            hits.append(card["id"])
    return hits


def compute(inventory: list[dict], cards: list[dict]) -> dict:
    """The coverage report."""
    kinds: dict[str, dict] = {}
    known: set[str] = set()
    for item in inventory:
        known.update(item["keys"])
        if item["kind"] == "command":
            known.update(item["name"].split())
        entry = kinds.setdefault(
            item["kind"], {"total": 0, "covered": 0, "uncovered": []}
        )
        entry["total"] += 1
        if _matches(item, cards):
            entry["covered"] += 1
        else:
            entry["uncovered"].append(item["name"])
    for kind, entry in kinds.items():
        entry["share"] = (
            round(entry["covered"] / entry["total"], 4) if entry["total"] else None
        )
        entry["wave"] = "wave-2" if kind in WAVE_2_KINDS else "wave-1"
    for kind in WAVE_2_KINDS:
        kinds.setdefault(
            kind,
            {"total": 0, "covered": 0, "uncovered": [], "share": None, "wave": "wave-2"},
        )
    unmatched: dict[str, list[str]] = {}
    for card in cards:
        for word in card["words"]:
            reportable = (
                word.startswith("-") or bool(_RULE_ID.match(word)) or card["bare_list"]
            )
            if reportable and word not in known:
                unmatched.setdefault(word, [])
                if card["id"] not in unmatched[word]:
                    unmatched[word].append(card["id"])
    return {
        "schema_version": 1,
        "cards": len(cards),
        "kinds": dict(sorted(kinds.items())),
        "unmatched_tokens": [
            {"token": t, "cards": c} for t, c in sorted(unmatched.items())
        ],
    }


def render_markdown(report: dict) -> str:
    """A short summary of a report."""
    lines = [
        "# Walk-through coverage",
        "",
        f"Cards read: {report['cards']}. Unmatched tokens: {len(report['unmatched_tokens'])}.",
        "",
        "| Kind | Covered | Total | Share | Uncovered | Wave |",
        "| --- | --- | --- | --- | --- | --- |",
    ]
    for kind, entry in report["kinds"].items():
        share = "n/a" if entry["share"] is None else f"{entry['share'] * 100:.0f}%"
        count = len(entry["uncovered"])
        lines.append(
            f"| {kind} | {entry['covered']} | {entry['total']} | {share} | {count} "
            f"| {entry['wave']} |"
        )
    if report["unmatched_tokens"]:
        lines += ["", "## Tokens that match nothing", ""]
        lines += [
            f"- `{u['token']}` ({', '.join(u['cards'])})"
            for u in report["unmatched_tokens"]
        ]
    return "\n".join(lines) + "\n"


def main(argv: list[str] | None = None) -> int:
    """Run the check. Exit 0 once a report is written."""
    parser = argparse.ArgumentParser(description=(__doc__ or "").splitlines()[0])
    parser.add_argument("cards", nargs="+", type=Path, help="card Markdown files")
    parser.add_argument("--binary", type=Path, help="built slopvac binary")
    parser.add_argument("--inventory", type=Path, help="read a JSON inventory instead")
    parser.add_argument(
        "--dump-inventory", type=Path, help="write the built inventory here"
    )
    parser.add_argument("--root", type=Path, default=ROOT)
    parser.add_argument("--json", action="store_true", help="print the report as JSON")
    parser.add_argument("--markdown", type=Path, help="write the Markdown summary here")
    args = parser.parse_args(argv)
    if args.inventory:
        inventory = json.loads(args.inventory.read_text(encoding="utf-8"))
    elif args.binary:
        inventory = build_inventory(args.binary, args.root)
    else:
        parser.error("give --binary or --inventory")
    if args.dump_inventory:
        args.dump_inventory.write_text(
            json.dumps(inventory, indent=2) + "\n", encoding="utf-8"
        )
    cards = [card for path in args.cards for card in parse_cards(path)]
    report = compute(inventory, cards)
    if args.markdown:
        args.markdown.write_text(render_markdown(report), encoding="utf-8")
    if args.json:
        print(json.dumps(report, indent=2))
    else:
        print(render_markdown(report), end="")
    return 0


if __name__ == "__main__":
    sys.exit(main())
