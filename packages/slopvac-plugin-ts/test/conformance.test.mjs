// The cross-SDK conformance table, run through the TypeScript SDK.
//
// tests/conformance/sdk-cases.json holds hook cases and plugin manifests. The Rust and Python
// SDKs run the same file, and all three must observe the same outcome for each entry: the same
// verdict, level, numeric code and `slopvac_code` for an error, the same value for a success,
// and for a refused manifest the driver's own message.
//
// A plugin process (conformance-plugin.cjs) serves every case as a hook of its own. Importing
// the package takes standard output for frames, so the test talks to child processes, as the
// exit tests do. Cost: one child for the cases, one for every refused manifest and one for
// each valid manifest, about 0.4 s in all.

import assert from "node:assert/strict";
import { spawn } from "node:child_process";
import { readFileSync } from "node:fs";
import { dirname, join } from "node:path";
import { test } from "node:test";
import { fileURLToPath } from "node:url";

const here = dirname(fileURLToPath(import.meta.url));
const pluginScript = join(here, "conformance-plugin.cjs");
const table = JSON.parse(
  readFileSync(join(here, "..", "..", "..", "tests", "conformance", "sdk-cases.json"), "utf8"),
);

const METHODS = {
  tagger: ["tagger/tag", "tagger"],
  extractor: ["extractor/extract", "extractor"],
  fixer: ["fixer/fix", "fixer"],
  scorer: ["scorer/score", "scorer"],
  reporter: ["reporter/render", "reporter"],
  provider: ["provider/complete", "provider"],
  recipe: ["recipe/plan", "recipe"],
  "binary-extractor": ["binary-extractor/extract", "extractor"],
};

/** The value with each `{"$repeat", "of"}` element repeated and each `{"$str", "$repeat"}`
 * string built. */
function expand(v) {
  if (Array.isArray(v)) {
    return v.flatMap((item) =>
      item !== null && typeof item === "object" && "$repeat" in item && "of" in item
        ? Array.from({ length: item.$repeat }, () => expand(item.of))
        : [expand(item)],
    );
  }
  if (v !== null && typeof v === "object") {
    if ("$str" in v) return v.$str.repeat(v.$repeat);
    return Object.fromEntries(Object.entries(v).map(([k, x]) => [k, expand(x)]));
  }
  return v;
}

function frame(message) {
  const body = Buffer.from(JSON.stringify({ jsonrpc: "2.0", ...message }));
  return Buffer.concat([Buffer.from(`Content-Length: ${body.length}\r\n\r\n`), body]);
}

/** A plugin child and the host's end of its frames. */
function start(args) {
  const child = spawn(process.execPath, [pluginScript, ...args], {
    stdio: ["pipe", "pipe", "pipe"],
  });
  let buffered = Buffer.alloc(0);
  const frames = [];
  const waiting = [];
  let stderr = "";
  child.stderr.on("data", (chunk) => {
    stderr += chunk;
  });
  child.stdout.on("data", (chunk) => {
    buffered = Buffer.concat([buffered, chunk]);
    for (;;) {
      const end = buffered.indexOf("\r\n\r\n");
      if (end < 0) return;
      const length = Number(/Content-Length: (\d+)/i.exec(buffered.subarray(0, end).toString())[1]);
      if (buffered.length < end + 4 + length) return;
      const body = buffered.subarray(end + 4, end + 4 + length);
      buffered = buffered.subarray(end + 4 + length);
      const message = JSON.parse(body.toString());
      const next = waiting.shift();
      if (next) next(message);
      else frames.push(message);
    }
  });
  const exited = new Promise((resolve) => child.on("close", (status) => resolve(status)));
  const timer = setTimeout(() => child.kill("SIGKILL"), 20_000);
  return {
    send: (message) => child.stdin.write(frame(message)),
    next: () =>
      new Promise((resolve, reject) => {
        if (frames.length > 0) return resolve(frames.shift());
        waiting.push(resolve);
        exited.then(() => reject(new Error(`the plugin ended; stderr: ${stderr}`)));
      }),
    initialize: async () => {
      child.stdin.write(
        frame({
          id: 1,
          method: "initialize",
          params: {
            protocolVersion: 1,
            hostInfo: { name: "t", version: "1" },
            capabilities: { hooks: Object.keys(METHODS), features: ["document-path", "x-extra"] },
            offline: false,
            limits: table.limits,
          },
        }),
      );
      const reply = await frames.length > 0 ? frames.shift() : new Promise((r) => waiting.push(r));
      child.stdin.write(frame({ method: "initialized", params: {} }));
      return reply;
    },
    finish: async () => {
      child.stdin.write(frame({ id: 9_999_999, method: "shutdown" }));
      child.stdin.write(frame({ method: "exit" }));
      const status = await exited;
      clearTimeout(timer);
      return status;
    },
    stderr: () => stderr,
    exited,
    clear: () => clearTimeout(timer),
  };
}

function errorOutcome(level, error) {
  return { verdict: "error", level, code: error.code, slopvac_code: error.data.slopvac_code };
}

function observe(kind, response) {
  if (response.error) return errorOutcome("request", response.error);
  if (kind === "reporter" || kind === "recipe") return { verdict: "ok", value: response.result };
  const { document: _document, item: _item, ...entry } = response.result.results[0];
  if (entry.error) return errorOutcome("document", entry.error);
  return { verdict: "ok", value: entry };
}

test("the TypeScript SDK gives every table case its outcome", async () => {
  const host = start(["cases"]);
  await host.initialize();
  const wrong = [];
  let n = 1;
  for (const c of table.cases) {
    // A case the table excepts for this SDK carries its reason.
    if (c.skip?.typescript) continue;
    const [method, key] = METHODS[c.hook];
    n += 1;
    host.send({ id: n, method, params: { ...c.params, [key]: c.hook_id ?? c.id } });
    const response = await host.next();
    assert.equal(response.id, n, c.id);
    const observed = observe(c.hook, response);
    const expected = expand(c.expect);
    try {
      assert.deepEqual(observed, expected);
    } catch {
      wrong.push(`${c.id}: expected ${JSON.stringify(expected)} observed ${JSON.stringify(observed)}`);
    }
  }
  assert.equal(await host.finish(), 0, host.stderr());
  assert.deepEqual(wrong, []);
});

test("the TypeScript SDK gives every table manifest its outcome", async () => {
  const wrong = [];
  const refused = table.manifests.filter((m) => m.expect.verdict === "refused");
  const refusals = start(["refused", ...refused.map((m) => m.id)]);
  await refusals.exited;
  refusals.clear();
  const messages = new Map(
    refusals
      .stderr()
      .split("\n")
      .filter((line) => line.startsWith("{"))
      .map((line) => JSON.parse(line))
      .map((line) => [line.id, line]),
  );
  for (const m of refused) {
    const observed = messages.get(m.id);
    const expectedMessage = m.expect.message;
    if (observed?.message !== expectedMessage) {
      wrong.push(`${m.id}: expected ${JSON.stringify(expectedMessage)} observed ${JSON.stringify(observed)}`);
    }
  }
  for (const m of table.manifests.filter((x) => x.expect.verdict === "ok")) {
    const host = start(["manifest", m.id]);
    const reply = await host.initialize();
    await host.finish();
    try {
      assert.deepEqual({ verdict: "ok", initialize: reply.result }, m.expect);
    } catch {
      wrong.push(`${m.id}: expected ${JSON.stringify(m.expect)} observed ${JSON.stringify(reply)}`);
    }
  }
  assert.deepEqual(wrong, []);
});
