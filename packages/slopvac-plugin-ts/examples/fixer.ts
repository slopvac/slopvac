// A fixer plugin: replaces the text of each selected finding with its upper case.
//
// Manifest entry: `{ kind = "fixer", id = "shout" }`.

import { DocumentInvalid, type Edit, Plugin } from "../src/index";

new Plugin({ name: "example-fixer", version: "1.0.0" })
  .fixer("shout", (doc, findings): Edit[] => {
    if (doc.text.includes("\0")) {
      throw new DocumentInvalid("the document holds a NUL byte");
    }
    const edits: Edit[] = [];
    findings.forEach((finding, index) => {
      const { start, end } = finding.span;
      // Findings may overlap; keep only edits that start after the last one ends.
      const last = edits.at(-1);
      if (last !== undefined && last.span.end > start) {
        return;
      }
      edits.push({ finding: index, span: { start, end }, text: doc.text.slice(start, end).toUpperCase() });
    });
    return edits;
  })
  .run();
