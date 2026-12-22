// A tagger plugin: tags each Markdown code fence marker as `code`.
//
// Manifest entry: `{ kind = "tagger", id = "fences", tags = ["code"] }`.

import { DocumentInvalid, Plugin, type Tag } from "../src/index";

new Plugin({ name: "example-tagger", version: "1.0.0" })
  .tagger("fences", ["code"], (doc): Tag[] => {
    if (doc.text.includes("\0")) {
      throw new DocumentInvalid("the document holds a NUL byte");
    }
    return [...doc.text.matchAll(/```/g)].map((m) => ({
      kind: "code",
      span: { start: m.index, end: m.index + m[0].length },
      confidence: 1,
      evidence: "fence",
    }));
  })
  .run();
