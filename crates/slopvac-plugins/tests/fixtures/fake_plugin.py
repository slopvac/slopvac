"""Scripted fake plugin for the host conformance tests (H-tests).

Usage: fake_plugin.py MODE [OVERRIDES_JSON] [PIDFILE]

MODE picks a misbehaviour; OVERRIDES_JSON is deep-merged into the initialize
result. With PIDFILE, every message received is appended to PIDFILE.log as a
JSON line before the plugin acts on it, so a test can wait for receipt and
check what the host sent. Standard library only.
"""

import base64
import json
import os
import signal
import subprocess
import sys
import time

mode = sys.argv[1] if len(sys.argv) > 1 else "ok"
overrides = json.loads(sys.argv[2]) if len(sys.argv) > 2 else {}
pidfile = sys.argv[3] if len(sys.argv) > 3 else None
# MODE "wire" or "wire+MODE2" also appends the raw bytes of every frame received to
# PIDFILE.wire, header included, and then behaves as "ok" or as MODE2.
wire = mode == "wire" or mode.startswith("wire+")
if wire:
    mode = "ok" if mode == "wire" else mode[len("wire+") :]
inp = sys.stdin.buffer
out = sys.stdout.buffer


def record(msg):
    if pidfile:
        with open(pidfile + ".log", "a") as f:
            f.write(json.dumps(msg) + "\n")


def frame(obj):
    body = json.dumps(obj).encode()
    return b"Content-Length: %d\r\n\r\n" % len(body) + body


def sized_frame(obj, size):
    """Frame obj with an envelope `pad` field so the body is exactly `size` bytes."""
    obj = dict(obj, pad="")
    base = len(json.dumps(obj).encode())
    assert size >= base, (size, base)
    obj["pad"] = "p" * (size - base)
    body = json.dumps(obj).encode()
    assert len(body) == size
    return b"Content-Length: %d\r\n\r\n" % len(body) + body


# A parked fixture ends on its own after this many seconds. No test waits for that: it only
# stops a host that never kills the plugin from leaving an orphan process behind.
PARK_SAFETY_EXIT = 60


def park():
    """Read nothing more and wait for the host's kill, the event that ends a blocked write."""
    # SIGALRM's default action ends the process, so a missed kill cannot leave it running.
    signal.alarm(PARK_SAFETY_EXIT)
    while True:
        signal.pause()


def park_after_head(script, length):
    """Read the head of a large binary request, act on it as `script` says, then park.

    x-binary "early_reply": answer from the head, which starts with the id, and then stop
    reading, so the host's write of the rest blocks on the pipe. "stall": stop reading after
    the head too, and never answer. "close_stdin": as "stall", but close standard input and
    keep standard output open, so the host's write fails while the plugin stays alive.
    "resume": with "early_reply" or "stall", read the rest of the request once SIGUSR1
    arrives, so the host's write finishes when the test says, then park.
    """
    resume = script.get("resume")
    head = inp.read(64)
    id_ = int(head.split(b",")[0].split(b":")[1])
    if pidfile:
        # Written before the answer, so a test that has the answer can read it.
        with open(pidfile, "w") as f:
            f.write(f"{os.getpid()}\n{id_}\n")
    early = script.get("early_reply")
    if early is not None:
        send(
            {
                "jsonrpc": "2.0",
                "id": id_,
                "result": {"results": [dict(early, document="d1")]},
            }
        )
    if script.get("close_stdin"):
        os.close(0)
    # The host's standard error reader sees this line once the head is read: the test's event
    # that the request is registered and its write has started.
    sys.stderr.write("parked\n")
    sys.stderr.flush()
    if resume:
        await_resume()
        inp.read(length - len(head))
    park()


def await_resume():
    """Wait for the test's SIGUSR1, which startup blocked for a script with "resume"."""
    signal.alarm(PARK_SAFETY_EXIT)
    signal.sigwait({signal.SIGUSR1})
    signal.alarm(0)


def read_msg():
    length = None
    raw = b""
    while True:
        line = inp.readline()
        if not line:
            return None
        raw += line
        line = line.rstrip(b"\r\n")
        if not line:
            break
        name, _, value = line.partition(b":")
        if name.lower() == b"content-length":
            length = int(value)
    script = overrides.get("x-binary", {})
    parks = (
        script.get("early_reply") is not None
        or script.get("stall")
        or script.get("close_stdin")
    )
    if parks and (length or 0) > 65536:
        park_after_head(script, length)
    body = inp.read(length)
    if wire and pidfile:
        with open(pidfile + ".wire", "ab") as f:
            f.write(raw + body)
    return json.loads(body)


def send(obj):
    out.write(frame(obj))
    out.flush()


def send_sized(obj, size):
    out.write(sized_frame(obj, size))
    out.flush()


def result(id_, value):
    send({"jsonrpc": "2.0", "id": id_, "result": value})


# A value that `raw_result` writes as the bare number 1e999, which no JSON encoder emits.
OVERFLOW = "@@1e999@@"


def raw_result(id_, value):
    body = json.dumps({"jsonrpc": "2.0", "id": id_, "result": value})
    body = body.replace(json.dumps(OVERFLOW), "1e999").encode()
    out.write(b"Content-Length: %d\r\n\r\n" % len(body) + body)
    out.flush()


def error(id_, code, slug, message="e"):
    send(
        {
            "jsonrpc": "2.0",
            "id": id_,
            "error": {"code": code, "message": message, "data": {"slopvac_code": slug}},
        }
    )


def token_error(code):
    """An error object that quotes the value of TOKEN in its message and in its data."""
    token = os.environ.get("TOKEN", "")
    return {
        "code": code,
        "message": f"token={token}",
        "data": {"slopvac_code": token, "detail": token, "supported": [token]},
    }


def merge(base, extra):
    for k, v in extra.items():
        if isinstance(v, dict) and isinstance(base.get(k), dict):
            merge(base[k], v)
        else:
            base[k] = v
    return base


def init_result():
    base = {
        "protocolVersion": 1,
        "pluginInfo": {"name": "fake", "version": "0.1"},
        "capabilities": {
            "hooks": [
                {"kind": "tagger", "id": "main"},
                {"kind": "fixer", "id": "main"},
            ],
            "features": {"required": [], "optional": []},
            "requiresNetwork": False,
        },
        "limits": {
            "maxMessageBytes": 1048576,
            "maxBatchDocuments": 64,
            "maxInFlight": 4,
        },
    }
    return merge(base, overrides)


def exec_environ():
    """The environment the process was started with. On Linux it is read from
    /proc/self/environ, so nothing the interpreter adds at startup shows."""
    try:
        with open("/proc/self/environ", "rb") as f:
            raw = f.read()
    except OSError:
        return dict(os.environ)
    pairs = (e.split(b"=", 1) for e in raw.split(b"\0") if e)
    return {k.decode("utf-8", "replace"): v.decode("utf-8", "replace") for k, v in pairs}


def tags_for(params):
    results = []
    for doc in params["documents"]:
        text = doc["text"]
        evidence = "ok"
        if mode == "env":
            evidence = json.dumps(dict(os.environ))
        if mode == "environ":
            evidence = json.dumps(exec_environ())
        if mode == "paths":
            evidence = json.dumps(doc.get("path"))
        if mode == "count":
            evidence = str(tag_requests)
        if mode in ("ids", "ids-cancel"):
            evidence = str(current_id)
        if mode == "rlimits":
            evidence = limits_evidence()
        if mode == "fds":
            evidence = json.dumps(open_fds())
        results.append(
            {
                "document": doc["id"],
                "tags": [
                    {
                        "kind": "code-fence",
                        "confidence": 1,
                        "span": {"start": 0, "end": len(text.encode())},
                        "evidence": evidence,
                    }
                ],
            }
        )
    return {"results": results}


def open_fds():
    """The descriptors above 2 that this process holds, each with its file's device and inode."""
    fds = []
    for name in os.listdir("/dev/fd"):
        fd = int(name)
        if fd <= 2:
            continue
        try:
            st = os.fstat(fd)
        except OSError:
            # The descriptor that listed the directory, closed by now.
            continue
        fds.append({"fd": fd, "dev": st.st_dev, "ino": st.st_ino})
    return fds


def write_pids(path, pids):
    """Write the pids to a temporary name, then rename, so a reader never sees part."""
    with open(path + ".tmp", "w") as f:
        f.write("\n".join(map(str, pids)))
    os.rename(path + ".tmp", path)


if overrides.get("x-binary", {}).get("resume"):
    # Blocked before the test can learn the pid, so an early signal waits for sigwait.
    signal.pthread_sigmask(signal.SIG_BLOCK, {signal.SIGUSR1})

if pidfile:
    # The host's leader heads the plugin's process group: the launcher on
    # Linux, the plugin itself elsewhere.
    write_pids(pidfile + ".leader", [os.getpgrp()])
    # The plugin itself, which the tests' process guard checks parents against.
    write_pids(pidfile + ".plugin", [os.getpid()])


def wait_for(path):
    """The contents of a file that a child creates by rename."""
    end = time.time() + 10
    while not os.path.exists(path) and time.time() < end:
        time.sleep(0.01)
    with open(path) as f:
        return f.read().strip()


def spawn_orphan():
    """A child in the same group that keeps the stdio pipes open, then the parent leaves."""
    child = subprocess.Popen(["sleep", "300"]).pid
    if pidfile:
        write_pids(pidfile, [child, os.getpid()])


def spawn_children(write=True):
    pids = [subprocess.Popen(["sleep", "300"]).pid]
    pids.append(subprocess.Popen(["sleep", "300"], start_new_session=True).pid)
    if pidfile and write:
        write_pids(pidfile, pids)
    return pids


def spawn_nested():
    """A child that leaves the group with `setsid` and starts a child of its own."""
    inner = pidfile + ".inner"
    sh = subprocess.Popen(
        ["sh", "-c", 'sleep 300 & echo $! > "$0.tmp"; mv "$0.tmp" "$0"; wait', inner],
        start_new_session=True,
    ).pid
    write_pids(pidfile, [sh, wait_for(inner)])


# Generation $2 writes its pid to "$1.$2", starts generation $2 - 1 and waits.
# Generation 1 sleeps.
CHAIN = """echo $$ > "$1.$2.tmp"; mv "$1.$2.tmp" "$1.$2"
if [ "$2" -gt 1 ]; then sh -c "$0" "$0" "$1" $(($2 - 1)) & wait; else exec sleep 300; fi"""


def spawn_chain(depth):
    """A chain of `depth` generations outside the group, each a child of the one before."""
    subprocess.Popen(
        ["sh", "-c", CHAIN, CHAIN, pidfile, str(depth)], start_new_session=True
    )
    write_pids(pidfile, [wait_for("%s.%d" % (pidfile, g)) for g in range(depth, 0, -1)])


def move_group():
    """Start a child in a new process group of the session, then move into that group."""
    child = subprocess.Popen(["sleep", "300"], preexec_fn=lambda: os.setpgid(0, 0)).pid
    os.setpgid(0, child)
    write_pids(pidfile, [os.getpid(), child])


def spawn_daemon():
    """Double fork: a child in a new session starts a grandchild and exits first."""
    inner = pidfile + ".daemon"
    sh = subprocess.Popen(
        ["sh", "-c", 'sleep 300 & echo $! > "$0.tmp"; mv "$0.tmp" "$0"', inner],
        start_new_session=True,
    )
    sh.wait()
    return int(wait_for(inner))


def loop_started():
    """Mark that a loop is running, so a test knows the cap did not end the
    plugin before the loop."""
    if pidfile:
        write_pids(pidfile + ".loop", [os.getpid()])


def fork_loop():
    """Fork a sleeping child every 10 ms until the host ends the plugin."""
    first = True
    while True:
        if os.fork() == 0:
            time.sleep(300)
            os._exit(0)
        if first:
            loop_started()
            first = False
        time.sleep(0.01)


def allocate():
    """Allocate and touch 1 MiB every 20 ms until an allocation fails."""
    held = [bytearray(1 << 20)]
    loop_started()
    while True:
        held.append(bytearray(1 << 20))
        time.sleep(0.02)


ODD_NAME = """import os, sys, time
with open("/proc/self/comm", "wb") as f:
    f.write(b"\\xff(x) ")
with open(sys.argv[1] + ".tmp", "w") as f:
    f.write(str(os.getpid()))
os.rename(sys.argv[1] + ".tmp", sys.argv[1])
time.sleep(300)
"""


def spawn_odd_name():
    """A child in a new session whose process name is not UTF-8."""
    inner = pidfile + ".odd"
    subprocess.Popen([sys.executable, "-c", ODD_NAME, inner], start_new_session=True)
    return int(wait_for(inner))


def limits_evidence():
    import resource

    names = ["CPU", "NOFILE", "CORE", "FSIZE", "DATA"]
    return json.dumps(
        {n: resource.getrlimit(getattr(resource, "RLIMIT_" + n)) for n in names}
    )


if mode == "stray-stdout":
    out.write(b"hello\r\n")
    out.flush()

shut = False
pending_tag = None
pending_params = None
# Mode "answer-after-drop": the tag request the plugin answered only with a cancel error.
dropped_tag = None
dropped_params = None
tag_requests = 0
current_id = None
sized = int(mode.split(":")[1]) if mode.startswith("body:") else None
init_sized = int(mode.split(":")[1]) if mode.startswith("init-body:") else None
# init-then:N writes the initialize reply and an N-byte notification in one write.
init_then = int(mode.split(":")[1]) if mode.startswith("init-then:") else None
while True:
    msg = read_msg()
    if msg is None:
        sys.exit(0)
    record(msg)
    method = msg.get("method")
    id_ = msg.get("id")
    current_id = id_
    if method == "tagger/tag":
        tag_requests += 1
    if method == "initialize":
        if mode == "silent-init":
            time.sleep(300)
        if mode == "version-unsupported":
            # The refusal carries the plugin's own range in `data.supported`.
            send(
                {
                    "jsonrpc": "2.0",
                    "id": id_,
                    "error": {
                        "code": -32001,
                        "message": "e",
                        "data": {
                            "slopvac_code": "protocol-version-unsupported",
                            "supported": [5, 6],
                        },
                    },
                }
            )
            continue
        if mode in ("init-error-token", "version-token"):
            # A refusal of initialize that quotes the value of a variable it received, in its
            # message and in its data.
            send(
                {
                    "jsonrpc": "2.0",
                    "id": id_,
                    "error": token_error(-32602 if mode == "init-error-token" else -32001),
                }
            )
            continue
        if mode.startswith("init-error:"):
            # init-error:CODE:LABEL answers initialize with that numeric code and label.
            _, num, label = mode.split(":", 2)
            send(
                {
                    "jsonrpc": "2.0",
                    "id": id_,
                    "error": {
                        "code": int(num),
                        "message": "refused",
                        "data": {"slopvac_code": label, "supported": [3, 4]},
                    },
                }
            )
            continue
        if mode in ("hang", "stderr-after-exit", "oversize-4g") and pidfile:
            write_pids(pidfile, [os.getpid()])
        if mode == "stray-init":
            # A child outside the group, started before a reply the host refuses.
            # It runs Python, not `sleep`: macOS `ps -E` shows no environment for
            # a system binary, and the test finds the child by its environment.
            stray = subprocess.Popen(
                [sys.executable, "-c", "import time; time.sleep(300)"],
                start_new_session=True,
            ).pid
            write_pids(pidfile, [stray])
        if mode == "info-token":
            # A successful initialize whose pluginInfo quotes the value of a variable it
            # received, in its name and in its version.
            token = os.environ.get("TOKEN", "")
            reply = init_result()
            reply["pluginInfo"] = {"name": f"fake-{token}", "version": f"0.1-{token}"}
            raw_result(id_, reply)
            continue
        if init_sized:
            send_sized({"jsonrpc": "2.0", "id": id_, "result": init_result()}, init_sized)
            continue
        if init_then:
            reply = frame({"jsonrpc": "2.0", "id": id_, "result": init_result()})
            noise = sized_frame({"jsonrpc": "2.0", "method": "noise"}, init_then)
            out.write(reply + noise)
            out.flush()
            continue
        raw_result(id_, init_result())
    elif method == "initialized":
        if mode == "orphan-init":
            spawn_orphan()
            sys.exit(0)
        if mode == "flood" or mode.startswith("flood:"):
            count = int(mode.split(":")[1]) if ":" in mode else 1500
            for _ in range(count):
                send({"jsonrpc": "2.0", "method": "noise", "params": {}})
        if mode == "header-padding":
            # Valid frames whose bodies are tiny and whose headers are not.
            body = json.dumps(
                {"jsonrpc": "2.0", "method": "noise", "params": {}}
            ).encode()
            pad = b"".join(b"X-Pad-%d: %s\r\n" % (i, b"a" * 1000) for i in range(7))
            head = b"Content-Length: %d\r\n" % len(body) + pad + b"\r\n"
            for _ in range(40):
                out.write(head + body)
            out.flush()
        if mode == "children" or mode == "ignore-shutdown":
            spawn_children()
        if mode == "nested":
            spawn_nested()
        if mode.startswith("chain:"):
            spawn_chain(int(mode.split(":")[1]))
        if mode.startswith("chain-hang:"):
            # The chain, then a leader that stops reading, so only a kill ends it.
            spawn_chain(int(mode.split(":")[1]))
            time.sleep(300)
        if mode == "move-group":
            # The leader stops reading, so only a kill ends it.
            move_group()
            time.sleep(300)
        if mode == "no-read":
            time.sleep(300)
        if mode == "three-children":
            # TM-4: one in the group, one after `setsid`, one by double fork.
            write_pids(pidfile, spawn_children(write=False) + [spawn_daemon()])
            time.sleep(300)
        if mode == "busy":
            while True:
                pass
        if mode == "alloc":
            allocate()
        if mode == "fork-loop":
            fork_loop()
        if mode == "stall-idle":
            # Part of a frame, then nothing, with no request in flight.
            out.write(b"Content-Length: 100\r\n\r\n{")
            out.flush()
            time.sleep(300)
        if mode == "stderr-lines":
            sys.stderr.write("first line\nsecond \x1b[31mline\nthird\r\n")
            sys.stderr.write("x" * 5000 + "\n")
            sys.stderr.flush()
            if pidfile:
                write_pids(pidfile, [os.getpid()])
        if mode == "detach-then-term":
            # On Linux the parent is the launcher, and the daemon is its child.
            write_pids(pidfile, [spawn_daemon()])
            os.kill(os.getppid(), 15)
            time.sleep(300)
        if mode == "leave-and-exit":
            # A child in the group, one after `setsid` and one by double fork.
            write_pids(pidfile, spawn_children(write=False) + [spawn_daemon()])
            sys.exit(3)
        if mode.startswith("odd-name:"):
            write_pids(pidfile, [spawn_odd_name()])
            if mode == "odd-name:exit":
                sys.exit(0)
            time.sleep(300)
        if mode == "kill-launcher":
            # On Linux the parent is the launcher.
            os.kill(os.getppid(), 9)
            time.sleep(300)
        if mode == "big-file":
            # Python ignores SIGXFSZ; restore the default so the limit kills.
            import signal

            signal.signal(signal.SIGXFSZ, signal.SIG_DFL)
            with open(pidfile + ".big", "wb") as f:
                f.write(b"x" * (2 << 20))
                f.flush()
            time.sleep(300)
        if mode == "stderr-flood":
            sys.stderr.write("x" * (10 * 1024 * 1024))
            sys.stderr.flush()
    elif method == "shutdown":
        if mode == "ignore-shutdown":
            time.sleep(300)
        if mode == "refuse-shutdown":
            error(id_, -32603, "internal-error")
            continue
        shut = True
        result(id_, None)
    elif method == "exit":
        if mode == "eof-before-exit":
            # Standard output ends first; the process leaves only after the
            # host has closed standard input, which it does after `exit`, and
            # a further pause. A host that treats this end of stream as a
            # failure has killed the plugin by then; the host's 10 s exit
            # timer leaves the pause no way to fail a correct host.
            os.close(1)
            while inp.read(65536):
                pass
            time.sleep(0.3)
        if mode == "exit-3":
            sys.exit(3)
        if mode == "stderr-after-exit":
            sys.stderr.write("x" * (2 * 1024 * 1024))
            sys.stderr.flush()
        if mode == "refuse-shutdown":
            sys.exit(0)
        sys.exit(0 if shut else 1)
    elif method == "$/cancelRequest":
        if mode in ("cancel-ok", "ids-cancel") and pending_tag is not None:
            error(pending_tag, -32005, "request-cancelled")
            pending_tag = None
        elif mode == "answer-after-drop" and pending_tag is not None:
            error(pending_tag, -32005, "request-cancelled")
            dropped_tag, dropped_params = pending_tag, pending_params
            pending_tag = None
        elif mode == "cancel-late-answer" and pending_tag is not None:
            result(pending_tag, tags_for(pending_params))
            pending_tag = None
    elif method == "tagger/tag":
        if mode == "tag-error-token":
            send({"jsonrpc": "2.0", "id": id_, "error": token_error(-32602)})
            continue
        if mode == "entry-error-token":
            results = [
                {"document": d["id"], "error": token_error(-32602)}
                for d in msg["params"]["documents"]
            ]
            result(id_, {"results": results})
            continue
        if mode == "dup-key-token":
            # A reply that the strict reader refuses, at a key that holds the value of TOKEN.
            key = json.dumps(os.environ.get("TOKEN", "")).encode()
            raw = b'{"jsonrpc":"2.0","id":%d,"result":{%s:1,%s:2}}' % (id_, key, key)
            out.write(b"Content-Length: %d\r\n\r\n" % len(raw) + raw)
            out.flush()
            continue
        if mode == "output-token":
            # A result that the host refuses, at a key and in a value that hold TOKEN.
            token = os.environ.get("TOKEN", "")
            results = [
                {"document": d["id"], "tags": [{"kind": token}], token: token}
                for d in msg["params"]["documents"]
            ]
            result(id_, {"results": results})
            continue
        if mode == "echo-token-and-exit":
            # A plugin that echoes the value of a variable it received, then fails.
            sys.stderr.write(f"token={os.environ.get('TOKEN', '')}\n")
            sys.stderr.flush()
            sys.exit(3)
        if mode in ("hang", "cancel-ok", "cancel-late-answer") or (
            mode == "answer-after-drop" and dropped_tag is None
        ):
            pending_tag = id_
            pending_params = msg["params"]
        elif mode == "answer-after-drop":
            # The host sends this request only after the dropped call returned, so the
            # late answer reaches a host that no longer waits for it.
            result(dropped_tag, tags_for(dropped_params))
            result(id_, tags_for(msg["params"]))
        elif mode == "slow-frame":
            # Half a frame, a pause longer than the stall limit, then the rest.
            body = json.dumps(
                {"jsonrpc": "2.0", "id": id_, "result": tags_for(msg["params"])}
            ).encode()
            head = b"Content-Length: %d\r\n\r\n" % len(body)
            out.write(head + body[:10])
            out.flush()
            time.sleep(1.0)
            out.write(body[10:])
            out.flush()
        elif mode == "orphan-tag":
            spawn_orphan()
            sys.exit(3)
        elif mode == "stderr-tail":
            for i in range(20000):
                sys.stderr.write("line-%05d\n" % i)
            sys.stderr.flush()
            sys.exit(3)
        elif sized:
            send_sized(
                {"jsonrpc": "2.0", "id": id_, "result": tags_for(msg["params"])}, sized
            )
        elif mode == "duplicate-response":
            result(id_, tags_for(msg["params"]))
            result(id_, tags_for(msg["params"]))
        elif mode == "top-array":
            send([])
        elif mode == "dup-key":
            # A reply whose result holds one key twice, which the strict reader refuses.
            raw = b'{"jsonrpc":"2.0","id":%d,"result":{"a":1,"a":2}}' % id_
            out.write(b"Content-Length: %d\r\n\r\n" % len(raw) + raw)
            out.flush()
        elif mode == "bad-envelope":
            # A reply that breaks the envelope: the version is not "2.0".
            send({"jsonrpc": "1.0", "id": id_, "result": {}})
        elif mode == "bad-error-object":
            # A top-level error reply whose code is not a number: there is no result.
            send({"jsonrpc": "2.0", "id": id_, "error": {"code": "bad", "message": "m"}})
        elif mode == "ids-cancel" and tag_requests == 1:
            pending_tag = id_
        elif mode == "exit-mid":
            sys.stderr.write("boom \x1b[31mred\x1b[0m\n")
            sys.stderr.flush()
            sys.exit(3)
        elif mode == "exit-hostile":
            sys.stderr.write(
                "x\x1b]8;;https://evil.example\x07link\x1b]8;;\x07\x9b31m\u202eRTL\u200b\n"
                "::error::injected\nkept\ttab\n"
            )
            sys.stderr.flush()
            sys.exit(3)
        elif mode == "partial-frame":
            out.write(b"Content-Length: 100\r\n\r\n{")
            out.flush()
            time.sleep(300)
        elif mode == "partial-big":
            # A header for a 1,000,000-byte body and 600,000 of its bytes.
            out.write(b"Content-Length: 1000000\r\n\r\n" + b" " * 600000)
            out.flush()
            time.sleep(300)
        elif mode == "oversize":
            out.write(b"Content-Length: 99999999\r\n\r\n")
            out.flush()
            time.sleep(300)
        elif mode == "oversize-4g":
            # Threat model TM-1: a 4 GiB header, then a 16 MiB + 1 byte body.
            # A closed pipe does not end the plugin, so only a kill does.
            try:
                out.write(b"Content-Length: 4294967296\r\n\r\n")
                out.write(b"x" * (16 * 1024 * 1024 + 1))
                out.flush()
            except OSError:
                pass
            time.sleep(300)
        elif mode == "doc-error":
            docs = msg["params"]["documents"]
            res = tags_for(msg["params"])
            res["results"][1] = {
                "document": docs[1]["id"],
                "error": {
                    "code": -32006,
                    "message": "binary",
                    "data": {"slopvac_code": "document-invalid"},
                },
            }
            result(id_, res)
        elif mode == "bad-span":
            res = tags_for(msg["params"])
            res["results"][0]["tags"][0]["span"]["end"] = 10_000
            result(id_, res)
        elif mode == "missing-doc":
            res = tags_for(msg["params"])
            res["results"] = res["results"][:-1]
            result(id_, res)
        elif mode == "unknown-id":
            result(9999, {"results": []})
            result(id_, tags_for(msg["params"]))
        else:
            result(id_, tags_for(msg["params"]))
    elif method == "fixer/fix" and mode.startswith(
        ("fix-edits:", "fix-bytes:", "fix-sizes:")
    ):
        # `fix-edits:N`: N edits of one inserted byte each. `fix-bytes:SIZE:N`: N edits of SIZE
        # inserted bytes each. `fix-sizes:A,B,...`: one edit per size. Every edit is a
        # zero-width insert inside the finding, at its own offset.
        parts = mode.split(":")
        if parts[0] == "fix-edits":
            sizes = [1] * int(parts[1])
        elif parts[0] == "fix-bytes":
            sizes = [int(parts[1])] * int(parts[2])
        else:
            sizes = [int(n) for n in parts[1].split(",")]
        results = []
        for doc in msg["params"]["documents"]:
            start = doc["findings"][0]["span"]["start"]
            edits = [
                {
                    "finding": 0,
                    "span": {"start": start + i, "end": start + i},
                    "text": "y" * size,
                }
                for i, size in enumerate(sizes)
            ]
            results.append({"document": doc["id"], "edits": edits})
        result(id_, {"results": results})
    elif method == "fixer/fix":
        findings_by_doc = msg["params"]["documents"]
        results = []
        for doc in findings_by_doc:
            f = doc["findings"][0]["span"]
            start = f["start"] - 1 if mode == "fix-outside" else f["start"]
            results.append(
                {
                    "document": doc["id"],
                    "edits": [
                        {
                            "finding": 0,
                            "span": {"start": start, "end": f["end"]},
                            "text": "fixed",
                        }
                    ],
                }
            )
        result(id_, {"results": results})
    elif method == "extractor/extract":
        # One segment over the first word, converted to upper case.
        res = []
        for doc in msg["params"]["documents"]:
            word = doc["text"].split(" ")[0]
            seg = {"span": {"start": 0, "end": len(word.encode())}, "context": "prose"}
            # `overflow-string` converts to the text "1e999", `overflow-number` to the
            # bare number 1e999 where the text belongs.
            text = {"overflow-string": "1e999", "overflow-number": OVERFLOW}.get(
                word, word.upper()
            )
            seg: dict[str, object] = dict(seg, text=text)
            # Extension data: `marker-literal` carries an ordinary object whose key is the
            # old in-band marker, `overflow-extension` a bare 1e999 the host ignores.
            if word == "marker-literal":
                seg["x-meta"] = {"slopvac-number-out-of-range": "1e999"}
            elif word == "overflow-extension":
                seg["x-meta"] = {"deep": [OVERFLOW]}
            res.append({"document": doc["id"], "segments": [seg]})
        raw_result(id_, {"results": res})
    elif method == "scorer/score":
        # 1.5 per finding; a document without findings gets no score.
        res = []
        for doc in msg["params"]["documents"]:
            entry = {"document": doc["id"]}
            if doc["text"].startswith("overflow"):
                entry["score"] = OVERFLOW
            elif doc["text"].startswith("mixed"):
                # An out-of-range number in an ignored field beside a score that is not a number.
                entry["x-extra"] = OVERFLOW
                entry["score"] = "bad"
            elif doc["findings"]:
                entry["score"] = 1.5 * len(doc["findings"])
            res.append(entry)
        raw_result(id_, {"results": res})
    elif method == "reporter/render":
        p = msg["params"]
        out_text = "%s:%s" % (p["report"]["schema_version"], p["options"]["width"])
        result(id_, {"output": out_text, "media_type": "text/plain"})
    elif method == "provider/complete":
        # The text reversed; an item whose instruction is "fail" gets an error.
        p = msg["params"]
        res = []
        for item in p["items"]:
            if item.get("instruction") == "fail":
                err = {
                    "code": -32007,
                    "message": "off",
                    "data": {"slopvac_code": "offline"},
                }
                res.append({"item": item["id"], "error": err})
            else:
                # Mode "env": the answer is the environment this plugin sees.
                text = (
                    json.dumps(dict(os.environ)) if mode == "env" else item["text"][::-1]
                )
                res.append(
                    {
                        "item": item["id"],
                        "text": text,
                        "model": p["model"] + "-echo",
                    }
                )
        result(id_, {"results": res})
    elif method == "recipe/plan":
        p = msg["params"]
        files = [
            {
                "path": p["harness"] + "/AGENTS.md",
                "action": "write",
                "content": p["options"]["marker"],
            },
            {"path": "old.md", "action": "remove"},
        ]
        result(id_, {"files": files})
    elif method == "binary-extractor/extract":
        # OVERRIDES_JSON key "x-binary" scripts the answer: "entry" is sent as the result
        # entry, "hang" never answers, "await_cancel" answers only the request's
        # "$/cancelRequest" (mode "cancel-ok"), "answer_after" waits that many seconds before
        # it answers, "resume" answers a request it read whole once SIGUSR1 arrives, and
        # "reply_size" pads the reply to that many bytes.
        # Without a script the plugin decodes the file and returns one segment that states
        # the decoded length, or extract-malformed when bytes and byte_length disagree.
        script = overrides.get("x-binary", {})
        doc = msg["params"]["documents"][0]
        if script.get("hang"):
            time.sleep(300)
        if script.get("await_cancel"):
            pending_tag = id_
            continue
        if "answer_after" in script:
            time.sleep(script["answer_after"])
        if script.get("resume"):
            await_resume()
        entry = script.get("entry")
        if entry is None:
            raw = base64.b64decode(doc["bytes"], validate=True)
            if len(raw) != doc["byte_length"]:
                entry = {
                    "error": {
                        "code": -32009,
                        "message": "length",
                        "data": {"slopvac_code": "extract-malformed"},
                    }
                }
            else:
                entry = {
                    "outcome": "extracted",
                    "segments": [
                        {
                            "part": "word/document.xml",
                            "locator": "p[1]",
                            "span": {"start": 0, "end": len(raw)},
                            "text": f"{doc['format']} {len(raw)}",
                            "context": "prose",
                            "role": "body",
                        }
                    ],
                }
        reply = {
            "jsonrpc": "2.0",
            "id": id_,
            "result": {"results": [dict(entry, document=doc["id"])]},
        }
        if "reply_size" in script:
            send_sized(reply, script["reply_size"])
        else:
            send(reply)
    elif id_ is not None:
        error(id_, -32601, "method-not-found")
