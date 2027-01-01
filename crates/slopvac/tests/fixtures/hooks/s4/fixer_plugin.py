"""A fixer (and extractor) plugin for the hook wiring S4 contract tests. Standard library only.

Usage: fixer_plugin.py LOG_DIR KIND:ID[,KIND:ID...]

The second argument lists the hooks the plugin offers in its `initialize` reply, for example
`fixer:fix,fixer:other,extractor:adoc`.

Every start appends a line to LOG_DIR/spawns. The `method` of every message the plugin reads is
appended to LOG_DIR/methods. The params of every `fixer/fix` request are appended to
LOG_DIR/fix_requests as one JSON line, so a test sees the text, the findings and the hook the
host sent. The params of every `extractor/extract` request go to LOG_DIR/extract_requests.
When the test writes LOG_DIR/features.json, a list such as ["document-path"], the `initialize`
reply asks for those features as optional; without it the reply asks for none.

How a hook answers comes from LOG_DIR/script.json, which the test writes before the run:
{"hooks": {"<hook id>": {...}}}. A hook with no entry answers with no edits. The keys of an
entry are:

- "edits": a list of edit specs, applied to every document of the request. A spec is one of
    {"find": text, "with": text, ...}     the span of an occurrence of `find` in the document
    {"span": [start, end], "with": text}  a literal byte span
  and may carry "occurrence" (a zero-based index, or "all"; default 0), "finding" (the index
  into the request's findings; default: the first finding whose span holds the edit, or
  `rule`, the first finding of that rule that holds it), "side" ("start" or "end": a
  zero-width insertion at that end of the occurrence) and "with_len" (a replacement of that
  many `x` bytes in place of "with").
- "groups": a list of lists of edit specs. Each inner list becomes the edits of one finding.
- "raw": a value sent as the `edits` of every document, as written.
- "mutate": {"path": absolute path, "text": text}. The plugin writes the file before it
  answers, once, so the file changes after the host read it.
- "error": true answers every document with an error object and no edits.

A top-level "shutdown_noise": n makes the plugin send n unsolicited notifications when it
receives `shutdown`, before it answers, so the host's final drain reads them. With
"shutdown_noise_once": true, only the first process that shuts down with this LOG_DIR sends
them; it leaves LOG_DIR/noise_sent behind. A top-level
"shutdown_hand_off": path makes it pass its standard output and standard error, at `shutdown`,
to the process that listens on the Unix socket at path, so the pipes stay open after it exits.
A top-level "shutdown_raw": text makes it send one frame with the body text, as is, when it
receives `shutdown`, before it answers.
"""

import json
import os
import sys

log_dir = sys.argv[1]
offered = [h.split(":", 1) for h in sys.argv[2].split(",")]
inp = sys.stdin.buffer
out = sys.stdout.buffer

with open(os.path.join(log_dir, "spawns"), "a") as f:
    f.write("spawn\n")


def script():
    try:
        with open(os.path.join(log_dir, "script.json")) as f:
            return json.load(f)
    except FileNotFoundError:
        return {}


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


def send(obj):
    body = json.dumps(obj).encode()
    out.write(b"Content-Length: %d\r\n\r\n" % len(body) + body)
    out.flush()


def log(name, value):
    with open(os.path.join(log_dir, name), "a") as f:
        f.write(json.dumps(value) + "\n")


def hook_decl(kind, ident):
    decl = {"kind": kind, "id": ident}
    if kind == "extractor":
        decl["suffixes"] = [".adoc"]
    return decl


def find_all(data, needle):
    spans = []
    start = 0
    while True:
        at = data.find(needle, start)
        if at < 0:
            return spans
        spans.append((at, at + len(needle)))
        start = at + max(len(needle), 1)


def resolve(spec, data, findings):
    """The edits one spec stands for, as wire edits."""
    if "span" in spec:
        spans = [tuple(spec["span"])]
    else:
        found = find_all(data, spec["find"].encode())
        pick = spec.get("occurrence", 0)
        spans = found if pick == "all" else found[pick:pick + 1]
    text = "x" * spec["with_len"] if "with_len" in spec else spec.get("with", "")
    edits = []
    for start, end in spans:
        if spec.get("side") == "start":
            end = start
        elif spec.get("side") == "end":
            start = end
        if "finding" in spec:
            index = spec["finding"]
        else:
            index = len(findings)
            for i, f in enumerate(findings):
                if spec.get("rule", f["rule"]) != f["rule"]:
                    continue
                if f["span"]["start"] <= start and end <= f["span"]["end"]:
                    index = i
                    break
        edits.append({"finding": index, "span": {"start": start, "end": end}, "text": text})
    return edits


def fix(params, entry):
    results = []
    for doc in params["documents"]:
        data = doc["text"].encode()
        findings = doc["findings"]
        if entry.get("error"):
            results.append({"document": doc["id"], "error": {"code": -32000, "message": "boom"}})
            continue
        if "mutate" in entry:
            marker = os.path.join(log_dir, "mutated")
            if not os.path.exists(marker):
                with open(entry["mutate"]["path"], "w") as f:
                    f.write(entry["mutate"]["text"])
                open(marker, "w").close()
        if "raw" in entry:
            edits = entry["raw"]
        elif "groups" in entry:
            edits = []
            for group in entry["groups"]:
                for spec in group:
                    edits.extend(resolve(spec, data, findings))
        else:
            edits = []
            for spec in entry.get("edits", []):
                edits.extend(resolve(spec, data, findings))
        results.append({"document": doc["id"], "edits": edits})
    return {"results": results}


def extract(params):
    results = []
    for doc in params["documents"]:
        end = len(doc["text"].encode())
        results.append({
            "document": doc["id"],
            "segments": [{"span": {"start": 0, "end": end}, "context": "prose"}],
        })
    return {"results": results}


def optional_features():
    try:
        with open(os.path.join(log_dir, "features.json")) as f:
            return json.load(f)
    except FileNotFoundError:
        return []


def init():
    return {
        "protocolVersion": 1,
        "pluginInfo": {"name": "fixer-plugin", "version": "1.0.0"},
        "capabilities": {
            "hooks": [hook_decl(k, i) for k, i in offered],
            "features": {"required": [], "optional": optional_features()},
            "requiresNetwork": False,
        },
        "limits": {"maxMessageBytes": 16777216, "maxBatchDocuments": 64, "maxInFlight": 4},
    }


while True:
    msg = read_msg()
    if msg is None:
        sys.exit(0)
    method = msg.get("method")
    id_ = msg.get("id")
    if method is not None:
        with open(os.path.join(log_dir, "methods"), "a") as f:
            f.write(method + "\n")
    if method == "initialize":
        send({"jsonrpc": "2.0", "id": id_, "result": init()})
    elif method == "fixer/fix":
        params = msg["params"]
        log("fix_requests", params)
        entry = script().get("hooks", {}).get(params["fixer"], {})
        send({"jsonrpc": "2.0", "id": id_, "result": fix(params, entry)})
    elif method == "extractor/extract":
        params = msg["params"]
        log("extract_requests", params)
        send({"jsonrpc": "2.0", "id": id_, "result": extract(params)})
    elif method == "shutdown":
        noise = script().get("shutdown_noise", 0)
        if script().get("shutdown_noise_once"):
            marker = os.path.join(log_dir, "noise_sent")
            if os.path.exists(marker):
                noise = 0
            else:
                open(marker, "w").close()
        for _ in range(noise):
            send({"jsonrpc": "2.0", "method": "noise", "params": {}})
        raw = script().get("shutdown_raw")
        if raw is not None:
            body = raw.encode()
            out.write(b"Content-Length: %d\r\n\r\n" % len(body) + body)
            out.flush()
        hand_off = script().get("shutdown_hand_off")
        if hand_off:
            import socket

            with socket.socket(socket.AF_UNIX) as s:
                s.connect(hand_off)
                socket.send_fds(s, [b"fds"], [1, 2])
                s.recv(1)
        send({"jsonrpc": "2.0", "id": id_, "result": None})
    elif method == "exit":
        sys.exit(0)
    elif id_ is not None:
        send({"jsonrpc": "2.0", "id": id_, "error": {"code": -32601, "message": "no such method"}})
