# @slopvac/plugin

`@slopvac/plugin` is the TypeScript SDK for slopvac plugins. You write one handler per hook,
and the SDK serves the plugin protocol ([protocol](https://github.com/slopvac/slopvac/blob/main/docs/contract/plugin-protocol.md)) for you. Under
the hood it is a Node-API addon over `slopvac-plugin`, the Rust driver that the Rust SDK
also uses. That driver reads requests, answers the lifecycle, checks each result against the
contract and owns standard output.

## Install

```sh
npm install @slopvac/plugin
```

The package lists its four platform packages as optional dependencies, each pinned to its own version, and npm installs the one that fits your machine: `@slopvac/plugin-darwin-arm64`, `-linux-arm64-gnu`, `-linux-x64-gnu` or `-linux-x64-musl`. Each version that CI uploads carries a provenance statement that links it to the GitHub Actions run that published it. 0.1.0, the first release, was published by hand from the tarballs that CI built for it, and carries none. `npm audit signatures` in your project checks the provenance.

## A plugin

```ts
import { DocumentInvalid, Plugin } from "@slopvac/plugin";

new Plugin({ name: "fence-tagger", version: "1.0.0" })
  .tagger("fences", ["code"], (doc) => {
    if (doc.text.includes("\0")) {
      throw new DocumentInvalid("the document holds a NUL byte");
    }
    return [...doc.text.matchAll(/```/g)].map((m) => ({
      kind: "code",
      span: { start: m.index, end: m.index + 3 },
      confidence: 1,
      evidence: "fence",
    }));
  })
  .run();
```

The builder has one method per hook kind: `tagger`, `extractor`, `fixer`, `scorer`,
`reporter`, `provider`, `recipe` and `binaryExtractor`. The `examples` directory holds one
plugin for each kind. Those examples import `../src/index`, as a plugin in the checkout does. A plugin that
installs the package imports `@slopvac/plugin`.

## What the SDK takes care of

- **Handlers can be async.** A handler returns its result or a Promise of it. The driver
  calls the handler once for each document or item, writes the result entry and checks it
  against the contract, and it writes each entry's document id itself.
- **Spans are string indices.** A text span holds JavaScript string indices, the offsets that
  `slice` and `indexOf` use. The SDK converts them to the UTF-8 byte offsets of the wire. A
  span that falls inside a surrogate pair, or past the end of the text, fails the hook. Spans
  of a binary segment stay byte offsets into `doc.bytes`.
- **Errors.** Throw `DocumentInvalid` or `PluginError` to fail one document, or one item, and
  leave the others standing. A binary extractor throws `VariantUnsupported`, `Encrypted`,
  `Malformed` or `BudgetExceeded`. Any other throw becomes `internal-error`, and the SDK logs
  one fixed line to standard error that names the hook. It reads nothing of the thrown value,
  neither its type nor its message, and the call is answered before the line is written.
- **Cancellation is cooperative.** The driver answers a cancelled request at once, from a
  native thread, even while a synchronous handler runs. One exception: while 64 cancelled
  handlers still run, the driver defers a further cancel, and that request is answered with
  its handler's result. A handler that wants to stop early reads `ctx.cancelled` or calls
  `ctx.throwIfCancelled()`.
- **Standard output carries frames only.** Importing the package moves descriptor 1 to a
  private frame descriptor and points descriptor 1 at standard error. `console.log`,
  `process.stdout.write` and any child process that inherits stdio therefore write to
  standard error.
- **End of input exits at once.** The driver exits the process when the host is done,
  without waiting for a handler that still runs: status 0 after `shutdown`, 1 otherwise.
  The driver owns that status, and the exit is immediate: `process.on("exit")` listeners
  do not run on a protocol exit, so none can change the status, and output that Node still
  buffers is lost. A synchronous handler that blocks the JavaScript thread delays the exit
  by at most half a second. The driver then ends the process itself, with the same status.
  On `exit`, the driver waits a bounded time for queued frames to be written. A host that
  stops reading can outlast that wait and lose a frame. End of input and a fatal input error
  drop queued frames at once.

## Ship it as one executable

Build with a Bun release that the `engines` field of [package.json](https://github.com/slopvac/slopvac/blob/main/packages/slopvac-plugin-ts/package.json) allows:

```sh
bun build --compile plugin.ts --outfile my-plugin
```

The executable embeds the Bun runtime and the addon, so the manifest declares it as a
`native` plugin, and the trust hash covers the runtime along with the code. Build one
executable for each target you ship. The addon comes from the platform package of the
target: `@slopvac/plugin-darwin-arm64`, `-linux-arm64-gnu`, `-linux-x64-gnu`
or `-linux-x64-musl`.

## Test it against the referee

The conformance suite of the Python SDK is the referee for the Python, Rust and TypeScript SDKs (P1 to P24). From a checkout,
build the TypeScript examples, then run the suite on the tagger from the repository root:

```sh
(cd packages/slopvac-plugin-ts && npm ci && npm run addon && npm run examples)
PYTHONPATH=packages/slopvac-plugin/src \
  uv run --no-project --with 'jsonschema>=4.18' python -m slopvac_plugin.conformance \
  --manifest crates/slopvac-plugin/tests/conformance/tagger.declaration.json \
  --inputs crates/slopvac-plugin/tests/conformance/tagger.inputs.json \
  -- target/slopvac-plugin-ts/examples/tagger
```

For your own plugin, give your declaration, your inputs file and your executable.

## Working in the checkout

Run these in `packages/slopvac-plugin-ts`:

```sh
npm ci
npm run addon      # cargo build of crates/slopvac-plugin-node -> slopvac-plugin.node
npm run check      # tsc over the package and the examples
npm test           # node --test, against the addon built above
npm run examples   # bun build --compile of each example -> target/slopvac-plugin-ts/examples
npm run docs       # typedoc API reference -> docs/api
npm run generate   # src/protocol.ts from schemas/v3/plugin-protocol.schema.json
node scripts/pack.mjs --outdir DIR   # the tarballs npm would publish, without publishing them
```

The pinned `json-schema-to-typescript` generates `src/protocol.ts`. `task generated` regenerates
it with the other generated files and fails when the committed copy differs. The
`slopvac-plugin-node::conformance` test runs each compiled example against the referee.
