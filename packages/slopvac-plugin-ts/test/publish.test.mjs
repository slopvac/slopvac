// The release publisher checks the five tarballs of a version, then publishes the missing ones
// in order: each platform package, then @slopvac/plugin.
import assert from "node:assert/strict";
import { execFileSync, spawnSync } from "node:child_process";
import { chmodSync, mkdirSync, mkdtempSync, readFileSync, rmSync, writeFileSync } from "node:fs";
import { tmpdir } from "node:os";
import { dirname, join } from "node:path";
import { after, test } from "node:test";
import { fileURLToPath } from "node:url";

import { PLATFORMS } from "../scripts/platforms.mjs";
import { check, manifestProblems, publish, REPOSITORY, ReleaseError } from "../scripts/publish.mjs";

const V = "0.3.0";
const DIRS = Object.values(PLATFORMS);
const PLATFORM_NAMES = DIRS.map((dir) => `@slopvac/plugin-${dir}`);
const ORDER = [...PLATFORM_NAMES, "@slopvac/plugin"];
const PINS = Object.fromEntries(PLATFORM_NAMES.map((name) => [name, V]));
const file = (name) => `${name.replace("@slopvac/", "slopvac-")}-${V}.tgz`;
const root = mkdtempSync(join(tmpdir(), "slopvac-plugin-publish-test-"));
after(() => rmSync(root, { recursive: true, force: true }));

const manifest = (name) => ({
  name,
  version: V,
  repository: { type: "git", url: REPOSITORY },
  ...(name === "@slopvac/plugin" ? { optionalDependencies: { ...PINS } } : {}),
});

// A directory of the tarballs pack.mjs writes; `change` edits a manifest, or drops the addon.
function release(label, change = () => {}) {
  const dir = join(root, label);
  mkdirSync(dir);
  for (const name of ORDER) {
    const stage = join(root, `${label}-stage`, "package");
    mkdirSync(stage, { recursive: true });
    const m = manifest(name);
    const addon = change(m) !== "no addon" && name !== "@slopvac/plugin";
    writeFileSync(join(stage, "package.json"), JSON.stringify(m));
    writeFileSync(join(stage, addon ? "slopvac-plugin.node" : "index.js"), name);
    execFileSync("tar", ["-czf", join(dir, file(name)), "-C", join(stage, ".."), "package"]);
    rmSync(join(stage, ".."), { recursive: true });
  }
  return dir;
}

const good = release("good");
const checked = check(V, good);
// One defect per tarball.
const bad = release("bad", (m) => {
  if (m.name === "@slopvac/plugin") m.optionalDependencies["@slopvac/plugin-linux-x64-gnu"] = `^${V}`;
  if (m.name === "@slopvac/plugin-linux-x64-musl") m.version = "0.2.9";
  if (m.name === "@slopvac/plugin-linux-arm64-gnu") m.repository.url = "git+https://github.com/fork/slopvac.git";
  if (m.name === "@slopvac/plugin-linux-x64-gnu") m.scripts = { postinstall: "node x.js" };
  if (m.name === "@slopvac/plugin-darwin-arm64") return "no addon";
});

// A fake npm over `registry`: name -> {version: integrity}. It records each call.
const reply = (status, value, stderr = "") => ({ status, stdout: value === undefined ? "" : JSON.stringify(value), stderr });
const E404 = reply(1, { error: { code: "E404" } });

const highest = (versions) =>
  versions.toSorted((a, b) => a.localeCompare(b, "en", { numeric: true })).at(-1);

function fakeView(registry, [spec, field]) {
  if (registry === "broken") return reply(1, undefined, "ETIMEDOUT");
  const at = spec.lastIndexOf("@");
  const [name, wanted] = at > 0 ? [spec.slice(0, at), spec.slice(at + 1)] : [spec, undefined];
  const versions = registry[name];
  if (versions === undefined) return E404;
  if (field === "versions") return reply(0, Object.keys(versions));
  if (field === "dist-tags.latest") return reply(0, highest(Object.keys(versions)));
  return wanted in versions ? reply(0, versions[wanted]) : E404;
}

function fakeNpm(registry, { version = "11.21.3", failPublish } = {}) {
  const calls = [];
  const npm = (args, env = {}) => {
    calls.push({ args, env });
    const [command, ...rest] = args;
    if (command === "--version") return { status: 0, stdout: `${version}\n`, stderr: "" };
    if (command === "view") return fakeView(registry, rest);
    assert.equal(command, "publish");
    const failed = failPublish !== undefined && rest[0].endsWith(file(failPublish));
    return failed ? reply(1, undefined, "E403") : reply(0);
  };
  const publishes = () => calls.filter((c) => c.args[0] === "publish");
  const published = () => publishes().map((c) => ORDER.find((name) => c.args[1].endsWith(file(name))));
  return { npm, publishes, published };
}
// Every package exists on the registry at an older version.
const existing = () => Object.fromEntries(ORDER.map((name) => [name, { "0.2.0": "sha512-old" }]));

test("the release targets are the four supported platforms", () => {
  assert.deepEqual(PLATFORMS, {
    "aarch64-apple-darwin": "darwin-arm64",
    "aarch64-unknown-linux-gnu": "linux-arm64-gnu",
    "x86_64-unknown-linux-gnu": "linux-x64-gnu",
    "x86_64-unknown-linux-musl": "linux-x64-musl",
  });
});

test("check passes the five tarballs and lists them in publish order", () => {
  assert.deepEqual(
    checked.map((p) => [p.name, p.file, p.platform]),
    [
      ...DIRS.map((dir) => [`@slopvac/plugin-${dir}`, `slopvac-plugin-${dir}-${V}.tgz`, true]),
      ["@slopvac/plugin", `slopvac-plugin-${V}.tgz`, false],
    ],
  );
});

test("check reports each tarball's defect", () => {
  assert.throws(
    () => check(V, bad),
    (err) => {
      assert.ok(err instanceof ReleaseError);
      assert.deepEqual(
        err.problems.map(({ file: f, kind }) => [f, kind]),
        [
          [file("@slopvac/plugin-darwin-arm64"), "contents"],
          [file("@slopvac/plugin-linux-arm64-gnu"), "repository"],
          [file("@slopvac/plugin-linux-x64-gnu"), "scripts"],
          [file("@slopvac/plugin-linux-x64-musl"), "version"],
          [file("@slopvac/plugin"), "optionalDependencies"],
        ],
      );
      return true;
    },
  );
});

test("the main package must pin exactly the four platform packages to its version", () => {
  const main = { name: "@slopvac/plugin", file: file("@slopvac/plugin"), platform: false };
  const kinds = (change) => {
    const m = manifest("@slopvac/plugin");
    change(m);
    return manifestProblems(main, m, V).map((p) => p.kind);
  };
  assert.deepEqual(
    kinds(() => {}),
    [],
  );
  for (const name of PLATFORM_NAMES) {
    assert.deepEqual(
      kinds((m) => (m.optionalDependencies[name] = `=${V}`)),
      ["optionalDependencies"],
    );
  }
  for (const change of [
    (m) => delete m.optionalDependencies["@slopvac/plugin-darwin-arm64"],
    (m) => (m.optionalDependencies["left-pad"] = "1.0.0"),
    (m) => delete m.optionalDependencies,
  ]) {
    assert.deepEqual(kinds(change), ["optionalDependencies"]);
  }
  assert.deepEqual(
    kinds((m) => (m.name = "@slopvac/plugins")),
    ["name"],
  );
});

test("check refuses a missing or an extra file, and a version that is not X.Y.Z", () => {
  const partial = join(root, "partial");
  mkdirSync(partial);
  writeFileSync(join(partial, "notes.txt"), "");
  assert.throws(
    () => check(V, partial),
    (err) => err.problems.length === 6 && err.problems.at(-1).kind === "unexpected",
  );
  assert.throws(() => check("0.3", good), ReleaseError);
});

test("publish puts each platform package before the main package, without a token", () => {
  const { npm, publishes, published } = fakeNpm(existing());
  publish(checked, V, { npm, token: "secret" });
  assert.deepEqual(published(), ORDER);
  for (const call of publishes()) {
    assert.deepEqual(call.args.slice(2), ["--provenance", "--access", "public", "--registry", "https://registry.npmjs.org/"]);
    assert.equal(call.env.NPM_TOKEN, undefined);
  }
});

test("a first publish takes the token only for the new package", () => {
  const registry = existing();
  delete registry["@slopvac/plugin-linux-x64-musl"];
  const { npm, publishes } = fakeNpm(registry);
  publish(checked, V, { npm, token: "secret" });
  assert.deepEqual(
    publishes().map((c) => c.env.NPM_TOKEN),
    [undefined, undefined, undefined, "secret", undefined],
  );
});

test("a first publish without a token publishes nothing", () => {
  const { npm, published } = fakeNpm({});
  assert.throws(() => publish(checked, V, { npm }), /NPM_TOKEN/);
  assert.deepEqual(published(), []);
});

test("a rerun skips the versions the registry holds with the same bytes", () => {
  const registry = existing();
  for (const pkg of checked.slice(0, 2)) registry[pkg.name][V] = pkg.integrity;
  const { npm, published } = fakeNpm(registry);
  publish(checked, V, { npm });
  assert.deepEqual(published(), ORDER.slice(2));
});

test("a version the registry holds with other bytes publishes nothing", () => {
  const registry = existing();
  registry["@slopvac/plugin"][V] = "sha512-other";
  const { npm, published } = fakeNpm(registry);
  assert.throws(() => publish(checked, V, { npm }), /differs/);
  assert.deepEqual(published(), []);
});

test("a registry failure, an old npm or a failed publish stops the run", () => {
  assert.throws(() => publish(checked, V, { npm: fakeNpm("broken").npm }), /npm view/);
  const old = fakeNpm(existing(), { version: "11.5.0" });
  assert.throws(() => publish(checked, V, { npm: old.npm }), /11\.5\.1/);
  assert.deepEqual(old.published(), []);
  const failing = fakeNpm(existing(), { failPublish: "@slopvac/plugin-linux-arm64-gnu" });
  assert.throws(() => publish(checked, V, { npm: failing.npm }), /npm publish/);
  assert.deepEqual(failing.published(), ORDER.slice(0, 2));
  const registry = existing();
  registry["@slopvac/plugin"]["next"] = "sha512-other";
  const odd = fakeNpm(registry);
  assert.throws(() => publish(checked, V, { npm: odd.npm }), /latest of @slopvac\/plugin is not a version/);
  assert.deepEqual(odd.published(), []);
});

test("a version below latest publishes under the backfill dist-tag, so latest stays on the highest", () => {
  const registry = existing();
  registry["@slopvac/plugin"]["0.4.0"] = "sha512-newer";
  registry["@slopvac/plugin-linux-x64-gnu"]["0.10.0"] = "sha512-newer";
  delete registry["@slopvac/plugin-linux-x64-musl"];
  const { npm, publishes } = fakeNpm(registry);
  publish(checked, V, { npm, token: "secret" });
  const tags = publishes().map((c) => {
    const at = c.args.indexOf("--tag");
    return at === -1 ? undefined : c.args[at + 1];
  });
  assert.deepEqual(tags, [undefined, undefined, "backfill", undefined, "backfill"]);
});

// The real child processes: a `tar` on PATH and the npm that NPM names record the environment
// they get, and the token reaches only the first publish of a new package.
test("only the bootstrap npm publish gets NPM_TOKEN; tar and every other npm call get none", () => {
  const dir = join(root, "subprocess");
  mkdirSync(dir);
  const log = join(dir, "env.log");
  const realTar = execFileSync("sh", ["-c", "command -v tar"], { encoding: "utf8" }).trim();
  const tar = join(dir, "tar");
  writeFileSync(
    tar,
    `#!/bin/sh\nprintf 'tar %s %s\\n' "\${NPM_TOKEN-none}" "\${NODE_AUTH_TOKEN-none}" >> "$FAKE_LOG"\nexec ${realTar} "$@"\n`,
  );
  const registry = existing();
  delete registry["@slopvac/plugin-linux-x64-musl"];
  writeFileSync(join(dir, "registry.json"), JSON.stringify(registry));
  const npm = join(dir, "npm");
  writeFileSync(
    npm,
    `#!${process.execPath}
const { appendFileSync, readFileSync } = require("node:fs");
const [command, spec, field] = process.argv.slice(2);
const target = command === "publish" ? spec.split("/").at(-1) : command === "view" ? spec : "";
appendFileSync(process.env.FAKE_LOG, \`npm \${command} \${target} \${process.env.NPM_TOKEN ?? "none"} \${process.env.NODE_AUTH_TOKEN ?? "none"}\\n\`);
if (command === "--version") { console.log("11.21.3"); process.exit(0); }
if (command === "publish") process.exit(0);
const registry = JSON.parse(readFileSync(process.env.FAKE_REGISTRY, "utf8"));
const at = spec.lastIndexOf("@");
const name = at > 0 ? spec.slice(0, at) : spec;
if (registry[name] === undefined) { console.log(JSON.stringify({ error: { code: "E404" } })); process.exit(1); }
const versions = Object.keys(registry[name]);
console.log(JSON.stringify(field === "versions" ? versions : versions.at(-1)));
`,
  );
  chmodSync(tar, 0o755);
  chmodSync(npm, 0o755);
  const script = join(dirname(fileURLToPath(import.meta.url)), "..", "scripts", "publish.mjs");
  const done = spawnSync(process.execPath, [script, "publish", "--version", V, "--dir", good], {
    encoding: "utf8",
    env: {
      ...process.env,
      PATH: `${dir}:${process.env.PATH}`,
      NPM: npm,
      NPM_TOKEN: "secret",
      NODE_AUTH_TOKEN: "other",
      FAKE_LOG: log,
      FAKE_REGISTRY: join(dir, "registry.json"),
    },
  });
  assert.equal(done.status, 0, done.stderr);
  const lines = readFileSync(log, "utf8").trim().split("\n");
  assert.deepEqual(
    lines.filter((line) => line.startsWith("tar ")),
    Array(5).fill("tar none none"),
  );
  const withToken = lines.filter((line) => line.startsWith("npm ") && !line.endsWith(" none none"));
  assert.deepEqual(withToken, [`npm publish ${file("@slopvac/plugin-linux-x64-musl")} secret none`]);
  assert.equal(lines.filter((line) => line.startsWith("npm publish ")).length, 5);
});
