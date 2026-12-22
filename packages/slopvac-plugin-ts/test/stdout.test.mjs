// Loading the package takes standard output: what the plugin module prints afterwards, with
// console.log or process.stdout.write, reaches standard error, and no byte reaches stdout.

import assert from "node:assert/strict";
import { spawnSync } from "node:child_process";
import { dirname, join } from "node:path";
import { test } from "node:test";
import { fileURLToPath } from "node:url";

const dist = join(dirname(fileURLToPath(import.meta.url)), "..", "dist", "index.js");

test("console.log after the import reaches standard error", () => {
  const script = `require(${JSON.stringify(dist)}); console.log("log line"); process.stdout.write("write line\\n");`;
  const child = spawnSync(process.execPath, ["-e", script], { encoding: "utf8" });
  assert.equal(child.status, 0, child.stderr);
  assert.equal(child.stdout, "");
  assert.match(child.stderr, /log line\nwrite line\n/);
});
