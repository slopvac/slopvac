// The pack assertion fails when a packed tarball is missing, extra or repeated.
import assert from "node:assert/strict";
import { spawnSync } from "node:child_process";
import { readFileSync } from "node:fs";
import { dirname, join } from "node:path";
import test from "node:test";
import { fileURLToPath } from "node:url";

const root = join(dirname(fileURLToPath(import.meta.url)), "..");
const { version } = JSON.parse(readFileSync(join(root, "package.json"), "utf8"));
const script = join(root, "scripts", "assert-packs.mjs");
const ALL = ["darwin-arm64", "linux-arm64-gnu", "linux-x64-gnu", "linux-x64-musl"];

const tarball = (dir) => `/tmp/pack/slopvac-plugin${dir ? `-${dir}` : ""}-${version}.tgz`;
const list = (dirs) => ["", ...dirs].map(tarball).join("\n");
const run = (platforms, tarballs) =>
  spawnSync(process.execPath, [script, "--platforms", platforms.join(","), "--tarballs", tarballs], {
    encoding: "utf8",
  });

test("the exact set passes", () => {
  assert.equal(run(["linux-x64-gnu"], list(["linux-x64-gnu"])).status, 0);
  assert.equal(run(ALL, list(ALL)).status, 0);
});

test("a pull request pack with only the main tarball fails", () => {
  const done = run(["linux-x64-gnu"], list([]));
  assert.equal(done.status, 1);
  assert.match(done.stderr, /missing \[slopvac-plugin-linux-x64-gnu-/);
});

test("a platform missing from the full set fails", () => {
  assert.equal(run(ALL, list(ALL.slice(1))).status, 1);
});

test("an extra or repeated tarball fails", () => {
  assert.equal(run(["linux-x64-gnu"], list(["linux-x64-gnu", "darwin-arm64"])).status, 1);
  assert.equal(run(["linux-x64-gnu"], `${list(["linux-x64-gnu"])}\n${tarball("")}`).status, 1);
});

test("an empty list or an unknown platform is a usage error or failure", () => {
  assert.equal(run(["linux-x64-gnu"], "").status, 1);
  assert.equal(run(["plan9"], list([])).status, 2);
});
