"""A fixture plugin for the hook-wiring S2 contract tests. Standard library only.

Usage: plugin.py LOG_DIR

LOG_DIR holds three files the test writes and two the plugin writes:

- hooks.json: the hooks the manifest declares. The `initialize` reply repeats them, unless
  script.json sets "init_hooks" (a list that replaces them) or "init_omit" (hook ids to leave
  out of the reply).
- script.json: how the plugin answers. Read again at every request. "requires_network": true
  makes the `initialize` reply declare the network, for a manifest with `network = true`.
- spawns: one line per start.
- requests.jsonl: one JSON line {"method", "params"} for each tagger/tag, extractor/extract
  and scorer/score request, as received.
- environ.json: the environment the process started with, read from /proc/self/environ on
  Linux so nothing the interpreter adds at startup shows.
- environs.jsonl: the same environment, one JSON line per start, so a run that starts the
  plugin once per config shows each start.
- features.json, when the test writes it: the list of features the `initialize` reply asks
  for as optional, such as ["document-path"]. Without it the reply asks for none.

script.json:

- "hooks": {hook_id: behavior}. A behavior is
  - "results": a list of {"when": substring or null, "result": object}. The first entry whose
    `when` is a substring of the document text (or null) gives the per-document result. The
    plugin adds the "document" id. A result may hold anything the protocol allows: "tags",
    "segments", "score", "error". The string "@@RAW@@" as a value is replaced by the
    behavior's "raw" text, so a test can send a number JSON text that Python cannot write.
  - "default": the result for a document no entry matches (default {}).
  - "omit_when": a substring; a document whose text holds it gets no entry.
  - "duplicate": true repeats the first entry.
  - "repeat": {"kind", "n"}: a "tags" result of n minimal tags, for budget tests.
  - "@@ENV:<NAME>@@" anywhere in a result is replaced by the value of the variable NAME.
- "die_on": a method; the plugin exits on receiving it.
- "die_on_call": {"method": m, "n": n}: the plugin exits on receiving the n-th request of
  method m since it started, so its earlier requests are answered.
- "hang_on": a method; the plugin reads it and never answers.
- "request_error": {"method": m, "code": c}: that method fails with a JSON-RPC error.
- "exit_at_init": true: leave in place of the `initialize` reply.
- "echo_token_at_init": true: write the value of TOKEN to standard error, then leave in place
  of the `initialize` reply.
"""

import json
import os
import re
import sys
import threading

log_dir = sys.argv[1]
inp = sys.stdin.buffer
out = sys.stdout.buffer

with open(os.path.join(log_dir, "spawns"), "a") as f:
    f.write("spawn\n")


def exec_environ():
    try:
        with open("/proc/self/environ", "rb") as f:
            raw = f.read()
    except OSError:
        return dict(os.environ)
    pairs = (e.split(b"=", 1) for e in raw.split(b"\0") if e)
    return {k.decode("utf-8", "replace"): v.decode("utf-8", "replace") for k, v in pairs}


with open(os.path.join(log_dir, "environ.json"), "w") as f:
    json.dump(exec_environ(), f)

# One write of one line, so two starts that append at once do not interleave.
with open(os.path.join(log_dir, "environs.jsonl"), "a") as f:
    f.write(json.dumps(exec_environ(), sort_keys=True) + "\n")


def script():
    try:
        with open(os.path.join(log_dir, "script.json")) as f:
            return json.load(f)
    except FileNotFoundError:
        return {}


def optional_features():
    try:
        with open(os.path.join(log_dir, "features.json")) as f:
            return json.load(f)
    except FileNotFoundError:
        return []


def manifest_hooks():
    with open(os.path.join(log_dir, "hooks.json")) as f:
        return json.load(f)


def read_msg():
    length = None
    while True:
        line = inp.readline()
        if not line:
            return None
        line = line.rstrip(b"\r\n")
        if not line:
            break
        name, _, value = line.partition(b":")
        if name.lower() == b"content-length":
            length = int(value)
    return json.loads(inp.read(-1 if length is None else length))


def send_raw(body):
    out.write(b"Content-Length: %d\r\n\r\n" % len(body) + body)
    out.flush()


def send(obj):
    send_raw(json.dumps(obj).encode())


def error(code):
    return {"code": code, "message": "fixture error"}


def pick(results, text):
    for entry in results:
        when = entry.get("when")
        if when is None or when in text:
            return entry["result"]
    return None


def answer(params, behavior):
    results = []
    raw = behavior.get("raw")
    for doc in params["documents"]:
        text = doc["text"]
        omit = behavior.get("omit_when")
        if omit is not None and omit in text:
            continue
        if "repeat" in behavior:
            rep = behavior["repeat"]
            tag = {"kind": rep["kind"], "span": {"start": 0, "end": 1}, "confidence": 1, "evidence": ""}
            res = {"tags": [tag] * rep["n"]}
        else:
            res = pick(behavior.get("results", []), text)
            if res is None:
                res = behavior.get("default", {})
        entry = {"document": doc["id"]}
        entry.update(res)
        results.append(entry)
        if behavior.get("duplicate") and len(results) == 1:
            results.append(dict(entry))
    body = json.dumps({"results": results}, separators=(",", ":"))
    if raw is not None:
        body = body.replace('"@@RAW@@"', raw)
    return re.sub(r"@@ENV:(\w+)@@", lambda m: os.environ.get(m.group(1), ""), body)


HOOK_METHODS = {
    "tagger/tag": "tagger",
    "extractor/extract": "extractor",
    "scorer/score": "scorer",
}

LIMITS = {"maxMessageBytes": 1048576, "maxBatchDocuments": 64, "maxInFlight": 4}

# The requests of each hook method this process received, for "die_on_call".
calls = {}

while True:
    msg = read_msg()
    if msg is None:
        sys.exit(0)
    method = msg.get("method")
    id_ = msg.get("id")
    s = script()
    if method == "initialize":
        if s.get("exit_at_init"):
            sys.exit(3)
        if s.get("echo_token_at_init"):
            sys.stderr.write(f"token={os.environ.get('TOKEN', '')}\n")
            sys.stderr.flush()
            sys.exit(3)
        hooks = s.get("init_hooks")
        if hooks is None:
            skip = s.get("init_omit", [])
            hooks = [h for h in manifest_hooks() if h["id"] not in skip]
        reply = {
            "protocolVersion": 1,
            "pluginInfo": {"name": "acme", "version": "1.0.0"},
            "capabilities": {
                "hooks": hooks,
                "features": {"required": [], "optional": optional_features()},
                "requiresNetwork": bool(s.get("requires_network", False)),
            },
            "limits": LIMITS,
        }
        send({"jsonrpc": "2.0", "id": id_, "result": reply})
    elif method in HOOK_METHODS:
        params = msg["params"]
        with open(os.path.join(log_dir, "requests.jsonl"), "a") as f:
            f.write(json.dumps({"method": method, "params": params}) + "\n")
        if s.get("die_on") == method:
            sys.exit(3)
        calls[method] = calls.get(method, 0) + 1
        nth = s.get("die_on_call")
        if nth and nth["method"] == method and nth["n"] == calls[method]:
            sys.exit(3)
        if s.get("hang_on") == method:
            # Never answer: block until the host kills the process.
            threading.Event().wait()
        failure = s.get("request_error")
        if failure and failure["method"] == method:
            send({"jsonrpc": "2.0", "id": id_, "error": error(failure["code"])})
            continue
        behavior = s.get("hooks", {}).get(params[HOOK_METHODS[method]], {})
        body = answer(params, behavior)
        send_raw(('{"jsonrpc": "2.0", "id": %s, "result": %s}' % (json.dumps(id_), body)).encode())
    elif method == "shutdown":
        send({"jsonrpc": "2.0", "id": id_, "result": None})
    elif method == "exit":
        sys.exit(0)
    elif id_ is not None:
        send({"jsonrpc": "2.0", "id": id_, "error": error(-32601)})
