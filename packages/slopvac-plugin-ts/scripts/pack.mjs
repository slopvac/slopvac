#!/usr/bin/env node
// Pack @slopvac/plugin and the platform packages whose addon is built, as npm would publish
// them, without publishing. Each publish needs the owner's yes.
//
//   node scripts/pack.mjs --outdir DIR
//
// Build first: `npm run build` for dist/, and `node scripts/build-addon.mjs --release
// --target <triple> --npm` for each platform package. The packed main package lists every
// platform package as an optional dependency at its own version, so an install picks the
// one of its target. The checkout's package.json leaves them out: they are not on the
// registry, and `npm ci` would fail on them.

import { execFileSync } from "node:child_process";
import { cpSync, existsSync, mkdirSync, mkdtempSync, readFileSync, rmSync, writeFileSync } from "node:fs";
import { tmpdir } from "node:os";
import { dirname, join, resolve } from "node:path";
import { fileURLToPath } from "node:url";

import { PLATFORMS } from "./platforms.mjs";

const pkg = join(dirname(fileURLToPath(import.meta.url)), "..");
const at = process.argv.indexOf("--outdir");
if (at === -1) {
  throw new Error("usage: pack.mjs --outdir DIR");
}
const outdir = resolve(process.argv[at + 1]);
mkdirSync(outdir, { recursive: true });

const manifest = JSON.parse(readFileSync(join(pkg, "package.json"), "utf8"));
const npm = process.env.NPM ?? "npm";

function pack(dir) {
  const out = execFileSync(npm, ["pack", "--json", "--pack-destination", outdir], {
    cwd: dir,
    encoding: "utf8",
  });
  // npm 11 prints a list of packed packages, npm 12 an object keyed by name.
  const packed = JSON.parse(out);
  const entry = Array.isArray(packed) ? packed[0] : Object.values(packed)[0];
  const file = join(outdir, entry.filename);
  process.stdout.write(`${file}\n`);
}

const stage = mkdtempSync(join(tmpdir(), "slopvac-plugin-pack-"));
try {
  if (!existsSync(join(pkg, "dist", "index.js"))) {
    throw new Error("no dist/: run `npm run build` first");
  }
  cpSync(join(pkg, "dist"), join(stage, "dist"), { recursive: true });
  cpSync(join(pkg, "README.md"), join(stage, "README.md"));
  const { devDependencies: _dev, scripts: _scripts, ...published } = manifest;
  published.optionalDependencies = Object.fromEntries(
    Object.values(PLATFORMS).map((dir) => [`@slopvac/plugin-${dir}`, manifest.version]),
  );
  writeFileSync(join(stage, "package.json"), `${JSON.stringify(published, null, 2)}\n`);
  pack(stage);
} finally {
  rmSync(stage, { recursive: true, force: true });
}

for (const dir of Object.values(PLATFORMS)) {
  const platform = join(pkg, "npm", dir);
  if (existsSync(join(platform, "slopvac-plugin.node"))) {
    pack(platform);
  }
}
