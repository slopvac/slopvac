/**
 * Write slopvac plugins in TypeScript.
 *
 * Importing the package takes standard output for the protocol's frames: from then on
 * `console.log`, `process.stdout.write` and a child process that inherits stdio write to
 * standard error, so nothing a plugin prints breaks the frame stream. Build the plugin into
 * one executable with `bun build --compile`, which embeds the runtime and the addon, and
 * declare it as a `native` plugin.
 *
 * @packageDocumentation
 */

import { load } from "./native";
import { useAddon } from "./plugin";

const addon = load();
addon.takeStdout();
useAddon(addon);

export { Plugin, type PluginOptions } from "./plugin";
export {
  BudgetExceeded,
  Cancelled,
  DocumentInvalid,
  Encrypted,
  Malformed,
  PluginError,
  VariantUnsupported,
} from "./errors";
export type * from "./types";
