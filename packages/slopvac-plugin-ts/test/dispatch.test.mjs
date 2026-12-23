// The dispatcher on a stand-in for the addon's call: how a handler's result or throw settles
// the call. It loads dist/dispatch.js, not the entry point, so the test process keeps its
// standard output.

import assert from "node:assert/strict";
import { createRequire } from "node:module";
import { test } from "node:test";

const require = createRequire(import.meta.url);
const { dispatcher } = require("../dist/dispatch.js");
const { BudgetExceeded, DocumentInvalid } = require("../dist/errors.js");

/** A call for hook 0 with `payload`, and a promise of how it settled. */
function call(payload, { cancelled = false, bytes = null } = {}) {
  let settle;
  const settled = new Promise((resolve) => {
    settle = resolve;
  });
  return {
    settled,
    call: {
      hook: 0,
      payload: JSON.stringify(payload),
      requestId: 7,
      offline: false,
      takeBytes: () => bytes,
      isCancelled: () => cancelled,
      hasFeature: (name) => name === "document-path",
      resolve: (json) => settle({ resolved: JSON.parse(json) }),
      reject: (json) => settle({ rejected: JSON.parse(json) }),
    },
  };
}

const doc = { document: { id: "d", text: "a```b" } };

test("an async handler's result resolves the call", async () => {
  const run = dispatcher([
    { kind: "tagger", id: "t", tags: ["code"], handler: async (d) => [{ kind: "code", span: { start: 1, end: 4 }, confidence: 1, evidence: d.text }] },
  ]);
  const c = call(doc);
  run(c.call);
  assert.deepEqual(await c.settled, {
    resolved: [{ kind: "code", span: { start: 1, end: 4 }, confidence: 1, evidence: "a```b" }],
  });
});

test("a thrown DocumentInvalid rejects the call with its message", async () => {
  const run = dispatcher([
    { kind: "tagger", id: "t", tags: ["code"], handler: () => { throw new DocumentInvalid("NUL"); } },
  ]);
  const c = call(doc);
  run(c.call);
  assert.deepEqual(await c.settled, { rejected: { kind: "document-invalid", message: "NUL" } });
});

test("a rejected promise of a binary budget names the budget", async () => {
  const run = dispatcher([
    { kind: "binary-extractor", id: "b", formats: ["docx"], handler: async () => { throw new BudgetExceeded("segments", 3); } },
  ]);
  const c = call({ document: { id: "d", format: "docx" } }, { bytes: new Uint8Array([1]) });
  run(c.call);
  assert.deepEqual(await c.settled, { rejected: { kind: "budget", budget: "segments", limit: 3 } });
});

test("a stray throw is internal and the fixed log line names neither its name nor its message", async (t) => {
  const lines = [];
  t.mock.method(process.stderr, "write", (line) => lines.push(line));
  const run = dispatcher([
    {
      kind: "scorer",
      id: "s",
      handler: (d) => {
        const e = new TypeError("secret document text");
        e.name = d.text;
        throw e;
      },
    },
  ]);
  const c = call({ document: { id: "d", text: "secret name" }, findings: [] });
  run(c.call);
  assert.deepEqual(await c.settled, { rejected: { kind: "internal" } });
  assert.deepEqual(lines, ["@slopvac/plugin: the scorer hook s failed; answered internal-error\n"]);
});

/** An error whose `name` getter throws, as a hostile or broken handler can raise. */
function nameThrows() {
  const e = new Error("x");
  Object.defineProperty(e, "name", {
    get() {
      throw new Error("name getter");
    },
  });
  return e;
}

for (const [how, handler] of [
  ["synchronously", () => { throw nameThrows(); }],
  ["from a promise", async () => { throw nameThrows(); }],
]) {
  test(`a throw ${how} whose name getter throws still settles the call`, { timeout: 2000 }, async (t) => {
    const lines = [];
    t.mock.method(process.stderr, "write", (line) => lines.push(line));
    const run = dispatcher([{ kind: "tagger", id: "t", tags: ["code"], handler }]);
    const c = call(doc);
    assert.doesNotThrow(() => run(c.call));
    assert.deepEqual(await c.settled, { rejected: { kind: "internal" } });
    assert.equal(lines.length, 1);
  });
}

test("a failing log write does not keep the call from settling", { timeout: 2000 }, async (t) => {
  t.mock.method(process.stderr, "write", () => {
    throw new Error("EPIPE");
  });
  const run = dispatcher([{ kind: "tagger", id: "t", tags: ["code"], handler: () => { throw new RangeError("r"); } }]);
  const c = call(doc);
  assert.doesNotThrow(() => run(c.call));
  assert.deepEqual(await c.settled, { rejected: { kind: "internal" } });
});

test("the context reads the call's cancel flag and features", async () => {
  const run = dispatcher([
    {
      kind: "provider",
      id: "p",
      handler: (item, task, model, ctx) => {
        assert.equal(ctx.requestId, 7);
        assert.ok(ctx.hasFeature("document-path"));
        ctx.throwIfCancelled();
        return { text: item.text, model };
      },
    },
  ]);
  const c = call({ item: { id: "i", text: "x" }, task: "rewrite", model: "m" }, { cancelled: true });
  run(c.call);
  assert.deepEqual(await c.settled, { rejected: { kind: "cancelled" } });
});

test("the binary handler gets the decoded bytes", async () => {
  const run = dispatcher([
    { kind: "binary-extractor", id: "b", formats: ["docx"], handler: (d) => ({ outcome: d.bytes[0] === 1 && d.bytes[1] === 0xff && d.bytes.length === 2 ? "no-source" : "empty" }) },
  ]);
  const c = call({ document: { id: "d", format: "docx" } }, { bytes: new Uint8Array([1, 0xff]) });
  run(c.call);
  assert.deepEqual(await c.settled, { resolved: { outcome: "no-source" } });
});
