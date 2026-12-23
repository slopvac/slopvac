// The SDK's messages come from the generated catalog module (src/messages.ts, written by
// slopvac-schemas from crates/slopvac-plugins/src/messages/sdk.rs), both before the addon loads
// and after. It loads dist/ modules, not the entry point, so no addon is needed.

import assert from "node:assert/strict";
import { readdirSync, readFileSync } from "node:fs";
import { createRequire } from "node:module";
import { join } from "node:path";
import { test } from "node:test";

const require = createRequire(import.meta.url);
const { message } = require("../dist/messages.js");
const { platformAddon } = require("../dist/native.js");

const SRC = join(import.meta.dirname, "..", "src");

/** Every parameter reads as a NUL, so splitting on it leaves the literal parts. */
const marks = new Proxy({}, { get: () => "\0" });

test("a parameter is inserted as given, braces included", () => {
  assert.equal(
    message("plugins-sdk-ts-hook-failed", { kind: "scorer", id: "{s}", code: "internal-error" }),
    "@slopvac/plugin: the scorer hook {s} failed; answered internal-error",
  );
});

test("a missing platform addon is reported with the catalog's text", () => {
  // The checkout installs no platform package, so every target lands here.
  assert.throws(platformAddon, (e) => {
    const target = e.message.slice(message("plugins-sdk-ts-addon-missing", { target: "" }).length);
    assert.equal(e.message, message("plugins-sdk-ts-addon-missing", { target }));
    assert.ok(target.startsWith(`${process.platform}-${process.arch}`), target);
    return true;
  });
});

test("no other source file holds a message's text", () => {
  const literals = ["plugins-sdk-ts-hook-failed", "plugins-sdk-ts-addon-missing"].flatMap((code) =>
    message(code, marks)
      .split("\0")
      .map((part) => part.trim())
      .filter((part) => part.length > 4),
  );
  for (const file of readdirSync(SRC).filter((f) => f.endsWith(".ts") && f !== "messages.ts")) {
    const text = readFileSync(join(SRC, file), "utf8");
    for (const literal of literals) {
      assert.ok(!text.includes(literal), `${file} holds ${JSON.stringify(literal)}`);
    }
  }
});
