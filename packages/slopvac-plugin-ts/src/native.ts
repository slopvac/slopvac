// Loading the Node-API addon (crates/slopvac-plugin-node).
//
// A checkout build puts `slopvac-plugin.node` at the package root (`npm run addon`). An npm
// install takes it from the platform package of the running target, one of the five release
// targets. Every `require` below names a literal path, so `bun build --compile` embeds the
// addon it finds in the executable, and a name it cannot resolve stays a runtime `require`
// inside its `try`.

import { message } from "./messages";

/** One handler call, as the addon hands it to the dispatcher. */
export interface NativeCall {
  readonly hook: number;
  readonly payload: string;
  readonly requestId: number;
  readonly offline: boolean;
  takeBytes(): Uint8Array | null;
  isCancelled(): boolean;
  hasFeature(name: string): boolean;
  resolve(json: string): void;
  reject(json: string): void;
}

/** The addon's exports. */
export interface Addon {
  takeStdout(): void;
  serve(
    config: string,
    dispatch: (call: NativeCall) => void,
    exit: (code: number) => void,
  ): void;
  /** End the process at once with the driver's status; no `process.on("exit")` listener runs. */
  exitProcess(): void;
}

function isMusl(): boolean {
  if (process.platform !== "linux") {
    return false;
  }
  return process.report?.getReport().header?.glibcVersionRuntime === undefined;
}

/**
 * The addon of the platform package for this target. Each `require` sits in a `try` of its
 * own: Bun's bundler leaves an unresolvable `require` in a `try` to the runtime, so a build
 * embeds the platform package that is installed and fails on none that is not.
 *
 * @internal
 */
export function platformAddon(): Addon {
  const target = `${process.platform}-${process.arch}${isMusl() ? "-musl" : ""}`;
  try {
    switch (target) {
      case "darwin-arm64":
        return require("@slopvac/plugin-darwin-arm64") as Addon;
      case "darwin-x64":
        return require("@slopvac/plugin-darwin-x64") as Addon;
      case "linux-arm64":
        return require("@slopvac/plugin-linux-arm64-gnu") as Addon;
      case "linux-x64":
        return require("@slopvac/plugin-linux-x64-gnu") as Addon;
      case "linux-x64-musl":
        return require("@slopvac/plugin-linux-x64-musl") as Addon;
    }
  } catch {
    // Not installed: the error below names the target.
  }
  throw new Error(message("plugins-sdk-ts-addon-missing", { target }));
}

/** The addon: the checkout build if there is one, else the platform package. */
export function load(): Addon {
  try {
    return require("../slopvac-plugin.node") as Addon;
  } catch {
    return platformAddon();
  }
}
