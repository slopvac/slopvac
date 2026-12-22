// A scorer plugin: findings per hundred words.
//
// Manifest entry: `{ kind = "scorer", id = "density" }`.

import { DocumentInvalid, Plugin } from "../src/index";

new Plugin({ name: "example-scorer", version: "1.0.0" })
  .scorer("density", (doc, findings) => {
    if (doc.text.includes("\0")) {
      throw new DocumentInvalid("the document holds a NUL byte");
    }
    const words = Math.max(doc.text.split(/\s+/).filter((w) => w !== "").length, 1);
    return (findings.length * 100) / words;
  })
  .run();
