// Validation plugin `ts-fixer`: the fixer sentinel and its refusal on the TypeScript SDK.
//
// The hook `probe` replaces the ASCII word `robust` inside the first finding that holds it
// with `vpfixed`. When the text holds `vp-refuse`, it names that finding but edits
// characters 0 to 1, outside the finding's span, which the SDK refuses before it answers
// (`internal-error`).

import { DocumentInvalid, type Edit, Plugin } from "../../../../packages/slopvac-plugin-ts/src/index";

new Plugin({ name: "ts-fixer", version: "1.0.0" })
  .fixer("probe", (doc, findings): Edit[] => {
    if (doc.text.includes("\0")) {
      throw new DocumentInvalid("the document holds a NUL byte");
    }
    const refuse = doc.text.includes("vp-refuse");
    for (const [index, finding] of findings.entries()) {
      const { start, end } = finding.span;
      const at = doc.text.slice(start, end).indexOf("robust");
      if (at === -1) {
        continue;
      }
      const span = refuse ? { start: 0, end: 1 } : { start: start + at, end: start + at + 6 };
      return [{ finding: index, span, text: "vpfixed" }];
    }
    return [];
  })
  .run();
