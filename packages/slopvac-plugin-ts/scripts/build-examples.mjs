#!/usr/bin/env node
// Compile each example plugin into one executable with `bun build --compile`, which embeds
// the Bun runtime and the addon, so the executable is all the trust hash needs to cover.
//
//   node scripts/build-examples.mjs [--outdir DIR] [NAME...]
//
// The default directory is target/slopvac-plugin-ts/examples at the repository root. Build
// the addon first (`npm run addon`). It prints each executable's path.

import { execFileSync } from "node:child_process";
import { mkdirSync, readdirSync, renameSync } from "node:fs";
import { dirname, join, resolve } from "node:path";
import { fileURLToPath } from "node:url";

const pkg = join(dirname(fileURLToPath(import.meta.url)), "..");
const root = join(pkg, "..", "..");

const args = process.argv.slice(2);
const at = args.indexOf("--outdir");
const outdir =
  at === -1 ? join(root, "target", "slopvac-plugin-ts", "examples") : resolve(args[at + 1]);
const names = args.filter((a, i) => !a.startsWith("--") && (at === -1 || i !== at + 1));
const all = readdirSync(join(pkg, "examples"))
  .filter((f) => f.endsWith(".ts") && !f.endsWith(".d.ts"))
  .map((f) => f.slice(0, -3));
const chosen = names.length === 0 ? all : names;

mkdirSync(outdir, { recursive: true });
for (const name of chosen) {
  if (!all.includes(name)) {
    throw new Error(`no example ${name}; the examples are ${all.join(", ")}`);
  }
  const outfile = join(outdir, name);
  // Compile beside the executable, then rename over it: an executable is never written in
  // place, so a test that runs the old one keeps a whole file.
  const staged = `${outfile}.${process.pid}.tmp`;
  execFileSync(
    process.env.BUN ?? "bun",
    ["build", "--compile", join(pkg, "examples", `${name}.ts`), "--outfile", staged],
    { stdio: ["ignore", "ignore", "inherit"] },
  );
  renameSync(staged, outfile);
  process.stdout.write(`${outfile}\n`);
}
