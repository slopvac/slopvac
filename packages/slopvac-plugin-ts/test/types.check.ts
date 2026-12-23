// Compile-time checks of the exported types: `npm run check` type-checks this file, and each
// `@ts-expect-error` fails the check when the type stops refusing what follows it.

import type { RecipeFile } from "../src/index";
import { message } from "../src/messages";

// The contract requires content for write and merge (plugin-protocol.schema.json, RecipeFile);
// the driver refuses either without it.
export const planned: RecipeFile[] = [
  { path: "a", action: "write", content: "x" },
  { path: "b", action: "merge", content: "y" },
  { path: "c", action: "remove" },
];

// @ts-expect-error: a write without content
export const write: RecipeFile = { path: "a", action: "write" };

// @ts-expect-error: a merge without content
export const merge: RecipeFile = { path: "b", action: "merge" };

// Each message takes exactly its own parameters (src/messages.ts, generated from the catalog).
export const missing: string = message("plugins-sdk-ts-addon-missing", { target: "linux-x64" });

// @ts-expect-error: the parameters of another message
export const crossed: string = message("plugins-sdk-ts-addon-missing", { kind: "tagger", id: "t", code: "c" });
