"""The walk-through coverage check, driven through `--binary` with captured producer output."""

from __future__ import annotations

import importlib.util
import json
import re
import subprocess
import sys
from pathlib import Path

import pytest

ROOT = Path(__file__).resolve().parents[1]
SCRIPT = ROOT / "scripts" / "release" / "walkthrough_coverage.py"
DOC = ROOT / "docs" / "release" / "walkthrough-cards.md"

# Shaped like `cargo run -p slopvac --example cli-inventory`: hidden commands, global
# `--color`, the built-in `--help`, and the hook kinds from `HookKind::ALL`.
CLAP = {
    "commands": [
        {
            "path": [],
            "hidden": False,
            "options": [
                {
                    "long": "--help",
                    "short": "-h",
                    "hidden": False,
                    "global": False,
                    "builtin": True,
                    "values": [],
                },
                {
                    "long": "--version",
                    "short": "-V",
                    "hidden": False,
                    "global": False,
                    "builtin": True,
                    "values": [],
                },
                {
                    "long": "--color",
                    "short": None,
                    "hidden": False,
                    "global": True,
                    "values": ["auto"],
                },
            ],
        },
        {
            "path": ["doctor"],
            "hidden": False,
            "options": [
                {
                    "long": "--format",
                    "short": None,
                    "hidden": False,
                    "global": False,
                    "values": ["text", "json"],
                },
                {
                    "long": "--color",
                    "short": None,
                    "hidden": False,
                    "global": True,
                    "values": ["auto"],
                },
            ],
        },
        {
            "path": ["rules"],
            "hidden": False,
            "options": [
                {
                    "long": "--format",
                    "short": None,
                    "hidden": False,
                    "global": False,
                    "values": ["text", "json"],
                },
            ],
        },
        {"path": ["cli-reference"], "hidden": True, "options": []},
        {
            "path": ["plugins", "add"],
            "hidden": False,
            "options": [
                {
                    "long": "--version",
                    "short": None,
                    "hidden": False,
                    "global": False,
                    "builtin": False,
                    "values": [],
                },
            ],
        },
        {"path": ["help"], "hidden": False, "options": []},
    ],
    "pre_clap": ["version-json"],
    "hook_kinds": ["tagger", "binary-extractor"],
}

RULES = {
    "rules": [
        {"id": "core:alpha.one", "category": "alpha"},
        {"id": "core:alpha.two", "category": "alpha"},
        {"id": "core:beta.one", "category": "beta"},
    ]
}

FAKE_BINARY = f"""#!/usr/bin/env python3
import sys
args = sys.argv[1:]
if args == ["rules", "--format", "json"]:
    print({json.dumps(RULES)!r})
elif args == ["setup", "--list"]:
    print("codex    ./AGENTS.md")
    print("kiro     ./.kiro/AGENTS.md")
else:
    sys.exit(3)
"""

REGISTRIES = {
    "crates/slopvac-fs/src/walk.rs": 'const PROSE: &[(&str, K)] = &[\n    (".md", K::M),\n];\n',
    "crates/slopvac-engine/src/discover/kind.rs": (
        'const SOURCE_EXTENSIONS: &[(&str, L)] = &[\n    (".py", L::P),\n];\n'
        'fn comment() { if lower.ends_with(".toml") { return 1; } }\n'
    ),
    "crates/slopvac-extract/src/detect.rs": 'const SUFFIXES: &[(&str, N)] = &[\n    (".docx", N::D),\n];\n',
}
SCHEMA = {"$defs": {"BinaryFormat": {"enum": ["docx", "pptx"]}}}


@pytest.fixture
def world(tmp_path: Path) -> dict:
    root = tmp_path / "root"
    for rel, text in REGISTRIES.items():
        (root / rel).parent.mkdir(parents=True, exist_ok=True)
        (root / rel).write_text(text, encoding="utf-8")
    (root / "schemas/v3").mkdir(parents=True)
    (root / "schemas/v3/plugin-protocol.schema.json").write_text(json.dumps(SCHEMA))
    (root / "docs/reference").mkdir(parents=True)
    (root / "docs/reference/error-codes.lock").write_text("# lock\ncode-a x\ncode-b y\n")
    (root / "docs/reference/plugin-protocol-codes.json").write_text(
        json.dumps({"c": [{"code": "code-c"}]})
    )
    (root / "packages/slopvac-plugin").mkdir(parents=True)
    (root / "packages/slopvac-plugin/pyproject.toml").write_text("")
    binary = tmp_path / "slopvac"
    binary.write_text(FAKE_BINARY, encoding="utf-8")
    binary.chmod(0o755)
    clap = tmp_path / "clap.json"
    clap.write_text(json.dumps(CLAP), encoding="utf-8")
    return {"root": root, "binary": binary, "clap": clap, "tmp": tmp_path}


def run(world: dict, cards: str, *extra: str, expect: int | None = None) -> dict:
    card_file = world["tmp"] / "cards-a.md"
    card_file.write_text(cards, encoding="utf-8")
    done = subprocess.run(
        [
            sys.executable,
            str(SCRIPT),
            str(card_file),
            "--binary",
            str(world["binary"]),
            "--clap-json",
            str(world["clap"]),
            "--root",
            str(world["root"]),
            "--json",
            *extra,
        ],
        capture_output=True,
        text=True,
        check=False,
    )
    assert done.returncode == (expect if expect is not None else done.returncode), (
        done.stderr
    )
    assert done.returncode in (0, 1), done.stderr
    return json.loads(done.stdout)


def card(*lines: str) -> str:
    return "**S1.01 — One**\n" + "\n".join(lines) + "\n"


def test_a_format_on_one_command_does_not_credit_the_same_flag_elsewhere(
    world: dict,
) -> None:
    report = run(world, card("covers: cmd:doctor; opt:doctor --format; fmt:doctor json"))
    kinds = report["kinds"]
    assert "doctor --format" not in kinds["option"]["uncovered"]
    assert "rules --format" in kinds["option"]["uncovered"]
    assert "rules json" in kinds["format"]["uncovered"]
    assert "doctor json" not in kinds["format"]["uncovered"]
    assert "rules" in kinds["command"]["uncovered"]


def test_prose_words_and_unknown_or_malformed_entries_are_rejected(world: dict) -> None:
    text = card(
        "covers: lint,--format,json,md,core:alpha.one",
        "covers: opt:doctor --nonesuch; fmt:rules sarif; cmd:nonesuch; suffix:md; "
        "hook:telepathy; rule-cat:alpha maybe; opt:rules --format --extra; cmd:doctor",
    )
    report = run(world, text, expect=1)
    reasons = {r["entry"]: r["reason"] for r in report["rejected_entries"]}
    assert reasons["opt:doctor --nonesuch"] == "not in the inventory"
    assert reasons["fmt:rules sarif"] == "not in the inventory"
    assert reasons["cmd:nonesuch"] == "not in the inventory"
    assert reasons["hook:telepathy"] == "not in the inventory"
    assert reasons["suffix:md"] == "malformed `suffix` entry"
    assert reasons["rule-cat:alpha maybe"] == "malformed `rule-cat` entry"
    assert reasons["opt:rules --format --extra"] == "malformed `opt` entry"
    assert reasons["lint,--format,json,md,core:alpha.one"] == "no type prefix"
    # An accepted entry on the same card still earns credit.
    assert "doctor" not in report["kinds"]["command"]["uncovered"]


def test_unknown_entries_keep_their_own_card_and_file(world: dict) -> None:
    text = (
        "**S1.01 — One**\ncovers: cmd:nonesuch\n"
        "**S1.02 — Two**\ncovers: hook:telepathy\n"
    )
    report = run(world, text, expect=1)
    assert report["rejected_entries"] == [
        {
            "card": "S1.01",
            "file": "cards-a.md",
            "entry": "cmd:nonesuch",
            "reason": "not in the inventory",
        },
        {
            "card": "S1.02",
            "file": "cards-a.md",
            "entry": "hook:telepathy",
            "reason": "not in the inventory",
        },
    ]


def test_a_global_option_belongs_to_the_root_command_only(world: dict) -> None:
    report = run(world, card("covers: opt:doctor --color; opt:slopvac --color"), expect=1)
    assert [r["entry"] for r in report["rejected_entries"]] == ["opt:doctor --color"]
    assert "slopvac --color" not in report["kinds"]["option"]["uncovered"]


def test_a_hidden_command_is_inventoried_and_inventory_credit_is_not_dispatch(
    world: dict,
) -> None:
    report = run(
        world, card("covers: inventory:cli-reference; inventory:doctor; cmd:doctor")
    )
    assert "cli-reference" in report["kinds"]["command"]["uncovered"]
    assert report["inventory_only"] == ["cli-reference"]
    assert "help" not in report["kinds"]["command"]["uncovered"]
    assert "slopvac --help" not in report["kinds"]["option"]["uncovered"]


def test_suffixes_include_toml_and_bare_names_stay_gaps(world: dict) -> None:
    report = run(world, card("covers: suffix:.md"))
    suffixes = report["kinds"]["suffix"]
    assert sorted(suffixes["uncovered"]) == [".docx", ".py", ".toml"]
    assert suffixes["covered"] == 1


def test_hook_kinds_come_from_the_producer_and_are_wave_2(world: dict) -> None:
    report = run(world, card("covers: hook:tagger"))
    hooks = report["kinds"]["hook-kind"]
    assert hooks["total"] == 2
    assert hooks["uncovered"] == ["binary-extractor"]
    assert hooks["wave"] == "wave-2"
    assert report["kinds"]["sdk"]["uncovered"] == ["python"]
    assert report["kinds"]["command"]["wave"] == "wave-1"


def test_an_empty_producer_output_stops_the_run(world: dict) -> None:
    world["clap"].write_text(json.dumps({**CLAP, "hook_kinds": []}), encoding="utf-8")
    done = subprocess.run(
        [
            sys.executable,
            str(SCRIPT),
            str(world["tmp"] / "x.md"),
            "--binary",
            str(world["binary"]),
            "--clap-json",
            str(world["clap"]),
            "--root",
            str(world["root"]),
        ],
        capture_output=True,
        text=True,
        check=False,
    )
    assert done.returncode == 2
    assert "no hook-kind items" in done.stderr


def test_a_rule_id_alone_is_rejected_and_earns_no_credit(world: dict) -> None:
    report = run(world, card("covers: core:alpha.one"), expect=1)
    assert [r["entry"] for r in report["rejected_entries"]] == ["core:alpha.one"]
    assert report["kinds"]["rule"]["covered"] == 0
    assert report["rule_evidence"]["alpha"]["missing"] == [
        "positive",
        "control",
        "catalogue:rules",
    ]


def test_a_category_without_a_control_case_is_not_credited(world: dict) -> None:
    report = run(
        world,
        card(
            "covers: rule-cat:alpha positive; rule-cat:beta positive; rule-cat:beta control; "
            "catalogue:rules"
        ),
    )
    evidence = report["rule_evidence"]
    assert evidence["alpha"]["missing"] == ["control"]
    assert evidence["alpha"]["credited"] is False
    assert evidence["beta"]["credited"] is True
    assert report["kinds"]["rule"]["uncovered"] == ["core:alpha.one", "core:alpha.two"]
    assert report["kinds"]["rule"]["covered"] == 1


def test_both_cases_without_catalogue_reconciliation_earn_nothing(world: dict) -> None:
    report = run(world, card("covers: rule-cat:alpha positive; rule-cat:alpha control"))
    assert report["rule_evidence"]["alpha"]["missing"] == ["catalogue:rules"]
    assert report["kinds"]["rule"]["covered"] == 0


def test_both_cases_and_reconciliation_credit_every_rule_of_the_category(
    world: dict,
) -> None:
    report = run(
        world,
        card("covers: rule-cat:alpha positive; rule-cat:alpha control; catalogue:rules"),
    )
    assert report["rule_evidence"]["alpha"]["credited"] is True
    assert report["kinds"]["rule"]["uncovered"] == ["core:beta.one"]


def test_message_codes_are_counted_and_never_listed_as_gaps(world: dict) -> None:
    report = run(world, card("covers: cmd:doctor"))
    assert report["message_codes"]["count"] == 3
    assert "message-code" not in report["kinds"]


def test_cards_dir_reads_only_card_files(world: dict) -> None:
    cards = world["tmp"] / "shared"
    cards.mkdir()
    (cards / "cards-x.md").write_text(card("covers: cmd:doctor"), encoding="utf-8")
    (cards / "coverage-wave1.md").write_text("covers: nonsense\n", encoding="utf-8")
    done = subprocess.run(
        [
            sys.executable,
            str(SCRIPT),
            "--cards-dir",
            str(cards),
            "--binary",
            str(world["binary"]),
            "--clap-json",
            str(world["clap"]),
            "--root",
            str(world["root"]),
            "--json",
        ],
        capture_output=True,
        text=True,
        check=False,
    )
    report = json.loads(done.stdout)
    assert done.returncode == 0, done.stderr
    assert report["cards"] == 1


def test_documented_examples_cover_every_entry_type_and_parse() -> None:
    spec = importlib.util.spec_from_file_location("walkthrough_coverage", SCRIPT)
    assert spec and spec.loader
    wc = importlib.util.module_from_spec(spec)
    spec.loader.exec_module(wc)

    text = DOC.read_text(encoding="utf-8")
    block = re.search(r"```text\n(.*?)```", text, re.DOTALL)
    assert block
    entries = [
        e.strip()
        for line in block.group(1).splitlines()
        for e in line.removeprefix("covers:").split(";")
    ]
    assert {e.split(":")[0] for e in entries} == set(wc.GRAMMAR)
    assert [e for e in entries if wc.parse_entry(e)[0] is None] == []


def test_a_real_version_option_and_exercised_aliases_are_accepted(world: dict) -> None:
    report = run(
        world,
        card(
            "covers: opt:plugins add --version; opt:slopvac -V; pre:version-json; "
            "opt:doctor -V"
        ),
        expect=1,
    )
    assert [r["entry"] for r in report["rejected_entries"]] == ["opt:doctor -V"]
    options = report["kinds"]["option"]["uncovered"]
    assert "plugins add --version" not in options
    assert "slopvac --version" not in options
    assert "slopvac --help" not in options
    assert "version-json" not in report["kinds"]["pre-clap"]["uncovered"]


def _every_entry(world: dict) -> list[str]:
    dump = world["tmp"] / "inventory.json"
    run(world, card("covers: cmd:doctor"), "--dump-inventory", str(dump))
    items = json.loads(dump.read_text(encoding="utf-8"))["items"]
    return [i["entry"] for i in items if i["entry"] and i["kind"] != "inventory"]


def test_strict_fails_on_incomplete_cards_and_report_only_does_not(world: dict) -> None:
    incomplete = card("covers: cmd:doctor")
    report_only = run(world, incomplete)
    assert report_only["kinds"]["command"]["uncovered"]
    run(world, incomplete, "--strict", "wave-1", expect=1)
    run(world, incomplete, "--strict", "wave-2", expect=1)


def test_strict_passes_when_the_selected_wave_is_fully_covered(world: dict) -> None:
    wave_1 = [
        e for e in _every_entry(world) if not e.startswith(("hook:", "sdk:"))
    ]
    cards = card("covers: " + "; ".join(wave_1))
    run(world, cards, "--strict", "wave-1", expect=0)
    run(world, cards, "--strict", "wave-2", expect=1)
    run(world, cards, expect=0)
