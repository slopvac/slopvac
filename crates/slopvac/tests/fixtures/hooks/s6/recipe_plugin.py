"""A recipe plugin for the hook wiring S6 setup apply tests. Standard library only.

Usage: recipe_plugin.py LOG_DIR PLUGIN_ID HOOKS_JSON

HOOKS_JSON is the `hooks` list of the manifest, as JSON, and the `initialize` reply offers
it unless the script says otherwise. Each start appends a line to LOG_DIR/<PLUGIN_ID>.spawns.
The params of every `recipe/plan` request are appended to LOG_DIR/<PLUGIN_ID>.requests as
one JSON line. How the plugin answers comes from LOG_DIR/script.json, which the test writes
before each run, under the key PLUGIN_ID:

- "plans": a map from the recipe hook id to the `files` of its plan.
- "offer_hooks": the hooks the `initialize` reply offers, in place of HOOKS_JSON.
- "shutdown_noise": n sends n unsolicited notifications when the plugin receives `shutdown`,
  before its answer, so the host's final drain reads them.

The plugin never writes a project file: the host applies the plan.
"""

import json
import os
import sys

log_dir, plugin_id, hooks_json = sys.argv[1], sys.argv[2], sys.argv[3]
inp = sys.stdin.buffer
out = sys.stdout.buffer

with open(os.path.join(log_dir, plugin_id + ".spawns"), "a") as f:
    f.write("spawn\n")


def script():
    try:
        with open(os.path.join(log_dir, "script.json")) as f:
            return json.load(f).get(plugin_id, {})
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


while True:
    msg = read_msg()
    if msg is None:
        sys.exit(0)
    method = msg.get("method")
    id_ = msg.get("id")
    if method == "initialize":
        hooks = script().get("offer_hooks", json.loads(hooks_json))
        send({"jsonrpc": "2.0", "id": id_, "result": {
            "protocolVersion": 1,
            "pluginInfo": {"name": plugin_id, "version": "1.0.0"},
            "capabilities": {
                "hooks": hooks,
                "features": {"required": [], "optional": []},
                "requiresNetwork": False,
            },
            "limits": {"maxMessageBytes": 1048576, "maxBatchDocuments": 64, "maxInFlight": 4},
        }})
    elif method == "recipe/plan":
        params = msg["params"]
        with open(os.path.join(log_dir, plugin_id + ".requests"), "a") as f:
            f.write(json.dumps(params) + "\n")
        files = script().get("plans", {}).get(params.get("recipe"), [])
        send({"jsonrpc": "2.0", "id": id_, "result": {"files": files}})
    elif method == "shutdown":
        for _ in range(script().get("shutdown_noise", 0)):
            send({"jsonrpc": "2.0", "method": "noise", "params": {}})
        send({"jsonrpc": "2.0", "id": id_, "result": None})
    elif method == "exit":
        sys.exit(0)
    elif id_ is not None:
        send({"jsonrpc": "2.0", "id": id_, "error": {"code": -32601, "message": "no such method"}})
