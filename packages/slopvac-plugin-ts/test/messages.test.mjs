// The SDK's messages come from the generated catalog module (src/messages.ts, written by
// slopvac-schemas from crates/slopvac-plugins/src/messages/sdk.rs), both before the addon loads
// and after. It loads dist/ modules, not the entry point, so no addon is needed.

import assert from "node:assert/strict";
import { createRequire } from "node:module";
import { test } from "node:test";

const require = createRequire(import.meta.url);
const { message } = require("../dist/messages.js");
const { platformAddon } = require("../dist/native.js");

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
