#!/usr/bin/env python3
"""Check which parts of the CLI the GA walk-through cards cover.

The inventory comes from the code: the clap command tree (the `cli-inventory` example, which
includes hidden commands such as `cli-reference`), the plugin hook kinds (`HookKind::ALL`),
`rules --format json`, `setup --list`, the file-kind registries in the sources and the
plugin-protocol schema. A card lists what it exercises on `covers:` lines, in the typed
grammar that docs/release/walkthrough-cards.md defines. The script rejects any unknown or
malformed entry and reports it, then reports the inventory no card covers and the covered
share per kind. Message codes are counted, never reported as gaps.

Exit 0: a report was written and every entry was accepted. Exit 1: at least one entry was
rejected, or `--strict <wave>` was given and an inventory item of that wave is uncovered
(without `--strict` the check only reports coverage, for use while cards are converted).
Exit 2: the inventory could not be built.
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
# Kinds an inventory must hold; an empty one means a producer broke, not that nothing exists.
REQUIRED_KINDS = (
    "command",
    "option",
    "rule",
    "harness",
    "suffix",
    "binary-format",
    "hook-kind",
)

_WORD = r"[a-z][a-z0-9-]*"
_PATH = rf"(?:{_WORD})(?: {_WORD})*"
_ID = r"[a-z0-9][a-z0-9-]*"
# One pattern per entry type. The type prefix selects the pattern; a fullmatch is required.
GRAMMAR: dict[str, re.Pattern[str]] = {
    "cmd": re.compile(rf"cmd:(?P<path>{_PATH})"),
    "opt": re.compile(
        rf"opt:(?P<path>{_PATH}) (?P<flag>--[a-z0-9][a-z0-9-]*|-[A-Za-z0-9])"
    ),
    "fmt": re.compile(rf"fmt:(?P<path>{_PATH}) (?P<value>{_ID})"),
    "suffix": re.compile(r"suffix:(?P<suffix>\.[a-z0-9]+(?:\.[a-z0-9]+)*)"),
    "harness": re.compile(rf"harness:(?P<name>{_ID})"),
    "binfmt": re.compile(rf"binfmt:(?P<id>{_ID})"),
    "rule-cat": re.compile(rf"rule-cat:(?P<category>{_ID}) (?P<case>positive|control)"),
    "catalogue": re.compile(r"catalogue:(?P<what>rules)"),
    "hook": re.compile(rf"hook:(?P<kind>{_WORD})"),
    "pre": re.compile(rf"pre:(?P<name>{_ID})"),
    "sdk": re.compile(rf"sdk:(?P<lang>{_WORD})"),
    "inventory": re.compile(rf"inventory:(?P<path>{_PATH})"),
}
_TYPE = re.compile(r"^([a-z][a-z-]*):")
_CARD_HEADING = re.compile(r"^(?:#{2,4}\s+|\*\*)(S\d+[a-z]?\.\d+)")


def _fail(message: str) -> None:
    print(f"error: {message}", file=sys.stderr)
    raise SystemExit(2)


def _item(kind: str, name: str, entry: str | None = None, **extra: object) -> dict:
    return {"kind": kind, "name": name, "entry": entry, **extra}


def _run(binary: Path, *args: str) -> str:
    done = subprocess.run(
        [str(binary), *args], capture_output=True, text=True, check=False, timeout=60
    )
    if done.returncode != 0:
        _fail(f"{binary.name} {' '.join(args)} exited {done.returncode}")
    return done.stdout


def _path_name(path: list[str] | tuple[str, ...]) -> str:
    """The name of a command path in entries: the root command is `slopvac`."""
    return " ".join(path) or "slopvac"


def _clap_metadata(root: Path, clap_json: Path | None) -> dict:
    """The clap tree and hook kinds: from a captured file, else the example producer."""
    if clap_json:
        text = clap_json.read_text(encoding="utf-8")
    else:
        cmd = ["cargo", "run", "-q", "-p", "slopvac", "--example", "cli-inventory"]
        done = subprocess.run(
            cmd, cwd=root, capture_output=True, text=True, check=False, timeout=900
        )
        if done.returncode != 0:
            _fail(
                f"the cli-inventory example exited {done.returncode}: {done.stderr[-400:]}"
            )
        text = done.stdout
    return json.loads(text)


def _quoted(source: str, start: str) -> list[str]:
    """Quoted `".suffix"` literals of the table that begins at `start`."""
    begin = source.index(start)
    table = source[begin : source.index("];", begin)]
    return re.findall(r'\(\s*"(\.[a-z0-9.]+)"', table)


def _count_codes(root: Path) -> int:
    codes: set[str] = set()
    lock = (root / "docs/reference/error-codes.lock").read_text(encoding="utf-8")
    for line in lock.splitlines():
        if line.strip() and not line.startswith("#"):
            codes.add(line.split()[0])
    codes_json = root / "docs/reference/plugin-protocol-codes.json"
    codes |= _walk_codes(json.loads(codes_json.read_text(encoding="utf-8")))
    return len(codes)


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


def _sdk_languages(root: Path) -> list[str]:
    """SDK languages: one per `packages/slopvac-plugin*` directory, by its manifest."""
    manifests = {
        "pyproject.toml": "python",
        "package.json": "typescript",
        "Cargo.toml": "rust",
    }
    found: set[str] = set()
    for pkg in sorted((root / "packages").glob("slopvac-plugin*")):
        for manifest, lang in manifests.items():
            if (pkg / manifest).is_file():
                found.add(lang)
    return sorted(found)


def build_inventory(
    binary: Path, root: Path = ROOT, clap_json: Path | None = None
) -> tuple[list[dict], int]:
    """Every inventory item and the count of message codes (never itemised)."""
    items: list[dict] = []
    clap = _clap_metadata(root, clap_json)
    for cmd in clap["commands"]:
        path = cmd["path"]
        if "help" in path:  # clap's generated `help` subcommands are not CLI behaviour
            continue
        name = _path_name(path)
        items.append(_item("command", name, f"cmd:{name}", hidden=cmd["hidden"]))
        items.append(_item("inventory", name, f"inventory:{name}"))
        for opt in cmd["options"]:
            long = opt["long"]
            # Clap's generated `--help` belongs to the inventory entry, and so does a
            # generated `--version` below the root. A real option named `--version` stays.
            # A global option is declared once, on the command that defines it.
            builtin = opt.get("builtin", False)
            if (builtin and (long == "--help" or path)) or (
                opt.get("global") and path
            ):
                continue
            short = opt.get("short")
            items.append(
                _item(
                    "option",
                    f"{name} {long}",
                    f"opt:{name} {long}",
                    hidden=opt["hidden"],
                    aliases=[f"opt:{name} {short}"] if short else [],
                )
            )
            if long == "--format":
                for value in opt["values"]:
                    items.append(
                        _item("format", f"{name} {value}", f"fmt:{name} {value}")
                    )
    # Invocations handled before clap parses, so the tree cannot list them.
    for name in clap["pre_clap"]:
        items.append(_item("pre-clap", name, f"pre:{name}"))
    for kind in clap["hook_kinds"]:
        items.append(_item("hook-kind", kind, f"hook:{kind}"))

    catalogue = json.loads(_run(binary, "rules", "--format", "json"))
    categories: set[str] = set()
    for rule in sorted(catalogue["rules"], key=lambda r: r["id"]):
        categories.add(rule["category"])
        items.append(_item("rule", rule["id"], None, category=rule["category"]))
    for category in sorted(categories):
        for case in ("positive", "control"):
            items.append(
                _item(
                    "rule-category", f"{category} {case}", f"rule-cat:{category} {case}"
                )
            )
    items.append(_item("catalogue", "rules", "catalogue:rules"))

    for line in _run(binary, "setup", "--list").splitlines():
        if line.strip():
            name = line.split()[0]
            items.append(_item("harness", name, f"harness:{name}"))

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
    # `.toml` is matched by a code branch, not a table row.
    kind_rs = (root / "crates/slopvac-engine/src/discover/kind.rs").read_text(
        encoding="utf-8"
    )
    for suffix in re.findall(r'ends_with\("(\.[a-z0-9.]+)"\)', kind_rs):
        suffixes.setdefault(suffix, "source")
    for suffix, tag in sorted(suffixes.items()):
        items.append(_item("suffix", suffix, f"suffix:{suffix}", registry=tag))

    schema_path = root / "schemas/v3/plugin-protocol.schema.json"
    schema = json.loads(schema_path.read_text(encoding="utf-8"))
    for fmt in schema["$defs"]["BinaryFormat"]["enum"]:
        items.append(_item("binary-format", fmt, f"binfmt:{fmt}"))
    for lang in _sdk_languages(root):
        items.append(_item("sdk", lang, f"sdk:{lang}"))

    present = {item["kind"] for item in items}
    for kind in REQUIRED_KINDS:
        if kind not in present:
            _fail(f"the inventory has no {kind} items; a producer or registry changed")
    return items, _count_codes(root)


def parse_entry(entry: str) -> tuple[str | None, str | None]:
    """The canonical form of one `covers:` entry, or a reason it is malformed."""
    typed = _TYPE.match(entry)
    if not typed:
        return None, "no type prefix"
    if typed.group(1) not in GRAMMAR:
        return None, f"unknown entry type `{typed.group(1)}`"
    if not GRAMMAR[typed.group(1)].fullmatch(entry):
        return None, f"malformed `{typed.group(1)}` entry"
    return entry, None


def parse_cards(path: Path) -> list[dict]:
    """The cards of one file: id and the raw entries of every `covers:` line."""
    cards: dict[str, dict] = {}
    heading = "?"
    for line in path.read_text(encoding="utf-8").splitlines():
        found = _CARD_HEADING.match(line)
        if found:
            heading = found.group(1)
        if not line.startswith("covers:"):
            continue
        card = cards.setdefault(
            heading, {"id": heading, "file": path.name, "entries": []}
        )
        card["entries"] += [
            e.strip() for e in line[len("covers:") :].split(";") if e.strip()
        ]
    return list(cards.values())


def compute(inventory: list[dict], cards: list[dict], message_codes: int = 0) -> dict:
    """The coverage report."""
    valid = {item["entry"] for item in inventory if item["entry"]}
    # An exercised short spelling earns the credit of its option.
    alias = {a: item["entry"] for item in inventory for a in item.get("aliases", [])}
    valid |= alias.keys()
    credit: dict[str, list[str]] = {}
    rejected: list[dict] = []
    for card in cards:
        for entry in card["entries"]:
            canonical, why = parse_entry(entry)
            if canonical is None:
                rejected.append(
                    {
                        "card": card["id"],
                        "file": card["file"],
                        "entry": entry,
                        "reason": why,
                    }
                )
            elif canonical not in valid:
                rejected.append(
                    {
                        "card": card["id"],
                        "file": card["file"],
                        "entry": entry,
                        "reason": "not in the inventory",
                    }
                )
            else:
                canonical = alias.get(canonical, canonical)
                if card["id"] not in credit.setdefault(canonical, []):
                    credit[canonical].append(card["id"])

    catalogue_cards = credit.get("catalogue:rules", [])
    evidence: dict[str, dict] = {}
    for item in inventory:
        if item["kind"] == "rule":
            evidence.setdefault(item["category"], {"rules": 0})["rules"] += 1
    for category, entry in evidence.items():
        entry["positive"] = credit.get(f"rule-cat:{category} positive", [])
        entry["control"] = credit.get(f"rule-cat:{category} control", [])
        entry["missing"] = [
            *(case for case in ("positive", "control") if not entry[case]),
            *([] if catalogue_cards else ["catalogue:rules"]),
        ]
        entry["credited"] = not entry["missing"]

    kinds: dict[str, dict] = {}
    for item in inventory:
        if item["kind"] in {"inventory"}:
            continue
        if item["kind"] == "rule":
            covered = evidence[item["category"]]["credited"]
        else:
            covered = item["entry"] in credit
        entry = kinds.setdefault(
            item["kind"], {"total": 0, "covered": 0, "uncovered": []}
        )
        entry["total"] += 1
        if covered:
            entry["covered"] += 1
        else:
            entry["uncovered"].append(item["name"])
    for kind in WAVE_2_KINDS:
        kinds.setdefault(kind, {"total": 0, "covered": 0, "uncovered": []})
    for kind, entry in kinds.items():
        entry["share"] = (
            round(entry["covered"] / entry["total"], 4) if entry["total"] else None
        )
        entry["wave"] = "wave-2" if kind in WAVE_2_KINDS else "wave-1"

    inventory_only = sorted(
        item["name"]
        for item in inventory
        if item["kind"] == "inventory"
        and item["entry"] in credit
        and f"cmd:{item['name']}" not in credit
    )
    return {
        "schema_version": 2,
        "cards": len(cards),
        "kinds": dict(sorted(kinds.items())),
        "rule_evidence": dict(sorted(evidence.items())),
        "inventory_only": inventory_only,
        "rejected_entries": rejected,
        "message_codes": {"count": message_codes, "reported_as_gaps": False},
    }


def render_markdown(report: dict) -> str:
    """A short summary of a report."""
    lines = [
        "# Walk-through coverage",
        "",
        f"Cards read: {report['cards']}. Rejected entries: {len(report['rejected_entries'])}. "
        f"Message codes (counted, not gaps): {report['message_codes']['count']}.",
        "",
        "| Kind | Covered | Total | Share | Uncovered | Wave |",
        "| --- | --- | --- | --- | --- | --- |",
    ]
    for kind, entry in report["kinds"].items():
        share = "n/a" if entry["share"] is None else f"{entry['share'] * 100:.0f}%"
        lines.append(
            f"| {kind} | {entry['covered']} | {entry['total']} | {share} "
            f"| {len(entry['uncovered'])} | {entry['wave']} |"
        )
    incomplete = {c: e for c, e in report["rule_evidence"].items() if e["missing"]}
    if incomplete:
        lines += ["", "## Rule categories without full evidence", ""]
        lines += [
            f"- `{category}` ({e['rules']} rules): missing {', '.join(e['missing'])}"
            for category, e in incomplete.items()
        ]
    if report["inventory_only"]:
        lines += ["", "## Commands listed but never dispatched", ""]
        lines += [f"- `{name}`" for name in report["inventory_only"]]
    if report["rejected_entries"]:
        lines += ["", "## Rejected entries", ""]
        lines += [
            f"- `{r['entry']}` ({r['card']}, {r['file']}): {r['reason']}"
            for r in report["rejected_entries"]
        ]
    return "\n".join(lines) + "\n"


def main(argv: list[str] | None = None) -> int:
    """Run the check. Exit 1: rejected entries, or an uncovered item under `--strict`."""
    parser = argparse.ArgumentParser(description=(__doc__ or "").splitlines()[0])
    parser.add_argument("cards", nargs="*", type=Path, help="card Markdown files")
    parser.add_argument(
        "--cards-dir", type=Path, help="read every cards-*.md file in this directory"
    )
    parser.add_argument("--binary", type=Path, help="built slopvac binary")
    parser.add_argument(
        "--clap-json",
        type=Path,
        help="captured cli-inventory output; else run the example",
    )
    parser.add_argument("--inventory", type=Path, help="read a JSON inventory instead")
    parser.add_argument(
        "--dump-inventory", type=Path, help="write the built inventory here"
    )
    parser.add_argument(
        "--strict",
        choices=("wave-1", "wave-2"),
        help="exit 1 when any inventory item of this wave is uncovered",
    )
    parser.add_argument("--root", type=Path, default=ROOT)
    parser.add_argument("--json", action="store_true", help="print the report as JSON")
    parser.add_argument("--markdown", type=Path, help="write the Markdown summary here")
    args = parser.parse_args(argv)
    files = list(args.cards)
    if args.cards_dir:
        if not args.cards_dir.is_dir():
            parser.error(f"--cards-dir {args.cards_dir} is not a directory")
        files += sorted(args.cards_dir.glob("cards-*.md"))
    if not files:
        parser.error("give card files or --cards-dir with at least one cards-*.md")
    message_codes = 0
    if args.inventory:
        loaded = json.loads(args.inventory.read_text(encoding="utf-8"))
        inventory, message_codes = loaded["items"], loaded.get("message_codes", 0)
    elif args.binary:
        inventory, message_codes = build_inventory(args.binary, args.root, args.clap_json)
    else:
        parser.error("give --binary or --inventory")
    if args.dump_inventory:
        dump = {"items": inventory, "message_codes": message_codes}
        args.dump_inventory.write_text(
            json.dumps(dump, indent=2) + "\n", encoding="utf-8"
        )
    cards = [card for path in files for card in parse_cards(path)]
    report = compute(inventory, cards, message_codes)
    if args.markdown:
        args.markdown.write_text(render_markdown(report), encoding="utf-8")
    if args.json:
        print(json.dumps(report, indent=2))
    else:
        print(render_markdown(report), end="")
    if args.strict:
        gaps = sum(
            len(e["uncovered"])
            for e in report["kinds"].values()
            if e["wave"] == args.strict
        )
        if gaps:
            print(f"error: {gaps} {args.strict} items uncovered", file=sys.stderr)
            return 1
    return 1 if report["rejected_entries"] else 0


if __name__ == "__main__":
    sys.exit(main())
