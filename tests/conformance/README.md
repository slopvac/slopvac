# Cross-SDK conformance table

`sdk-cases.json` is the one table that the Rust, Python and TypeScript plugin SDKs all run. The
Rust SDK (`crates/slopvac-plugin`) is the source: the Python and TypeScript SDKs bind its driver,
so a case that they answer differently marks a defect in the binding.

Each SDK serves every case through its own public API and compares what the host sees on the
wire with the case's `expect`:

- `cases`: a hook kind, the request `params`, and either the `reply` the handler returns or the
  error it `raise`s. An error expectation names the `level` (`request`, or `document` for the
  one entry of a batch), the numeric `code` and the `slopvac_code`. A success names the `value`.
- `manifests`: a plugin's name, version, limits, features and hooks. A valid one expects the
  `initialize` reply. A refused one expects the driver's refusal message.
- A `reply` or an `expect` may hold `{"$repeat": n, "of": x}` (an array element repeated),
  `{"$str": s, "$repeat": n}` (a long string) and `{"$float": "nan" | "inf"}`.
- `skip` names an SDK and the reason a case cannot run there. TypeScript positions are UTF-16
  code units, so three byte-offset cases have no TypeScript form.

The SDK tests are `crates/slopvac-plugin/tests/sdk_conformance.rs`,
`packages/slopvac-plugin/tests/test_sdk_conformance.py` and
`packages/slopvac-plugin-ts/test/conformance.test.mjs`.
