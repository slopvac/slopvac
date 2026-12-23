// A tagger plugin: tags each Markdown code fence marker as `code`. It logs with console.log
// while it serves requests: the SDK sends that line to standard error, and the referee's P14
// fails when a byte of it reaches standard output.
//
// Manifest entry: `{ kind = "tagger", id = "fences", tags = ["code"] }`.

import { DocumentInvalid, Plugin, type Tag } from "../src/index";

new Plugin({ name: "example-tagger", version: "1.0.0" })
  .tagger("fences", ["code"], (doc): Tag[] => {
    console.log("example-tagger: tagging one document");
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
