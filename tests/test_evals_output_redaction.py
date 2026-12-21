"""Provider and engine output must be redacted before it is stored or raised."""

from __future__ import annotations

import json
import os
import shlex
import subprocess
import sys
from pathlib import Path

import pytest

from evals import diagrams, models, opencode_model, procs, runner, twins

REPO = Path(__file__).resolve().parents[1]

FAKE_KEY = "AKIAFAKEFAKEFAKE0000"
FAKE_SECRET = "FAKEsecretFAKEsecretFAKEsecretFAKEsecret00"
LEAK = f"AWS_ACCESS_KEY_ID={FAKE_KEY} AWS_SECRET_ACCESS_KEY={FAKE_SECRET}"


def python_command(script: str) -> str:
    return shlex.join([sys.executable, "-c", script])


def writes(stream: str, text: str, code: int = 0) -> str:
    return python_command(f"import sys; sys.{stream}.write({text!r}); sys.exit({code})")


def assert_clean(text: str) -> None:
    assert FAKE_KEY not in text
    assert FAKE_SECRET not in text


def engine(stdout: str, stderr: str, code: int) -> runner.Engine:
    script = (
        f"import sys; sys.stdout.write({stdout!r}); "
        f"sys.stderr.write({stderr!r}); sys.exit({code})"
    )
    return runner.Engine("fake", (sys.executable, "-c", script), runner.REPO_ROOT)


@pytest.mark.parametrize(
    ("stdout", "code"),
    [("not json", 0), (json.dumps({"no": "documents"}), 0), ("", 3)],
    ids=["no-report", "report-without-documents", "failed-exit"],
)
def test_engine_errors_do_not_echo_credentials_from_stderr(stdout, code):
    with pytest.raises(runner.EngineError) as caught:
        engine(stdout, LEAK, code).lint([])
    assert_clean(str(caught.value))
    assert "fake exited" in str(caught.value)


def test_diagram_engine_errors_do_not_echo_credentials_from_stderr():
    command = [
        sys.executable,
        "-c",
        f"import sys; sys.stderr.write({LEAK!r}); sys.exit(4)",
    ]
    with pytest.raises(diagrams.DiagramEvalError) as caught:
        diagrams.run_engine(command, [])
    assert_clean(str(caught.value))
    assert "engine exited 4" in str(caught.value)


def test_a_successful_model_answer_is_not_rewritten_in_memory():
    """The scorer reads the answer as written; only what is stored is redacted."""
    reply = models.command_ask(writes("stdout", f"Answer. {LEAK}"), attempts=1)("x")
    assert reply.text == f"Answer. {LEAK}"


REVIEW_TASK = {
    "id": "p1",
    "type": "rewrite",
    "role": "reviewer",
    "variant": "planted",
    "doc": "d",
    "genre": "g",
    "prompt": "review",
    "edits": [{"kind": "n", "sentence": "alpha beta gamma delta"}],
    "passage": "alpha beta gamma delta\nalpha beta gamma epsilon",
}
ROSTER = [{"name": "m", "family": "f", "tier": "t", "command": "unused"}]


def test_a_successful_model_answer_is_journaled_without_credentials(tmp_path):
    task, roster = REVIEW_TASK, ROSTER
    journal = models.Journal(tmp_path / "run.journal.jsonl")
    out = models.execute(
        [task],
        roster,
        3,
        lambda text: [],
        ask_for=lambda m: models.command_ask(writes("stdout", f"[] {LEAK}")),
        journal=journal,
    )
    assert_clean((tmp_path / "run.journal.jsonl").read_text("utf-8"))
    assert_clean(json.dumps(out))


def test_a_successful_twin_is_returned_without_credentials():
    text = twins.run_provider(writes("stdout", f"A twin. {LEAK}"), "prompt", 30)
    assert_clean(text)
    assert text.startswith("A twin.")


@pytest.mark.parametrize(
    "answer",
    [
        "Cache 40 items now. Use `max_retries` 3 times.",
        "Set max_tokens = 4096 and a token budget of 63.",
        "The token budget is 63.\nSecret sauce stays optional.",
        "See /Users/docs/policy.md for a 40-character-long-identifier-name-here.",
    ],
)
def test_ordinary_model_text_is_stored_unchanged(answer):
    reply = models.command_ask(writes("stdout", answer), attempts=1)("x")
    assert reply.text == answer


def crossing_the_boundary(limit: int) -> str:
    """Filler, then a key whose first 8 characters fall inside `limit`."""
    return ("x " * limit)[: limit - 8] + FAKE_KEY + " tail"


def test_a_credential_cut_by_the_stderr_limit_is_still_redacted():
    command = writes("stderr", crossing_the_boundary(300), code=3)
    with pytest.raises(models.CallFailed) as caught:
        models.command_ask(command, attempts=1)("x")
    assert FAKE_KEY[:8] not in str(caught.value)


def test_a_credential_cut_by_the_error_event_limit_is_still_redacted():
    event = json.dumps(
        {"type": "error", "error": {"message": crossing_the_boundary(300)}}
    )
    with pytest.raises(opencode_model.ModelCallError) as caught:
        opencode_model.parse_events(event)
    assert FAKE_KEY[:8] not in str(caught.value)


SCHEME_LEAKS = [
    ("Authorization: Bearer abc123def", "abc123def"),
    ("curl -H 'Authorization: Bearer lowercaseonly'", "lowercaseonly"),
    ('{"Authorization": "Basic dXNlcjpwYXNz"}', "dXNlcjpwYXNz"),
    ('{"password": "ab\\"cd-SECRETTAIL\\"ef"}', "SECRETTAIL"),
]


@pytest.mark.parametrize(("leak", "gone"), SCHEME_LEAKS)
def test_a_twin_with_a_standalone_scheme_is_returned_without_it(leak, gone):
    text = twins.run_provider(writes("stdout", f"A twin. {leak}"), "prompt", 30)
    assert gone not in text


@pytest.mark.parametrize(("leak", "gone"), SCHEME_LEAKS)
def test_a_journaled_answer_with_a_standalone_scheme_is_stored_without_it(
    tmp_path, leak, gone
):
    path = tmp_path / "run.journal.jsonl"
    models.execute(
        [REVIEW_TASK],
        ROSTER,
        3,
        lambda text: [],
        ask_for=lambda m: models.command_ask(writes("stdout", f"[] {leak}")),
        journal=models.Journal(path),
    )
    assert gone not in path.read_text("utf-8")


BODY = "MIIEvQIBADANBgkqhkiG9w0BAQEFAASCBKcwggSjAgEAAoIBAQC7FAKEFAKEFAKE"


def pem(kind: str, complete: bool = True) -> str:
    block = f"-----BEGIN {kind}-----\n{BODY}\n{BODY}\n"
    return block + (f"-----END {kind}-----" if complete else "")


def stored_answer(tmp_path, text: str) -> str:
    path = tmp_path / "pem.journal.jsonl"
    models.Journal(path).record("job", text, None, 1)
    return json.loads(path.read_text("utf-8"))["answer"]


@pytest.mark.parametrize(
    "kind",
    ["PRIVATE KEY", "RSA PRIVATE KEY", "OPENSSH PRIVATE KEY", "ENCRYPTED PRIVATE KEY"],
)
def test_a_complete_private_key_is_removed_and_the_text_around_it_survives(
    tmp_path, kind
):
    stored = stored_answer(tmp_path, f"Before the key.\n{pem(kind)}\nAfter the key.")
    assert BODY not in stored
    assert "BEGIN" not in stored
    assert stored.startswith("Before the key.\n")
    assert stored.endswith("\nAfter the key.")


def test_a_truncated_private_key_is_removed_and_the_text_before_it_survives(tmp_path):
    stored = stored_answer(
        tmp_path, f"Before the key.\n{pem('PRIVATE KEY', complete=False)}"
    )
    assert BODY not in stored
    assert stored.startswith("Before the key.\n")


@pytest.mark.parametrize("complete", [True, False], ids=["complete", "truncated"])
def test_a_private_key_in_a_journaled_answer_is_stored_without_its_body(
    tmp_path, complete
):
    path = tmp_path / "run.journal.jsonl"
    models.execute(
        [REVIEW_TASK],
        ROSTER,
        3,
        lambda text: [],
        ask_for=lambda m: models.command_ask(
            writes("stdout", f"[] {pem('PRIVATE KEY', complete)}")
        ),
        journal=models.Journal(path),
    )
    stored = path.read_text("utf-8")
    assert BODY not in stored
    assert "BEGIN PRIVATE KEY" not in stored


# --- sinks of successful output: stored reasons, matched text, adapter answers ------


def report_engine(report: dict) -> runner.Engine:
    script = f"import sys; sys.stdout.write({json.dumps(report)!r})"
    return runner.Engine("fake", (sys.executable, "-c", script), runner.REPO_ROOT)


def finding(matched: str) -> dict:
    return {
        "rule_id": "r.one",
        "line": 1,
        "severity": "warning",
        "matched_text": matched,
    }


def test_an_unchecked_note_with_a_credential_is_stored_without_it():
    report = {
        "documents": [
            {"unchecked": [f"rule r.two could not run: {LEAK}"], "findings": []}
        ]
    }
    with pytest.raises(models.LintIncomplete) as caught:
        models.make_linter(report_engine(report))("text")
    assert_clean(str(caught.value))
    assert "rule r.two could not run" in str(caught.value)


def test_engine_matched_text_with_a_credential_is_stored_without_it():
    report = {"documents": [{"findings": [finding(f"use {LEAK} here")]}]}
    found = models.make_linter(report_engine(report))("text")
    assert_clean(json.dumps(found))
    assert found[0]["text"].startswith("use ")


def test_ordinary_matched_text_is_unchanged():
    report = {
        "documents": [{"findings": [finding("delve into the max_tokens setting")]}]
    }
    found = models.make_linter(report_engine(report))("text")
    assert found[0]["text"] == "delve into the max_tokens setting"


def test_diagram_matched_text_with_a_credential_is_stored_without_it():
    labels = {"s": {"labels": []}}
    findings = {
        "s": [
            {"rule": "diagram.note-long", "line": 2, "matched": f"note {LEAK}"},
        ]
    }
    counts = diagrams.score(labels, findings)
    stored = counts["diagram.note-long"]["false_positives"]
    assert len(stored) == 1
    assert_clean(json.dumps(stored))


def test_diagram_matched_text_still_pairs_with_its_label():
    labels = {"s": {"labels": [{"rule": "diagram.note-long", "text": "long note"}]}}
    findings = {
        "s": [{"rule": "diagram.note-long", "line": 2, "matched": "a long note"}]
    }
    assert diagrams.score(labels, findings)["diagram.note-long"]["matched"] == 1


def test_adapter_answers_are_returned_without_credentials():
    events = [
        {"type": "text", "part": {"text": "Answer with AKIAFAKE"}},
        {"type": "text", "part": {"text": "FAKEFAKE0000 inside."}},
    ]
    stream = "\n".join(json.dumps(e) for e in events)
    text = opencode_model.parse_events(stream)
    assert_clean(text)
    assert text.startswith("Answer with")


def test_ordinary_adapter_answers_are_unchanged():
    stream = json.dumps({"type": "text", "part": {"text": "Set max_tokens = 4096."}})
    assert opencode_model.parse_events(stream) == "Set max_tokens = 4096."


CAMEL_JSON = (
    '{"sessionToken": "FAKEsess1234", "accessToken": "FAKEacc5678", '
    '"refreshToken": "FAKErefr9012", "SessionToken": "FAKEcap3456", "limit": 63}'
)
CAMEL_VALUES = ["FAKEsess1234", "FAKEacc5678", "FAKErefr9012", "FAKEcap3456"]


def test_camel_case_token_fields_in_adapter_json_lose_their_values():
    stream = json.dumps({"type": "text", "part": {"text": f"Creds: {CAMEL_JSON}"}})
    text = opencode_model.parse_events(stream)
    assert not any(v in text for v in CAMEL_VALUES)
    assert '"limit": 63' in text


def test_camel_case_token_fields_in_a_journaled_answer_lose_their_values(tmp_path):
    path = tmp_path / "run.journal.jsonl"
    models.execute(
        [REVIEW_TASK],
        ROSTER,
        3,
        lambda text: [],
        ask_for=lambda m: models.command_ask(writes("stdout", f"[] {CAMEL_JSON}")),
        journal=models.Journal(path),
    )
    stored = path.read_text("utf-8")
    assert not any(v in stored for v in CAMEL_VALUES)


RANDOM = "Zk3Qw9Xe7Lm2Vb8Rt5Yn1Hc4Ja6Gd0"
B64 = "QWxhZGRpbjpvcGVuIHNlc2FtZTEyMzQ1Njc4OTBhYmNkZWY="
HEX_MIXED = "9F86d081884C7d659A2feaa0c55ad015A3bf4f1b2b0b822cd15d6c15b0f00a08"

SHAPE_LEAKS = [
    "ghp_" + "aB3dE5gH7jK9mN1pQ3sT5vW7yZ9bC1dE3fG5",
    "github_pat_" + "11ABCDEFG0abcdefghij_klmnopqrstuvwxyz0123456789",
    "glpat-" + "abcdefghij0123456789",
    "xoxb-" + "123456789012-abcdefghijkl",
    "sk-proj-" + "abcDEF0123456789abcdefGHIJ",
    "sk_live_" + "abcdefghijklmnop0123",
    "AIza" + "SyA-abcdefghijklmnopqrstuvwxyz01234",
    "eyJhbGciOiJIUzI1NiJ9.eyJzdWIiOiIxMjM0NTY3ODkwIn0.abc_def-123",
]


@pytest.mark.parametrize("leak", SHAPE_LEAKS)
def test_vendor_and_random_credential_shapes_are_removed(leak):
    assert leak not in procs.redact_credentials(f"see {leak} here")


@pytest.mark.parametrize("leak", SHAPE_LEAKS)
def test_replayed_text_matches_fresh_text_for_credential_shapes(leak):
    once = procs.redact_credentials(f"see {leak} here")
    assert procs.redact_credentials(once) == once


@pytest.mark.parametrize(
    "text",
    [
        "Authorization was sent as bearer lowercaseonlyvalue123 earlier",
        "retry with bearer abcdefghijklmnopqrstuvwxyz",
    ],
)
def test_a_bearer_value_outside_a_header_is_removed(text):
    cleaned = procs.redact_credentials(text)
    assert "lowercaseonlyvalue123" not in cleaned
    assert "abcdefghijklmnopqrstuvwxyz" not in cleaned
    assert cleaned.count("bearer <redacted>") == 1


@pytest.mark.parametrize(
    "text",
    [
        "Set max_tokens = 4096 and sk-learn plus ghp alone.",
        "The bearer of bad news said so.",
        "sha 9f86d081884c7d659a2feaa0c55ad015a3bf4f1b2b0b822cd15d6c15b0f00a08 ok",
        "See /Users/docs/AbcDefGhiJklMnoPqrStuVwx1234/policy.md and snake_case_identifier_12345678",
        "ThisIsAVeryLongCamelCaseIdentifierName here",
        "Fixture " + B64 + " and digest " + HEX_MIXED + " stay.",
        "## Bearer\n\n./fixtures/model-weights.safetensors",
        "key_name: " + HEX_MIXED,
        "client_secret: " + HEX_MIXED,
    ],
)
def test_ordinary_text_is_unchanged_by_the_shape_rules(text):
    assert procs.redact_credentials(text) == text


@pytest.mark.parametrize(
    "text",
    [
        f"client_secret: {RANDOM}",
        f"my_key = {RANDOM}",
        f'{{"apiKey": "{RANDOM}"}}',
        f"Set the client_secret: {RANDOM}.",
        f"Use my_token={RANDOM}. Then retry.",
    ],
)
def test_a_random_value_in_credential_context_is_removed(text):
    cleaned = procs.redact_credentials(text)
    assert RANDOM not in cleaned
    assert "<redacted>" in cleaned


def test_a_trailing_period_after_a_credential_keeps_the_sentence():
    assert procs.redact_credentials(f"Use my_token={RANDOM}. Then retry.") == (
        "Use my_token=<redacted>. Then retry."
    )


def test_a_bearer_scheme_and_value_must_share_a_line():
    text = "## Bearer\n\n./fixtures/model-weights.safetensors"
    assert procs.redact_credentials(text) == text
    assert "<redacted>" in procs.redact_credentials("Bearer abcdefghijklmnopqrstuvwxyz")


def test_policy_one_keeps_the_original_rules():
    text = f"my_key: {RANDOM} and ghp_{'aB3dE5gH7j' * 4}"
    assert procs.redact_credentials(text, 1) == text
    assert procs.redact_credentials(text, 2) != text
    with pytest.raises(ValueError):
        procs.redact_credentials(text, 99)


FIXTURE_TASK = {
    "id": "t0",
    "type": "update",
    "role": "author",
    "doc": "d",
    "genre": "g",
    "prompt": "Update the passage",
    "source": f"Cache 40 items. Fixture {B64} has digest {HEX_MIXED}.",
    "expected": [],
}


def test_a_preserved_fixture_scores_through_the_adapter_as_it_does_unredacted():
    answer = f"Cache 40 items. Fixture {B64} has digest {HEX_MIXED}. Done."
    stream = json.dumps({"type": "text", "part": {"text": answer}})
    assert opencode_model.parse_events(stream) == answer
    out = models.execute(
        [FIXTURE_TASK],
        ROSTER,
        3,
        lambda text: [],
        ask_for=lambda m: lambda prompt: opencode_model.parse_events(stream),
    )
    expected = models.score_author(FIXTURE_TASK, answer, lambda text: [])
    assert all(r["score"] == expected for r in out["runs"])
    assert expected["facts_lost"] == 0


def old_journal_lines(path):
    """Strip the policy field, as a journal written before policies has it."""
    lines = [json.loads(x) for x in path.read_text("utf-8").splitlines()]
    for line in lines:
        line.pop("redaction_policy", None)
    path.write_text("".join(json.dumps(x, sort_keys=True) + "\n" for x in lines))


def test_an_old_journal_resumes_with_zero_repeat_calls(tmp_path, monkeypatch):
    rewrite = dict(FIXTURE_TASK, type="rewrite", prompt="Rewrite the passage")
    rewrite["source"] = "Cache 40 items."
    two = [
        {"name": "a", "family": "anthropic", "id": "anthropic.a", "tier": "t", "command": "unused"},
        {"name": "b", "family": "openai", "id": "openai.b", "tier": "t", "command": "unused"},
    ]
    answer = f"Cache 40 items. my_key: {RANDOM} now."
    calls: list[str] = []

    def ask_for(model):
        def ask(prompt):
            calls.append(prompt)
            return answer if prompt == rewrite["prompt"] else "[]"

        return ask

    path = tmp_path / "run.journal.jsonl"
    with monkeypatch.context() as patch:
        patch.setattr(procs, "REDACTION_POLICY", 1)
        models.execute(
            [rewrite],
            two,
            3,
            lambda t: [],
            ask_for=ask_for,
            journal=models.Journal(path),
        )
    old_journal_lines(path)
    first_run = len(calls)
    assert first_run == 12  # six rewrites, six reviews

    journal = models.Journal(path)
    assert {journal.policy_of(e["job"]) for e in journal.executions()} == {1}
    models.execute([rewrite], two, 3, lambda t: [], ask_for=ask_for, journal=journal)
    assert len(calls) == first_run  # no repeat paid call
    assert models.Journal(tmp_path / "new.jsonl").policy == procs.REDACTION_POLICY


GHP = "ghp_" + "aB3dE5gH7jK9mN1pQ3sT5vW7yZ9bC1dE3fG5"


def test_a_partial_old_journal_redacts_new_replies_with_the_current_policy(
    tmp_path, monkeypatch
):
    rewrite = dict(FIXTURE_TASK, type="rewrite", prompt="Rewrite the passage")
    rewrite["source"] = "Cache 40 items."
    two = [
        {"name": "a", "family": "anthropic", "id": "anthropic.a", "tier": "t", "command": "unused"},
        {"name": "b", "family": "openai", "id": "openai.b", "tier": "t", "command": "unused"},
    ]
    answer = f"Cache 40 items. my_key: {RANDOM} now."
    calls: list[str] = []
    reviews_fail = True

    def ask_for(model):
        def ask(prompt):
            calls.append(prompt)
            if prompt == rewrite["prompt"]:
                return answer
            if reviews_fail:
                raise models.ModelEvalError("stopped")
            return f"[] token leaked as {GHP}"

        return ask

    path = tmp_path / "run.journal.jsonl"
    with monkeypatch.context() as patch:
        patch.setattr(procs, "REDACTION_POLICY", 1)
        models.execute(
            [rewrite], two, 3, lambda t: [], ask_for=ask_for, journal=models.Journal(path)
        )
    old_journal_lines(path)
    old_prompts = [p for p in calls if p != rewrite["prompt"]]
    assert len(old_prompts) == 6 and all(RANDOM in p for p in old_prompts)

    reviews_fail = False
    calls.clear()
    out = models.execute(
        [rewrite], two, 3, lambda t: [], ask_for=ask_for, journal=models.Journal(path)
    )
    # The six rewrites replay under policy 1, so the review prompts are unchanged.
    assert sorted(calls) == sorted(old_prompts)
    stored = path.read_text("utf-8")
    assert GHP not in stored
    assert GHP not in json.dumps(out)
    new = [json.loads(x) for x in stored.splitlines()][-12:]
    assert {x["redaction_policy"] for x in new} == {procs.REDACTION_POLICY}
    assert sum("<key>" in x.get("answer", "") for x in new) == 6


def test_an_unknown_policy_anywhere_in_a_journal_is_refused(tmp_path):
    path = tmp_path / "run.journal.jsonl"
    lines = [
        {"job": "j1", "answer": "", "error": None, "attempts": 1},
        {"job": "j2", "answer": "", "error": None, "attempts": 1},
        {"job": "j3", "answer": "", "error": None, "attempts": 1},
    ]
    lines[0]["redaction_policy"] = 99
    lines[1]["redaction_policy"] = procs.REDACTION_POLICY
    path.write_text("".join(json.dumps(x) + "\n" for x in lines))
    with pytest.raises(models.ModelEvalError, match="line 1 uses redaction policy 99"):
        models.Journal(path)
    lines[0]["redaction_policy"] = 1
    path.write_text("".join(json.dumps(x) + "\n" for x in lines))
    journal = models.Journal(path)
    assert [journal.policy_of(j) for j in ("j1", "j2", "j3", "new")] == [
        1,
        procs.REDACTION_POLICY,
        1,
        procs.REDACTION_POLICY,
    ]


@pytest.mark.parametrize("joiner", ["-", "."])
def test_redaction_of_long_dotted_and_hyphenated_text_finishes_and_keeps_it(joiner):
    # 200,000 joined parts: linear redaction takes well under a second, and the quadratic
    # scan this guards against needs on the order of 10^11 steps, so it cannot finish.
    # The call runs in a child process; the wait bounds a hang, not a speed.
    code = (
        "import sys\n"
        "from evals import procs\n"
        f"text = {joiner!r}.join(['ab'] * 200_000)\n"
        "sys.exit(0 if procs.redact_credentials(text) == text else 3)\n"
    )
    try:
        done = subprocess.run(
            [sys.executable, "-c", code], cwd=REPO, timeout=120, check=False
        )
    except subprocess.TimeoutExpired:
        pytest.fail("hung: redaction of long joined text did not finish (quadratic scan?)")
    assert done.returncode == 0, "redaction changed text that holds no credential"


@pytest.mark.parametrize(
    "answer",
    [
        "Load it with Bearer ./fixtures/model-weights.safetensors today.",
        "Load it with Bearer ../fixtures/model-weights.safetensors today.",
        "Load it with Bearer /srv/fixtures/model-weights.safetensors today.",
        "Load it with Bearer ~/fixtures/model-weights.safetensors today.",
        "Load it with Bearer fixtures/model-weights.safetensors today.",
    ],
)
def test_a_path_after_bearer_passes_the_adapter_unchanged(answer):
    stream = json.dumps({"type": "text", "part": {"text": answer}})
    assert opencode_model.parse_events(stream) == answer


def test_a_bearer_token_at_the_end_of_a_sentence_keeps_its_period():
    answer = "Send Bearer abcdefghijklmnopqrstuvwxyz0123. Then retry."
    stream = json.dumps({"type": "text", "part": {"text": answer}})
    assert opencode_model.parse_events(stream) == "Send Bearer <redacted>. Then retry."


WRAPPED_HEADERS = [
    "Send it.\nAuthorization: Basic\n  dXNlcjpwYXNzd29yZA==\nThe next line stays.",
    "Send it.\nAuthorization:\n\tBasic dXNlcjpwYXNzd29yZA==\nThe next line stays.",
    "Send it.\nProxy-Authorization: Digest username=u,\n  dXNlcjpwYXNzd29yZA==\n"
    "The next line stays.",
]


@pytest.mark.parametrize("text", WRAPPED_HEADERS)
def test_a_wrapped_authorization_header_loses_its_value_in_the_adapter(text):
    stream = json.dumps({"type": "text", "part": {"text": text}})
    cleaned = opencode_model.parse_events(stream)
    assert "dXNlcjpw" not in cleaned
    assert cleaned.endswith("<redacted>\nThe next line stays.")
    assert procs.redact_credentials(cleaned) == cleaned


@pytest.mark.parametrize("text", WRAPPED_HEADERS)
def test_a_wrapped_authorization_header_is_journaled_without_its_value(tmp_path, text):
    path = tmp_path / "run.journal.jsonl"
    models.execute(
        [REVIEW_TASK],
        ROSTER,
        3,
        lambda t: [],
        ask_for=lambda m: models.command_ask(writes("stdout", f"[] {text}")),
        journal=models.Journal(path),
    )
    stored = path.read_text("utf-8")
    assert "dXNlcjpw" not in stored
    assert "The next line stays." in stored


@pytest.mark.parametrize("end", ["", "."])
@pytest.mark.parametrize(
    ("value", "removed"),
    [
        ("a" * 23, False),
        ("a" * 24, True),
        ("a" * 14 + "1", False),
        ("a" * 15 + "1", True),
    ],
)
def test_bare_bearer_cutoffs_read_the_value_without_its_period(value, removed, end):
    text = f"Send Bearer {value}{end}"
    cleaned = procs.redact_credentials(text)
    assert cleaned == (f"Send Bearer <redacted>{end}" if removed else text)


def test_a_boolean_policy_anywhere_in_a_journal_is_refused(tmp_path):
    path = tmp_path / "run.journal.jsonl"
    lines = [
        {"job": "j1", "answer": "", "error": None, "attempts": 1},
        {"job": "j2", "answer": "", "error": None, "attempts": 1},
    ]
    lines[0]["redaction_policy"] = True
    lines[1]["redaction_policy"] = procs.REDACTION_POLICY
    path.write_text("".join(json.dumps(x) + "\n" for x in lines))
    with pytest.raises(models.ModelEvalError, match="line 1 uses redaction policy True"):
        models.Journal(path)
    with pytest.raises(ValueError):
        procs.redact_credentials("x", True)


BEARER_VALUE = "abcdefghijklmnopqrstuvwx1234"
BEARER_SOURCE = f"Cache 40 items. Send Bearer {BEARER_VALUE} to the API."


@pytest.fixture
def adapter_command(tmp_path, monkeypatch):
    """The real adapter as a model command, over a fake `opencode` that echoes."""
    bin_dir = tmp_path / "bin"
    bin_dir.mkdir()
    stream = json.dumps({"type": "text", "part": {"text": BEARER_SOURCE}})
    fake = bin_dir / "opencode"
    fake.write_text(
        f"#!{sys.executable}\nimport sys\nsys.stdin.read()\nprint({stream!r})\n"
    )
    fake.chmod(0o755)
    monkeypatch.setenv("PATH", f"{bin_dir}:{os.environ['PATH']}")
    monkeypatch.setenv("PYTHONPATH", str(runner.REPO_ROOT))
    return shlex.join(
        [sys.executable, "-m", "evals.opencode_model", "--model", "m"]
        + ["--aws-region", "r"]
    )


def test_an_echoed_bearer_source_scores_unchanged_through_the_adapter(
    tmp_path, adapter_command
):
    task = dict(FIXTURE_TASK, type="rewrite", prompt="Rewrite the passage")
    task["source"] = BEARER_SOURCE
    path = tmp_path / "run.journal.jsonl"
    out = models.execute(
        [task],
        ROSTER,
        3,
        lambda t: [],
        ask_for=lambda m: models.command_ask(adapter_command, attempts=1),
        journal=models.Journal(path),
    )
    assert len(out["runs"]) == 3
    assert all(r["score"]["unchanged"] is True for r in out["runs"])
    assert all(r["score"]["success"] is False for r in out["runs"])
    assert BEARER_VALUE not in path.read_text("utf-8")
    assert BEARER_VALUE not in json.dumps(out)


def test_the_adapter_writes_only_the_redacted_answer_to_stdout(adapter_command):
    proc = procs.run_group(shlex.split(adapter_command), input="x", timeout=60)
    assert proc.returncode == 0
    assert BEARER_VALUE not in proc.stdout + proc.stderr
    assert "Send Bearer <redacted> to the API." in proc.stdout


def test_redact_credentials_replaces_a_nested_object_with_a_json_string():
    text = json.dumps(
        {"access_token": {"value": "x", "token": "hunter2hunter2"}, "n": 1}
    )
    out = procs.redact_credentials(text)
    assert json.loads(out) == {"access_token": "<redacted>", "n": 1}


def test_redact_credentials_is_idempotent_for_an_object_with_a_numeric_token():
    text = json.dumps({"access_token": {"token": 123456789}, "n": 1})
    once = procs.redact_credentials(text)
    assert json.loads(once) == {"access_token": "<redacted>", "n": 1}
    assert procs.redact_credentials(once) == once


def test_redact_credentials_drops_a_credential_under_a_generic_value_key():
    text = json.dumps({"access_token": {"value": "hunter2hunter2"}})
    out = procs.redact_credentials(text)
    assert "hunter2hunter2" not in out
    assert "value" not in out
    assert json.loads(out) == {"access_token": "<redacted>"}


def test_redact_credentials_redacts_an_object_prefix_with_trailing_text_as_policy_1():
    text = 'API_KEY={"a": 1}hunter2hunter2'
    out = procs.redact_credentials(text)
    assert out == procs.redact_credentials(text, policy=1)
    assert out == 'API_KEY=<redacted>"a": 1}hunter2hunter2'


def test_a_second_redaction_pass_keeps_the_resumed_review_job_id():
    # Resume redacts the stored answer again; the review prompt and its job id
    # come from that copy, so a changed second pass would repeat a paid call.
    answer = json.dumps({"access_token": {"token": 123456789}, "n": 1})
    task = {
        "id": "rewrite-1",
        "type": "rewrite",
        "role": "author",
        "doc": "doc.md",
        "genre": "docs",
        "source": "The access token lasts 3600 seconds.",
    }
    once = procs.redact_credentials(answer)
    twice = procs.redact_credentials(once)
    first = models.authored_review_task(task, once)
    second = models.authored_review_task(task, twice)
    assert models.review_job_id(first, "a", "b", 0) == models.review_job_id(
        second, "a", "b", 0
    )


def test_redact_credentials_redacts_a_brace_prefixed_bare_value():
    out = procs.redact_credentials("API_KEY={hunter2hunter2}")
    assert "hunter2hunter2" not in out
    assert out == "API_KEY=<redacted>}"
