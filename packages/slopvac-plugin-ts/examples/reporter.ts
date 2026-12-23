// A reporter plugin: renders one line per finding as `path: rule`.
//
// Manifest entry: `{ kind = "reporter", id = "lines" }`.

import { Plugin } from "../src/index";

interface ReportDocument {
  path?: string;
  findings?: { rule_id?: string }[];
}

new Plugin({ name: "example-reporter", version: "1.0.0" })
  .reporter("lines", (report) => {
    const documents = (report["documents"] ?? []) as ReportDocument[];
    const lines = documents.flatMap((doc) =>
      (doc.findings ?? []).map((f) => `${doc.path ?? "<unknown>"}: ${f.rule_id ?? "<unknown>"}\n`),
    );
    return { output: lines.join("") };
  })
  .run();
