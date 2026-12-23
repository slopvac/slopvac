"use strict";
// The plugin that conformance.test.mjs spawns: it serves the cross-SDK table
// (tests/conformance/sdk-cases.json) through the TypeScript SDK.
//
//   node conformance-plugin.cjs cases           one hook per case, named by the case id
//   node conformance-plugin.cjs manifest <id>   the plugin of one manifest, which must be valid
//   node conformance-plugin.cjs refused <id>... the driver's refusal message of each manifest
//
// Importing the package takes standard output for frames; `refused` reports on standard error.

const { readFileSync } = require("node:fs");
const { join } = require("node:path");

const table = JSON.parse(
  readFileSync(join(__dirname, "..", "..", "..", "tests", "conformance", "sdk-cases.json"), "utf8"),
);
const {
  BudgetExceeded,
  DocumentInvalid,
  Encrypted,
  Malformed,
  Plugin,
  PluginError,
  VariantUnsupported,
} = require("../dist/index.js");

/** The value with each `{"$repeat", "of"}` element repeated, each `{"$str", "$repeat"}` string
 * built and each `{"$float"}` stand-in made a number. */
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
    if ("$float" in v) return v.$float === "nan" ? Number.NaN : Number.POSITIVE_INFINITY;
    return Object.fromEntries(Object.entries(v).map(([k, x]) => [k, expand(x)]));
  }
  return v;
}

function raised(r) {
  switch (r.kind) {
    case "document-invalid":
      return new DocumentInvalid(r.message);
    case "plugin":
      return new PluginError(r.code, r.slopvac_code, r.message);
    case "declined":
      return new VariantUnsupported();
    case "encrypted":
      return new Encrypted();
    case "malformed":
      return new Malformed();
    case "budget":
      return new BudgetExceeded(r.budget, r.limit);
    case "fail":
      return new Error("the handler fails");
  }
  throw new Error(`unknown raise ${r.kind}`);
}

/** The UTF-16 offset of the UTF-8 byte offset `bytes` in `text`. TypeScript positions are
 * UTF-16 code units and the table's are bytes; the addon converts back. An offset past the end
 * stays past the end, and a value that is no offset is left as it is. */
function units(text, bytes) {
  if (!Number.isInteger(bytes) || bytes < 0) return bytes;
  let seen = 0;
  let at = 0;
  for (const ch of text) {
    if (seen >= bytes) break;
    seen += Buffer.byteLength(ch);
    at += ch.length;
  }
  return seen >= bytes ? at : at + (bytes - seen);
}

/** `reply` with the span of each tag, segment or edit in UTF-16 units of `text`. */
function inUnits(reply, text) {
  if (!Array.isArray(reply)) return reply;
  return reply.map((item) =>
    item !== null && typeof item === "object" && item.span !== null && typeof item.span === "object"
      ? { ...item, span: { ...item.span, start: units(text, item.span.start), end: units(text, item.span.end) } }
      : item,
  );
}

/** The act of a case or of one of its documents: throw its error or return its value, with
 * the spans of a text hook in the document's own units. */
function actOf(c) {
  if (c.raise !== undefined) {
    const error = raised(c.raise);
    return () => {
      throw error;
    };
  }
  const reply = expand(c.reply ?? null);
  return (doc) => (doc !== null && typeof doc === "object" && typeof doc.text === "string" ? inUnits(reply, doc.text) : reply);
}

/** The longest a handler waits for the driver to see the host's cancel. The wait ends when the
 * cancel arrives; the bound only stops a missing cancel from hanging the run. */
const HOLD_LIMIT_MS = 10_000;

/** The case's handler: the act of the document it is called for, else the case's own. */
function handlerOf(c) {
  const byDocument = new Map(
    Object.entries(c.by_document ?? {}).map(([id, spec]) => [id, actOf(spec)]),
  );
  const fallback = actOf(c);
  const act = (doc) => (byDocument.get(doc?.id) ?? fallback)(doc);
  if (c.cancel === undefined) return act;
  return async (doc, ctx) => {
    const deadline = Date.now() + HOLD_LIMIT_MS;
    while (!ctx.cancelled && Date.now() < deadline) {
      await new Promise((resolve) => setTimeout(resolve, 2));
    }
    return act(doc);
  };
}

/** Register `hook` on `plugin` with `handler`. */
function register(plugin, hook, handler) {
  const { kind, id, values } = hook;
  switch (kind) {
    case "tagger":
      return plugin.tagger(id, values, handler);
    case "extractor":
      return plugin.extractor(id, values, handler);
    case "fixer":
      return plugin.fixer(id, handler);
    case "scorer":
      return plugin.scorer(id, handler);
    case "reporter":
      return plugin.reporter(id, handler);
    case "provider":
      return plugin.provider(id, handler);
    case "recipe":
      return plugin.recipe(id, values, handler);
    case "binary-extractor":
      return plugin.binaryExtractor(id, values, handler);
  }
  throw new Error(`unknown hook kind ${kind}`);
}

function manifestPlugin(id) {
  const { plugin: config } = table.manifests.find((m) => m.id === id);
  const { hooks, ...options } = config;
  const plugin = new Plugin(options);
  for (const hook of hooks) register(plugin, hook, () => null);
  return plugin;
}

const [mode, ...args] = process.argv.slice(2);
if (mode === "cases") {
  const plugin = new Plugin({ name: "conformance", version: "1" });
  for (const c of table.cases) {
    const values = c.hook === "binary-extractor" ? ["docx"] : [];
    register(plugin, { kind: c.hook, id: c.id, values }, handlerOf(c));
  }
  plugin.run();
} else if (mode === "manifest") {
  manifestPlugin(args[0]).run();
} else if (mode === "refused") {
  for (const id of args) {
    let line = { id, accepted: true };
    try {
      manifestPlugin(id).run();
    } catch (e) {
      line = { id, message: e.message, code: e.code };
    }
    process.stderr.write(`${JSON.stringify(line)}\n`);
  }
} else {
  throw new Error(`unknown mode ${mode}`);
}
