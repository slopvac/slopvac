#!/usr/bin/env node
// Check and publish the npm tarballs of one @slopvac/plugin release: the four platform packages
// and the main package, as `pack.mjs` packed them in the merge queue's build. publish-ts-sdk.yml
// runs it on the tarballs of that build; it builds and packs nothing itself.
//
//   node scripts/publish.mjs check   --version VERSION --dir DIR
//   node scripts/publish.mjs publish --version VERSION --dir DIR
//
// `check` requires DIR to hold exactly the five tarballs of VERSION. Each must name its package
// at VERSION with this repository's URL (npm's trusted publishing and provenance match it) and
// no npm scripts. Each platform tarball must hold the addon, and the main package must list
// the four platform packages as optional dependencies, each pinned to exactly VERSION. It
// prints the tarball paths in publish order.
//
// `publish` checks first, then looks every package up on the registry before it publishes any:
// a version the registry holds with the same bytes is skipped (a rerun), and one it holds with
// other bytes stops the run. Then it publishes the rest with `npm publish --provenance --access
// public`, each platform package before the main package that depends on them. A version below
// the package's `latest` or below any X.Y.Z version the registry holds (an earlier release rerun
// after a later one) publishes under the `backfill` dist-tag, so `latest` stays where it is. This
// lookup is not atomic with the publish, so publish-ts-sdk.yml runs one publish at a time across
// all tags. Every publish authenticates through trusted
// publishing (OIDC) alone: no tar or npm child gets a token. Trusted publishing cannot make a
// package's first publish (npm/cli#8544), so a package the registry does not have yet stops the
// run before it publishes any; the owner publishes that first version by hand and reruns
// (docs/release/maintainer-setup.md).
//
// Exit 0 on success, 1 on a failed check or publish, 2 on a usage error.

import { spawnSync } from "node:child_process";
import { createHash } from "node:crypto";
import { lstatSync, mkdirSync, mkdtempSync, readdirSync, readFileSync, rmSync, writeFileSync } from "node:fs";
import { tmpdir } from "node:os";
import { join, resolve } from "node:path";
import { pathToFileURL } from "node:url";
import { isDeepStrictEqual } from "node:util";

import { PLATFORMS } from "./platforms.mjs";

export const REGISTRY = "https://registry.npmjs.org/";
export const REPOSITORY = "git+https://github.com/slopvac/slopvac.git";
const MAIN = "@slopvac/plugin";
// npm sends a scoped package to the registry that an npmrc names for its scope even when
// --registry names another, so every npm call that reaches the registry names both.
const REGISTRY_ARGS = ["--registry", REGISTRY, `--@slopvac:registry=${REGISTRY}`];
const ADDON = "package/slopvac-plugin.node";
// The first npm that publishes through trusted publishing (docs.npmjs.com/trusted-publishers).
const MIN_NPM = [11, 5, 1];
const SEMVER = /^(0|[1-9][0-9]*)\.(0|[1-9][0-9]*)\.(0|[1-9][0-9]*)$/;
// The dist-tag of a version published after a higher one; npm refuses a dist-tag that parses as
// a version range.
const BACKFILL_TAG = "backfill";

/** A failed check or publish; `problems` lists each failed check as {file, kind}. */
export class ReleaseError extends Error {
  constructor(message, problems = []) {
    super(message);
    this.problems = problems;
  }
}

/** The packages of a release, in publish order. */
function releasePackages(version) {
  const platforms = Object.values(PLATFORMS).map((dir) => ({
    name: `${MAIN}-${dir}`,
    file: `slopvac-plugin-${dir}-${version}.tgz`,
    platform: true,
  }));
  return [...platforms, { name: MAIN, file: `slopvac-plugin-${version}.tgz`, platform: false }];
}

// Extract only the named members into an empty directory, so no other path of the tarball is
// written; a missing member fails the extraction. null when tar fails or a member is not a file.
function extract(path, members, into) {
  const done = spawnSync("tar", ["-xzf", path, "-C", into, ...members], { encoding: "utf8", env: childEnv() });
  if (done.status !== 0) return null;
  const files = members.map((member) => join(into, member));
  return files.every((file) => lstatSync(file, { throwIfNoEntry: false })?.isFile()) ? files : null;
}

/** The problems of one packed manifest: `pkg` is {name, file, platform}. */
export function manifestProblems(pkg, manifest, version) {
  const pins = Object.fromEntries(Object.values(PLATFORMS).map((dir) => [`${MAIN}-${dir}`, version]));
  const failed = [
    [manifest.name !== pkg.name, "name", `name ${JSON.stringify(manifest.name)} is not ${pkg.name}`],
    [manifest.version !== version, "version", `version ${JSON.stringify(manifest.version)} is not ${version}`],
    [manifest.repository?.url !== REPOSITORY, "repository", `repository.url is not ${REPOSITORY}`],
    [manifest.scripts !== undefined, "scripts", "it ships npm scripts"],
    [
      !pkg.platform && !isDeepStrictEqual(manifest.optionalDependencies, pins),
      "optionalDependencies",
      `optionalDependencies ${JSON.stringify(manifest.optionalDependencies ?? null)} must be exactly ${JSON.stringify(pins)}`,
    ],
  ];
  return failed.filter(([bad]) => bad).map(([, kind, detail]) => ({ file: pkg.file, kind, detail }));
}

/** Check the tarballs of `version` in `dir`; return them in publish order, with their integrity. */
export function check(version, dir) {
  if (!SEMVER.test(version)) throw new ReleaseError(`not a release version: ${version}`);
  const packages = releasePackages(version);
  const expected = packages.map((pkg) => pkg.file);
  const actual = readdirSync(dir);
  const missing = expected.filter((name) => !actual.includes(name));
  const extra = actual.filter((name) => !expected.includes(name));
  if (missing.length > 0 || extra.length > 0) {
    const problems = [
      ...missing.map((file) => ({ file, kind: "missing" })),
      ...extra.map((file) => ({ file, kind: "unexpected" })),
    ];
    throw new ReleaseError(`${dir} differs from the release: missing [${missing}], unexpected [${extra}]`, problems);
  }
  const scratch = mkdtempSync(join(tmpdir(), "slopvac-plugin-check-"));
  try {
    const problems = [];
    const checked = packages.map((pkg, i) => {
      const path = join(dir, pkg.file);
      const into = join(scratch, String(i));
      mkdirSync(into);
      const files = extract(path, pkg.platform ? ["package/package.json", ADDON] : ["package/package.json"], into);
      if (files === null) {
        problems.push({ file: pkg.file, kind: "contents", detail: `it holds no regular package/package.json${pkg.platform ? ` or ${ADDON}` : ""}` });
      } else {
        problems.push(...manifestProblems(pkg, JSON.parse(readFileSync(files[0], "utf8")), version));
      }
      const integrity = `sha512-${createHash("sha512").update(readFileSync(path)).digest("base64")}`;
      return { ...pkg, path, integrity };
    });
    if (problems.length > 0) {
      throw new ReleaseError(problems.map((p) => `${p.file}: ${p.detail}`).join("\n"), problems);
    }
    return checked;
  } finally {
    rmSync(scratch, { recursive: true, force: true });
  }
}

const E404 = Symbol("E404");

/** One `npm view` as JSON; E404 when the registry has no such package or version. */
function view(npm, args) {
  const done = npm(["view", ...args, "--json", ...REGISTRY_ARGS]);
  let body;
  try {
    body = JSON.parse(done.stdout);
  } catch {
    body = undefined;
  }
  if (done.status === 0 && body !== undefined) return body;
  if (done.status !== 0 && body?.error?.code === "E404") return E404;
  throw new ReleaseError(`npm view ${args.join(" ")} failed (exit ${done.status}): ${done.stderr.trim()}`);
}

/** The registry's state of one package version: new (no such package), absent, or published. */
function registryState(npm, name, version) {
  // The package, not the version: npm answers E404 for a missing version of a package as well.
  const versions = view(npm, [name, "versions"]);
  if (versions === E404) return { state: "new" };
  const published = Array.isArray(versions) ? versions : [versions];
  if (!published.includes(version)) {
    return { state: "absent", published, latest: view(npm, [name, "dist-tags.latest"]) };
  }
  const integrity = view(npm, [`${name}@${version}`, "dist.integrity"]);
  if (typeof integrity !== "string") {
    throw new ReleaseError(`the registry lists ${name}@${version} without an integrity`);
  }
  return { state: "published", registryIntegrity: integrity };
}

// True when the X.Y.Z parts `theirs` are above `ours`.
function above(theirs, ours) {
  const differs = theirs.findIndex((part, i) => part !== ours[i]);
  return differs !== -1 && theirs[differs] > ours[differs];
}

// True when `version` is below the registry's `latest` or below a published X.Y.Z version.
// npm refuses an implicit `latest` below its highest published stable version even after
// `latest` was moved back below it, so both count. A `latest` that is not X.Y.Z, with an
// optional pre-release or build suffix, stops the run.
function backfills(name, { latest, published }, version) {
  const core = typeof latest === "string" ? /^(\d+)\.(\d+)\.(\d+)(?:[-+].*)?$/.exec(latest) : null;
  if (core === null) throw new ReleaseError(`the registry's latest of ${name} is not a version: ${JSON.stringify(latest)}`);
  const ours = version.split(".").map(Number);
  const stable = published.filter((v) => SEMVER.test(v)).map((v) => v.split(".").map(Number));
  return [core.slice(1).map(Number), ...stable].some((theirs) => above(theirs, ours));
}

function requireNpm(npm) {
  const done = npm(["--version"]);
  const found = done.stdout.trim();
  const parts = found.split(/[.-]/, 3).map(Number);
  const newer = MIN_NPM.findIndex((part, i) => parts[i] !== part);
  if (done.status !== 0 || (newer !== -1 && !(parts[newer] > MIN_NPM[newer]))) {
    throw new ReleaseError(`trusted publishing needs npm ${MIN_NPM.join(".")} or later, found ${found || "none"}`);
  }
}

/**
 * Look every package up on the registry before any write: each gets its registry state and
 * whether `version` publishes under BACKFILL_TAG. A version the registry holds with other bytes, or a
 * package the registry does not have, stops the run here.
 */
function publishPlan(packages, version, npm) {
  const plan = packages.map((pkg) => {
    const found = registryState(npm, pkg.name, version);
    // npm refuses an implicit `latest` below a published version, so a rerun of an earlier
    // release after a later one publishes under BACKFILL_TAG and leaves `latest` where it is.
    return { ...pkg, ...found, backfill: found.state === "absent" && backfills(pkg.name, found, version) };
  });
  const problems = [];
  for (const pkg of plan) {
    if (pkg.state === "published" && pkg.registryIntegrity !== pkg.integrity) {
      const detail = `${pkg.name}@${version} is on the registry, and its tarball differs from ${pkg.file}`;
      problems.push({ file: pkg.file, kind: "differs", detail });
    }
    if (pkg.state === "new") {
      const detail = `${pkg.name} is not on the registry yet: publish its first version by hand, then rerun (docs/release/maintainer-setup.md)`;
      problems.push({ file: pkg.file, kind: "new", detail });
    }
  }
  if (problems.length > 0) throw new ReleaseError(problems.map((p) => p.detail).join("\n"), problems);
  return plan;
}

/** Publish `packages`, the result of `check`, at `version`. */
export function publish(packages, version, { npm }) {
  requireNpm(npm);
  const plan = publishPlan(packages, version, npm);

  const config = mkdtempSync(join(tmpdir(), "slopvac-plugin-npmrc-"));
  try {
    // A userconfig that names the registry alone, so no token of another npmrc reaches a publish.
    const oidc = join(config, "oidc.npmrc");
    writeFileSync(oidc, `registry=${REGISTRY}\n`, { mode: 0o600 });
    for (const pkg of plan) {
      if (pkg.state === "published") {
        process.stderr.write(`${pkg.name}@${version} is already on the registry with these bytes; skipped\n`);
        continue;
      }
      const args = ["publish", pkg.path, "--provenance", "--access", "public", ...REGISTRY_ARGS];
      const done = npm(pkg.backfill ? [...args, "--tag", BACKFILL_TAG] : args, { NPM_CONFIG_USERCONFIG: oidc });
      if (done.status !== 0) {
        throw new ReleaseError(`npm publish ${pkg.file} failed (exit ${done.status}): ${done.stderr.trim()}`);
      }
    }
  } finally {
    rmSync(config, { recursive: true, force: true });
  }
  return plan;
}

// The job's environment minus NPM_TOKEN, NODE_AUTH_TOKEN and every variable whose name holds
// `_authToken`: the environment of each tar and npm child. `extra` adds a publish's userconfig.
function childEnv(extra = {}) {
  const base = Object.fromEntries(
    Object.entries(process.env).filter(
      ([key]) => key !== "NPM_TOKEN" && key !== "NODE_AUTH_TOKEN" && !/_authtoken/i.test(key),
    ),
  );
  return { ...base, ...extra };
}

function runNpm(args, env = {}) {
  const done = spawnSync(process.env.NPM ?? "npm", args, { encoding: "utf8", env: childEnv(env) });
  if (args[0] === "publish") process.stderr.write(done.stdout + done.stderr);
  return { status: done.status ?? 1, stdout: done.stdout ?? "", stderr: done.stderr ?? String(done.error ?? "") };
}

function option(argv, name) {
  const at = argv.indexOf(name);
  return at === -1 ? undefined : argv[at + 1];
}

export function main(argv) {
  const [command] = argv;
  const version = option(argv, "--version");
  const dir = option(argv, "--dir");
  if (!["check", "publish"].includes(command) || version === undefined || dir === undefined) {
    console.error("usage: publish.mjs check|publish --version VERSION --dir DIR");
    return 2;
  }
  try {
    const done =
      command === "check"
        ? check(version, resolve(dir))
        : publish(check(version, resolve(dir)), version, { npm: runNpm });
    for (const pkg of done) process.stdout.write(`${pkg.path}\n`);
    return 0;
  } catch (err) {
    if (!(err instanceof ReleaseError)) throw err;
    console.error(`error: ${err.message}`);
    return 1;
  }
}

if (process.argv[1] !== undefined && import.meta.url === pathToFileURL(resolve(process.argv[1])).href) {
  process.exitCode = main(process.argv.slice(2));
}
