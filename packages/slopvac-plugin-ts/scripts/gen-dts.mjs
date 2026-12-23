// Write the declaration files of the package into api/ from a clean emit.
//
// `tsc` overwrites the files it emits and never removes one whose source is gone, so an
// in-place run would keep an obsolete declaration and the drift check would pass. This script
// emits into a fresh temporary directory, then replaces api/ with that emit: a declaration
// without a source is deleted and shows up as drift.
//
//   node scripts/gen-dts.mjs     (from anywhere; paths come from this file's location)
import { spawnSync } from "node:child_process";
import { cpSync, mkdtempSync, rmSync } from "node:fs";
import { tmpdir } from "node:os";
import { dirname, join } from "node:path";
import { fileURLToPath } from "node:url";

const root = join(dirname(fileURLToPath(import.meta.url)), "..");
const tsc = join(root, "node_modules", "typescript", "bin", "tsc");
const api = join(root, "api");
const emit = mkdtempSync(join(tmpdir(), "slopvac-dts-"));
try {
  const done = spawnSync(
    process.execPath,
    [tsc, "-p", join(root, "tsconfig.dts.json"), "--outDir", emit],
    { stdio: "inherit" },
  );
  if (done.status !== 0) {
    process.exit(done.status ?? 1);
  }
  rmSync(api, { recursive: true, force: true });
  cpSync(emit, api, { recursive: true });
} finally {
  rmSync(emit, { recursive: true, force: true });
}
