"""Offline checks on the eval corpus manifest and its committed files.

No network: upstream downloads are verified by `python -m evals.fetch`.
"""

from __future__ import annotations

import copy
import hashlib
import json
import re
import tomllib
from collections import Counter

import pytest
import yaml

from evals import build_derived, runner, scoring, twins
from evals import corpuslib as lib

MANIFEST = lib.load_manifest()
DOCS = MANIFEST["documents"]
COMMITTED = [d for d in DOCS if d["committed"]]
REQUIRED_GENRES = {
    "product", "reference", "tutorials", "changelogs", "readmes", "adrs",
    "prs", "commits", "ui-strings", "code-comments", "diagrams",
}  # fmt: skip


def test_manifest_matches_schema():
    assert lib.validate_manifest(MANIFEST) == []


def test_every_genre_and_origin_class_is_present():
    human_genres = {d["genre"] for d in DOCS if d["origin"] == "human"}
    assert REQUIRED_GENRES <= human_genres
    assert {d["origin"] for d in DOCS} == set(lib.ORIGINS)


def test_committed_files_match_their_hashes():
    bad = []
    for doc in COMMITTED:
        path = lib.committed_file(doc)
        if (
            not path.is_file()
            or lib.sha256_text(path.read_text("utf-8")) != doc["sha256"]
        ):
            bad.append(doc["id"])
    assert bad == []


def test_committed_json_documents_parse():
    # A ui-strings document that does not parse is skipped by `evals run`, so it
    # scores nothing; a line slice must close its object (`close_json`).
    bad = []
    for doc in COMMITTED:
        if doc["format"] != "json":
            continue
        try:
            json.loads(lib.committed_file(doc).read_text("utf-8"))
        except json.JSONDecodeError:
            bad.append(doc["id"])
    assert bad == []


def _close_json_errors(source_edit, fmt=None):
    doc = copy.deepcopy(next(d for d in COMMITTED if d["source"].get("close_json")))
    source_edit(doc["source"])
    if fmt:
        doc["format"] = fmt
    manifest = {"schema": 1, "repos": MANIFEST["repos"], "documents": [doc]}
    return [e for e in lib.validate_manifest(manifest) if "close_json" in e]


def test_close_json_is_valid_on_a_json_file_slice():
    assert _close_json_errors(lambda s: None) == []


@pytest.mark.parametrize(
    ("edit", "fmt"),
    [
        (lambda s: s.update(close_json=None), None),
        (lambda s: s.update(close_json="yes"), None),
        (lambda s: s.pop("lines"), None),
        (lambda s: None, "markdown"),
        (lambda s: s.update(type="github-commit"), None),
    ],
    ids=["null", "string", "no-lines", "not-json", "not-a-file"],
)
def test_close_json_is_refused_outside_a_json_file_slice(edit, fmt):
    assert _close_json_errors(edit, fmt)


def test_no_unlisted_files_under_corpus():
    listed = {lib.committed_file(d) for d in COMMITTED}
    on_disk = set((lib.EVALS_DIR / "corpus").rglob("*.corpus"))
    assert on_disk == listed


def test_only_permissive_licences_are_committed():
    for doc in COMMITTED:
        assert lib.may_commit(doc["license"], doc["genre"]), doc["id"]
    terms = {t for d in COMMITTED for t in lib.licence_terms(d["license"])}
    assert terms - lib.PERMISSIVE <= lib.SHARE_ALIKE
    assert {d["genre"] for d in COMMITTED if lib.is_share_alike(d["license"])} <= (
        lib.SHARE_ALIKE_GENRES
    )
    # Non-permissive upstream documents exist and stay in the cache.
    cache_only = [d for d in DOCS if d["origin"] == "human" and not d["committed"]]
    assert cache_only


def test_every_committed_repo_is_credited_in_notice():
    notice = (lib.EVALS_DIR / "NOTICE").read_text("utf-8")
    repos = {d["source"]["repo"] for d in COMMITTED}
    assert [r for r in sorted(repos) if f"https://github.com/{r}" not in notice] == []


def test_human_documents_predate_the_cutoff():
    late = [
        d["id"]
        for d in DOCS
        if d["origin"] == "human" and d["date"] >= lib.HUMAN_CUTOFF
    ]
    assert late == []


def test_share_alike_is_committed_only_in_the_vendor_docs_genre():
    assert lib.may_commit("CC-BY-SA-4.0", "vendor-docs")
    assert not lib.may_commit("CC-BY-SA-4.0", "product")
    assert not lib.may_commit("GPL-3.0-only", "vendor-docs")
    assert lib.may_commit("CC-BY-4.0", "product")
    doc = copy.deepcopy(next(d for d in DOCS if d["origin"] == "human"))
    doc.update(
        committed=True,
        genre="vendor-docs",
        license="CC-BY-SA-4.0",
        path="corpus/vendor-docs/x.corpus",
    )
    manifest = {"schema": 1, "repos": MANIFEST["repos"], "documents": [doc]}
    assert not [e for e in lib.validate_manifest(manifest) if "may not" in e]


def _mutated(**changes):
    doc = copy.deepcopy(next(d for d in DOCS if d["origin"] == "human"))
    doc.update(changes)
    manifest = {"schema": 1, "repos": MANIFEST["repos"], "documents": [doc]}
    return lib.validate_manifest(manifest)


@pytest.mark.parametrize(
    ("changes", "fragment"),
    [
        ({"date": "2023-01-02"}, "predate"),
        ({"sha256": "abc"}, "sha256"),
        ({"genre": "poetry"}, "unknown genre"),
        ({"origin": "oracle"}, "unknown origin"),
        (
            {"committed": True, "license": "GPL-3.0-only", "path": "corpus/x.corpus"},
            "may not be committed",
        ),
        (
            {
                "committed": True,
                "genre": "product",
                "license": "CC-BY-SA-4.0",
                "path": "corpus/x.corpus",
            },
            "may not be committed",
        ),
    ],
)
def test_schema_rejects_bad_records(changes, fragment):
    assert any(fragment in e for e in _mutated(**changes))


@pytest.mark.parametrize("licence", [42, None, ["MIT"]])
def test_non_string_licence_is_a_validation_error_not_an_exception(licence):
    errors = _mutated(committed=True, license=licence, path="corpus/x.corpus")
    assert any("license" in e for e in errors)


def test_seeded_defects_have_minimal_pair_controls():
    seeded = {d["id"]: d for d in DOCS if d["origin"] == "seeded-defect"}
    controls = [d for d in DOCS if d["origin"] == "clean-control"]
    assert seeded and len(controls) == len(seeded)
    for control in controls:
        defect = seeded[control["source"]["pair"]]
        assert [c["rule"] for c in control["source"]["controls"]] == [
            d["rule"] for d in defect["source"]["defects"]
        ]


# Rule 125 retired into rule 70 (slopvac-sc49.19): its defect-bank cases moved, so build_derived
# drew the v1 seeded and control documents again. A variant change must still leave them as is.
V1_SEEDED_DIGEST = "189c381d4d969999b23ffc99a9c319730e96d381cd15663e2264858d3f128c76"


def _is_variant(doc):
    return doc["source"].get("generator", "").startswith("seed-variants/")


def test_seeded_variants_leave_the_v1_seeded_and_control_documents_unchanged():
    v1 = sorted(
        (d["id"], d["sha256"], json.dumps(d["source"], sort_keys=True))
        for d in DOCS
        if d["origin"] in ("seeded-defect", "clean-control") and not _is_variant(d)
    )
    assert len(v1) == 140
    assert hashlib.sha256(json.dumps(v1).encode()).hexdigest() == V1_SEEDED_DIGEST


SEEDED_FLOOR = 10  # specified independently of build_derived.MIN_SEEDED_PER_RULE
BANK = json.loads(build_derived.BANK_PATH.read_text("utf-8"))


def test_the_generator_floor_is_the_specified_floor():
    assert build_derived.MIN_SEEDED_PER_RULE == SEEDED_FLOOR


EVAL_CONFIG = lib.EVALS_DIR / "eval.toml"


def _blocklist_sources(config_path):
    """What in a 3.x config could give the Rust engine a blocklist.

    `terms.blocklists` is the setting `slopvac-config` reads
    (`crates/slopvac-config/src/validate.rs`, `schema.rs`). `extends` and `styles`
    can bring in another config or a style that sets one, so any of them counts.
    """
    config = tomllib.loads(config_path.read_text("utf-8"))
    terms = config.get("terms", {})
    found = {"terms.blocklists": terms.get("blocklists")}
    found |= {key: config.get(key) for key in ("extends", "styles")}
    return {key: value for key, value in found.items() if value}


def test_the_blocklist_probe_sees_a_blocklist_in_a_config(tmp_path):
    config = tmp_path / "slopvac.toml"
    config.write_text('schema_version = 3\n[terms]\nblocklists = ["words.toml"]\n')
    assert _blocklist_sources(config) == {"terms.blocklists": ["words.toml"]}
    config.write_text('schema_version = 3\nextends = ["other.toml"]\n')
    assert _blocklist_sources(config) == {"extends": ["other.toml"]}


OWNER_RULE = "ste-words.word-outside-controlled-vocabulary"
EVAL_BLOCKLIST = lib.EVALS_DIR / "eval-blocklist.toml"


@pytest.mark.pre30_2x
def test_unemittable_rules_are_exactly_the_bank_rules_that_need_a_blocklist(tmp_path):
    needing_blocklist = {e["rule"] for e in BANK["entries"] if e["kind"] == "vocabulary"}
    assert set(build_derived.UNEMITTABLE_RULES) == needing_blocklist
    assert all(build_derived.UNEMITTABLE_RULES.values())
    # Rust: the eval config gives the smoke-test blocklist, pulls in no other config,
    # and turns on only the sweep owner, because only the owner reports.
    assert _blocklist_sources(EVAL_CONFIG) == {"terms.blocklists": [EVAL_BLOCKLIST.name]}
    rules = tomllib.loads(EVAL_CONFIG.read_text("utf-8")).get("rules", {})
    on = {r.removeprefix("core:") for r, level in rules.items() if level != "off"}
    assert on & needing_blocklist == {OWNER_RULE}
    # Python: it reads no config, and `compile_ruleset` takes its blocklist only
    # through `vocabulary` (`compile_vale.py`, the `if not vocabulary` branch). The
    # runner passes none, so every vocabulary rule compiles native and cannot emit.
    assert runner.Engine.parse("python").reads_config is False
    assert _python_native_rules(tmp_path) >= needing_blocklist


def _committed_human_texts():
    for doc in MANIFEST["documents"]:
        if doc["origin"] == "human" and doc.get("committed"):
            yield doc["id"], (lib.EVALS_DIR / doc["path"]).read_text("utf-8", errors="replace")


def test_the_eval_blocklist_flags_no_committed_human_document():
    """The blocklist is a smoke test: a listed word in human prose would count against it."""
    entries = tomllib.loads(EVAL_BLOCKLIST.read_text("utf-8"))["entries"]
    assert entries and all(e["reason"] for e in entries)
    words = "|".join(re.escape(e["word"]) for e in entries)
    listed = re.compile(rf"(?<![A-Za-z])(?:{words})(?![A-Za-z])", re.I)
    texts = dict(_committed_human_texts())
    assert texts
    assert [doc_id for doc_id, text in texts.items() if listed.search(text)] == []
    # The check reads whole words in any case, so a listed word in a document fails it.
    assert listed.search(f"We {entries[0]['word'].upper()} now.")


def _python_native_rules(tmp_path):
    """Rule ids the Python compiler leaves native when it is given no blocklist."""
    # The 2.x package is imported here, not at the top: the recurring run does not install it.
    from slopvac.compile_vale import compile_ruleset
    from slopvac.config import Config, resolve_for
    from slopvac.rules import load_ruleset
    source = tmp_path / "a.md"
    source.write_text("text\n", "utf-8")
    result = compile_ruleset(
        load_ruleset(),
        resolve_for(Config(root=tmp_path), source),
        outdir=tmp_path / "compiled",
        validate=False,
    )
    return {native.rule_id for native in result.native_rules}


def _perfect_run(documents):
    """Result rows for a run that finds every inserted defect, as the Python baseline runs."""
    return {
        "engine": {"name": "python"},
        "corpus": {},
        "documents": {
            d["id"]: {
                "words": d["words"],
                "unchecked": [],
                "findings": [
                    {"rule": x["rule"], "line": x["line"]} for x in d["source"]["defects"]
                ],
            }
            for d in documents
            if d["origin"] == "seeded-defect"
            and d["format"] not in build_derived.PYTHON_SKIPPED_FORMATS
        },
    }


def _scorer_shortfalls(documents):
    """Finding rules with fewer than `SEEDED_FLOOR` seeded cases in `scoring.score`."""
    manifest = {"documents": documents}
    card = scoring.score(manifest, _perfect_run(documents), resamples=10)
    seeded = {
        rule: entry.get("seeded_recall", {}).get("n", 0)
        for rule, entry in card["rules"].items()
    }
    return {
        rule: seeded.get(rule, 0)
        for rule in build_derived.finding_rules(BANK)
        if seeded.get(rule, 0) < SEEDED_FLOOR
    }


def _disabled(baseline):
    table = build_derived.BASELINE_DISABLED_RULES
    assert all(isinstance(v, dict) and v and all(v.values()) for v in table.values())
    return {rule for rule, why in table.items() if baseline in why}


def test_python_disabled_rules_are_the_finding_rules_with_zero_python_recall():
    """Zero Python recall (slopvac-8l4.23.29) is 2.x shipping the rule off, not a defect."""
    mapping = lib.EVALS_DIR.parent / "docs/contract/compat/profiles/mapping.json"
    profiles = json.loads(mapping.read_text())["profiles"]
    off_everywhere = set.intersection(
        *({r for r, v in p["rule_defaults"].items() if v == "off"} for p in profiles.values())
    )
    finding = build_derived.finding_rules(BANK)
    assert _disabled("python") == finding & off_everywhere
    baseline = json.loads((lib.EVALS_DIR / "baselines" / "python.json").read_text())
    hits, scored = Counter(), Counter()
    for split in baseline["splits"].values():
        for rule, row in split["rules"].items():
            hits[rule] += row.get("recall", {}).get("hits", 0)
            scored[rule] += row.get("recall", {}).get("n", 0)
    # a listed rule must still have scored cases; missing rows are not zero hits
    for rule in _disabled("python"):
        assert scored[rule] > 0, rule
        assert hits[rule] == 0, rule
    assert {r for r in finding if scored[r] > 0 and hits[r] == 0} == _disabled("python")


def _category_level(value):
    """A category's level in either form: `"warning"` or `{ severity = "warning", ... }`.

    The 3.x resolver reads only `severity` of a category table, so a weight-only table sets no level.
    """
    return value.get("severity") if isinstance(value, dict) else value


def test_category_level_reads_both_forms_and_ignores_weight_only_tables():
    assert _category_level("warning") == "warning"
    assert _category_level({"severity": "warning", "weight": 2}) == "warning"
    assert _category_level({"severity": "off"}) == "off"
    assert _category_level({"weight": 2}) is None


def _rust_eligibility_off(config):
    """Finding rules the 3.x run leaves off: category default level plus `config`, no cargo."""
    resolver = (lib.EVALS_DIR.parent / "crates/slopvac-config/src/resolve.rs").read_text()
    found = re.search(r"STE_CATEGORIES: \[&str; \d+\] = \[(.*?)\];", resolver, re.S)
    assert found, "STE_CATEGORIES not found in resolve.rs"
    off_by_default = set(re.findall(r'"core:([a-z-]+)"', found.group(1)))
    assert off_by_default  # the regex found the const
    on = {
        c.removeprefix("core:")
        for c, v in config.get("categories", {}).items()
        if _category_level(v) not in (None, "off")
    }
    rules = config.get("rules", {})

    def is_off(rule):
        explicit = rules.get(rule, rules.get(f"core:{rule}"))
        if explicit is not None:  # a per-rule level beats the category level, both ways
            return explicit == "off"
        return rule.split(".")[0] in off_by_default - on

    return {r for r in build_derived.finding_rules(BANK) if is_off(r)}


def test_a_weight_only_category_table_does_not_enable_the_category():
    base = tomllib.loads(EVAL_CONFIG.read_text())
    weighted = {**base, "categories": {**base["categories"], "core:ste-words": {"weight": 2}}}
    enabled = {**base, "categories": {**base["categories"], "core:ste-words": {"severity": "warning"}}}
    off = _rust_eligibility_off(base)
    assert _rust_eligibility_off(weighted) == off
    assert _rust_eligibility_off(enabled) == {r for r in off if not r.startswith("ste-words.")}


def test_explicit_rule_levels_override_the_category_level_both_ways():
    base = tomllib.loads(EVAL_CONFIG.read_text())
    cat = {**base["categories"], "core:ste-words": "warning"}
    word = next(r for r in build_derived.finding_rules(BANK) if r.startswith("ste-words."))
    off = _rust_eligibility_off(base)
    assert word in off
    # explicit `off` beats an enabled category
    assert word in _rust_eligibility_off({**base, "categories": cat, "rules": {word: "off"}})
    # an explicit level beats a category left off
    assert word not in _rust_eligibility_off({**base, "rules": {word: "warning"}})
    assert word not in _rust_eligibility_off({**base, "rules": {f"core:{word}": "warning"}})


def test_rust_disabled_rules_are_the_finding_rules_in_categories_the_eval_leaves_off():
    """Effective 3.x eligibility: category default level plus `evals/eval.toml`, no cargo."""
    expected = _rust_eligibility_off(tomllib.loads(EVAL_CONFIG.read_text()))
    assert expected  # the two STE rules of slopvac-8l4.23.29 are among them
    assert _disabled("rust") == expected
    assert {"ste-practices.gendered-or-exclusionary-language", "ste-practices.latin-abbreviation"} <= expected


def test_the_python_baseline_skips_the_formats_the_generator_assumes():
    tasks = yaml.safe_load((lib.EVALS_DIR.parent / "Taskfile.yml").read_text("utf-8"))["tasks"]
    for name in ("eval-ratchet", "eval-baseline"):  # the two tasks that run the baseline
        run = [
            line
            for cmd in tasks[name]["cmds"]
            if isinstance(cmd, str)
            for line in cmd.splitlines()
            if "python -m evals run --available" in line
        ]
        assert len(run) == 1, name
        assert "--skip-format" not in run[0], name  # the baseline includes rst
    assert build_derived.PYTHON_SKIPPED_FORMATS == {"rst"} | runner.PYTHON_UNSUPPORTED


def _scored_seeded_counts(skipped=()):
    """Seeded cases per finding rule that the scorer would count, as `scoring.score` does."""
    counts = build_derived.seeded_counts(DOCS, skipped)
    return {r: counts[r] for r in build_derived.finding_rules(BANK)}


def test_every_finding_rule_has_at_least_ten_seeded_cases():
    counts = _scored_seeded_counts()
    assert counts
    assert {r: n for r, n in counts.items() if n < SEEDED_FLOOR} == {}


def test_every_finding_rule_has_ten_cases_in_the_formats_the_python_baseline_runs():
    counts = _scored_seeded_counts(build_derived.PYTHON_SKIPPED_FORMATS)
    assert {r: n for r, n in counts.items() if n < SEEDED_FLOOR} == {}


def test_the_scorer_counts_ten_seeded_cases_for_every_finding_rule():
    assert _scorer_shortfalls(DOCS) == {}


def test_the_scorer_floor_fails_when_a_rule_loses_its_seeded_rows():
    rule = sorted(build_derived.finding_rules(BANK))[0]
    kept = copy.deepcopy(DOCS)
    for d in kept:
        if d["origin"] == "seeded-defect":
            d["source"]["defects"] = [x for x in d["source"]["defects"] if x["rule"] != rule]
    assert _scorer_shortfalls(kept) == {rule: 0}


def test_unemittable_rules_get_no_variant_cases():
    variants = [d for d in DOCS if d["origin"] == "seeded-defect" and _is_variant(d)]
    drawn = {item["rule"] for d in variants for item in d["source"]["defects"]}
    assert drawn.isdisjoint(build_derived.UNEMITTABLE_RULES)


def test_variant_parents_are_formats_the_python_baseline_runs():
    by_id = {d["id"]: d for d in DOCS}
    variants = [d for d in DOCS if _is_variant(d)]
    assert variants
    for doc in variants:
        assert by_id[doc["source"]["parents"][0]]["format"] == "markdown"
        assert doc["format"] not in build_derived.PYTHON_SKIPPED_FORMATS


def test_the_floor_is_measured_on_the_baseline_formats_not_on_all_formats():
    short = {
        "id": "s",
        "origin": "seeded-defect",
        "format": "rst",
        "source": {"defects": [{"rule": "a.b"}]},
    }
    assert build_derived.seeded_counts([short])["a.b"] == 1
    assert build_derived.seeded_counts([short], {"rst"})["a.b"] == 0


def test_variants_have_new_ids_and_a_control_with_the_same_insertion_lines():
    by_id = {d["id"]: d for d in DOCS}
    variants = [d for d in DOCS if d["origin"] == "seeded-defect" and _is_variant(d)]
    assert variants
    for defect in variants:
        assert defect["id"].startswith("seeded.m")
        assert defect["source"]["generator_version"] == (
            build_derived.VARIANT_GENERATOR_VERSION
        )
        control = by_id[defect["id"].replace("seeded.", "control.", 1)]
        assert control["source"]["pair"] == defect["id"]
        assert [(c["rule"], c["line"]) for c in control["source"]["controls"]] == [
            (d["rule"], d["line"]) for d in defect["source"]["defects"]
        ]


def test_derived_generation_is_deterministic():
    bank = json.loads(build_derived.BANK_PATH.read_text("utf-8"))

    def digest():
        outputs, _ = build_derived.generate_all(
            MANIFEST, bank, build_derived.committed_reader
        )
        return [(d["id"], d["sha256"]) for d, _ in outputs]

    assert digest() == digest()


def test_derived_documents_regenerate_identically_from_committed_parents():
    bank = json.loads(build_derived.BANK_PATH.read_text("utf-8"))
    assert MANIFEST["derived"]["bank_sha256"] == build_derived.bank_digest(bank)
    outputs, slots = build_derived.generate_all(
        MANIFEST, bank, build_derived.committed_reader
    )
    expected = {d["id"]: (d["sha256"], d["source"]) for d, _ in outputs}
    actual = {
        d["id"]: (d["sha256"], d["source"])
        for d in DOCS
        if d["origin"] in ("seeded-defect", "clean-control", "rewrite-pair")
    }
    assert actual == expected
    assert {s["id"] for s in slots} == {
        d["id"] for d in DOCS if d["origin"] == "model-twin"
    }


def test_seeded_defect_lines_hold_the_inserted_text():
    outputs, _ = build_derived.generate_all(
        MANIFEST,
        json.loads(build_derived.BANK_PATH.read_text("utf-8")),
        build_derived.committed_reader,
    )
    for doc, text in outputs:
        if doc["origin"] in ("seeded-defect", "clean-control"):
            key = "defects" if doc["origin"] == "seeded-defect" else "controls"
            lines = text.split("\n")
            for item in doc["source"][key]:
                assert lines[item["line"] - 1] == item["text"]


def test_rewrite_pairs_differ_from_their_parent_and_record_edits():
    pairs = [d for d in DOCS if d["origin"] == "rewrite-pair"]
    assert pairs
    by_id = {d["id"]: d for d in DOCS}
    for pair in pairs:
        parent = by_id[pair["source"]["parents"][0]]
        assert pair["sha256"] != parent["sha256"]
        assert pair["source"]["original_sha256"] == parent["sha256"]
        assert len(pair["source"]["edits"]) >= 2


def test_twin_outlines_match_pinned_hashes_and_slots_are_recorded():
    by_id = {d["id"]: d for d in DOCS}
    slots = twins.slots(MANIFEST)
    assert slots
    assert Counter(s["source"]["family"] for s in slots).keys() == set(
        MANIFEST["derived"]["twin_families"]
    )
    for slot in slots:
        parent = by_id[slot["source"]["outline_of"]]
        text = lib.committed_file(parent).read_text("utf-8")
        assert (
            lib.sha256_text(twins.outline_text(parent, text))
            == slot["source"]["outline_sha256"]
        )
        assert slot["status"] == "generated" and slot["sha256"]


def test_outline_leaks_no_sentence_from_the_parent():
    parent = next(
        d
        for d in DOCS
        if d["id"] in {s["source"]["outline_of"] for s in twins.slots(MANIFEST)}
    )
    text = lib.committed_file(parent).read_text("utf-8")
    outline = twins.outline_text(parent, text)
    from evals.textops import prose_paragraphs, split_sentences

    lines = text.split("\n")
    for first, last in prose_paragraphs(text):
        for sentence in split_sentences("\n".join(lines[first : last + 1])):
            if len(sentence.split()) >= 8:
                assert sentence not in outline


def test_a_licence_expression_is_committed_only_when_every_term_is():
    assert lib.may_commit("CC-BY-4.0 AND MIT", "product")
    assert lib.may_commit("CC-BY-SA-4.0 AND MIT-0", "vendor-docs")
    assert not lib.may_commit("CC-BY-SA-4.0 AND MIT-0", "product")
    assert not lib.may_commit("CC-BY-4.0 AND GPL-3.0-only", "vendor-docs")
    assert not lib.may_commit(None, "vendor-docs")


def test_share_alike_text_must_live_under_its_genre_directory():
    doc = copy.deepcopy(next(d for d in DOCS if d["origin"] == "human"))
    doc.update(
        committed=True,
        genre="vendor-docs",
        license="CC-BY-SA-4.0 AND MIT-0",
        path="corpus/product/x.corpus",
    )
    manifest = {"schema": 1, "repos": MANIFEST["repos"], "documents": [doc]}
    assert any(
        "must live under corpus/vendor-docs/" in e
        for e in lib.validate_manifest(manifest)
    )
    doc["path"] = "corpus/vendor-docs/x.corpus"
    assert not any("must live" in e for e in lib.validate_manifest(manifest))
