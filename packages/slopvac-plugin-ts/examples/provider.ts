// A provider plugin: an async handler that answers each item with its own text, as the
// model `echo`. A real provider awaits a model's API here.
//
// Manifest entry: `{ kind = "provider", id = "echo" }`.

import { Plugin } from "../src/index";

new Plugin({ name: "example-provider", version: "1.0.0" })
  .provider("echo", async (item, _task, _model, ctx) => {
    await new Promise((resolve) => setTimeout(resolve, 0));
    ctx.throwIfCancelled();
    return { text: item.text, model: "echo" };
  })
  .run();
