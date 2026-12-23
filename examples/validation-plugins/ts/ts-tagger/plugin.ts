// Validation plugin `ts-tagger`: the tagger sentinel and its refusal on the TypeScript SDK.
//
// The hook `probe` tags the whole document `vp-tag`. When the text holds `vp-refuse`, the
// tag ends one character past the text, which the SDK refuses before it answers
// (`internal-error`).

import { DocumentInvalid, Plugin, type Tag } from "../../../../packages/slopvac-plugin-ts/src/index";

new Plugin({ name: "ts-tagger", version: "1.0.0" })
  .tagger("probe", ["vp-tag"], (doc): Tag[] => {
    if (doc.text.includes("\0")) {
      throw new DocumentInvalid("the document holds a NUL byte");
    }
    if (doc.text === "") {
      return [];
    }
    const end = doc.text.length + (doc.text.includes("vp-refuse") ? 1 : 0);
    return [{ kind: "vp-tag", span: { start: 0, end }, confidence: 1, evidence: "VP" }];
  })
  .run();
