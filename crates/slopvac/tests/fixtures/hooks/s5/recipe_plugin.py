"""A recipe plugin for the hook wiring S5 setup safety tests. Standard library only.

Usage: recipe_plugin.py LOG_DIR

Each start appends a line to LOG_DIR/spawns. The params of every `recipe/plan` request are
appended to LOG_DIR/requests as one JSON line. How the plugin answers comes from
LOG_DIR/script.json, which the test writes before each run:

- "files": the `files` of the plan, a list of {"path", "action", "content"?} objects.
- "offer_hooks": the hooks the `initialize` reply offers, in place of the one recipe hook.

A `{env:NAME}` in a planned path becomes the value of the environment variable NAME, so a test
sees where a granted value goes.

The plugin never writes a file: the host applies the plan.
"""

import json
import os
import re
import sys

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


INIT = {
    "protocolVersion": 1,
    "pluginInfo": {"name": "acme", "version": "1.0.0"},
    "capabilities": {
        "hooks": [{"kind": "recipe", "id": "zed", "harnesses": ["zed"]}],
        "features": {"required": [], "optional": []},
        "requiresNetwork": False,
    },
    "limits": {"maxMessageBytes": 1048576, "maxBatchDocuments": 64, "maxInFlight": 4},
}

while True:
    msg = read_msg()
    if msg is None:
        sys.exit(0)
    method = msg.get("method")
    id_ = msg.get("id")
    if method == "initialize":
        reply = json.loads(json.dumps(INIT))
        offered = script().get("offer_hooks")
        if offered is not None:
            reply["capabilities"]["hooks"] = offered
        send({"jsonrpc": "2.0", "id": id_, "result": reply})
    elif method == "recipe/plan":
        with open(os.path.join(log_dir, "requests"), "a") as f:
            f.write(json.dumps(msg["params"]) + "\n")
        files = script().get("files", [])
        for f in files:
            f["path"] = re.sub(r"\{env:(\w+)\}", lambda m: os.environ.get(m[1], ""), f["path"])
        send({"jsonrpc": "2.0", "id": id_, "result": {"files": files}})
    elif method == "shutdown":
        send({"jsonrpc": "2.0", "id": id_, "result": None})
    elif method == "exit":
        sys.exit(0)
    elif id_ is not None:
        send({"jsonrpc": "2.0", "id": id_, "error": {"code": -32601, "message": "no such method"}})
