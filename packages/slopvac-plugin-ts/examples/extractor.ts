// An extractor plugin: one `prose` segment per paragraph of a `.para` file, where a blank
// line ends a paragraph.
//
// Manifest entry: `{ kind = "extractor", id = "paragraphs", suffixes = [".para"] }`.

import { DocumentInvalid, Plugin, type Segment } from "../src/index";

new Plugin({ name: "example-extractor", version: "1.0.0" })
  .extractor("paragraphs", [".para"], (doc): Segment[] => {
    const { text } = doc;
    if (text.includes("\0")) {
      throw new DocumentInvalid("the document holds a NUL byte");
    }
    const segments: Segment[] = [];
    let start = 0;
    const gaps = [...text.matchAll(/\n\n/g)].map((m) => [m.index, 2] as const);
    for (const [at, len] of [...gaps, [text.length, 0] as const]) {
      if (text.slice(start, at).trim() !== "") {
        segments.push({ span: { start, end: at }, context: "prose" });
      }
      start = at + len;
    }
    return segments;
  })
  .run();
