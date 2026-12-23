// A handler result that breaks an output rule: the shared driver refuses it and writes its one
// code line to standard error, and the SDK adds no line of its own for it.

import assert from "node:assert/strict";
import { spawn } from "node:child_process";
import { dirname, join } from "node:path";
import { test } from "node:test";
import { fileURLToPath } from "node:url";

const dist = join(dirname(fileURLToPath(import.meta.url)), "..", "dist", "index.js");

// The tagger answers a span one string index past the end of the text.
const plugin = `
const { Plugin } = require(${JSON.stringify(dist)});
new Plugin({ name: "bad-span", version: "1.0.0" })
  .tagger("bad-span", ["prose"], (doc) => [
    { kind: "prose", span: { start: 0, end: doc.text.length + 1 }, confidence: 1, evidence: "past the end" },
  ])
  .run();
`;

function frame(message) {
  const body = Buffer.from(JSON.stringify({ jsonrpc: "2.0", ...message }));
  return Buffer.concat([Buffer.from(`Content-Length: ${body.length}\r\n\r\n`), body]);
}

/** The plugin's frames on standard output, one parsed message per `next()`. */
function frames(stream) {
  let buffered = Buffer.alloc(0);
  const waiting = [];
  const ready = [];
  stream.on("data", (chunk) => {
    buffered = Buffer.concat([buffered, chunk]);
    for (;;) {
      const end = buffered.indexOf("\r\n\r\n");
      if (end === -1) return;
      const length = Number(/Content-Length: (\d+)/.exec(buffered.subarray(0, end).toString())[1]);
      if (buffered.length < end + 4 + length) return;
      const message = JSON.parse(buffered.subarray(end + 4, end + 4 + length).toString());
      buffered = buffered.subarray(end + 4 + length);
      (waiting.shift() ?? ((m) => ready.push(m)))(message);
    }
  });
  return () => (ready.length > 0 ? Promise.resolve(ready.shift()) : new Promise((r) => waiting.push(r)));
}

test("a span past the end is refused and standard error names the rule once", async () => {
  const child = spawn(process.execPath, ["-e", plugin], { stdio: ["pipe", "pipe", "pipe"] });
  let stderr = "";
  child.stderr.setEncoding("utf8").on("data", (chunk) => {
    stderr += chunk;
  });
  const closed = new Promise((resolve) => child.on("close", resolve));
  const next = frames(child.stdout);

  child.stdin.write(
    frame({
      id: 1,
      method: "initialize",
      params: {
        protocolVersion: 2,
        minProtocolVersion: 1,
        hostInfo: { name: "sdk-ts-test", version: "1" },
        capabilities: { hooks: ["tagger"], features: [] },
        offline: true,
        limits: { maxMessageBytes: 1048576, maxBatchDocuments: 64 },
      },
    }),
  );
  assert.ok((await next()).result);
  child.stdin.write(frame({ method: "initialized", params: {} }));
  child.stdin.write(
    frame({ id: 2, method: "tagger/tag", params: { tagger: "bad-span", documents: [{ id: "d1", text: "héllo" }] } }),
  );
  const reply = await next();
  assert.equal(reply.result.results[0].error.data.slopvac_code, "internal-error");
  // The driver writes the line before the reply, so it is in the pipe by now. Ending the
  // process by signal keeps the test off the exit path, which this test does not cover.
  child.kill("SIGKILL");
  await closed;

  const lines = stderr.split("\n").filter((line) => line !== "");
  assert.deepEqual(lines, ["slopvac-plugin: output-invalid[plugins-hooks-tag-span]"]);
});
