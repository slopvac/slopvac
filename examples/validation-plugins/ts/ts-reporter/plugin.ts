// Validation plugin `ts-reporter`: the reporter sentinel and its control-character case on
// the TypeScript SDK.
//
// The hook `probe` renders `{"producer":"VP","passed":<summary.passed>}`. The hook `bytes`
// renders `vp` ESC, a newline, `::x` and a newline. The host escapes the control character
// and the `::` at a line start on standard output, and writes the bytes unchanged to `--out`.
// When a document path of the report holds `vp-refuse`, `probe` throws `DocumentInvalid`, the SDK
// refusal: the host exits 2 and writes no report.

import { DocumentInvalid, Plugin } from "../../../../packages/slopvac-plugin-ts/src/index";

new Plugin({ name: "ts-reporter", version: "1.0.0" })
  .reporter("probe", (report) => {
    const documents = (report["documents"] as { path?: unknown }[] | undefined) ?? [];
    if (documents.some((d) => typeof d.path === "string" && d.path.includes("vp-refuse"))) {
      throw new DocumentInvalid("vp refuses to render");
    }
    const summary = report["summary"] as { passed?: unknown } | undefined;
    const output = JSON.stringify({ passed: summary?.passed ?? null, producer: "VP" });
    return { output, media_type: "application/json" };
  })
  .reporter("bytes", () => ({ output: "vp\x1b\n::x\n" }))
  .run();
