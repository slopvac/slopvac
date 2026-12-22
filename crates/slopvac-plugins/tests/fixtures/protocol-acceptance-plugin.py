"""Replay plugin for the protocol acceptance corpus.

Usage: protocol-acceptance-plugin.py REPLY_FILE [INIT_FILE]

It answers `initialize` with a fixed reply that offers every hook kind under the id `main`.
When INIT_FILE is given, it answers `initialize` with the raw bytes of that file as the
`result` instead, so the corpus can drive the host's handshake with any `InitializeResult`.
For every other request it reads the raw bytes of REPLY_FILE, which the test writes before the
call, and sends them as the `result` of a response with the request's id. The bytes are
forwarded untouched, so the host's reader sees them exactly. Standard library only.
"""

import json
import sys

inp = sys.stdin.buffer
out = sys.stdout.buffer
reply_file = sys.argv[1]
init_file = sys.argv[2] if len(sys.argv) > 2 else None

KINDS = ["tagger", "extractor", "reporter", "fixer", "scorer", "provider", "recipe"]
HOOKS: list[dict] = [{"kind": k, "id": "main"} for k in KINDS]
HOOKS.append({"kind": "binary-extractor", "id": "main", "formats": ["docx"]})
INIT = {
    "protocolVersion": 1,
    "pluginInfo": {"name": "replay", "version": "1"},
    "capabilities": {
        "hooks": HOOKS,
        "features": {"required": [], "optional": []},
        "requiresNetwork": False,
    },
    "limits": {"maxMessageBytes": 1048576, "maxBatchDocuments": 8, "maxInFlight": 4},
}


def read_msg():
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


def send(body):
    out.write(b"Content-Length: %d\r\n\r\n" % len(body) + body)
    out.flush()


while True:
    msg = read_msg()
    if msg is None:
        sys.exit(0)
    method = msg.get("method")
    id_ = msg.get("id")
    if method == "initialize" and init_file is not None:
        with open(init_file, "rb") as f:
            raw = f.read()
        send(b'{"jsonrpc":"2.0","id":%d,"result":' % id_ + raw + b"}")
    elif method == "initialize":
        send(json.dumps({"jsonrpc": "2.0", "id": id_, "result": INIT}).encode())
    elif method == "shutdown":
        send(json.dumps({"jsonrpc": "2.0", "id": id_, "result": None}).encode())
    elif method == "exit":
        sys.exit(0)
    elif id_ is not None:
        with open(reply_file, "rb") as f:
            raw = f.read()
        send(b'{"jsonrpc":"2.0","id":%d,"result":' % id_ + raw + b"}")
