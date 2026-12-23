// Validation plugin `ts-reporter`: the reporter sentinel and its control-character case on
// the TypeScript SDK.
//
// The hook `probe` renders `{"producer":"VP","passed":<summary.passed>}`. The hook `bytes`
// renders `vp` ESC, a newline, `::x` and a newline. The host escapes the control character
// and the `::` at a line start on standard output, and writes the bytes unchanged to `--out`.

import { Plugin } from "../../../../packages/slopvac-plugin-ts/src/index";

new Plugin({ name: "ts-reporter", version: "1.0.0" })
  .reporter("probe", (report) => {
    const summary = report["summary"] as { passed?: unknown } | undefined;
    const output = JSON.stringify({ passed: summary?.passed ?? null, producer: "VP" });
    return { output, media_type: "application/json" };
  })
  .reporter("bytes", () => ({ output: "vp\x1b\n::x\n" }))
  .run();
