# Cross-SDK conformance table

`sdk-cases.json` is the one table that the Rust, Python and TypeScript plugin SDKs all run. The
Rust SDK (`crates/slopvac-plugin`) is the source: the Python and TypeScript SDKs bind its driver,
so a case that they answer differently marks a defect in the binding.

Each SDK serves every case through its own public API and compares what the host sees on the
wire with the case's `expect`:

- `cases`: a hook kind, the request `params`, and either the `reply` the handler returns or the
  error it `raise`s. An error expectation names the `level` (`request`, or `document` for the
  entry of a batch), the numeric `code` and the `slopvac_code`. A success names the `value`.
  A batch hook's `expect` is one outcome for every document, or a list with one outcome per
  document. Each SDK compares the whole ordered list of entries, ids included, so a dropped,
  reordered or misattributed entry fails. `by_document` sets a separate `reply`
  or `raise` for one document of the batch, so a case can have one document fail beside one
  that succeeds.
- `offline: true` runs the case on a session that the host initialized offline. `cancel: true`
  has the host send `$/cancelRequest` right behind the request, and the handler holds the
  request until its context reports the cancel (bounded at 10 s), so the driver answers
  `request-cancelled` first however the reader is scheduled.
- `manifests`: a plugin's name, version, limits, features and hooks. A valid one expects the
  `initialize` reply. A refused one expects a refusal. The Rust SDK compares the driver's
  message. The Python and TypeScript SDKs compare only that the construction is refused, plus
  `names`, a limit's name that its refusal must contain, so a rewording of other refusals
  does not fail them.
- `lifecycle_codes`: the error codes of `docs/contract/plugin-protocol.md` that no hook handler
  can return, because the driver sends them for framing, the handshake or method dispatch. Every
  other code of the contract appears in a case, and the Rust test
  `the_table_accounts_for_every_error_code_of_the_contract` fails when one has neither.
- A `reply` or an `expect` may hold `{"$repeat": n, "of": x}` (an array element repeated),
  `{"$str": s, "$repeat": n}` (a long string) and `{"$float": "nan" | "inf"}`.
- `skip` names an SDK and the reason a case cannot run there. TypeScript positions are UTF-16
  code units, so three byte-offset cases have no TypeScript form.

The SDK tests are `crates/slopvac-plugin/tests/sdk_conformance.rs`,
`packages/slopvac-plugin/tests/test_sdk_conformance.py` and
`packages/slopvac-plugin-ts/test/conformance.test.mjs`.
