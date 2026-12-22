"""Protocol v1 binary extractor without the SDK, for the P20 and P24 cases.

Usage: binary_plugin.py MODE. Every mode declares one hook, ``office``, for docx and odt.
``ok`` gives each document the ``empty`` outcome. ``repeat-error`` gives each document the
same ``extract-malformed`` error, so two requests give equal results. ``odt-error`` gives that
error to odt documents only. Standard library only, like a plugin in any other language.
"""

import json
import sys

mode = sys.argv[1]
inp, out = sys.stdin.buffer, sys.stdout.buffer
state = "new"


def read():
    length = 0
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
    return json.loads(inp.read(length))


def send(obj):
    body = json.dumps(obj).encode()
    out.write(b"Content-Length: %d\r\n\r\n" % len(body) + body)
    out.flush()


def entry(doc):
    if mode == "repeat-error" or (mode == "odt-error" and doc["format"] == "odt"):
        error = {
            "code": -32009,
            "message": "e",
            "data": {"slopvac_code": "extract-malformed"},
        }
        return {"document": doc["id"], "error": error}
    return {"document": doc["id"], "outcome": "empty"}


while True:
    msg = read()
    if msg is None:
        sys.exit(0 if state == "shutdown" else 1)
    method, i, params = msg.get("method"), msg.get("id"), msg.get("params") or {}
    if method == "exit":
        sys.exit(0 if state == "shutdown" else 1)
    if i is None:
        continue
    if method == "initialize":
        hook = {"kind": "binary-extractor", "id": "office", "formats": ["docx", "odt"]}
        result = {
            "protocolVersion": 1,
            "pluginInfo": {"name": "binary", "version": "0"},
            "capabilities": {
                "hooks": [hook],
                "features": {"required": [], "optional": []},
                "requiresNetwork": False,
            },
            "limits": {
                "maxMessageBytes": params["limits"]["maxMessageBytes"],
                "maxBatchDocuments": 64,
                "maxInFlight": 1,
            },
        }
        state = "ready"
    elif method == "shutdown":
        state, result = "shutdown", None
    elif method == "binary-extractor/extract":
        result = {"results": [entry(d) for d in params["documents"]]}
    else:
        error = {
            "code": -32601,
            "message": "e",
            "data": {"slopvac_code": "method-not-found"},
        }
        send({"jsonrpc": "2.0", "id": i, "error": error})
        continue
    send({"jsonrpc": "2.0", "id": i, "result": result})
