"""SDK behaviour, seen from the wire."""

import time

import pytest
from conftest import script
from slopvac_plugin import Plugin
from slopvac_plugin.conformance.cases import error_of, handshake, host_params, result_of
from slopvac_plugin.conformance.session import CaseFailure

DOC = {"id": "d1", "text": "héllo"}  # 6 bytes


def tag_params(hook: str, **extra) -> dict:
    return {"tagger": hook, "documents": [DOC], **extra}


def raw_frame(body: bytes) -> bytes:
    return b"Content-Length: %d\r\n\r\n" % len(body) + body


def test_reply_lists_registered_hooks_and_defaults_max_in_flight_to_one(start):
    s = start(script("all_hooks_plugin.py"))
    reply = handshake(s)
    assert reply["capabilities"]["hooks"] == [
        {"kind": "tagger", "id": "words"},
        {"kind": "extractor", "id": "lines"},
        {"kind": "reporter", "id": "plain"},
        {"kind": "fixer", "id": "upper"},
        {"kind": "scorer", "id": "count"},
        {"kind": "provider", "id": "echo"},
        {"kind": "recipe", "id": "files"},
    ]
    assert reply["capabilities"]["requiresNetwork"] is True
    assert reply["limits"]["maxInFlight"] == 1


@pytest.mark.parametrize(
    ("proposed", "expected"),
    [(65536, 65536), (16 * 1024 * 1024, 16 * 1024 * 1024), (10**9, 16 * 1024 * 1024)],
)
def test_message_limit_is_the_lower_of_host_and_plugin(start, proposed, expected):
    s = start(script("all_hooks_plugin.py"))
    reply = result_of(s.request("initialize", host_params(max_message_bytes=proposed)))
    assert reply["limits"]["maxMessageBytes"] == expected


def test_a_host_protocol_version_above_the_api_range_negotiates_version_1(start):
    from slopvac_plugin.models import InitializeParams

    params = host_params(highest=2**32)
    InitializeParams.model_validate(params)
    s = start(script("all_hooks_plugin.py"))
    reply = result_of(s.request("initialize", params))
    assert reply["protocolVersion"] == 1


def test_duplicate_key_is_a_framing_error_and_the_plugin_exits_1(start):
    s = start(script("all_hooks_plugin.py"))
    s.send_bytes(
        raw_frame(b'{"jsonrpc":"2.0","jsonrpc":"2.0","id":1,"method":"initialize"}')
    )
    assert s.wait(5) == 1


def test_invalid_json_gets_parse_error_with_null_id_and_the_plugin_goes_on(start):
    s = start(script("all_hooks_plugin.py"))
    s.send_bytes(raw_frame(b"{not json"))
    reply = s.next_frame()
    assert reply["id"] is None
    error_of(reply, -32700, "parse-error")
    handshake(s)


def test_top_level_array_gets_invalid_request(start):
    s = start(script("all_hooks_plugin.py"))
    s.send_bytes(raw_frame(b'[{"jsonrpc":"2.0","id":1,"method":"initialize"}]'))
    reply = s.next_frame()
    assert reply["id"] is None
    error_of(reply, -32600, "invalid-request")


@pytest.mark.parametrize(
    "bad_id", ["1.0", "1e2", "9007199254740992", "0", '"1"', "null", "-1"]
)
def test_request_id_must_be_an_integer_from_1_to_2_53_minus_1(start, bad_id):
    s = start(script("all_hooks_plugin.py"))
    body = b'{"jsonrpc":"2.0","id":' + bad_id.encode() + b',"method":"shutdown"}'
    s.send_bytes(raw_frame(body))
    reply = s.next_frame()
    assert reply["id"] is None
    error_of(reply, -32600, "invalid-request")


def test_integer_field_given_as_float_is_invalid_params_with_the_id_kept(start):
    s = start(script("all_hooks_plugin.py"))
    handshake(s)
    params = {
        "fixer": "upper",
        "documents": [
            {
                "id": "d",
                "text": "abc",
                "findings": [
                    {
                        "rule": "a:b",
                        "severity": "warning",
                        "span": {"start": 0.0, "end": 2},
                        "message": "m",
                    }
                ],
            }
        ],
    }
    reply = s.request("fixer/fix", params)
    assert reply["id"] == 2
    error_of(reply, -32602, "invalid-params")


def test_second_initialize_is_invalid_request(start):
    s = start(script("all_hooks_plugin.py"))
    handshake(s)
    error_of(s.request("initialize", host_params()), -32600, "invalid-request")


def test_required_feature_the_host_lacks_stops_the_load(start):
    s = start(script("behaviour_plugin.py", "needs-feature"))
    error = error_of(
        s.request("initialize", host_params()), -32002, "required-feature-missing"
    )
    assert error["data"]["feature"] == "x-needed"


def test_granted_features_reach_the_hook(start):
    s = start(script("behaviour_plugin.py"))
    handshake(s)
    result = result_of(s.request("tagger/tag", tag_params("features")))
    assert result["results"][0]["tags"][0]["evidence"] == "document-path"


def document_error(reply, code, slopvac_code):
    """The error of the first document of a batch reply, whose second document, SIBLING,
    still gets its valid tag: the request itself succeeds."""
    first, sibling = result_of(reply)["results"]
    assert first["document"] == DOC["id"], first
    assert first["error"]["code"] == code, first
    assert first["error"]["data"]["slopvac_code"] == slopvac_code, first
    assert sibling == {
        "document": SIBLING["id"],
        "tags": [
            {
                "kind": "prose",
                "span": {"start": 0, "end": 0},
                "confidence": 1.0,
                "evidence": "sibling",
            }
        ],
    }, sibling
    return first["error"]


# The document the misbehaving hooks of behaviour_plugin.py answer correctly.
SIBLING = {"id": "sibling", "text": "ok"}


def mixed_batch(hook: str) -> dict:
    return {"tagger": hook, "documents": [DOC, SIBLING]}


def test_span_past_the_end_is_never_sent(start):
    s = start(script("behaviour_plugin.py"))
    handshake(s)
    reply = s.request("tagger/tag", mixed_batch("bad-span"))
    # Section 5.3: output that breaks a rule fails its document; the others stand.
    document_error(reply, -32603, "internal-error")
    result_of(s.request("shutdown"))
    s.notify("exit")
    assert s.wait(5) == 0
    # The log names the broken rule by its registry id, once, and carries no document data.
    lines = s.stderr_after_exit(5).splitlines()
    rule = "slopvac-plugin: output-invalid[plugins-hooks-tag-span]"
    assert [line for line in lines if "output-invalid" in line] == [rule]
    assert not [line for line in lines if "past the end" in line or "héllo" in line]


def test_crash_in_a_hook_is_internal_error_and_the_log_omits_the_message(start):
    s = start(script("behaviour_plugin.py"))
    handshake(s)
    reply = s.request("tagger/tag", mixed_batch("crash"))
    document_error(reply, -32603, "internal-error")
    result_of(s.request("shutdown"))
    s.notify("exit")
    assert s.wait(5) == 0
    tail = s.stderr_after_exit(5)
    assert "secret document text" not in tail
    assert "RuntimeError" in tail


def test_a_plugin_error_reaches_the_wire_with_its_data(start):
    """RpcError's data goes out as 0.2 sent it: every extension key, under the kind's
    own slopvac_code, in the failed document's entry only."""
    s = start(script("behaviour_plugin.py"))
    handshake(s)
    error = document_error(
        s.request("tagger/tag", mixed_batch("custom-error")), -32050, "quota-exceeded"
    )
    assert error == {
        "code": -32050,
        "message": "quota exceeded",
        "data": {
            "retry_after": 3,
            "detail": {"at": [1, 2]},
            "slopvac_code": "quota-exceeded",
        },
    }


def plan(start, *files: list) -> dict:
    s = start(script("behaviour_plugin.py"))
    handshake(s)
    params = {"harness": "h", "recipe": "planned", "options": {"files": list(files)}}
    return s.request("recipe/plan", params)


def test_a_remove_with_content_is_planned_as_a_remove(start):
    """0.2 accepted content on a remove, and the schema allows it: the plan stands."""
    reply = plan(start, ["old.md", "remove", ""], ["new.md", "write", "x"])
    assert result_of(reply) == {
        "files": [
            {"path": "old.md", "action": "remove"},
            {"path": "new.md", "action": "write", "content": "x"},
        ]
    }


@pytest.mark.parametrize("terminator", ["\n", "\r", "\u2028", "\u2029"])
def test_a_recipe_path_with_a_line_terminator_is_never_sent(start, terminator):
    """The schema's ECMAScript `.` matches no line terminator, so the path breaks it."""
    reply = plan(start, [f"a{terminator}b", "write", "x"])
    error_of(reply, -32603, "internal-error")


def test_reply_over_the_limit_becomes_message_too_large(start):
    s = start(script("behaviour_plugin.py"))
    result_of(s.request("initialize", host_params(max_message_bytes=65536)))
    s.notify("initialized", {})
    error_of(s.request("tagger/tag", tag_params("huge")), -32004, "message-too-large")


def test_cancel_stops_a_running_hook_with_request_cancelled(start):
    s = start(script("behaviour_plugin.py"))
    handshake(s)
    request_id = s.start_request("tagger/tag", tag_params("slow"))
    s.notify("$/cancelRequest", {"id": request_id})
    error_of(s.response_to(request_id, 4), -32005, "request-cancelled")


def test_stdout_stays_clean_when_a_hook_prints_logs_and_spawns_children(start):
    s = start(script("behaviour_plugin.py"))
    handshake(s)
    result_of(s.request("tagger/tag", tag_params("chatty")))
    result_of(s.request("shutdown"))
    s.notify("exit")
    assert s.wait(5) == 0
    assert [kind for kind, _ in s.drain_events()] == ["eof"]
    assert "print to stdout" in s.stderr_after_exit(5)


def test_two_requests_run_at_once_when_max_in_flight_is_two(start):
    s = start(script("behaviour_plugin.py", "in-flight-2"))
    reply = handshake(s)
    assert reply["limits"]["maxInFlight"] == 2
    ids = [s.start_request("tagger/tag", tag_params("gate")) for _ in range(2)]
    answers = {m["id"]: m for m in (s.next_frame(8), s.next_frame(8))}
    assert sorted(answers) == ids
    assert all("result" in m for m in answers.values())


def test_a_request_while_not_initialized_is_not_a_hang(start):
    s = start(script("all_hooks_plugin.py"))
    error_of(s.request("tagger/tag", tag_params("words")), -32003, "not-initialized")
    with pytest.raises(CaseFailure):
        s.next_frame(0.3)  # nothing else arrives


@pytest.mark.parametrize("ending", ["end of input", "framing error"])
def test_a_plugin_with_a_busy_hook_still_ends_at_once(start, ending):
    """The handler holds the GIL (time.sleep would release it), and the input ends only
    once it has started, so the driver must end the plugin without taking the GIL."""
    s = start(script("behaviour_plugin.py"))
    handshake(s)
    s.start_request("tagger/tag", tag_params("gil"))  # holds the GIL for minutes
    deadline = time.monotonic() + 10
    while "gil-held" not in s.stderr_tail():
        assert time.monotonic() < deadline, s.stderr_tail()
        time.sleep(0.01)
    if ending == "end of input":
        s.close_stdin()
    else:
        s.send_bytes(b"Content-Length: nope\r\n\r\n")
    assert s.wait(10) == 1


def test_a_request_over_max_in_flight_ends_the_plugin_with_status_1(start):
    """Section 6.1: a host that keeps more than maxInFlight requests pending is at fault.

    The 0.2 SDK stopped reading until a slot freed; a core-based SDK exits with status 1,
    as for a framing error, and does not wait for the stuck handler.
    """
    s = start(script("behaviour_plugin.py"))  # maxInFlight 1
    handshake(s)
    s.start_request("tagger/tag", tag_params("stuck"))  # the hook stalls for 30 s
    s.start_request("tagger/tag", tag_params("features"))
    assert s.wait(10) == 1


@pytest.mark.parametrize(
    "body",
    [
        b'{"jsonrpc":"1.0","id":900,"method":"tagger/tag","params":{}}',
        b'{"id":900,"method":"tagger/tag","params":{}}',
        b'{"jsonrpc":"2.0","id":900,"method":"extractor/extract","params":{}}',
    ],
    ids=["wrong-version", "missing-version", "kind-not-registered"],
)
def test_a_rejected_request_frees_its_slot_for_the_next_hook_and_for_exit(start, body):
    """Round 3, finding 1: maxInFlight is 1, so a leaked slot would wedge the plugin."""
    s = start(script("behaviour_plugin.py"))
    handshake(s)
    s.send_bytes(raw_frame(body))
    assert "error" in s.response_to(900, 5)
    result_of(s.request("tagger/tag", tag_params("features")))
    result_of(s.request("shutdown"))
    s.notify("exit")
    assert s.wait(5) == 0


def test_a_hook_request_before_initialize_does_not_hold_a_slot(start):
    s = start(script("behaviour_plugin.py"))
    s.send_bytes(
        raw_frame(
            b'{"jsonrpc":"2.0","id":900,"method":"tagger/tag","params":{"tagger":"features"}}'
        )
    )
    error_of(s.response_to(900, 5), -32003, "not-initialized")
    handshake(s)
    result_of(s.request("tagger/tag", tag_params("features")))


def test_a_hook_that_names_an_unknown_id_frees_its_slot(start):
    s = start(script("behaviour_plugin.py"))
    handshake(s)
    error_of(s.request("tagger/tag", tag_params("nope")), -32602, "invalid-params")
    result_of(s.request("tagger/tag", tag_params("features")))


def test_a_duplicate_pending_id_is_refused_and_does_not_disturb_the_first(start):
    """Round 3, finding 2: the stalled hook keeps its slot and the copies queue nothing."""
    s = start(script("behaviour_plugin.py"))
    handshake(s)
    first = s.start_request("tagger/tag", tag_params("slow"))
    body = (
        b'{"jsonrpc":"2.0","id":%d,"method":"tagger/tag","params":{"tagger":"slow",'
        b'"documents":[{"id":"d1","text":"x"}]}}' % first
    )
    for _ in range(50):
        s.send_bytes(raw_frame(body))
    for _ in range(50):
        error_of(s.response_to(first, 5), -32600, "invalid-request")
    s.notify("$/cancelRequest", {"id": first})
    error_of(s.response_to(first, 5), -32005, "request-cancelled")
    result_of(s.request("tagger/tag", tag_params("features")))


@pytest.mark.parametrize("value", [-1, 0])
@pytest.mark.parametrize("limit", ["max_in_flight", "max_message_bytes", "max_batch_documents"])
def test_a_limit_out_of_range_is_a_value_error_that_names_the_limit(limit, value):
    camel = "".join(w if i == 0 else w.title() for i, w in enumerate(limit.split("_")))
    with pytest.raises(ValueError, match=camel):
        Plugin("p", "1", **{limit: value})
