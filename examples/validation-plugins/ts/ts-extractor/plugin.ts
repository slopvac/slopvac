// Validation plugin `ts-extractor`: the extractor sentinel and its refusal on the TypeScript
// SDK.
//
// The hook `probe` returns the whole `.vp` document as one `vp-segment` segment. When the
// text holds `vp-refuse`, the segment ends one character past the text, which the SDK
// refuses before it answers (`internal-error`).

import { DocumentInvalid, Plugin, type Segment } from "../../../../packages/slopvac-plugin-ts/src/index";

new Plugin({ name: "ts-extractor", version: "1.0.0" })
  .extractor("probe", [".vp"], (doc): Segment[] => {
    if (doc.text.includes("\0")) {
      throw new DocumentInvalid("the document holds a NUL byte");
    }
    if (doc.text === "") {
      return [];
    }
    const end = doc.text.length + (doc.text.includes("vp-refuse") ? 1 : 0);
    return [{ span: { start: 0, end }, context: "vp-segment" }];
  })
  .run();
