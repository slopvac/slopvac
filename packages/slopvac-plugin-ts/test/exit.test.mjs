// The process exit (plugin-protocol.md, section 3, step 5; referee cases P10 and P11): the
// plugin exits with the driver's status, 0 after `shutdown` and `exit` and 1 after `exit`
// alone, never by a signal. The JavaScript thread ends the process well before the driver's
// deadline, and no `process.on("exit")` listener runs, so one that sets `exitCode` or stalls
// changes nothing. A synchronous handler that blocks the JavaScript thread still gives the
// status, from the driver's deadline, well within the host's two-second kill. The nightly
// referee loop (crates/slopvac-plugin-node/tests/conformance.rs) repeats the exits on the
// compiled examples.
//
// Standard input stays open until the plugin exits, so only `exit` can end it: an end of input
// gives the same statuses and would hide a plugin that ignores `exit`.

import assert from "node:assert/strict";
import { spawn } from "node:child_process";
import { dirname, join } from "node:path";
import { afterEach, test } from "node:test";
import { fileURLToPath } from "node:url";

const dist = join(dirname(fileURLToPath(import.meta.url)), "..", "dist", "index.js");

/** The host's kill deadline after `exit` (plugin-protocol.md, section 3). */
const HOST_KILL_MS = 2000;
/**
 * The driver's deadline (crates/slopvac-plugin-node/src/stdio.rs, EXIT_GRACE). An exit before
 * it came from the JavaScript thread.
 */
const EXIT_GRACE_MS = 500;
/** How long a test waits for any one step before it kills the plugin. */
const STEP_MS = 10_000;
/** Written by the plugin's `process.on("exit")` listener, which a protocol exit never runs. */
const LISTENER = "exit-listener";
/** Written by the blocking handler just before it starts to spin. */
const SPINNING = "spinning";

/** Listener bodies, run after the marker: one that overrides the status, one that stalls. */
const SETS_EXIT_CODE_0 = "process.exitCode = 0;";
const STALLS = "for (;;) {}";

/**
 * A plugin whose tagger runs `handler`, the source of a function, with a `process.on("exit")`
 * listener that writes the marker and then runs `listener`.
 */
function plugin(handler, listener) {
  return `const { Plugin } = require(${JSON.stringify(dist)});
process.on("exit", () => { process.stderr.write(${JSON.stringify(`${LISTENER}\n`)}); ${listener} });
new Plugin({ name: "exit-test", version: "1.0.0" }).tagger("t", ["code"], ${handler}).run();`;
}

function frame(message) {
  const body = Buffer.from(JSON.stringify({ jsonrpc: "2.0", ...message }));
  return Buffer.concat([Buffer.from(`Content-Length: ${body.length}\r\n\r\n`), body]);
}

const initialize = {
  id: 1,
  method: "initialize",
  params: {
    protocolVersion: 2,
    minProtocolVersion: 1,
    hostInfo: { name: "exit-test", version: "1" },
    capabilities: { hooks: ["tagger"], features: [] },
    offline: true,
    limits: { maxMessageBytes: 16777216, maxBatchDocuments: 64 },
  },
};

/** Reject after `ms` with `what`, and kill `child`. */
function deadline(child, ms, what) {
  let timer;
  const expired = new Promise((_, reject) => {
    timer = setTimeout(() => {
      child.kill("SIGKILL");
      reject(new Error(`timed out: ${what}`));
    }, ms);
  });
  return { expired, clear: () => clearTimeout(timer) };
}

/** Every plugin still running, killed after each test so a failed one leaves none behind. */
const children = new Set();
afterEach(() => {
  for (const child of children) {
    child.kill("SIGKILL");
    child.stdin.destroy();
  }
  children.clear();
});

/** Start the plugin with `handler` and `listener`, with standard input open, and read its frames. */
function start(handler = "() => []", listener = "") {
  const child = spawn(process.execPath, ["-e", plugin(handler, listener)], {
    stdio: ["pipe", "pipe", "pipe"],
  });
  children.add(child);
  child.on("exit", () => children.delete(child));
  let out = Buffer.alloc(0);
  let err = "";
  const replies = [];
  const waiters = [];
  const wake = () => {
    for (const w of waiters.splice(0)) w();
  };
  child.stdout.on("data", (chunk) => {
    out = Buffer.concat([out, chunk]);
    for (;;) {
      const head = out.indexOf("\r\n\r\n");
      if (head === -1) break;
      const length = Number(/Content-Length: (\d+)/i.exec(out.subarray(0, head).toString())[1]);
      if (out.length < head + 4 + length) break;
      replies.push(JSON.parse(out.subarray(head + 4, head + 4 + length).toString()));
      out = out.subarray(head + 4 + length);
    }
    wake();
  });
  child.stderr.on("data", (chunk) => {
    err += chunk;
    wake();
  });
  const exited = new Promise((resolve) => {
    child.on("exit", (status, signal) => resolve({ status, signal, at: performance.now() }));
  });
  // Standard error is read to its end only by `close`, which can come after `exit`.
  const closed = new Promise((resolve) => child.on("close", resolve));
  child.on("exit", wake);
  /** Wait until `ready()` holds, failing after STEP_MS or when the plugin exits first. */
  async function until(what, ready) {
    const { expired, clear } = deadline(child, STEP_MS, what);
    try {
      while (!ready()) {
        if (child.exitCode !== null || child.signalCode !== null) {
          throw new Error(`plugin exited before ${what}; stderr: ${err}`);
        }
        await Promise.race([new Promise((r) => waiters.push(r)), expired]);
      }
    } finally {
      clear();
    }
  }
  return {
    send: (message) => child.stdin.write(frame(message)),
    stderr: () => err,
    /** The reply with `id`, once it arrives. */
    async reply(id) {
      await until(`the reply to ${id}`, () => replies.some((r) => r.id === id));
      return replies.find((r) => r.id === id);
    },
    stderrHas: (marker) => until(`"${marker}" on stderr`, () => err.includes(marker)),
    /**
     * The exit, with standard input still open: its status, signal and time, and the whole of
     * standard error, read once the streams close.
     */
    async exit() {
      const { expired, clear } = deadline(child, STEP_MS, "the exit");
      try {
        const ended = await Promise.race([exited, expired]);
        child.stdin.destroy();
        await Promise.race([closed, expired]);
        return { ...ended, stderr: err };
      } finally {
        clear();
        child.stdin.destroy();
      }
    },
  };
}

/** Start a plugin and finish the handshake, checking the reply to `initialize`. */
async function initialized(handler, listener) {
  const p = start(handler, listener);
  p.send(initialize);
  const reply = await p.reply(1);
  assert.deepEqual(
    { protocolVersion: reply.result?.protocolVersion, pluginInfo: reply.result?.pluginInfo },
    { protocolVersion: 1, pluginInfo: { name: "exit-test", version: "1.0.0" } },
    JSON.stringify(reply),
  );
  p.send({ method: "initialized", params: {} });
  return p;
}

/**
 * Send `exit`, after `shutdown` when `shutDown`, and return how the plugin ended: status,
 * signal, milliseconds after `exit`, and whether its exit listener ran.
 */
async function protocolExit(p, shutDown) {
  if (shutDown) {
    p.send({ id: 2, method: "shutdown" });
    assert.deepEqual(await p.reply(2), { jsonrpc: "2.0", id: 2, result: null });
  }
  const sent = performance.now();
  p.send({ method: "exit" });
  const { status, signal, at, stderr } = await p.exit();
  return { status, signal, ms: at - sent, listener: stderr.includes(LISTENER), stderr };
}

/** Check that the plugin ended with `status`, no signal and no listener, from the JavaScript thread. */
function assertJsExit(run, status) {
  assert.deepEqual(
    { status: run.status, signal: run.signal, listener: run.listener },
    { status, signal: null, listener: false },
    run.stderr,
  );
  assert.ok(run.ms < EXIT_GRACE_MS, `exit took ${run.ms} ms, so the deadline gave it`);
}

test("exit after shutdown gives status 0 from the JavaScript thread", async () => {
  assertJsExit(await protocolExit(await initialized(), true), 0);
});

test("exit without shutdown gives status 1 from the JavaScript thread", async () => {
  assertJsExit(await protocolExit(await initialized(), false), 1);
});

test("an exit listener that sets exitCode = 0 does not change the driver's status 1", async () => {
  assertJsExit(await protocolExit(await initialized(undefined, SETS_EXIT_CODE_0), false), 1);
});

test("an exit listener that stalls does not hold the exit or change the driver's status", async () => {
  assertJsExit(await protocolExit(await initialized(undefined, STALLS), true), 0);
  assertJsExit(await protocolExit(await initialized(undefined, STALLS), false), 1);
});

test("exit while a handler blocks the JavaScript thread gives the status within the kill deadline", async () => {
  const p = await initialized(
    `() => { process.stderr.write(${JSON.stringify(`${SPINNING}\n`)}); for (;;) {} }`,
  );
  p.send({ id: 2, method: "tagger/tag", params: { tagger: "t", documents: [{ id: "d", text: "x" }] } });
  await p.stderrHas(SPINNING);
  const run = await protocolExit(p, false);
  assert.deepEqual(
    { status: run.status, signal: run.signal, listener: run.listener },
    { status: 1, signal: null, listener: false },
    run.stderr,
  );
  assert.ok(run.ms < HOST_KILL_MS, `exit took ${run.ms} ms`);
});
