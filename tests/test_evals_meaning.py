"""The meaning-level fact oracle (`evals/meaning.py`) and the reviewer pairing rules."""

from __future__ import annotations

import pytest

from evals import meaning, models

KEPT, LOST = True, False


def kept(source: str, output: str, expected=()) -> bool:
    return not meaning.lost(source, output, expected)[1]


@pytest.mark.parametrize(
    ("source", "output", "verdict"),
    [
        ("Set min 5, max 10 for the pool.", "Set min 10, max 5 for the pool.", LOST),
        ("Set min 5, max 10 for the pool.", "Set max 10 and min 5 for the pool.", KEPT),
        ("Retry between 2 and 5 times.", "Retry between 5 and 2 times.", LOST),
        ("Retry between 2 and 5 times.", "Retry from 2 to 5 times.", KEPT),
        ("Retry 2-5 times.", "Retry between 2 and 5 times.", KEPT),
        ("Wait at least 30 seconds.", "Wait 30 s or more.", KEPT),
        ("Wait at least 30 seconds.", "Wait at most 30 seconds.", LOST),
        ("Wait at least 30 seconds.", "Wait at least 30 minutes.", LOST),
        ("No more than 3 retries.", "At most 3 retries.", KEPT),
        ("Allow up to 10% loss.", "Allow at most 10 percent loss.", KEPT),
        ("Use 40 items.", "Use 41 items.", KEPT),  # no unit or bound: lexical
    ],
    ids=[
        "swapped-limits",
        "reordered-limits",
        "swapped-range",
        "range-rephrased",
        "dash-range",
        "bound-moved-after",
        "bound-flipped",
        "unit-changed",
        "bound-synonym",
        "percent-unit",
        "bare-number",
    ],
)
def test_quantities_keep_their_unit_and_bound(source, output, verdict):
    assert kept(source, output) is verdict


@pytest.mark.parametrize(
    ("source", "output", "verdict"),
    [
        (
            "Never skip the check; always run it.",
            "Always skip the check; never run it.",
            LOST,
        ),
        (
            "Never skip the check; always run it.",
            "Always run the check and never skip it.",
            KEPT,
        ),
        ("Do not cache the token.", "Cache the token.", LOST),
        ("Don't cache the token.", "Do not cache the token.", KEPT),
        ("You cannot resume a run.", "A run can't be resumed.", KEPT),
        ("You must restart the server.", "You should restart the server.", LOST),
        ("You must restart the server.", "The server must be restarted.", KEPT),
        ("You may skip the check.", "You must skip the check.", LOST),
        ("Never skip the check.", "The check must never be skipped.", KEPT),
    ],
    ids=[
        "moved-negation",
        "negation-kept-in-order",
        "negation-dropped",
        "contraction",
        "cannot-forms",
        "modal-weakened",
        "modal-passive",
        "modal-strengthened",
        "negation-passive",
    ],
)
def test_negations_and_modals_keep_their_scope(source, output, verdict):
    assert kept(source, output) is verdict


@pytest.mark.parametrize(
    ("source", "output", "verdict"),
    [
        ("Store the cache in Redis.", "Redis stores the cache.", KEPT),
        ("Store the cache in Redis.", "Store the cache in memory.", LOST),
        ("Call the AWS endpoint.", "Call the endpoint.", LOST),
        ("The tool runs fast.", "This tool runs fast.", KEPT),  # "The" opens it
    ],
    ids=["entity-moved", "entity-dropped", "acronym-dropped", "sentence-start"],
)
def test_named_entities_survive(source, output, verdict):
    assert kept(source, output) is verdict


@pytest.mark.parametrize(
    ("source", "output", "verdict"),
    [
        ("Do not restart automatically.", "Do not automatically restart.", KEPT),
        ("Never retry silently.", "Never silently retry.", KEPT),
        ("Do not restart automatically.", "Do automatically restart.", LOST),
        ("Restart, but not automatically.", "Restart automatically.", LOST),
        ("Retry at least 3 times.", "Retry at least three times.", KEPT),
        ("Retry at least three times.", "Retry at least 3 times.", KEPT),
        ("Wait at least 1 second.", "Wait at least one second.", KEPT),
        ("Keep twenty-one items.", "Keep 21 items.", KEPT),
        ("Retry at least 3 times.", "Retry at least four times.", LOST),
        ("Retry at least 3 times.", "Retry 3 or more times.", KEPT),
        ("Set min 5, max 10 for the pool.", "Set max 10 and min 5 for the pool.", KEPT),
    ],
    ids=[
        "adverb-moved-into-negated-verb",
        "adverb-moved-never",
        "negation-dropped-adverb-moved",
        "negated-adverb-alone",
        "number-as-word",
        "word-as-number",
        "one-before-unit",
        "compound-number-word",
        "number-word-changed",
        "bound-moved-after",
        "list-reorder",
    ],
)
def test_equivalent_paraphrases_keep_both_checks(source, output, verdict):
    """Adverb position and number words are read alike by the lexical and the
    structured check, so a harmless paraphrase loses nothing in `preservation`."""
    assert (not meaning.preservation(source, output)["lost"]) is verdict


def test_one_stays_a_word_when_it_is_a_pronoun():
    assert meaning.numerals("One of the jobs, at least one job") == (
        "One of the jobs, at least 1 job"
    )


def test_an_expected_number_change_keeps_its_unit_and_bound():
    change = [{"kind": "number", "old": "30", "new": "60"}]
    assert kept("Wait at least 30 seconds.", "Wait at least 60 seconds.", change)
    assert not kept("Wait at least 30 seconds.", "Wait at most 60 seconds.", change)


def test_preservation_adds_structured_losses_with_a_reading():
    result = meaning.preservation(
        "Set min 5, max 10 for the pool.", "Set min 10, max 5 for the pool."
    )
    assert [(d["kind"], d["fact"], d["detail"]) for d in result["lost"]] == [
        ("quantity", "10", "max 10"),
        ("quantity", "5", "min 5"),
    ]
    assert result["rate"] == pytest.approx(2 / 4)  # two numbers kept, two bounds lost


# --- families and pairs -------------------------------------------------------------


@pytest.mark.parametrize(
    ("ident", "family"),
    [
        ("amazon-bedrock/global.anthropic.claude-sonnet-5-5", "anthropic"),
        ("amazon-bedrock/global.openai.gpt-6-luna", "openai"),
        ("amazon-bedrock/mistral.mistral-large-3-675b-instruct", "mistral"),
        ("amazon-bedrock/qwen.qwen3-coder-next", "qwen"),
        ("amazon-bedrock/global.amazon.ergo-1.0", "amazon"),
        ("openrouter/anthropic/claude-opus-5", "anthropic"),
        ("gpt-6.1-sol", "openai"),
        ("o3-mini", "openai"),
        ("gemini-3-pro", "google"),
        ("ollama/llama4", "meta"),
        ("local/my-model", None),
        ("omega-1", None),
    ],
)
def test_the_family_comes_from_the_model_id(ident, family):
    assert models.model_family({"name": "x", "id": ident}) == family


def test_the_model_id_defaults_to_the_command_model_flag():
    model = {
        "name": "x",
        "command": "python -m evals.opencode_model --model amazon-bedrock/global.openai.gpt-6",
    }
    assert models.model_family(model) == "openai"


def test_same_family_and_unknown_family_pairs_are_excluded():
    roster = [
        {"name": "sonnet", "id": "anthropic.claude-sonnet"},
        {"name": "haiku", "id": "anthropic.claude-haiku"},
        {"name": "gpt", "id": "openai.gpt-6"},
        {"name": "mystery", "id": "acme.thing"},
    ]
    pairs, excluded = models.review_pairs(roster)
    assert sorted(pairs) == [
        ("gpt", "haiku"),
        ("gpt", "sonnet"),
        ("haiku", "gpt"),
        ("sonnet", "gpt"),
    ]
    reasons = {(e["author"], e["reviewer"]): e["reason"] for e in excluded}
    assert reasons[("sonnet", "haiku")] == "same family (anthropic)"
    assert reasons[("mystery", "gpt")] == "unknown family"
    assert models.unknown_families(roster) == ["mystery"]


def test_a_declared_family_that_the_id_contradicts_is_refused(tmp_path):
    path = tmp_path / "models.json"
    path.write_text(
        '{"models": [{"name": "a", "family": "openai", "tier": "t",'
        ' "command": "run --model amazon-bedrock/global.anthropic.claude-x"}]}'
    )
    with pytest.raises(models.ModelEvalError, match="belongs to 'anthropic'"):
        models.load_models(path)


def test_the_committed_models_file_declares_the_derived_families():
    loaded = models.load_models(models.lib.EVALS_DIR / "models.json")
    assert models.unknown_families(loaded) == []


# --- the matched comparison -----------------------------------------------------------


def review(found, planted, alarms):
    return {
        "found": found,
        "planted": planted,
        "false_alarms": alarms,
        "recall": found / planted if planted else None,
        "success": planted > 0 and found == planted and alarms <= 1,
    }


def test_reviewers_are_compared_on_the_candidates_both_reviewed():
    by_candidate = {
        ("rewrite", "c1", 0): {"a": review(1, 1, 0), "b": review(0, 1, 2)},
        ("rewrite", "c2", 0): {"a": review(0, 0, 1), "b": review(0, 0, 0)},
        # Only b reviewed c3 (a wrote it), so it is not in the a/b comparison.
        ("rewrite", "c3", 0): {"b": review(1, 1, 0)},
    }
    assert models.matched_reviews(by_candidate) == [
        {
            "type": "rewrite",
            "a": "a",
            "b": "b",
            "candidates": 2,
            "with_losses": 1,
            "a_found_all": 1,
            "b_found_all": 0,
            "a_false_alarms": 1,
            "b_false_alarms": 2,
        }
    ]


SOURCE = "Set min 5, max 10 for the pool."
REWRITE = {
    "id": "a1",
    "type": "rewrite",
    "role": "author",
    "doc": "d",
    "genre": "g",
    "prompt": "Rewrite the passage: " + SOURCE,
    "source": SOURCE,
    "rule": "r",
}


def _results(reviewer, rewrite_sha):
    """One file: author `w` wrote one rewrite, and `reviewer` reviewed it."""
    stable = models.task_id("authored", "a1")
    return {
        "schema": models.RESULTS_SCHEMA,
        "scorer_version": models.SCORER_VERSION,
        "date": "d",
        "prompt_version": "1",
        "tasks_sha256": "t",
        "repeats": 1,
        "models": [
            {"name": n, "family": f, "tier": "t"}
            for n, f in (("w", "mistral"), ("a", "anthropic"), ("b", "openai"))
        ],
        "runs": [
            {
                "task": "a1",
                "type": "rewrite",
                "role": "author",
                "model": "w",
                "repeat": 0,
                "output_sha256": rewrite_sha,
                "score": {"success": True},
            },
            {
                "task": f"{stable}:w",
                "type": "rewrite",
                "role": "reviewer",
                "variant": "authored",
                "model": reviewer,
                "repeat": 0,
                "score": review(1, 1, 0),
            },
        ],
    }


def test_a_merge_matches_reviews_on_the_reviewed_rewrite_not_the_task():
    """Two runs of one task set: author w wrote a different rewrite in each, and
    a and b each reviewed one of them. They share a task and repeat, not a
    candidate, so they are not compared."""
    first, second = _results("a", "1" * 64), _results("b", "2" * 64)
    second["runs"] = second["runs"][1:]  # the author row lives in the first file
    second["candidate_pool"] = [
        {"task": second["runs"][0]["task"], "repeat": 0, "output_sha256": "2" * 64}
    ]
    merged = models.merge_results(first, second)
    shas = [r["candidate_sha256"] for r in merged["runs"] if r.get("variant")]
    assert shas == ["1" * 64, "2" * 64]
    assert models.summarize(merged, resamples=1)["matched"] == []
    same = models.merge_results(first, second | {"candidate_pool": [
        {"task": second["runs"][0]["task"], "repeat": 0, "output_sha256": "1" * 64}
    ]})
    [pair] = models.summarize(same, resamples=1)["matched"]
    assert (pair["a"], pair["b"], pair["candidates"]) == ("a", "b", 1)


def test_every_reviewer_reviews_the_one_pool_except_its_own_family():
    roster = [
        {"name": n, "family": f, "id": f"{f}.{n}", "tier": "t", "command": "unused"}
        for n, f in (("sonnet", "anthropic"), ("haiku", "anthropic"), ("gpt", "openai"))
    ]

    def ask_for(model):
        return lambda prompt: "[]" if prompt != REWRITE["prompt"] else (
            "Set min 10, max 5 for the pool."
        )

    results = models.execute([REWRITE], roster, 3, lambda t: [], ask_for=ask_for)
    pool = results["candidate_pool"]
    assert len(pool) == 9  # three authors, three repeats
    reviewers = {(c["author_model"], tuple(c["reviewers"])) for c in pool}
    assert reviewers == {
        ("sonnet", ("gpt",)),
        ("haiku", ("gpt",)),
        ("gpt", ("sonnet", "haiku")),
    }
    assert all(c["lost_facts"] == 2 for c in pool)  # the swapped limits
    reviews = [r for r in results["runs"] if r.get("variant") == "authored"]
    assert len(reviews) == results["planned_calls"] - 9 == 12
    assert all(r["family"] != r["author_family"] for r in reviews)
