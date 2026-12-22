#!/usr/bin/env node
// Load the release addon of a target's platform package and check its exports.
//
//   node scripts/smoke-addon.mjs <target>

import { createRequire } from "node:module";
import { dirname, join } from "node:path";
import { fileURLToPath } from "node:url";

import { PLATFORMS } from "./platforms.mjs";

const pkg = join(dirname(fileURLToPath(import.meta.url)), "..");
const target = process.argv[2];
if (!(target in PLATFORMS)) {
  throw new Error(`unknown target ${target}`);
}
const addon = createRequire(import.meta.url)(
  join(pkg, "npm", PLATFORMS[target], "slopvac-plugin.node"),
);
for (const name of ["serve", "takeStdout"]) {
  if (typeof addon[name] !== "function") {
    throw new Error(`the addon exports no ${name}`);
  }
}
