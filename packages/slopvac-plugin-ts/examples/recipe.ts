// A recipe plugin: plans one settings file for the `demo` harness.
//
// Manifest entry: `{ kind = "recipe", id = "demo", harnesses = ["demo"] }`.

import { Plugin } from "../src/index";

new Plugin({ name: "example-recipe", version: "1.0.0" })
  .recipe("demo", ["demo"], (harness) => [
    {
      path: ".demo/slopvac.toml",
      action: "write",
      content: `# slopvac lint settings for ${harness}\n`,
    },
  ])
  .run();
