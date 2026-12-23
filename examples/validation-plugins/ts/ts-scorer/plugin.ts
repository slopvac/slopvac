// Validation plugin `ts-scorer`: the scorer sentinel and its refusal on the TypeScript SDK.
//
// The hook `probe` scores every document 142.5, a valid score above 100. When the text holds
// `vp-refuse`, it scores -1, which the SDK refuses before it answers (`internal-error`).

import { DocumentInvalid, Plugin } from "../../../../packages/slopvac-plugin-ts/src/index";

new Plugin({ name: "ts-scorer", version: "1.0.0" })
  .scorer("probe", (doc) => {
    if (doc.text.includes("\0")) {
      throw new DocumentInvalid("the document holds a NUL byte");
    }
    return doc.text.includes("vp-refuse") ? -1 : 142.5;
  })
  .run();
