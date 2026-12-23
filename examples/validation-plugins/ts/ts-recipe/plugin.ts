// Validation plugin `ts-recipe`: the recipe sentinel and its refusal on the TypeScript SDK.
//
// The hook `probe` plans `docs/VP.md` with the content `VP-body` and a newline for the
// harness `zed`. For the harness `vim` it plans `../outside.md`, a path outside the
// project, which the SDK refuses before it answers (`internal-error`).

import { Plugin } from "../../../../packages/slopvac-plugin-ts/src/index";

new Plugin({ name: "ts-recipe", version: "1.0.0" })
  .recipe("probe", ["zed", "vim"], (harness) => [
    {
      path: harness === "vim" ? "../outside.md" : "docs/VP.md",
      action: "write",
      content: "VP-body\n",
    },
  ])
  .run();
