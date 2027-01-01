# slopvac-plugin

A Python SDK for slopvac plugin protocol v1, and a conformance suite that tests plugins written in any language. The protocol is in [`docs/contract/plugin-protocol.md`](https://github.com/slopvac/slopvac/blob/main/docs/contract/plugin-protocol.md).

The SDK runs on the `slopvac-plugin` Rust driver, the same protocol core as the Rust SDK, built into the native module `slopvac_plugin._core`. Each release ships one abi3 wheel per target for CPython 3.11 and later: Linux x86-64 and arm64 (manylinux), Linux x86-64 musl, and macOS arm64. No macOS x86-64 wheel ships. Native Windows and free-threaded CPython are not supported. The SDK has no Python dependency. The conformance suite is pure Python and needs `jsonschema`, which the `conformance` extra installs. The typed message models need Pydantic 2.5 or later in the 2.x line, which the `models` extra installs.

The API reference is generated from the package: [slopvac.dev/api/python](https://slopvac.dev/api/python/slopvac_plugin.html).

## Install

```sh
pip install slopvac-plugin
```

The package is on PyPI as [`slopvac-plugin`](https://pypi.org/project/slopvac-plugin/), which lists its versions. The `models` extra is covered under "Typed message models" and the `conformance` extra under "Run the conformance suite". This package is the SDK for plugin authors. To install a plugin into a project, use `slopvac plugins add <name>` if an index lists it, and `slopvac plugins add <name> --source oci://ghcr.io/<namespace>/<name>` if none does, where `<namespace>` and `<name>` are yours to fill in. A publisher other than `slopvac` needs its signing key pinned first: `slopvac plugins pin <namespace> <fingerprint> --key minisign.pub`. An external plugin, data or code, must also be authorized before it loads: on your machine with `slopvac plugins trust <name>`, or in CI with the `SLOPVAC_TRUST` variable that [Lint in CI](https://github.com/slopvac/slopvac/blob/main/docs/guides/ci.md) describes.

## Write a plugin

Register one handler for each hook, then call `run()`. [`examples/fence-tagger/plugin.py`](https://github.com/slopvac/slopvac/blob/main/packages/slopvac-plugin/examples/fence-tagger/plugin.py) is a tagger, and [`examples/binary-extractor/plugin.py`](https://github.com/slopvac/slopvac/blob/main/packages/slopvac-plugin/examples/binary-extractor/plugin.py) reads `.docx` and draw.io PNG files. Both pass the conformance suite in CI.

The decorators are `tagger`, `extractor`, `reporter`, `fixer`, `scorer`, `provider`, `recipe` and `binary_extractor`; the reference gives each handler signature. The values a handler receives and returns, such as `Document`, `Tag` and `BinarySegment`, are frozen dataclasses generated from the protocol schema. Document hooks receive one `Document` at a time; the driver batches, echoes document ids, and turns `DocumentInvalid` into a per-document error. A binary extractor returns `Extracted`, `Empty` or `NoSource`, or raises `Declined`, `Encrypted`, `Malformed` or `Budget` for one document.

What the driver does for you:

- **Framing and lifecycle.** It reads and writes `Content-Length` frames under the negotiated limit, answers `initialize`, `shutdown` and `exit`, and builds the capability reply from the registered hooks. `maxInFlight` defaults to 1.
- **Threads.** The reader and the writer are native threads that never take the interpreter lock. A handler runs on a thread of its own, which takes the lock only to call the handler and convert its values. A handler that holds the lock in C code delays no cancel answer and no exit.
- **Cancellation.** A `$/cancelRequest` for a running request turns `ctx.cancelled` true and is answered `request-cancelled` at once. The driver keeps at most 64 cancelled handlers running. A cancel past that leaves the request pending, and the handler's result answers it. Cancellation is cooperative: call `ctx.raise_if_cancelled()` in long loops.
- **Host faults.** A host that keeps more than `maxInFlight` requests pending ends the plugin with exit status 1, as a framing error does (section 6.1).
- **Standard output.** `run()` points `print`, logging and descriptor 1 at standard error. Only frames reach the real standard output.
- **Offline mode.** When the host sets `offline`, the driver answers a provider request with `offline` (-32007) and skips the handler.
- **Output checks.** Before it sends a result, it checks spans, fixer edits, scores, recipe paths and the binary budgets. Output that breaks a rule fails its document with `internal-error`. The driver then writes `slopvac-plugin: output-invalid[<code>]` to standard error, with no document text. The code is the id of the host's message for that rule. The generated Rust reference of `slopvac_plugin::OutputRule` lists the codes.

Spans are UTF-8 byte offsets. `Document.span(start, end)` converts character offsets, and `Document.data` holds the bytes. It raises `ValueError` for offsets that [the position contract](https://github.com/slopvac/slopvac/blob/main/docs/contract/positions.md) calls invalid: outside the text, a start after the end, or between the CR and LF of one CRLF.

`Plugin(network=...)` must equal the `network` value in the plugin manifest. The hooks you register must be a subset of the hooks the manifest declares.

## Build from source

A checkout builds the native module with maturin and the Rust toolchain that `rust-toolchain.toml` pins. From the repository root, `uv sync --all-packages` installs the SDK in editable mode and rebuilds the module when the driver's sources change. The sdist holds the driver's crates, so `pip install` can build it where no wheel fits.

## Typed message models

`slopvac_plugin.models` holds a Pydantic model for each definition of the protocol schema, with the same name, such as `TagParams`, `TagResult` or `InitializeResult`. The handlers above do not need it. Install the extra to use it:

```sh
pip install "slopvac-plugin[models]"
```

```python
from slopvac_plugin.models import TagResult

reply = TagResult.model_validate({"results": []})
```

Without Pydantic, or with a release older than 2.5 or from 3.x, `import slopvac_plugin.models` raises an `ImportError` that names the extra. The models check the shape and the field constraints of each message. Integer, string and boolean fields are strict, as JSON types are, so `RequestId.model_validate("1")` fails instead of giving 1. They do not check the conditional rules of the schema, so the conformance suite validates against the JSON Schema itself.

`scripts/gen_sdk_models.py` reads `schemas/v3/plugin-protocol.schema.json` and generates the models from it with a pinned datamodel-code-generator. After a schema change, install the root `dev` extra, run the script and commit `src/slopvac_plugin/_models.py`, `_values.py` (the value dataclasses) and `schemas/` (the vendored copy of the schema files). CI runs `scripts/generated.py`, which fails when the committed files differ from a fresh run.

## Run the conformance suite

```sh
pip install "slopvac-plugin[conformance]"
slopvac-plugin-conformance --manifest slopvac-plugin.toml -- python plugin.py
```

`python -m slopvac_plugin.conformance` runs the same command. The suite starts the plugin command, drives cases P1 to P24 from section 12.2 of the contract over standard input and output, and prints a report. The plugin can use any language. The suite checks every message the plugin sends against `plugin-protocol.schema.json`.

| Option | Meaning |
|---|---|
| `--manifest FILE` | Plugin manifest (TOML) or declaration (JSON). Enables P19. |
| `--inputs FILE` | JSON with sample requests for each hook kind. |
| `--only P1,P13` | Run only these cases. |
| `--timeout`, `--exit-timeout` | Seconds to wait for a reply and for an exit. |
| `--cancel-grace` | Seconds a plugin may take to answer after a cancel. The default is 2, from section 6.3. |
| `--case-budget`, `--suite-budget` | Wall-clock seconds one case and the whole run may take, all waits included. The defaults are 120 and 900. A case that runs over fails. |
| `--env NAME` | Pass this environment variable to the plugin. Repeat for more names. |
| `--format json` | Machine-readable report. |

The suite treats the plugin as untrusted. It gets only `PATH` and `LANG` (and the variables Windows needs to start a process), plus the names you give with `--env`, so CI tokens and credentials stay out of it. The plugin runs in its own process group, and the suite ends the whole group when it closes the session. The suite also caps how much the plugin may print, ends a plugin that stops reading its input, and checks each reply against the 1 MiB limit before `initialize` and the negotiated `maxMessageBytes` after it.

A plugin that declares more than 1,024 hooks, or a feature list longer than 1,024 entries, fails P1. The protocol sets no count, so the suite picks this bound to keep its own work linear. The suite also fails a plugin that sends any call, because protocol v1 has no plugin-to-host calls, and it does so before it validates the call's params.

The case budget covers cleanup too:

- Each wait to close a session stops at the deadline. The suite kills the process group after the last wait.
- A case that ends past its deadline fails, even when its checks passed or it skipped.
- After the plugin exits, the first frame on its output fails P13 or P14 at once.
- On POSIX, a descendant that calls `setsid` leaves the process group, and the suite cannot kill it. When such a process keeps the plugin's output open, the case fails and the suite detaches the pipe. After one more write from that process, its writes fail with a broken pipe. A silent process stays alive: this gap is a known limit of the suite. On Windows, the job object ends every descendant.

Exit 0 means every applicable case passed. Exit 1 means a case failed. Exit 2 means the suite could not run, for example because the command does not start. A skipped case prints its reason and does not fail the run.

### Sample requests

The suite sends built-in documents, findings and recipe options. To test with your own, pass `--inputs`:

```json
{
  "tagger": {
    "documents": [{"id": "a", "text": "Some text.\n"}],
    "invalid_document": {"id": "bad", "text": "bad\u0000bytes"}
  },
  "provider": {}
}
```

- Keys under a hook kind replace the matching request params.
- `invalid_document` turns on P7. The suite sends it with a valid document and expects an error for it alone.
- For a binary extractor that declares `docx`, P7 needs no input: the suite sends the corrupt file of `binary-extractor-inputs.json` with a valid file.
- Under `binary-extractor`, `documents` replaces the P20 samples of the formats it covers. The other declared formats keep their built-in samples, and each document must get an outcome, not an error.
- Under `binary-extractor`, `oversized_document` replaces the P22 document that does not fit. `unsupported_document` replaces the P24 file with an embedded object, and it needs `unsupported_part`, the part name the extractor must list in `unsupported`. When one is given without the other, the suite exits 2 and names the missing key.
- A `provider` key lets the suite call the provider hook, which may reach a model. Without it, only P16 touches a provider, and only with offline mode on.

### What the cases cannot see

- P16 checks the `offline` error. It cannot observe whether the plugin opened a socket.
- P17 compares the working directory before and after `recipe/plan`. A plugin that writes elsewhere is not caught.
- P9 cancels a request right after it sends it. A fast plugin answers first, which the case allows.

## Example

[`examples/fence-tagger`](https://github.com/slopvac/slopvac/tree/main/packages/slopvac-plugin/examples/fence-tagger) is a tagger built on the SDK with a plugin manifest. Run the suite against it from that directory:

```sh
slopvac-plugin-conformance --manifest slopvac-plugin.toml --inputs conformance-inputs.json -- python plugin.py
```

The host sets `PATH` to `/usr/bin:/bin` and `LANG`, and adds the variables that the plugin's `env` entry in the run's root config grants. A plugin with `runtime = "python"` runs on a managed interpreter instead. The example's shebang is `#!/usr/bin/env python3`, so it resolves `python3` in those two directories, and that interpreter must be able to import `slopvac_plugin`. A Python that exists only in your virtual environment does not qualify. Install the SDK into the system Python, or change the shebang to an absolute interpreter path that has it, before you trust the plugin.

It passes P1 to P15 and P19. P16 to P18 and P20 to P24 skip because it declares no provider, recipe, fixer or binary extractor.
