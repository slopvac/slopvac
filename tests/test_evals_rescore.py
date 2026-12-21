"""`models rescore`: an archived run scored again by the current scorers, asking no model.

The journal here has the format of the archived pre-15.24 journals (branch
`evals/raw-journals-data`): lines of `job`, `answer`, `error` and `attempts`
only, with no scorer identity line and no redaction policy. A stale score line of
scorer 15.19 is added; the rescore must ignore it.
"""

from __future__ import annotations

import json

import pytest

from evals import __main__ as cli
from evals import models, procs

SOURCE = "Set min 5, max 10 for the pool."
SWAPPED = "Set min 10, max 5 for the pool."
TASK = {
    "id": "a1",
    "type": "rewrite",
    "role": "author",
    "doc": "d",
    "genre": "g",
    "prompt": "Rewrite the passage: " + SOURCE,
    "source": SOURCE,
    "rule": "r",
}
# A results file names no model id, so the family comes from the name.
A, B = "claude-x", "gpt-x"
MODELS = [
    {"name": A, "family": "anthropic", "tier": "t"},
    {"name": B, "family": "openai", "tier": "t"},
]
# Under the lexical scorer the swapped limits kept every number, so it passed.
LEGACY_SCORE = {"success": True, "fact_rate": 1.0, "facts_lost": 0}


def no_findings(text):
    return []


def archive(tmp_path, *, drop_review=False):
    """A results file and its pre-15.24 journal: a and b each rewrote three times
    and reviewed the other's rewrites with no finding."""
    lines = []
    review = models.authored_review_task(TASK, SWAPPED)
    for repeat in range(models.MIN_REPEATS):
        for author in (A, B):
            job = models.job_id("task", author, TASK["prompt"], repeat)
            lines.append({"job": job, "answer": SWAPPED, "error": None, "attempts": 1})
            lines.append(
                {"kind": "score", "job": job, "scorer_version": "15.19", "score": LEGACY_SCORE}
            )
        for author, reviewer in ((A, B), (B, A)):
            if drop_review and reviewer == A and repeat == 2:
                continue
            job = models.review_job_id(review, author, reviewer, repeat)
            lines.append({"job": job, "answer": "[]", "error": None, "attempts": 1})
    journal = tmp_path / "run.journal.jsonl"
    journal.write_text("".join(json.dumps(line) + "\n" for line in lines))
    results = {
        "schema": models.RESULTS_SCHEMA,
        "scorer_version": "15.19",
        "date": "2026-11-14",
        "prompt_version": models.PROMPT_VERSION,
        "tasks_sha256": models.tasks_digest([TASK]),
        "repeats": models.MIN_REPEATS,
        "invocations": 12,
        "models": MODELS,
        "runs": [],
    }
    path = tmp_path / "run.json"
    path.write_text(json.dumps(results))
    return path, journal


@pytest.fixture
def no_model(monkeypatch):
    """Every way to reach a model or adapter command raises."""
    calls = []

    def refuse(*args, **kwargs):
        calls.append(args)
        raise AssertionError("rescore reached a model command")

    monkeypatch.setattr(models, "command_ask", refuse)
    monkeypatch.setattr(procs, "run_group", refuse)
    return calls


def rescore(path, journal):
    return models.rescore(
        models.load(path), models.ArchivedJournal(journal), [TASK], no_findings
    )


def test_a_pre_15_24_journal_is_rescored_by_the_new_oracle_with_no_model_call(
    tmp_path, no_model
):
    path, journal = archive(tmp_path)
    before = journal.read_bytes()
    out = rescore(path, journal)
    assert no_model == []
    assert journal.read_bytes() == before
    assert out["scorer_version"] == models.SCORER_VERSION == "15.24"
    assert out["rescored_from"]["scorer_version"] == "15.19"
    authors = [r for r in out["runs"] if r["role"] == "author"]
    assert len(authors) == 6
    for row in authors:
        # The structured oracle reads the swapped bounds; the stored 15.19 score
        # (success) is ignored.
        assert row["score"]["success"] is False
        assert row["score"]["facts_lost"] == 2
        assert row["scorer_version"] == "15.24"
    reviews = [r for r in out["runs"] if r.get("variant") == "authored"]
    assert {(r["author_model"], r["model"]) for r in reviews} == {(A, B), (B, A)}
    assert all(r["score"]["planted"] == 2 and r["score"]["found"] == 0 for r in reviews)
    assert out["invocations"] == 12  # the archived spend; the rescore adds none


def test_a_missing_raw_answer_stops_the_rescore_before_any_model_call(
    tmp_path, no_model
):
    path, journal = archive(tmp_path, drop_review=True)
    with pytest.raises(models.ModelEvalError, match="no archived answer for job"):
        rescore(path, journal)
    assert no_model == []


def test_a_missing_author_answer_is_named_before_the_replay(tmp_path, no_model):
    path, journal = archive(tmp_path)
    kept = [line for line in journal.read_text().splitlines() if "kind" in line]
    journal.write_text("\n".join(kept) + "\n")
    with pytest.raises(models.ModelEvalError, match="no archived answer for 6 jobs"):
        rescore(path, journal)
    assert no_model == []


def test_a_task_set_of_another_hash_is_refused(tmp_path, no_model):
    path, journal = archive(tmp_path)
    with pytest.raises(models.ModelEvalError, match="pass them with --tasks"):
        models.rescore(
            models.load(path),
            models.ArchivedJournal(journal),
            [TASK | {"source": "other"}],
            no_findings,
        )


def test_the_command_reads_the_journal_beside_the_results_and_writes_only_out(
    tmp_path, monkeypatch, no_model
):
    path, journal = archive(tmp_path)
    tasks = tmp_path / "tasks.json"
    tasks.write_text(json.dumps([TASK]))
    monkeypatch.setattr(models, "memory_engine", lambda spec: (None, "slopvac 3.0 fp"))
    monkeypatch.setattr(models, "make_linter", lambda engine: no_findings)
    before = {p: p.read_bytes() for p in (path, journal, tasks)}
    out = tmp_path / "rescored.json"
    argv = ["models", "rescore", str(journal), "--tasks", str(tasks), "--out", str(out)]
    assert cli.main(argv) == 0
    assert {p: p.read_bytes() for p in before} == before
    written = json.loads(out.read_text())
    assert (written["scorer_version"], written["engine"]) == ("15.24", "slopvac 3.0 fp")
    assert no_model == []
    # --out may not name an input.
    assert cli.main([*argv[:-1], str(journal)]) == 2
    assert journal.read_bytes() == before[journal]


@pytest.mark.parametrize("via", ["path", "symlink"])
def test_out_may_not_name_a_file_the_default_task_builder_reads(
    tmp_path, monkeypatch, no_model, via
):
    """With no --tasks the rescore builds its tasks from the manifest, so --out
    may not name it, directly or through a link."""
    path, journal = archive(tmp_path)
    manifest = tmp_path / "manifest.json"
    manifest.write_bytes(cli.lib.MANIFEST_PATH.read_bytes())
    before = manifest.read_bytes()
    monkeypatch.setattr(cli.lib, "MANIFEST_PATH", manifest)
    monkeypatch.setattr(models, "build_tasks", lambda *a, **k: [TASK])
    monkeypatch.setattr(models, "memory_engine", lambda spec: (None, "slopvac 3.0 fp"))
    monkeypatch.setattr(models, "make_linter", lambda engine: no_findings)
    out = manifest
    if via == "symlink":
        out = tmp_path / "link.json"
        out.symlink_to(manifest)
    assert cli.main(["models", "rescore", str(journal), "--out", str(out)]) == 2
    assert manifest.read_bytes() == before
    assert no_model == []


LEGACY_PLANTED = {
    "id": "p1",
    "type": "rewrite",
    "role": "reviewer",
    "variant": "planted",
    "doc": "d",
    "genre": "g",
    "prompt": (
        "Review the candidate.\n\nOriginal:\nThe queue holds 64 jobs.\n\n"
        "Candidate:\nThe queue holds 68 jobs.\n\nAnswer with a JSON list of findings."
    ),
    "edits": [{"kind": "number", "sentence": "The queue holds 68 jobs."}],
}


def test_a_rescored_legacy_task_set_can_be_rescored_again_with_the_same_tasks(
    tmp_path, no_model
):
    """The archived task-set hash is kept, though a legacy planted task gains its
    passage for the scorers, so the same --tasks rescores the output again."""
    lines = [
        {
            "job": models.job_id("task", model, LEGACY_PLANTED["prompt"], repeat),
            "answer": "[]",
            "error": None,
            "attempts": 1,
        }
        for repeat in range(models.MIN_REPEATS)
        for model in (A, B)
    ]
    journal = tmp_path / "run.journal.jsonl"
    journal.write_text("".join(json.dumps(line) + "\n" for line in lines))
    digest = models.tasks_digest([LEGACY_PLANTED])
    results = {
        "schema": models.RESULTS_SCHEMA,
        "scorer_version": "15.19",
        "date": "2026-11-14",
        "prompt_version": models.PROMPT_VERSION,
        "tasks_sha256": digest,
        "repeats": models.MIN_REPEATS,
        "invocations": 6,
        "models": MODELS,
        "runs": [],
    }
    first = models.rescore(
        results, models.ArchivedJournal(journal), [LEGACY_PLANTED], no_findings
    )
    second = models.rescore(
        first, models.ArchivedJournal(journal), [LEGACY_PLANTED], no_findings
    )
    assert first["tasks_sha256"] == second["tasks_sha256"] == digest
    assert no_model == []
