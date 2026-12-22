#!/usr/bin/env python3
"""A scripted code plugin for the journeys J08 and J10, in the Python standard library.

The plugin reads `spec.json` from its own directory. The spec lists the hooks it
declares and the result it returns for each hook method:

  {"name": "demo", "hooks": [{"kind": "recipe", "id": "rec", "harnesses": ["agents"]}],
   "results": {"recipe/plan": {"files": []}}, "returned_model": "other", "text": "ok"}

`provider/complete` answers every item with `text` and the model `returned_model`,
or the requested model when the spec has none. The plugin writes only frames to
standard output (docs/contract/plugin-protocol.md, section 2.1) and exits 0 after
`shutdown` and `exit`.
"""

import json
import os
import sys

SPEC = json.load(open(os.path.join(os.path.dirname(os.path.abspath(__file__)), "spec.json")))
LIMITS = {"maxMessageBytes": 65536, "maxBatchDocuments": 64, "maxInFlight": 1}


def read():
    length = 0
    while True:
        line = sys.stdin.buffer.readline()
        if not line:
            return None
        if line in (b"\r\n", b"\n"):
            break
        name, _, value = line.decode().partition(":")
        if name.lower() == "content-length":
            length = int(value)
    return json.loads(sys.stdin.buffer.read(length))


def send(message):
    body = json.dumps(message).encode()
    sys.stdout.buffer.write(b"Content-Length: %d\r\n\r\n" % len(body) + body)
    sys.stdout.buffer.flush()


def result(method, params):
    if method == "initialize":
        caps = {"hooks": SPEC["hooks"], "features": {"required": [], "optional": []}, "requiresNetwork": False}
        return {"protocolVersion": 1, "pluginInfo": {"name": SPEC["name"], "version": "0.1.0"}, "capabilities": caps, "limits": LIMITS}
    if method == "provider/complete":
        model = SPEC.get("returned_model") or params["model"]
        return {"results": [{"item": i["id"], "text": SPEC.get("text", "ok"), "model": model} for i in params["items"]]}
    if method == "shutdown":
        return None
    return SPEC["results"][method]


while True:
    message = read()
    if message is None or message.get("method") == "exit":
        break
    if "id" in message:
        send({"jsonrpc": "2.0", "id": message["id"], "result": result(message["method"], message.get("params") or {})})
