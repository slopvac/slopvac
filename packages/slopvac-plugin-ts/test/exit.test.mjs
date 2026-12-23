// The process exit (plugin-protocol.md, section 3, step 5; referee cases P10 and P11): the
// plugin exits with status 0 after `shutdown` and `exit`, and with status 1 after `exit`
// alone, from the JavaScript thread and never by a signal. The nightly referee loop
// (crates/slopvac-plugin-node/tests/conformance.rs) repeats this on the compiled examples.

import assert from "node:assert/strict";
import { spawnSync } from "node:child_process";
import { dirname, join } from "node:path";
import { test } from "node:test";
import { fileURLToPath } from "node:url";

const dist = join(dirname(fileURLToPath(import.meta.url)), "..", "dist", "index.js");

const plugin = `const { Plugin } = require(${JSON.stringify(dist)});
new Plugin({ name: "exit-test", version: "1.0.0" }).tagger("t", ["code"], () => []).run();`;

function frame(message) {
  const body = Buffer.from(JSON.stringify({ jsonrpc: "2.0", ...message }));
  return Buffer.concat([Buffer.from(`Content-Length: ${body.length}\r\n\r\n`), body]);
}

const initialize = frame({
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
});

/** Run the plugin on `frames` as its whole input. */
function run(...frames) {
  return spawnSync(process.execPath, ["-e", plugin], {
    input: Buffer.concat([initialize, frame({ method: "initialized", params: {} }), ...frames]),
    timeout: 20_000,
  });
}

test("exit after shutdown gives status 0", () => {
  const child = run(frame({ id: 2, method: "shutdown" }), frame({ method: "exit" }));
  assert.deepEqual({ status: child.status, signal: child.signal }, { status: 0, signal: null });
});

test("exit without shutdown gives status 1", () => {
  const child = run(frame({ method: "exit" }));
  assert.deepEqual({ status: child.status, signal: child.signal }, { status: 1, signal: null });
});
