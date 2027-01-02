// The release publisher checks the five tarballs of a version, then publishes the missing ones
// in order: each platform package, then @slopvac/plugin.
import assert from "node:assert/strict";
import { execFileSync, spawnSync } from "node:child_process";
import { createHash } from "node:crypto";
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
const file = (name, version = V) => `${name.replace("@slopvac/", "slopvac-")}-${version}.tgz`;
const root = mkdtempSync(join(tmpdir(), "slopvac-plugin-publish-test-"));
after(() => rmSync(root, { recursive: true, force: true }));

const manifest = (name, version = V) => ({
  name,
  version,
  repository: { type: "git", url: REPOSITORY },
  ...(name === "@slopvac/plugin"
    ? { optionalDependencies: Object.fromEntries(PLATFORM_NAMES.map((n) => [n, version])) }
    : {}),
});

// A directory of the tarballs pack.mjs writes; `change` edits a manifest, or drops the addon.
function release(label, change = () => {}, version = V) {
  const dir = join(root, label);
  mkdirSync(dir);
  for (const name of ORDER) {
    const stage = join(root, `${label}-stage`, "package");
    mkdirSync(stage, { recursive: true });
    const m = manifest(name, version);
    const addon = change(m) !== "no addon" && name !== "@slopvac/plugin";
    writeFileSync(join(stage, "package.json"), JSON.stringify(m));
    writeFileSync(join(stage, addon ? "slopvac-plugin.node" : "index.js"), `${name}@${version}`);
    execFileSync("tar", ["-czf", join(dir, file(name, version)), "-C", join(stage, ".."), "package"]);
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

const reply = (status, value, stderr = "") => ({ status, stdout: value === undefined ? "" : JSON.stringify(value), stderr });
const E404 = reply(1, { error: { code: "E404" } });
const byVersion = (a, b) => a.localeCompare(b, "en", { numeric: true });
const highest = (versions) => versions.toSorted(byVersion).at(-1);

// A recording registry: name -> {versions: {version: integrity}, tags: {dist-tag: version}}.
const entry = (versions, latest = highest(Object.keys(versions))) => ({ versions, tags: { latest } });
// Every package exists on the registry at an older version.
const existing = (version = "0.2.0") =>
  Object.fromEntries(ORDER.map((name) => [name, entry({ [version]: "sha512-old" })]));

function fakeView(registry, [spec, field]) {
  if (registry === "broken") return reply(1, undefined, "ETIMEDOUT");
  const at = spec.lastIndexOf("@");
  const [name, wanted] = at > 0 ? [spec.slice(0, at), spec.slice(at + 1)] : [spec, undefined];
  const pkg = registry[name];
  if (pkg === undefined) return E404;
  if (field === "versions") return reply(0, Object.keys(pkg.versions));
  if (field === "dist-tags.latest") return reply(0, pkg.tags.latest);
  return wanted in pkg.versions ? reply(0, pkg.versions[wanted]) : E404;
}

// npm 11's publish: without --tag it refuses a version below the highest published X.Y.Z
// version, and otherwise it writes the dist-tag with no condition on its current value.
// `beforeWrite(name, version)` runs between that check and the write.
function fakePublish(registry, [path, ...flags], beforeWrite) {
  const [, slug, version] = /^(slopvac-plugin(?:-[a-z0-9-]+?)?)-(\d+\.\d+\.\d+)\.tgz$/.exec(path.split("/").at(-1));
  const name = slug.replace("slopvac-", "@slopvac/");
  const at = flags.indexOf("--tag");
  const tag = at === -1 ? undefined : flags[at + 1];
  const published = Object.keys(registry[name]?.versions ?? {});
  if (published.includes(version)) return reply(1, undefined, "E403 cannot publish over a published version");
  const top = highest(published.filter((v) => /^\d+\.\d+\.\d+$/.test(v)));
  if (tag === undefined && top !== undefined && byVersion(version, top) < 0) {
    return reply(1, undefined, `Cannot implicitly apply the "latest" tag because previously published version ${top} is higher`);
  }
  beforeWrite?.(name, version);
  const pkg = (registry[name] ??= { versions: {}, tags: {} });
  pkg.versions[version] = `sha512-${createHash("sha512").update(readFileSync(path)).digest("base64")}`;
  pkg.tags[tag ?? "latest"] = version;
  return reply(0);
}

function fakeNpm(registry, { version = "11.21.3", failPublish, beforeWrite } = {}) {
  const calls = [];
  const npm = (args, env = {}) => {
    calls.push({ args, env });
    const [command, ...rest] = args;
    if (command === "--version") return { status: 0, stdout: `${version}\n`, stderr: "" };
    if (command === "view") return fakeView(registry, rest);
    assert.equal(command, "publish");
    if (failPublish !== undefined && rest[0].endsWith(file(failPublish))) return reply(1, undefined, "E403");
    return fakePublish(registry, rest, beforeWrite);
  };
  const publishes = () => calls.filter((c) => c.args[0] === "publish");
  const published = () => publishes().map((c) => ORDER.find((name) => c.args[1].endsWith(file(name))));
  return { npm, calls, publishes, published };
}
const distTags = (calls) =>
  calls.map((c) => {
    const at = c.args.indexOf("--tag");
    return at === -1 ? undefined : c.args[at + 1];
  });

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

// An npmrc that names a registry for the @slopvac scope overrides --registry, so each registry
// call names the public registry for the scope as well.
const REGISTRY_ARGS = ["--registry", "https://registry.npmjs.org/", "--@slopvac:registry=https://registry.npmjs.org/"];

test("publish puts each platform package before the main package", () => {
  const { npm, calls, publishes, published } = fakeNpm(existing());
  publish(checked, V, { npm });
  assert.deepEqual(published(), ORDER);
  for (const call of publishes()) {
    assert.deepEqual(call.args.slice(2), ["--provenance", "--access", "public", ...REGISTRY_ARGS]);
    assert.equal(call.env.NPM_TOKEN, undefined);
  }
  const views = calls.filter((c) => c.args[0] === "view");
  assert.ok(views.length >= ORDER.length);
  for (const call of views) assert.deepEqual(call.args.slice(-4), ["--json", ...REGISTRY_ARGS]);
});

test("a rerun skips the versions the registry holds with the same bytes", () => {
  const registry = existing();
  for (const pkg of checked.slice(0, 2)) registry[pkg.name].versions[V] = pkg.integrity;
  const { npm, published } = fakeNpm(registry);
  publish(checked, V, { npm });
  assert.deepEqual(published(), ORDER.slice(2));
});

test("a version the registry holds with other bytes publishes nothing", () => {
  const registry = existing();
  registry["@slopvac/plugin"].versions[V] = "sha512-other";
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
});

test("a latest that is not a version publishes nothing", () => {
  const registry = existing();
  registry["@slopvac/plugin"].tags.latest = "next";
  const odd = fakeNpm(registry);
  assert.throws(() => publish(checked, V, { npm: odd.npm }), /latest of @slopvac\/plugin is not a version/);
  assert.deepEqual(odd.published(), []);
});

test("a version below latest publishes under the backfill dist-tag, so latest stays on the highest", () => {
  const registry = existing();
  registry["@slopvac/plugin"] = entry({ "0.2.0": "sha512-old", "0.4.0": "sha512-newer" });
  registry["@slopvac/plugin-linux-x64-gnu"] = entry({ "0.2.0": "sha512-old", "0.10.0": "sha512-newer" });
  const { npm, publishes } = fakeNpm(registry);
  publish(checked, V, { npm });
  assert.deepEqual(distTags(publishes()), [undefined, undefined, "backfill", undefined, "backfill"]);
  assert.equal(registry["@slopvac/plugin"].tags.latest, "0.4.0");
  assert.equal(registry["@slopvac/plugin-linux-x64-gnu"].tags.latest, "0.10.0");
});

// A maintainer moved `latest` back to 0.2.0 while 0.4.0 stays published. npm still refuses an
// implicit `latest` for 0.3.0, so the publisher backfills it, and `latest` stays on 0.2.0.
test("a version below a published version backfills even when latest was moved back below it", () => {
  const registry = Object.fromEntries(
    ORDER.map((name) => [name, entry({ "0.2.0": "sha512-old", "0.4.0": "sha512-newer" }, "0.2.0")]),
  );
  const { npm, publishes } = fakeNpm(registry);
  publish(checked, V, { npm });
  assert.deepEqual(distTags(publishes()), Array(5).fill("backfill"));
  for (const name of ORDER) {
    assert.ok(V in registry[name].versions, name);
    assert.equal(registry[name].tags.latest, "0.2.0", name);
  }
});

// publish-ts-sdk.yml runs the npm job of one tag at a time (one fixed concurrency group, with
// every waiting job kept), so a 0.3.0 run that starts while 0.2.0 is between npm's version
// check and its write waits until the 0.2.0 run ends. `group` models that: a run that arrives
// while another holds it runs after the holder.
test("a release that arrives during another's publish waits for it, so latest ends on the highest", () => {
  const older = check("0.2.0", release("older", () => {}, "0.2.0"));
  const registry = existing("0.1.0");
  const waiting = [];
  let holder = null;
  const group = (run) => {
    if (holder !== null) return void waiting.push(run);
    for (holder = run; holder !== null; holder = waiting.shift() ?? null) holder();
  };
  let arrived = false;
  const beforeWrite = () => {
    if (arrived) return;
    arrived = true;
    group(() => publish(checked, V, { npm: fakeNpm(registry).npm }));
  };
  group(() => publish(older, "0.2.0", { npm: fakeNpm(registry, { beforeWrite }).npm }));
  assert.ok(arrived);
  for (const name of ORDER) {
    assert.deepEqual(Object.keys(registry[name].versions).toSorted(byVersion), ["0.1.0", "0.2.0", V], name);
    assert.equal(registry[name].tags.latest, V, name);
  }
});

// The real CLI and child processes: a `tar` on PATH and the npm that NPM names record the
// environment they get and every npm command. The job's environment holds an NPM_TOKEN and a
// NODE_AUTH_TOKEN. `registry` maps a package name to {version: integrity}.
function runPublishCli(label, registry) {
  const dir = join(root, label);
  mkdirSync(dir);
  const log = join(dir, "env.log");
  const realTar = execFileSync("sh", ["-c", "command -v tar"], { encoding: "utf8" }).trim();
  const tar = join(dir, "tar");
  writeFileSync(
    tar,
    `#!/bin/sh\nprintf 'tar %s %s\\n' "\${NPM_TOKEN-none}" "\${NODE_AUTH_TOKEN-none}" >> "$FAKE_LOG"\nexec ${realTar} "$@"\n`,
  );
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
  return { ...done, lines: readFileSync(log, "utf8").trim().split("\n") };
}
const registryVersions = (registry) =>
  Object.fromEntries(Object.entries(registry).map(([name, pkg]) => [name, pkg.versions]));

test("tar and every npm child get no NPM_TOKEN and no NODE_AUTH_TOKEN", () => {
  const { status, stderr, lines } = runPublishCli("subprocess", registryVersions(existing()));
  assert.equal(status, 0, stderr);
  assert.deepEqual(
    lines.filter((line) => line.startsWith("tar ")),
    Array(5).fill("tar none none"),
  );
  assert.deepEqual(
    lines.filter((line) => line.startsWith("npm ") && !line.endsWith(" none none")),
    [],
  );
  assert.equal(lines.filter((line) => line.startsWith("npm publish ")).length, 5);
});

// Trusted publishing cannot make a package's first publish, and the publisher uses no token for
// one even when the job's environment holds NPM_TOKEN: the owner publishes a new package's first
// version by hand, then reruns. The missing package comes after platform packages the registry
// has, so a run that published in order up to it would already have written.
test("a package the registry does not have stops the run before any publish, with NPM_TOKEN set", () => {
  const registry = existing();
  delete registry["@slopvac/plugin-linux-x64-musl"];
  const { status, stderr, lines } = runPublishCli("first-publish", registryVersions(registry));
  assert.equal(status, 1, stderr);
  assert.match(stderr, /@slopvac\/plugin-linux-x64-musl is not on the registry yet: publish its first version by hand/);
  assert.deepEqual(
    lines.filter((line) => line.startsWith("npm publish ")),
    [],
  );
});
