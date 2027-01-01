"""The 2.x to v3 rule converter: every shipped rule converts and validates."""

from __future__ import annotations

import dataclasses
import importlib.util
import json
import shutil
import subprocess
import sys
from pathlib import Path
from typing import Any

import pcre2
import pytest
from jsonschema import Draft202012Validator
from referencing import Registry, Resource

ROOT = Path(__file__).resolve().parents[2]
SCHEMA_DIR = ROOT / "schemas" / "v3"


def _load_converter():
    path = ROOT / "scripts" / "contract" / "convert_rules_v2_to_v3.py"
    spec = importlib.util.spec_from_file_location("convert_rules_v2_to_v3", path)
    assert spec is not None and spec.loader is not None
    module = importlib.util.module_from_spec(spec)
    sys.modules[spec.name] = module  # the converter defines an exception class
    spec.loader.exec_module(module)
    return module


convert = _load_converter()


def _validator(fragment: str = "") -> Draft202012Validator:
    schemas = [
        json.loads(p.read_text(encoding="utf-8"))
        for p in sorted(SCHEMA_DIR.glob("*.schema.json"))
    ]
    registry = Registry().with_resources(
        [(s["$id"], Resource.from_contents(s)) for s in schemas]
    )
    root = next(s for s in schemas if s["$id"].endswith("/category.schema.json"))
    if fragment:
        rule = next(s for s in schemas if s["$id"].endswith("/rule.schema.json"))
        root = {"$ref": f"{rule['$id']}#/$defs/{fragment}"}
    return Draft202012Validator(root, registry=registry)


SOURCES = convert.load_categories(convert.DEFAULT_RULES_DIR)
PAIRS = [(c, r) for c in SOURCES for r in c["rules"]]


def _case(category: dict, rule: dict):
    return pytest.param(category, rule, id=f"{category['id']}.{rule['id']}")


RULE_PARAMS = [_case(c, r) for c, r in PAIRS]


def _errors(validator: Draft202012Validator, instance: Any) -> list[str]:
    return [
        f"{'/'.join(map(str, e.absolute_path))}: {e.message[:120]}"
        for e in validator.iter_errors(instance)
    ]


def _patterns(rule: dict) -> list[str]:
    match = rule["match"]
    return [p for p in [match.get("pattern"), *match.get("substitutions", {})] if p]


def test_ruleset_has_categories() -> None:
    assert len(SOURCES) >= 20


@pytest.mark.parametrize(("category", "rule"), RULE_PARAMS)
def test_converted_rule_validates(category: dict, rule: dict) -> None:
    converted = convert.convert_rule(rule)
    assert _errors(_validator("Rule"), converted) == []


@pytest.mark.parametrize("category", SOURCES, ids=lambda c: c["id"])
def test_converted_category_envelope_validates(category: dict) -> None:
    converted = convert.convert_category({**category, "rules": []})
    assert _errors(_validator(), converted) == []


def test_every_rule_converts_without_tiers() -> None:
    converted = [convert.convert_rule(rule) for _, rule in PAIRS]
    assert len(converted) == len(PAIRS)
    assert all("tiers" not in r for r in converted)


@pytest.mark.parametrize(("category", "rule"), RULE_PARAMS)
def test_converted_patterns_compile_with_pcre2(category: dict, rule: dict) -> None:
    converted = convert.convert_rule(rule)
    for pattern in _patterns(converted):
        pcre2.compile(pattern)


@pytest.mark.parametrize(
    ("source", "found"),
    [
        (r"(?<=\u2014\s)x", [r"\u2014"]),
        (r"[\U0001F300-\U0001FAFF]", [r"\U0001F300", r"\U0001FAFF"]),
        (r"\\u2014", []),  # an escaped backslash then a literal u
        (r"\x{2014}", []),  # PCRE2-native, allowed
        (r"x\u00e9", [r"\u00e9"]),
    ],
)
def test_unicode_escapes_are_found(source: str, found: list[str]) -> None:
    assert convert.unicode_escapes(source) == found


@pytest.mark.parametrize("escape", [r"\u2014", r"\U0001F680"])
def test_unicode_escape_fails_with_the_rule_id(escape: str) -> None:
    rule = {
        "id": "esc-rule",
        "name": "n",
        "kind": "pattern",
        "message": "m",
        "pattern": f"a{escape}b",
        "provenance": {"source": "s"},
    }
    with pytest.raises(convert.ConversionError, match="esc-rule"):
        convert.convert_rule(rule)


@pytest.mark.parametrize(
    ("source", "found"),
    [
        (r"(?<=\bthat\s+)will", [r"(?<=\bthat\s+)"]),
        (r"(?<!\w*)x", [r"(?<!\w*)"]),
        (r"(?<=a{2,})x", [r"(?<=a{2,})"]),
        (
            r"(?<=\b(?:which|where)(?:\s+\w+){0,2}\s+)x",
            [r"(?<=\b(?:which|where)(?:\s+\w+){0,2}\s+)"],
        ),
        (r"(?<![\w*+])x", []),  # quantifier characters in a class are literals
        (r"(?<=a\+)x", []),
        (r"(?<=a{1,8})x", []),
        (r"\w+(?<=a)b*", []),  # only a quantifier inside a lookbehind counts
    ],
)
def test_unbounded_lookbehinds_are_found(source: str, found: list[str]) -> None:
    assert convert.unbounded_lookbehinds(source) == found


def test_unbounded_lookbehind_fails_with_the_rule_id() -> None:
    rule = {
        "id": "bad-one",
        "name": "n",
        "kind": "pattern",
        "message": "m",
        "pattern": r"(?<=a+)b",
        "provenance": {"source": "s"},
    }
    with pytest.raises(convert.ConversionError, match="bad-one"):
        convert.convert_rule(rule)


def test_allowed_words_placeholder_is_declared_for_title_case_only() -> None:
    base = {
        "name": "n",
        "kind": "pattern",
        "message": "m",
        "pattern": "(?!ALLOWED_WORDS)x",
        "provenance": {"source": "s"},
    }
    title = convert.convert_rule({**base, "id": "title-case-heading"})
    other = convert.convert_rule({**base, "id": "something-else"})
    assert title["match"]["placeholders"] == {"ALLOWED_WORDS": "allowed-words"}
    assert "placeholders" not in other["match"]


def test_shipped_title_case_heading_declares_the_placeholder() -> None:
    rule = next(r for _, r in PAIRS if r["id"] == "title-case-heading")
    converted = convert.convert_rule(rule)
    assert converted["match"]["placeholders"] == {"ALLOWED_WORDS": "allowed-words"}


def test_judgement_is_forced_to_suggestion() -> None:
    rule = convert.convert_rule(
        {
            "id": "r",
            "name": "n",
            "kind": "judgement",
            "severity": "error",
            "message": "m",
            "judgement_question": "Is it so?",
            "tiers": {"strict": "enforced"},
            "provenance": {"source": "s"},
        }
    )
    assert rule["severity"] == "suggestion"
    assert rule["match"] == {"kind": "judgement", "question": "Is it so?"}


def test_rule_conversion_carries_allowlist_comparison_exceptions_and_drops_nulls() -> (
    None
):
    source = {
        "id": "long-metric",
        "name": "Shorten it",
        "kind": "metric",
        "severity": "error",
        "message": "too long",
        "scope": "sentence",
        "text_type": "procedural",
        "metric": "sentence_words",
        "threshold": 20,
        "comparison": "gte",
        "exceptions": ["quotation", "api-name"],
        "allowlist": ["Foo Bar", "baz"],
        "examples": [{"bad": "x", "good": None, "note": "n"}],
        "fix": "Split it.",
        "ai_signal": "weak",
        "ai_signal_source": "catalog",
        "tiers": {"strict": "enforced", "normal": "advisory", "relaxed": "excluded"},
        "provenance": {"source": "ASD", "ste_ref": "9:1.2", "url": None, "note": None},
    }
    want = {
        "id": "long-metric",
        "name": "Shorten it",
        "message": "too long",
        "severity": "error",
        "scope": "sentence",
        "text_type": "procedural",
        "match": {
            "kind": "metric",
            "metric": "sentence_words",
            "threshold": 20,
            "comparison": "gte",
        },
        "exceptions": [
            {"name": "quotation", "detector": "quotation"},
            {"name": "api-name"},
        ],
        "allowlist": ["Foo Bar", "baz"],
        "examples": [{"bad": "x", "note": "n"}],
        "fix": "Split it.",
        "ai_signal": "weak",
        "ai_signal_source": "catalog",
        "citation": {"source": "ASD", "ste_ref": "9:1.2"},
    }
    assert convert.convert_rule(source) == want


@pytest.mark.parametrize(
    ("name", "want"),
    [
        ("quotation", {"name": "quotation", "detector": "quotation"}),
        (
            "negated-antecedent",
            {"name": "negated-antecedent", "detector": "negated-antecedent"},
        ),
        ("proper-noun", {"name": "proper-noun", "detector": "proper-noun"}),
        ("requirement", {"name": "requirement"}),
        ("enforced-invariant", {"name": "enforced-invariant"}),
        ("code-span", {"name": "code-span"}),
    ],
)
def test_only_the_mechanical_exceptions_become_detectors(name: str, want: dict) -> None:
    rule = convert.convert_rule(
        {
            "id": "r",
            "name": "n",
            "kind": "pattern",
            "message": "m",
            "pattern": "x",
            "exceptions": [name],
            "tiers": {"strict": "enforced"},
            "provenance": {"source": "s"},
        }
    )
    assert rule["exceptions"] == [want]
    assert _errors(_validator("Rule"), rule) == []


def test_context_gate_is_carried_into_the_v3_rule_and_validates() -> None:
    rule = convert.convert_rule(
        {
            "id": "r",
            "name": "n",
            "kind": "pattern",
            "message": "m",
            "pattern": "x",
            "contexts": {"only": ["requirement"], "skip": None},
            "tiers": {"strict": "enforced"},
            "provenance": {"source": "s"},
        }
    )
    assert rule["contexts"] == {"only": ["requirement"]}
    assert _errors(_validator("Rule"), rule) == []


@pytest.mark.parametrize(
    "contexts",
    [{"only": []}, {"only": [], "skip": ["code-fence"]}, {"skip": []}],
)
def test_empty_context_lists_are_kept_and_validate(contexts: dict) -> None:
    rule = convert.convert_rule(
        {
            "id": "r",
            "name": "n",
            "kind": "pattern",
            "message": "m",
            "pattern": "x",
            "contexts": contexts,
            "tiers": {"strict": "enforced"},
            "provenance": {"source": "s"},
        }
    )
    assert rule["contexts"] == contexts
    assert _errors(_validator("Rule"), rule) == []


def test_lexical_options_move_into_match() -> None:
    rule = convert.convert_rule(
        {
            "id": "t",
            "name": "n",
            "kind": "tokens",
            "message": "m",
            "tokens": ["a", "b"],
            "ignore_case": False,
            "match_all_caps": True,
            "provenance": {"source": "s"},
        }
    )
    assert rule["match"] == {
        "kind": "tokens",
        "tokens": ["a", "b"],
        "ignore_case": False,
        "match_all_caps": True,
    }


def test_category_conversion_keeps_budgets_weight_and_genres() -> None:
    source = {
        "id": "cat-one",
        "title": "T",
        "description": "D",
        "weight": 0.8,
        "max_per_100_words": {"strict": 0.4, "normal": 0.8},
        "recommended_for": ["reference", "internal"],
        "rules": [],
    }
    assert convert.convert_category(source) == {
        "schema_version": 3,
        "id": "cat-one",
        "title": "T",
        "description": "D",
        "weight": 0.8,
        "max_per_100_words": {"strict": 0.4, "normal": 0.8},
        "recommended_for": ["reference", "internal"],
        "rules": [],
    }


@pytest.mark.parametrize("bad", ["../evil", "a/b", "Upper", "", "..", "x\\y"])
def test_category_id_is_validated_before_any_path_is_built(
    bad: str, tmp_path: Path, capsys: pytest.CaptureFixture[str]
) -> None:
    rules_dir = tmp_path / "rules"
    rules_dir.mkdir()
    (rules_dir / "x.yml").write_text(
        f"id: '{bad}'\ntitle: t\ndescription: d\nrules: []\n", encoding="utf-8"
    )
    out = tmp_path / "out"
    assert convert.main([str(out), "--rules-dir", str(rules_dir)]) == 1
    assert "invalid category id" in capsys.readouterr().err
    assert [p for p in tmp_path.rglob("*.json")] == []


def test_a_rules_dir_without_the_core_categories_converts(
    tmp_path: Path, capsys: pytest.CaptureFixture[str]
) -> None:
    rules_dir = tmp_path / "rules"
    rules_dir.mkdir()
    (rules_dir / "a.yml").write_text(
        "id: cat-one\ntitle: t\ndescription: d\nrules: []\n", encoding="utf-8"
    )
    out = tmp_path / "out"
    assert convert.main([str(out), "--rules-dir", str(rules_dir)]) == 0, (
        capsys.readouterr().err
    )
    assert sorted(p.name for p in out.iterdir()) == ["cat-one.json"]
    written = json.loads((out / "cat-one.json").read_text(encoding="utf-8"))
    assert (written["id"], written["rules"]) == ("cat-one", [])
    assert [c["id"] for c in convert.convert_dir(rules_dir)] == ["cat-one"]


def test_a_rules_dir_category_named_like_a_core_one_gets_no_added_rule(
    tmp_path: Path,
) -> None:
    rules_dir = tmp_path / "rules"
    rules_dir.mkdir()
    (rules_dir / "a.yml").write_text(
        "id: docs-discipline\ntitle: t\ndescription: d\nrules: []\n", encoding="utf-8"
    )
    (converted,) = convert.convert_dir(rules_dir)
    assert converted["rules"] == []


def test_an_invalid_category_after_a_valid_one_writes_nothing(
    tmp_path: Path, capsys: pytest.CaptureFixture[str]
) -> None:
    rules_dir = tmp_path / "rules"
    rules_dir.mkdir()
    (rules_dir / "a.yml").write_text(
        "id: good\ntitle: t\ndescription: d\nrules: []\n", encoding="utf-8"
    )
    (rules_dir / "b.yml").write_text(
        "id: Bad\ntitle: t\ndescription: d\nrules: []\n", encoding="utf-8"
    )
    out = tmp_path / "out"
    tiers = tmp_path / "tiers.json"
    assert (
        convert.main([str(out), "--rules-dir", str(rules_dir), "--tiers-out", str(tiers)])
        == 1
    )
    assert "error: Bad: invalid category id 'Bad'" in capsys.readouterr().err
    assert list(tmp_path.rglob("*.json")) == []


def test_tiers_are_extracted_for_the_profile_mapping() -> None:
    category = {
        "id": "c",
        "rules": [{"id": "r", "tiers": {"strict": "enforced", "normal": "advisory"}}],
    }
    assert convert.extract_tiers(category) == {
        "c.r": {"strict": "enforced", "normal": "advisory"}
    }


SHIPPED_CATEGORIES = ROOT / "crates" / "slopvac-plugin-loader" / "core" / "categories"


def _shipped_text() -> str:
    return "\n".join(
        p.read_text(encoding="utf-8") for p in sorted(SHIPPED_CATEGORIES.glob("*.json"))
    )


def test_no_shipped_category_names_a_removed_rule() -> None:
    shipped = {
        f"{category['id']}.{rule['id']}"
        for category in (
            json.loads(p.read_text(encoding="utf-8"))
            for p in SHIPPED_CATEGORIES.glob("*.json")
        )
        for rule in category["rules"]
    }
    assert sorted(shipped & convert.REMOVED_RULES) == []


def test_no_shipped_category_describes_a_removed_check() -> None:
    # Written out here, not read from the converter, so the test fails if the list is lost.
    described = [
        "separate mechanizable rules",
        "explains the consequence",
        "phrasal verbs, consistency",
    ]
    text = _shipped_text()
    assert [p for p in described if p in text] == []


def _generated_module():
    """scripts/generated.py, loaded as a module."""
    spec = importlib.util.spec_from_file_location("generated", ROOT / "scripts" / "generated.py")
    assert spec is not None and spec.loader is not None
    generated = importlib.util.module_from_spec(spec)
    sys.modules[spec.name] = generated  # a dataclass looks its module up
    spec.loader.exec_module(generated)
    return generated


def _core_categories_entry():
    """The core-categories entry of scripts/generated.py."""
    (entry,) = [e for e in _generated_module().ENTRIES if e.name == "core-categories"]
    return entry


def test_the_generated_entry_names_every_file_the_converter_reads() -> None:
    # `--changed` and the PR path class follow the inputs; a missing one skips the check.
    read = [
        convert.DEFAULT_RULES_DIR,
        convert.RULE_OVERRIDES_FILE,
        convert.ADDED_RULES_FILE,
        convert.REMOVED_RULES_FILE,
        ROOT / "scripts" / "contract" / "convert_rules_v2_to_v3.py",
    ]
    inputs = set(_core_categories_entry().inputs)
    assert [p for p in read if p.relative_to(ROOT).as_posix() not in inputs] == []


def test_the_generated_entry_deletes_a_category_file_the_converter_no_longer_writes(
    tmp_path: Path,
) -> None:
    # scripts/generated.py runs this command and then compares the directory with git, so
    # a stale file left in place would pass its drift check.
    entry = _core_categories_entry()
    (output,) = entry.outputs
    script = entry.command.index("scripts/contract/convert_rules_v2_to_v3.py")
    argv = [str(tmp_path) if arg == output else arg for arg in entry.command[script + 1 :]]
    (tmp_path / "obsolete-category.json").write_text("{}\n", encoding="utf-8")
    assert convert.main(argv) == 0
    assert sorted(p.name for p in tmp_path.iterdir()) == sorted(
        p.name for p in SHIPPED_CATEGORIES.glob("*.json")
    )


def test_the_generated_check_reports_an_obsolete_category_without_touching_the_checkout(
    tmp_path: Path, monkeypatch: pytest.MonkeyPatch, capsys: pytest.CaptureFixture[str]
) -> None:
    # The check run must not write the checkout: a concurrent save would be overwritten,
    # and an interrupted write would leave invalid JSON behind.
    if shutil.which("git") is None:
        pytest.skip("git is not installed")
    generated = _generated_module()
    entry = _core_categories_entry()
    (output,) = entry.outputs
    repo = tmp_path / "repo"
    shutil.copytree(SHIPPED_CATEGORIES, repo / output)
    (repo / output / "obsolete-category.json").write_text("{}\n", encoding="utf-8")
    git = ["git", "-C", str(repo), "-c", "user.name=t", "-c", "user.email=t@t"]
    subprocess.run([*git, "init", "-q"], check=True)
    subprocess.run([*git, "add", "."], check=True)
    subprocess.run([*git, "commit", "-q", "-m", "fixture"], check=True)
    before = {p: p.read_bytes() for p in (repo / output).iterdir()}
    # The converter of this checkout, run by this interpreter, on the fixture's category dir.
    script = entry.command.index("scripts/contract/convert_rules_v2_to_v3.py")
    command = (sys.executable, str(ROOT / entry.command[script]), *entry.command[script + 1 :])
    monkeypatch.setattr(generated, "ROOT", repo)
    monkeypatch.setattr(generated, "ENTRIES", (dataclasses.replace(entry, command=command),))

    assert generated.main(["--only", "core-categories"]) == 1
    assert {p: p.read_bytes() for p in (repo / output).iterdir()} == before
    assert "obsolete-category.json" in capsys.readouterr().out


@pytest.mark.parametrize("change", ["none", "edited", "missing"])
def test_the_converter_check_compares_names_and_bytes_and_writes_nothing(
    tmp_path: Path, change: str
) -> None:
    shutil.copytree(SHIPPED_CATEGORIES, tmp_path, dirs_exist_ok=True)
    first = sorted(tmp_path.glob("*.json"))[0]
    if change == "edited":
        first.write_bytes(first.read_bytes() + b" ")
    elif change == "missing":
        first.unlink()
    before = {p: p.read_bytes() for p in tmp_path.iterdir()}
    assert convert.main([str(tmp_path), "--prune", "--check"]) == (change != "none")
    assert {p: p.read_bytes() for p in tmp_path.iterdir()} == before


def test_shipped_core_categories_are_exactly_the_converter_output() -> None:
    converted = {c["id"]: c for c in convert.convert_dir(convert.DEFAULT_RULES_DIR)}
    shipped = {
        p.stem: json.loads(p.read_text(encoding="utf-8"))
        for p in SHIPPED_CATEGORIES.glob("*.json")
    }
    assert shipped == converted


@pytest.mark.parametrize("category_id", sorted(convert.CATEGORY_DESCRIPTION_OVERRIDES))
def test_a_custom_description_survives_conversion(category_id: str) -> None:
    category = {
        "id": category_id,
        "title": "T",
        "description": "A description the user wrote.",
        "rules": [],
    }
    assert convert.convert_category(category)["description"] == category["description"]


def test_a_sentence_that_names_a_removed_rule_is_dropped() -> None:
    removed = min(convert.REMOVED_RULES).replace(".", "/")
    note = f"The half overlaps {removed}, which is mechanical. What is unique here is the key word."
    assert convert.scrub_removed_rules(note) == "What is unique here is the key word."


def test_text_that_names_only_a_removed_rule_fails_conversion() -> None:
    removed = min(convert.REMOVED_RULES).split(".", 1)[1]
    with pytest.raises(convert.ConversionError):
        convert.scrub_removed_rules(f"See {removed}.")


def test_an_unrelated_custom_citation_with_the_same_words_survives() -> None:
    text = "Our product groups independent requirements into separate mechanizable rules."
    rule = {
        "id": "custom.rule",
        "citation": text,
        "note": text,
    }
    assert convert.scrub_removed_rules(text) == text
    assert convert._scrub_rule(rule) == rule


def test_the_exact_stale_sentence_is_still_dropped() -> None:
    (stale,) = convert.REMOVED_RULE_SENTENCES
    assert convert.scrub_removed_rules(f"Keep this. {stale}") == "Keep this."


def test_a_citation_note_override_whose_stale_text_does_not_match_fails_loudly(
    monkeypatch: pytest.MonkeyPatch,
) -> None:
    monkeypatch.setattr(
        convert,
        "CITATION_NOTE_OVERRIDES",
        {"cat.rule-a": ("the stale note", "the replacement")},
        raising=False,
    )
    category = {
        "id": "cat",
        "title": "T",
        "description": "D",
        "rules": [
            {
                "id": "rule-a",
                "name": "n",
                "kind": "pattern",
                "message": "m",
                "pattern": "a",
                "provenance": {"source": "s", "note": "a note that was edited"},
            }
        ],
    }
    with pytest.raises(convert.ConversionError, match="cat.rule-a"):
        convert.convert_category(category)
    category["rules"][0]["provenance"]["note"] = "the stale note"
    (rule,) = convert.convert_category(category)["rules"]
    assert rule["citation"]["note"] == "the replacement"


def test_a_citation_note_override_compares_the_raw_note_not_the_scrubbed_one(
    monkeypatch: pytest.MonkeyPatch,
) -> None:
    monkeypatch.setattr(
        convert,
        "CITATION_NOTE_OVERRIDES",
        {"cat.rule-a": ("the stale note.", "the replacement")},
        raising=False,
    )
    removed = min(convert.REMOVED_RULES).replace(".", "/")
    category = {
        "id": "cat",
        "title": "T",
        "description": "D",
        "rules": [
            {
                "id": "rule-a",
                "name": "n",
                "kind": "pattern",
                "message": "m",
                "pattern": "a",
                "provenance": {
                    "source": "s",
                    "note": f"the stale note. It also overlaps {removed}.",
                },
            }
        ],
    }
    with pytest.raises(convert.ConversionError, match="cat.rule-a"):
        convert.convert_category(category)


def _override_inputs() -> tuple[str, dict, dict]:
    """The category, raw 2.x rule and converted rule of the one 3.x override."""
    key = next(iter(convert.RULE_OVERRIDES))
    category_id, rule_id = key.rsplit(".", 1)
    category = next(
        c
        for c in convert.load_categories(convert.DEFAULT_RULES_DIR)
        if c["id"] == category_id
    )
    source = next(r for r in category["rules"] if r["id"] == rule_id)
    return category_id, source, convert.convert_rule(source)


def test_a_rule_override_applies_when_both_source_hashes_match() -> None:
    category_id, source, rule = _override_inputs()
    out = convert.apply_rule_override(category_id, source, rule)
    override = convert.RULE_OVERRIDES[f"{category_id}.{source['id']}"]
    assert out["match"]["pattern"] == override["pattern"]
    assert out["citation"]["note"] == override["note"]


@pytest.mark.parametrize(
    ("field", "message"),
    [("pattern", "2.x pattern"), ("note", "2.x note")],
)
def test_a_drifted_2x_source_rejects_the_override(field: str, message: str) -> None:
    """Each hash is checked alone: the other field still matches."""
    category_id, source, rule = _override_inputs()
    if field == "pattern":
        source = {**source, "pattern": str(source["pattern"]) + " "}
    else:
        source = {**source, "provenance": {**source["provenance"], "note": "changed"}}
    with pytest.raises(convert.ConversionError, match=message):
        convert.apply_rule_override(category_id, source, rule)


def _synthetic_override(
    monkeypatch: pytest.MonkeyPatch, **entry: object
) -> tuple[dict, dict]:
    """A substitution rule and its converted form, with ``entry`` registered as its override."""
    source = {
        "id": "rule-a",
        "name": "Rule A",
        "message": "m",
        "kind": "substitution",
        "substitutions": {"utilize": "use"},
        "examples": [{"bad": "utilize it", "good": "use it"}],
        "provenance": {"source": "s", "note": "n"},
    }
    monkeypatch.setattr(convert, "RULE_OVERRIDES", {"cat.rule-a": entry})
    return source, convert.convert_rule(source)


def test_a_fields_override_sets_whole_rule_keys_and_keeps_the_rest(
    monkeypatch: pytest.MonkeyPatch,
) -> None:
    sha = convert._value_sha256
    source, rule = _synthetic_override(
        monkeypatch,
        fields={
            "allowlist": {"source_sha256": sha(None), "value": ["slide master"]},
            "exclude_blocks": {"source_sha256": sha(None), "value": ["code"]},
            "examples": {
                "source_sha256": sha(
                    rule_examples := [{"bad": "utilize it", "good": "use it"}]
                ),
                "value": [{**rule_examples[0], "note": "n"}],
            },
        },
    )
    out = convert.apply_rule_override("cat", source, rule)
    assert out["allowlist"] == ["slide master"]
    assert out["exclude_blocks"] == ["code"]
    assert out["examples"][0]["note"] == "n"
    assert out["match"] == rule["match"]


def test_a_severity_override_sets_the_3x_level_of_a_2x_rule(
    monkeypatch: pytest.MonkeyPatch,
) -> None:
    source, rule = _synthetic_override(
        monkeypatch,
        fields={
            "severity": {
                "source_sha256": convert._value_sha256("warning"),
                "value": "error",
            }
        },
    )
    # The synthetic 2.x rule names no severity, so it converts at the default, warning.
    assert rule["severity"] == "warning"
    assert convert.apply_rule_override("cat", source, rule)["severity"] == "error"


def test_a_severity_override_of_a_drifted_level_fails(
    monkeypatch: pytest.MonkeyPatch,
) -> None:
    source, rule = _synthetic_override(
        monkeypatch,
        fields={
            "severity": {
                "source_sha256": convert._value_sha256("error"),
                "value": "warning",
            }
        },
    )
    with pytest.raises(convert.ConversionError, match="no longer matches"):
        convert.apply_rule_override("cat", source, rule)


def test_a_match_fields_override_replaces_the_substitutions(
    monkeypatch: pytest.MonkeyPatch,
) -> None:
    sha = convert._value_sha256({"utilize": "use"})
    source, rule = _synthetic_override(
        monkeypatch,
        match_fields={
            "substitutions": {"source_sha256": sha, "value": {"utili[sz]e": "use"}}
        },
    )
    out = convert.apply_rule_override("cat", source, rule)
    assert out["match"]["substitutions"] == {"utili[sz]e": "use"}


def _pattern_override(
    monkeypatch: pytest.MonkeyPatch, **entry: object
) -> tuple[dict, dict]:
    """A pattern rule and its converted form, with ``entry`` registered as its override."""
    source = {
        "id": "rule-a",
        "name": "Rule A",
        "message": "m",
        "kind": "pattern",
        "pattern": r"\bonly\s+\w+s\b",
        "examples": [{"bad": "it only reads", "good": "it reads"}],
        "provenance": {"source": "s", "note": "n"},
    }
    monkeypatch.setattr(convert, "RULE_OVERRIDES", {"cat.rule-a": entry})
    return source, convert.convert_rule(source)


POS = [{"group": "verb", "tags": ["VBZ"]}]


def test_a_pos_override_sets_the_entries_of_its_pattern(
    monkeypatch: pytest.MonkeyPatch,
) -> None:
    source, rule = _pattern_override(
        monkeypatch,
        source_pattern_sha256=convert._sha256(r"\bonly\s+\w+s\b"),
        pattern=r"\bonly\s+(?<verb>\w+s)\b",
        pos=POS,
    )
    out = convert.apply_rule_override("cat", source, rule)
    assert out["match"]["pattern"] == r"\bonly\s+(?<verb>\w+s)\b"
    assert out["match"]["pos"] == POS


def test_a_pos_override_without_its_pattern_is_rejected(
    monkeypatch: pytest.MonkeyPatch,
) -> None:
    source, rule = _pattern_override(monkeypatch, pos=POS)
    with pytest.raises(convert.ConversionError, match="pos needs a 3.x pattern"):
        convert.apply_rule_override("cat", source, rule)


def _metric_source(**extra: object) -> dict[str, object]:
    """A 2.x-shaped dash density rule, plus ``extra``."""
    return {
        "id": "rule-a",
        "name": "Rule A",
        "message": "m",
        "kind": "metric",
        "metric": "dash_per_1000_words",
        "threshold": 6,
        "comparison": "gt",
        "provenance": {"source": "s", "note": "n"},
        **extra,
    }


def test_a_match_fields_override_moves_a_metric_onto_the_pattern_metric(
    monkeypatch: pytest.MonkeyPatch,
) -> None:
    sha = convert._value_sha256
    source = _metric_source()
    monkeypatch.setattr(
        convert,
        "RULE_OVERRIDES",
        {
            "cat.rule-a": {
                "match_fields": {
                    "metric": {
                        "source_sha256": sha("dash_per_1000_words"),
                        "value": "pattern_per_1000_words",
                    },
                    "pattern": {"source_sha256": sha(None), "value": "--"},
                }
            }
        },
    )
    out = convert.apply_rule_override("cat", source, convert.convert_rule(source))
    assert out["match"] == {
        "kind": "metric",
        "metric": "pattern_per_1000_words",
        "threshold": 6,
        "comparison": "gt",
        "pattern": "--",
    }


def test_an_added_metric_rule_keeps_the_pattern_it_counts() -> None:
    source = _metric_source(metric="pattern_per_1000_words", pattern=r"(?i)\bevery\b")
    assert convert.convert_rule(source)["match"]["pattern"] == r"(?i)\bevery\b"


def test_a_metric_pattern_with_a_unicode_escape_is_refused() -> None:
    source = _metric_source(metric="pattern_per_1000_words", pattern=r"\u2014")
    with pytest.raises(convert.ConversionError, match="Unicode escape"):
        convert.convert_rule(source)


def _tokens_override(
    monkeypatch: pytest.MonkeyPatch, **entry: object
) -> tuple[dict, dict]:
    """A tokens rule and its converted form, with ``entry`` registered as its override."""
    source = {
        "id": "rule-a",
        "name": "Rule A",
        "message": "m",
        "kind": "tokens",
        "tokens": ["utilize"],
        "provenance": {"source": "s", "note": "n"},
    }
    monkeypatch.setattr(convert, "RULE_OVERRIDES", {"cat.rule-a": entry})
    return source, convert.convert_rule(source)


def test_a_match_fields_override_replaces_an_existing_token_list(
    monkeypatch: pytest.MonkeyPatch,
) -> None:
    sha = convert._value_sha256(["utilize"])
    source, rule = _tokens_override(
        monkeypatch,
        match_fields={"tokens": {"source_sha256": sha, "value": ["utilize", "utilizes"]}},
    )
    out = convert.apply_rule_override("cat", source, rule)
    assert out["match"] == {"kind": "tokens", "tokens": ["utilize", "utilizes"]}


def test_a_tokens_override_on_a_substitution_matcher_is_rejected(
    monkeypatch: pytest.MonkeyPatch,
) -> None:
    """A matcher of one kind never gets the payload of another."""
    source, rule = _synthetic_override(
        monkeypatch,
        match_fields={
            "tokens": {
                "source_sha256": convert._value_sha256(None),
                "value": ["utilize", "utilizes"],
            }
        },
    )
    with pytest.raises(convert.ConversionError, match="needs a 'tokens' matcher"):
        convert.apply_rule_override("cat", source, rule)


def test_a_substitutions_override_on_a_tokens_matcher_is_rejected(
    monkeypatch: pytest.MonkeyPatch,
) -> None:
    source, rule = _tokens_override(
        monkeypatch,
        match_fields={
            "substitutions": {
                "source_sha256": convert._value_sha256(None),
                "value": {"utilize": "use"},
            }
        },
    )
    with pytest.raises(convert.ConversionError, match="needs a 'substitution' matcher"):
        convert.apply_rule_override("cat", source, rule)


@pytest.mark.parametrize(
    ("name", "value"),
    [
        ("tokens", []),
        ("tokens", "utilize"),
        ("tokens", ["utilize", ""]),
        ("tokens", ["utilize", 3]),
        ("substitutions", {}),
        ("substitutions", ["utilize"]),
        ("substitutions", {"utilize": 3}),
        ("substitutions", {"": "use"}),
    ],
)
def test_a_match_fields_override_with_a_malformed_value_is_rejected(
    monkeypatch: pytest.MonkeyPatch, name: str, value: object
) -> None:
    make = _tokens_override if name == "tokens" else _synthetic_override
    current = ["utilize"] if name == "tokens" else {"utilize": "use"}
    source, rule = make(
        monkeypatch,
        match_fields={
            name: {"source_sha256": convert._value_sha256(current), "value": value}
        },
    )
    with pytest.raises(convert.ConversionError, match="malformed"):
        convert.apply_rule_override("cat", source, rule)


def test_a_match_fields_override_adds_pos_entries_to_a_pattern_rule(
    monkeypatch: pytest.MonkeyPatch,
) -> None:
    entries = [{"group": "verb", "tags": ["VBN"]}]
    source = {
        "id": "rule-a",
        "name": "Rule A",
        "message": "m",
        "kind": "pattern",
        "pattern": "(?<verb>a)",
        "provenance": {"source": "s", "note": "n"},
    }
    override = {"match_fields": {"pos": {"source_sha256": convert._value_sha256(None), "value": entries}}}
    monkeypatch.setattr(convert, "RULE_OVERRIDES", {"cat.rule-a": override})
    out = convert.apply_rule_override("cat", source, convert.convert_rule(source))
    assert out["match"]["pos"] == entries


@pytest.mark.parametrize("value", [[], ["verb"], [{"tags": ["VBN"]}]])
def test_a_malformed_pos_override_is_rejected(
    monkeypatch: pytest.MonkeyPatch, value: object
) -> None:
    source = {
        "id": "rule-a",
        "name": "Rule A",
        "message": "m",
        "kind": "pattern",
        "pattern": "(?<verb>a)",
        "provenance": {"source": "s", "note": "n"},
    }
    override = {"match_fields": {"pos": {"source_sha256": convert._value_sha256(None), "value": value}}}
    monkeypatch.setattr(convert, "RULE_OVERRIDES", {"cat.rule-a": override})
    with pytest.raises(convert.ConversionError, match="malformed"):
        convert.apply_rule_override("cat", source, convert.convert_rule(source))


@pytest.mark.parametrize("group", ["fields", "match_fields"])
def test_a_drifted_converted_value_rejects_a_field_override(
    monkeypatch: pytest.MonkeyPatch, group: str
) -> None:
    name = "allowlist" if group == "fields" else "substitutions"
    source, rule = _synthetic_override(
        monkeypatch, **{group: {name: {"source_sha256": "0" * 64, "value": []}}}
    )
    with pytest.raises(convert.ConversionError, match="no longer matches"):
        convert.apply_rule_override("cat", source, rule)


def test_a_fields_override_replaces_the_finding_message(
    monkeypatch: pytest.MonkeyPatch,
) -> None:
    source, rule = _synthetic_override(
        monkeypatch,
        fields={
            "message": {
                "source_sha256": convert._value_sha256("m"),
                "value": "m2: {match} -- why it fired",
            }
        },
    )
    out = convert.apply_rule_override("cat", source, rule)
    assert out["message"] == "m2: {match} -- why it fired"
    assert out["match"] == rule["match"]


@pytest.mark.parametrize("value", [None, "", "  "])
def test_a_field_override_rejects_a_null_or_empty_message(
    monkeypatch: pytest.MonkeyPatch, value: object
) -> None:
    source, rule = _synthetic_override(
        monkeypatch,
        fields={"message": {"source_sha256": convert._value_sha256("m"), "value": value}},
    )
    with pytest.raises(convert.ConversionError, match="requires nonblank"):
        convert.apply_rule_override("cat", source, rule)


def test_a_field_override_cannot_set_an_undeclared_key(
    monkeypatch: pytest.MonkeyPatch,
) -> None:
    source, rule = _synthetic_override(
        monkeypatch,
        fields={
            "scope": {
                "source_sha256": convert._value_sha256("prose"),
                "value": "document",
            }
        },
    )
    with pytest.raises(convert.ConversionError, match="cannot be overridden"):
        convert.apply_rule_override("cat", source, rule)


def test_a_pattern_only_override_leaves_the_note_alone(
    monkeypatch: pytest.MonkeyPatch,
) -> None:
    source = {
        "id": "rule-a",
        "name": "A",
        "message": "m",
        "kind": "pattern",
        "pattern": "old",
        "provenance": {"source": "s", "note": "n"},
    }
    monkeypatch.setattr(
        convert,
        "RULE_OVERRIDES",
        {
            "cat.rule-a": {
                "source_pattern_sha256": convert._sha256("old"),
                "pattern": "new",
            }
        },
    )
    out = convert.apply_rule_override("cat", source, convert.convert_rule(source))
    assert out["match"]["pattern"] == "new"
    assert out["citation"]["note"] == "n"


ADDED_PARAMS = [
    pytest.param(key.partition(".")[0], key, id=key) for key in convert.ADDED_RULES
]


@pytest.mark.parametrize(("category_id", "key"), ADDED_PARAMS)
def test_an_added_rule_validates_and_its_patterns_compile(
    category_id: str, key: str
) -> None:
    rule = next(
        r
        for r in convert.added_rules(category_id, set())
        if f"{category_id}.{r['id']}" == key
    )
    assert _errors(_validator("Rule"), rule) == []
    for pattern in _patterns(rule):
        pcre2.compile(pattern)


def _added(
    monkeypatch: pytest.MonkeyPatch, rule: dict[str, Any], key: str = "cat.rule-b"
) -> None:
    monkeypatch.setattr(
        convert, "ADDED_RULES", {key: {"why": "3.x only: a test.", "rule": rule}}
    )


ADDED_SOURCE = {
    "id": "rule-b",
    "name": "Rule B",
    "message": "b: {match} -- why. Fix.",
    "what": "Flags b.",
    "why": "B costs the reader.",
    "kind": "pattern",
    "pattern": r"\bb\b",
    "provenance": {"source": "s"},
}


def test_an_added_rule_follows_the_2x_rules_with_its_what_and_why_after_the_message(
    monkeypatch: pytest.MonkeyPatch,
) -> None:
    _added(monkeypatch, ADDED_SOURCE)
    old = {k: v for k, v in ADDED_SOURCE.items() if k not in ("what", "why")}
    category = {
        "id": "cat",
        "title": "Cat",
        "description": "d",
        "rules": [{**old, "id": "rule-a"}],
    }
    out = convert.convert_category(category)
    assert [r["id"] for r in out["rules"]] == ["rule-a", "rule-b"]
    assert list(out["rules"][1])[:5] == ["id", "name", "message", "what", "why"]


@pytest.mark.parametrize(
    ("change", "message"),
    [
        ({"id": "rule-a"}, "added rule's id"),
        ({"what": " "}, "nonblank what"),
    ],
)
def test_a_malformed_added_rule_fails(
    monkeypatch: pytest.MonkeyPatch, change: dict[str, str], message: str
) -> None:
    _added(monkeypatch, {**ADDED_SOURCE, **change})
    with pytest.raises(convert.ConversionError, match=message):
        convert.added_rules("cat", set())


def test_an_added_rule_with_the_id_of_a_2x_rule_fails(
    monkeypatch: pytest.MonkeyPatch,
) -> None:
    _added(monkeypatch, ADDED_SOURCE)
    with pytest.raises(convert.ConversionError, match="id of a 2.x rule"):
        convert.added_rules("cat", {"rule-b"})


@pytest.mark.parametrize(
    "entry",
    [
        pytest.param({"why": "3.x only: a test.", "rule": None}, id="null-rule"),
        pytest.param(None, id="null-entry"),
    ],
)
def test_an_added_entry_without_a_rule_object_fails_the_conversion(
    entry: dict[str, Any] | None,
    monkeypatch: pytest.MonkeyPatch,
    tmp_path: Path,
    capsys: pytest.CaptureFixture[str],
) -> None:
    rules_dir = tmp_path / "rules"
    rules_dir.mkdir()
    (rules_dir / "a.yml").write_text(
        "id: cat\ntitle: t\ndescription: d\nrules: []\n", encoding="utf-8"
    )
    monkeypatch.setattr(convert, "DEFAULT_RULES_DIR", rules_dir)
    monkeypatch.setattr(convert, "ADDED_RULES", {"cat.rule-b": entry})
    out = tmp_path / "out"
    assert convert.main([str(out)]) == 1
    assert "cat.rule-b: an added rule needs" in capsys.readouterr().err
    assert not out.exists()


def test_an_added_rule_in_an_unknown_category_fails_the_core_conversion(
    monkeypatch: pytest.MonkeyPatch, tmp_path: Path, capsys: pytest.CaptureFixture[str]
) -> None:
    rules_dir = tmp_path / "rules"
    rules_dir.mkdir()
    (rules_dir / "a.yml").write_text(
        "id: cat\ntitle: t\ndescription: d\nrules: []\n", encoding="utf-8"
    )
    monkeypatch.setattr(convert, "DEFAULT_RULES_DIR", rules_dir)
    _added(monkeypatch, ADDED_SOURCE, key="nowhere.rule-b")
    out = tmp_path / "out"
    assert convert.main([str(out)]) == 1
    assert (
        "error: nowhere.rule-b: an added rule names an unknown category"
        in capsys.readouterr().err
    )
    assert not out.exists()
    with pytest.raises(convert.ConversionError, match="unknown category"):
        convert.convert_dir(rules_dir)
