"""The cross-SDK conformance table, run through the Python SDK.

`tests/conformance/sdk-cases.json` holds hook cases and plugin manifests. The Rust and
TypeScript SDKs run the same file, and all three must observe the same outcome for each entry:
the same verdict, level, numeric code and `slopvac_code` for an error, the same value for a
success, and for a refused manifest the driver's own message.

A case names a hook kind, the request params and either the value the handler returns or the
error it raises. The harness builds each value from the case's JSON with the SDK's public
classes and leaves a wrong type as it is, so the SDK's own checks see it. One in-process
session serves every case, over pipes, through `Plugin.serve`. Runtime: about 0.3 s, most of it
the table's 140 requests.
"""

from __future__ import annotations

import json
import os
import threading
import time
from collections.abc import Callable
from pathlib import Path
from typing import Any, BinaryIO, cast

import pytest
from slopvac_plugin import (
    BinarySegment,
    BinaryUnsupported,
    Budget,
    Completion,
    Declined,
    DocumentInvalid,
    Edit,
    Empty,
    Encrypted,
    Extracted,
    Malformed,
    NoSource,
    Plugin,
    RecipeFile,
    Rendered,
    RpcError,
    Segment,
    Span,
    Tag,
)
from slopvac_plugin.framing import encode_frame, read_frame

TABLE = Path(__file__).parents[3] / "tests" / "conformance" / "sdk-cases.json"
JSON = Any

METHODS = {
    "tagger": ("tagger/tag", "tagger"),
    "extractor": ("extractor/extract", "extractor"),
    "fixer": ("fixer/fix", "fixer"),
    "scorer": ("scorer/score", "scorer"),
    "reporter": ("reporter/render", "reporter"),
    "provider": ("provider/complete", "provider"),
    "recipe": ("recipe/plan", "recipe"),
    "binary-extractor": ("binary-extractor/extract", "extractor"),
}


# --- the case's JSON ------------------------------------------------------------------------


def expand(v: JSON) -> JSON:
    """The value with each ``{"$repeat", "of"}`` array element repeated, each ``{"$str",
    "$repeat"}`` string built and each ``{"$float"}`` stand-in made a float."""
    if isinstance(v, list):
        out: list[JSON] = []
        for item in cast("list[JSON]", v):
            if isinstance(item, dict) and "$repeat" in item and "of" in item:
                out.extend(expand(item["of"]) for _ in range(item["$repeat"]))
            else:
                out.append(expand(item))
        return out
    if isinstance(v, dict):
        members = cast("dict[str, JSON]", v)
        if "$str" in members:
            return members["$str"] * members["$repeat"]
        if "$float" in members:
            return float(members["$float"])
        return {k: expand(x) for k, x in members.items()}
    return v


def span(v: JSON) -> JSON:
    return Span(**v) if isinstance(v, dict) else v


def with_span(v: dict[str, JSON]) -> dict[str, JSON]:
    return {**v, "span": span(v["span"])} if "span" in v else v


def strict(v: dict[str, JSON], allowed: set[str]) -> dict[str, JSON]:
    unknown = set(v) - allowed
    if unknown:
        raise TypeError(f"unknown members {sorted(unknown)}")
    return v


def tag(v: JSON) -> Tag:
    return Tag(**with_span(v))


def segment(v: JSON) -> Segment:
    return Segment(**with_span(v))


def edit(v: JSON) -> Edit:
    return Edit(**with_span(v))


def binary_segment(v: JSON) -> BinarySegment:
    return BinarySegment(**with_span(v))


def binary_outcome(v: JSON) -> JSON:
    members = strict(v, {"outcome", "segments", "unsupported"})
    unsupported = [BinaryUnsupported(**u) for u in members.get("unsupported", [])]
    match members["outcome"]:
        case "extracted":
            segments = [binary_segment(s) for s in members.get("segments", [])]
            return Extracted(segments, unsupported)
        case "empty":
            return Empty(unsupported)
        case "no-source":
            return NoSource()
        case other:
            return other  # not an outcome: the SDK refuses it


def raised(r: dict[str, JSON]) -> BaseException:
    match r["kind"]:
        case "document-invalid":
            return DocumentInvalid(r["message"])
        case "plugin":
            return RpcError((r["code"], r["slopvac_code"]), r["message"])
        case "declined":
            return Declined()
        case "encrypted":
            return Encrypted()
        case "malformed":
            return Malformed()
        case "budget":
            return Budget(r["budget"], r["limit"])
        case "fail":
            return RuntimeError("the handler fails")
    raise AssertionError(r)


# The longest a cancelled case's handler waits for the driver to see the host's cancel. The wait
# ends when the cancel arrives; the bound only stops a missing cancel from hanging the suite.
HOLD_LIMIT_SECONDS = 10.0


def act(case: dict[str, JSON]) -> Callable[..., JSON]:
    """The act of a case or of one of its documents: raise the error or return the value,
    built per kind."""
    reply = expand(case["reply"]) if "reply" in case else None
    if "raise" in case:
        error = raised(case["raise"])

        def fails(*_: JSON) -> JSON:
            raise error

        return fails
    builders: dict[str, Callable[[JSON], JSON]] = {
        "tagger": lambda v: [tag(t) for t in v],
        "extractor": lambda v: [segment(s) for s in v],
        "fixer": lambda v: [edit(e) for e in v],
        "scorer": lambda v: v,
        "reporter": lambda v: Rendered(**v),
        "provider": lambda v: Completion(**v),
        "recipe": lambda v: [RecipeFile(**f) for f in v],
        "binary-extractor": binary_outcome,
    }
    build = builders[case["hook"]]

    def answers(*_: JSON) -> JSON:
        return build(reply)

    return answers


def handler(case: dict[str, JSON]) -> Callable[..., JSON]:
    """The case's handler: the act of the document it is called for, else the case's own. A
    cancelled case holds its request until the driver has seen the host's cancel."""
    default = act(case)
    by_document = {
        doc_id: act({"hook": case["hook"], **spec})
        for doc_id, spec in case.get("by_document", {}).items()
    }

    def serves(first: JSON = None, *rest: JSON) -> JSON:
        if "cancel" in case:
            context = rest[0]
            deadline = time.monotonic() + HOLD_LIMIT_SECONDS
            while not context.cancelled and time.monotonic() < deadline:
                time.sleep(0.002)
        chosen = by_document.get(getattr(first, "id", None), default)
        return chosen(first, *rest)

    return serves


def plugin_of(cases: list[dict[str, JSON]]) -> Plugin:
    plugin = Plugin("conformance", "1")
    for case in cases:
        kind = case["hook"]
        values = ["docx"] if kind == "binary-extractor" else []
        plugin.hook(kind, case["id"], values)(handler(case))
    return plugin


# --- the host side --------------------------------------------------------------------------


class Host:
    """The host end of a plugin served in this process over two pipes."""

    def __init__(self, plugin: Plugin) -> None:
        to_plugin, self._to = os.pipe()
        self._from, from_plugin = os.pipe()
        self._write = os.fdopen(self._to, "wb")
        self._read = os.fdopen(self._from, "rb")
        # Unbuffered: the driver calls `read(n)`, which a buffered reader holds until n bytes arrive.
        plugin_in = os.fdopen(to_plugin, "rb", buffering=0)
        plugin_out = os.fdopen(from_plugin, "wb")
        self.status: list[int] = []

        def serve() -> None:
            self.status.append(
                plugin.serve(cast(BinaryIO, plugin_in), cast(BinaryIO, plugin_out))
            )
            # Closing the plugin's end of the output pipe is the host's end of input.
            plugin_out.close()
            plugin_in.close()

        self._server = threading.Thread(target=serve, daemon=True)
        self._server.start()

    def send(self, message: JSON) -> None:
        self._write.write(encode_frame(json.dumps(message).encode()))
        self._write.flush()

    def next(self) -> JSON:
        body = read_frame(cast(BinaryIO, self._read), lambda: 1 << 24)
        return None if body is None else json.loads(body)

    def initialize(self, limits: JSON, offline: bool = False) -> JSON:
        self.send(
            {
                "jsonrpc": "2.0",
                "id": 1,
                "method": "initialize",
                "params": {
                    "protocolVersion": 1,
                    "hostInfo": {"name": "t", "version": "1"},
                    "capabilities": {
                        "hooks": list(METHODS),
                        "features": ["document-path", "x-extra"],
                    },
                    "offline": offline,
                    "limits": limits,
                },
            }
        )
        reply = self.next()
        self.send({"jsonrpc": "2.0", "method": "initialized", "params": {}})
        return reply

    def finish(self) -> None:
        self.send({"jsonrpc": "2.0", "id": 9_999_999, "method": "shutdown"})
        self.send({"jsonrpc": "2.0", "method": "exit"})
        while self.next() is not None:
            pass
        self._server.join(10)
        self._write.close()
        self._read.close()
        assert self.status == [0]


# --- the observed outcome -------------------------------------------------------------------


def error_outcome(level: str, error: JSON) -> JSON:
    return {
        "verdict": "error",
        "level": level,
        "code": error["code"],
        "slopvac_code": error["data"]["slopvac_code"],
    }


def id_key(kind: str) -> str:
    """The member that names an entry of a batch result: `item` for a provider, `document` for
    every other hook (docs/contract/plugin-protocol.md, section 5.3)."""
    return "item" if kind == "provider" else "document"


def entry_outcome(kind: str, entry: JSON) -> JSON:
    entry = dict(entry)
    entry_id = entry.pop(id_key(kind), None)
    if "error" in entry:
        return {**error_outcome("document", entry["error"]), "id": entry_id}
    return {"verdict": "ok", "value": entry, "id": entry_id}


def observe(kind: str, response: JSON) -> JSON:
    """The one outcome of a failed request or a single-value hook, else every entry of the
    reply with its id, in order."""
    if "error" in response:
        return error_outcome("request", response["error"])
    result = response["result"]
    if kind in ("reporter", "recipe"):
        return {"verdict": "ok", "value": result}
    return [entry_outcome(kind, entry) for entry in result["results"]]


def expected(case: dict[str, JSON]) -> JSON:
    """What the case expects of the whole reply, one outcome with its id per request entry."""
    expect = expand(case["expect"])
    if case["hook"] in ("reporter", "recipe") or (
        isinstance(expect, dict) and expect.get("level") == "request"
    ):
        return expect
    params = case["params"]
    ids = [d["id"] for d in params.get("documents", params.get("items"))]
    outcomes = expect if isinstance(expect, list) else [expect] * len(ids)
    assert len(outcomes) == len(ids), case["id"]
    return [{**outcome, "id": i} for i, outcome in zip(ids, outcomes, strict=True)]


def within(seconds: float, fn: Callable[[], None]) -> None:
    """Run ``fn`` on a helper thread; a hang fails the test instead of the run."""
    failure: list[BaseException] = []

    def run() -> None:
        try:
            fn()
        except BaseException as exc:  # reported on the main thread
            failure.append(exc)

    thread = threading.Thread(target=run, daemon=True)
    thread.start()
    thread.join(seconds)
    assert not thread.is_alive(), f"no answer in {seconds} s"
    if failure:
        raise failure[0]


@pytest.fixture(scope="module")
def table() -> dict[str, JSON]:
    return json.loads(TABLE.read_text(encoding="utf-8"))


def serve_cases(table: dict[str, JSON], offline: bool, wrong: list[str]) -> None:
    """Serve the table's cases that are, or are not, offline on one session."""
    cases = table["cases"]
    host = Host(plugin_of(cases))
    host.initialize(table["limits"], offline)
    mine = [c for c in cases if ("offline" in c) == offline]
    for n, case in enumerate(mine, start=2):
        method, key = METHODS[case["hook"]]
        params = {**case.get("params", {}), key: case.get("hook_id", case["id"])}
        host.send({"jsonrpc": "2.0", "id": n, "method": method, "params": params})
        if "cancel" in case:
            host.send({"jsonrpc": "2.0", "method": "$/cancelRequest", "params": {"id": n}})
        response = host.next()
        assert response["id"] == n, case["id"]
        observed, wanted = observe(case["hook"], response), expected(case)
        if observed != wanted:
            wrong.append(f"{case['id']}: expected {wanted} observed {observed}")
    host.finish()


def test_the_python_sdk_gives_every_table_case_its_outcome(table: dict[str, JSON]) -> None:
    wrong: list[str] = []

    def run() -> None:
        serve_cases(table, False, wrong)
        serve_cases(table, True, wrong)

    within(30, run)
    assert not wrong, "\n".join(wrong)


def manifest_plugin(config: dict[str, JSON]) -> Plugin:
    limits = {
        name: config[key]
        for name, key in (
            ("max_in_flight", "maxInFlight"),
            ("max_message_bytes", "maxMessageBytes"),
            ("max_batch_documents", "maxBatchDocuments"),
        )
        if key in config
    }
    plugin = Plugin(
        config["name"],
        config["version"],
        network=config.get("network", False),
        required_features=tuple(config.get("requiredFeatures", ())),
        optional_features=tuple(config.get("optionalFeatures", ())),
        **limits,
    )
    for hook in config["hooks"]:
        plugin.hook(hook["kind"], hook["id"], hook["values"])(lambda *_: None)
    return plugin


def test_the_python_sdk_gives_every_table_manifest_its_outcome(table: dict[str, JSON]) -> None:
    wrong: list[str] = []

    def run() -> None:
        for manifest in table["manifests"]:
            try:
                plugin = manifest_plugin(manifest["plugin"])
            except ValueError as exc:
                # The refusal's type is the contract. Only a limit's refusal has to name the
                # limit; the rest of the wording may change.
                observed = {"verdict": "refused"}
                if manifest.get("names", str(exc)) not in str(exc):
                    wrong.append(f"{manifest['id']}: {exc} does not name {manifest['names']}")
            else:
                host = Host(plugin)
                reply = host.initialize(table["limits"])
                host.finish()
                observed = {"verdict": "ok", "initialize": reply["result"]}
            expect = manifest["expect"]
            wanted = {"verdict": "refused"} if expect["verdict"] == "refused" else expect
            if observed != wanted:
                wrong.append(
                    f"{manifest['id']}: expected {wanted} observed {observed}"
                )

    within(30, run)
    assert not wrong, "\n".join(wrong)
