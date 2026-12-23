#!/usr/bin/env node
// Build the Node-API addon (crates/slopvac-plugin-node) and copy it where the loader finds it.
//
//   node scripts/build-addon.mjs                       # dev build -> slopvac-plugin.node
//   node scripts/build-addon.mjs --release             # release build, same place
//   node scripts/build-addon.mjs --release --target x86_64-unknown-linux-gnu --npm
//       # -> npm/linux-x64-gnu/slopvac-plugin.node, the platform package of that target
//
// Plain cargo, no @napi-rs/cli: a cdylib is the addon once it has the `.node` name.

import { execFileSync } from "node:child_process";
import { copyFileSync, renameSync } from "node:fs";
import { dirname, join } from "node:path";
import { fileURLToPath } from "node:url";

import { PLATFORMS } from "./platforms.mjs";

const pkg = join(dirname(fileURLToPath(import.meta.url)), "..");
const root = join(pkg, "..", "..");


const args = process.argv.slice(2);
const release = args.includes("--release");
const at = args.indexOf("--target");
const target = at === -1 ? undefined : args[at + 1];
const npm = args.includes("--npm");
if (npm && (target === undefined || !(target in PLATFORMS))) {
  throw new Error(`--npm needs --target, one of ${Object.keys(PLATFORMS).join(", ")}`);
}

const cargo = ["build", "--locked", "-p", "slopvac-plugin-node", "--message-format=json-render-diagnostics"];
if (release) cargo.push("--release");
if (target !== undefined) cargo.push("--target", target);
const out = execFileSync(process.env.CARGO ?? "cargo", cargo, {
  cwd: root,
  encoding: "utf8",
  stdio: ["ignore", "pipe", "inherit"],
  maxBuffer: 64 * 1024 * 1024,
});

let built;
for (const line of out.split("\n")) {
  if (!line.startsWith("{")) continue;
  const msg = JSON.parse(line);
  if (msg.reason === "compiler-artifact" && msg.target?.name === "slopvac_plugin_node") {
    built = msg.filenames.find((f) => /\.(so|dylib|dll)$/.test(f));
  }
}
if (built === undefined) {
  throw new Error("cargo built no slopvac-plugin-node cdylib");
}
const dest = npm
  ? join(pkg, "npm", PLATFORMS[target], "slopvac-plugin.node")
  : join(pkg, "slopvac-plugin.node");
// Copy beside the destination, then rename over it: a process that loaded the old addon, or a
// `bun build` that is reading it, keeps a whole file, and nothing writes into a loaded one.
const staged = `${dest}.${process.pid}.tmp`;
copyFileSync(built, staged);
renameSync(staged, dest);
process.stdout.write(`${dest}\n`);
