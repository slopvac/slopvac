"""Offline checks on the eval corpus manifest and its committed files.

No network: upstream downloads are verified by `python -m evals.fetch`.
"""

from __future__ import annotations

import copy
import hashlib
import json
import tomllib
from collections import Counter

import pytest

from evals import build_derived, runner, twins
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


V1_SEEDED_DIGEST = "6f30f164c60060a6ee92c5f0f2ea843b0f20146637369a4db0d5851b34688a9d"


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


def test_unemittable_rules_are_exactly_the_bank_rules_that_need_a_blocklist():
    needing_blocklist = {e["rule"] for e in BANK["entries"] if e["kind"] == "vocabulary"}
    assert set(build_derived.UNEMITTABLE_RULES) == needing_blocklist
    assert all(build_derived.UNEMITTABLE_RULES.values())
    # The eval config supplies no blocklist, and the Python engine reads no config.
    config = tomllib.loads((lib.EVALS_DIR / "eval.toml").read_text("utf-8"))
    assert "vocabulary" not in config


def test_the_python_baseline_skips_the_formats_the_generator_assumes():
    recipes = [
        line
        for line in (lib.EVALS_DIR.parent / "justfile").read_text("utf-8").splitlines()
        if "python -m evals run --available" in line
    ]
    assert len(recipes) == 2  # eval and eval-baseline
    assert all("--skip-format rst" in line for line in recipes)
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


def test_twin_outlines_match_pinned_hashes_and_are_pending():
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
        assert slot["status"] == "pending" and slot["sha256"] is None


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
