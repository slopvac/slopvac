"""A reporter plugin for the `slopvac lint --format plugin:<plugin>:<hook>` tests. Standard
library only.

Usage: reporter.py LOG_DIR

Each start appends a line to LOG_DIR/spawns. The `method` of every message the plugin reads is
appended to LOG_DIR/methods, one per line. The params of every `reporter/render` request are
appended to LOG_DIR/renders as one JSON line. How the plugin answers comes from
LOG_DIR/script.json, which the test writes before the run:

- "offer_hooks": the hooks the `initialize` reply offers, in place of the declared ones.
- "output": the `output` string of the result. The default is the JSON text
  {"sentinel": "acme-render", "passed": <report.summary.passed>}.
- "media_type": the `media_type` of the result (default "application/json").
- "render": how `reporter/render` fails. "exit" writes PLUGIN-SECRET-MESSAGE to standard error
  and leaves with requests pending. "hang" never answers. "invalid" answers with an `output` that is not a string.
  "no_media_type" answers without `media_type`.
"""

import json
import os
import sys
import time

log_dir = sys.argv[1]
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


HOOKS = [
    {"kind": "reporter", "id": "html"},
    {"kind": "reporter", "id": "other"},
    {"kind": "tagger", "id": "sentinel"},
]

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
        s = script()
        send({
            "jsonrpc": "2.0",
            "id": id_,
            "result": {
                "protocolVersion": 1,
                "pluginInfo": {"name": "acme", "version": "1.0.0"},
                "capabilities": {
                    "hooks": s.get("offer_hooks", HOOKS),
                    "features": {"required": [], "optional": []},
                    "requiresNetwork": False,
                },
                "limits": {"maxMessageBytes": 1048576, "maxBatchDocuments": 64, "maxInFlight": 4},
            },
        })
    elif method == "reporter/render":
        params = msg["params"]
        with open(os.path.join(log_dir, "renders"), "a") as f:
            f.write(json.dumps(params) + "\n")
        s = script()
        how = s.get("render")
        if how == "hang":
            while True:
                time.sleep(3600)
        if how == "exit":
            sys.stderr.write("PLUGIN-SECRET-MESSAGE\n")
            sys.stderr.flush()
            sys.exit(3)
        output = s.get("output")
        if output is None:
            output = json.dumps({
                "sentinel": "acme-render",
                "passed": params["report"]["summary"]["passed"],
            })
        result = {"output": output, "media_type": s.get("media_type", "application/json")}
        if how == "invalid":
            result["output"] = 42
        elif how == "no_media_type":
            del result["media_type"]
        send({"jsonrpc": "2.0", "id": id_, "result": result})
    elif method == "shutdown":
        send({"jsonrpc": "2.0", "id": id_, "result": None})
    elif method == "exit":
        sys.exit(0)
    elif id_ is not None:
        send({"jsonrpc": "2.0", "id": id_, "error": {"code": -32601, "message": "unknown"}})
