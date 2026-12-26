#!/usr/bin/env node
// Assert that `pack.mjs` packed exactly the expected set: the main package and the named
// platform packages. `pack.mjs` skips a platform whose addon is absent, so a missing artifact
// would otherwise reach the package-contents check unnoticed.
//
//   node scripts/assert-packs.mjs --platforms linux-x64-gnu,darwin-arm64 --tarballs "$LIST"
//
// LIST is the newline-separated tarball paths `pack.mjs` printed. Exit 0 when the tarball
// names are exactly the main package and each named platform at the package version, 1 when
// one is missing or extra, and 2 on a usage error.

import { readFileSync } from "node:fs";
import { basename, dirname, join } from "node:path";
import { fileURLToPath } from "node:url";

import { PLATFORMS } from "./platforms.mjs";

function option(name) {
  const at = process.argv.indexOf(name);
  return at === -1 ? undefined : process.argv[at + 1];
}

const platforms = option("--platforms");
const tarballs = option("--tarballs");
if (platforms === undefined || tarballs === undefined) {
  console.error("usage: assert-packs.mjs --platforms DIR[,DIR...] --tarballs LIST");
  process.exit(2);
}
const known = new Set(Object.values(PLATFORMS));
const wanted = platforms.split(",").filter((dir) => dir !== "");
const unknown = wanted.filter((dir) => !known.has(dir));
if (wanted.length === 0 || unknown.length > 0) {
  console.error(`error: --platforms needs names among ${[...known].join(", ")}; got ${platforms}`);
  process.exit(2);
}

const pkg = join(dirname(fileURLToPath(import.meta.url)), "..");
const { version } = JSON.parse(readFileSync(join(pkg, "package.json"), "utf8"));
const expected = ["", ...wanted].map((dir) => `slopvac-plugin${dir ? `-${dir}` : ""}-${version}.tgz`).sort();
const actual = tarballs
  .split("\n")
  .filter((line) => line.trim() !== "")
  .map((line) => basename(line.trim()))
  .sort();

const missing = expected.filter((name) => !actual.includes(name));
const extra = actual.filter((name) => !expected.includes(name));
const duplicate = actual.filter((name, i) => actual.indexOf(name) !== i);
if (missing.length > 0 || extra.length > 0 || duplicate.length > 0) {
  console.error(
    `error: packed tarballs differ from the expected set: missing [${missing}], unexpected [${extra}], duplicate [${duplicate}]`,
  );
  process.exit(1);
}
