// Validation plugin `ts-provider`: the provider sentinel and its refusal on the TypeScript
// SDK. It opens no connection.
//
// The hook `probe` answers each item `VP-REVIEW` under the requested model name. For the
// model `vp-malformed` it returns a Completion with an empty model name, which the SDK
// refuses before it answers (`internal-error`). The SDK echoes item ids itself, so the
// item-id mismatch has its own raw wire fixture, `rs-provider-wire`.

import { Plugin } from "../../../../packages/slopvac-plugin-ts/src/index";

new Plugin({ name: "ts-provider", version: "1.0.0" })
  .provider("probe", (_item, _task, model) => ({
    text: "VP-REVIEW",
    model: model === "vp-malformed" ? "" : model,
  }))
  .run();
