# Slopvac 3.0 plugin protocol v1

Status: contract for 3.0. Plan: [slopvac-3.md](../design/slopvac-3.md). Decision: [0001-slopvac-3-architecture.md](../design/0001-slopvac-3-architecture.md), decisions 8 and 9. Policies: [policies.md](policies.md).

A code plugin is a separate program, and its manifest declares `kind = "code"` ([plugins.md](plugins.md), section 2). The host starts it as a subprocess and speaks JSON-RPC 2.0 to it over the plugin's standard input and output. This document fixes the wire format, the lifecycle, and the hooks. The schema is [`plugin-protocol.schema.json`](../../schemas/v3/plugin-protocol.schema.json). It holds the message shapes and their field descriptions. This document does not repeat them.

2.x has no plugin API. Its only subprocess is Vale, which `vale.py` starts with a timeout and which 3.0 removes. Every statement below is a 3.0 requirement.

"Must" binds the party named in the sentence. The host is the slopvac binary, and the plugin is the subprocess.

## 1. Constraints from the plan

- The host uses no async runtime. It runs one reader thread per plugin, joined to the work threads by `crossbeam-channel`, and enforces deadlines with `recv_deadline` or `select!`.
- The host starts a plugin only after its content hash is trusted: `slopvac plugins trust` records trust, and in CI the `SLOPVAC_TRUST` exception of policies.md section 1.6 applies. Nothing in this protocol records or implies trust. Nothing from a code plugin that `slopvac.toml` lists under `[[plugins]]` without trust loads: neither its process nor its data files. A command that would call one of its hooks or read one of its data files exits 2. It reports the refusal with its code, such as `plugin-untrusted`, or `plugin-hash-mismatch` for an installed tree that does not match its hash at spawn (section 10). A command that uses neither, such as `lint` for a plugin with only a provider hook and no data files, reports nothing about it, and its exit code does not change.
- A plugin that may open connections declares it in its trusted manifest (section 4.3). The host spawns it only when offline mode is off, and policies.md sections 1.5 and 1.6 apply.
- The unknown-field rule of policies.md section 3.3 applies in both directions (section 9).

## 2. Transport

### 2.1 Framing

The framing is the one the Language Server Protocol uses. Each message is a header block, an empty line, and a body:

```text
Content-Length: 33\r\n
\r\n
{"jsonrpc":"2.0","method":"exit"}
```

- The body is one JSON value in UTF-8 without a byte order mark. `Content-Length` counts the body bytes.
- `Content-Length` is required. It is a decimal number with no sign and no leading zeros, except for the single digit 0. A reader parses it with checked arithmetic into an unsigned 64-bit value and then into the platform size type. A value that overflows either conversion, or that exceeds the limit, is a framing error.
- A second `Content-Length` header, even with the same value, is a framing error.
- A sender may add a `Content-Type` header. A reader accepts and ignores every header other than `Content-Length`. A header line has at most 1024 bytes, and a header block has at most 8 lines.
- Header names compare without regard to case. Lines end in `\r\n`. A bare `\n` is a framing error.
- A header line with no colon is a framing error.
- The body is a JSON object. A plugin that receives a top-level array (JSON-RPC batch) from the host answers it with `invalid-request` and a null id. A host that receives any body that is not an object, an array included, treats it as a framing error. Batching happens inside the params of a hook (section 5.3).
- The plugin writes nothing but frames to standard output. Any other byte there is a framing error. Logs go to standard error (section 7).
- A stream that ends between frames is end of input. A stream that ends after the first byte of a frame and before its last body byte is a framing error, whether or not the process has exited.

A framing error is fatal. The host kills the plugin, fails all pending requests with `plugin-protocol-violation`, and does not reuse the plugin during the run. A plugin that detects a framing error from the host exits with status 1.

### 2.2 Message size and depth

| Limit | Default | Rule |
|---|---|---|
| `maxMessageBytes` | 16 MiB (16777216) | Body size. The floor is 64 KiB (65536). The host proposes it in `initialize`; the plugin may lower it in its reply, not raise it. The lower value binds both directions. |
| `maxBatchDocuments` | 64 | Documents in one request. The host splits larger batches. |
| JSON nesting depth | 64 | A reader rejects deeper values as a framing error. |
| Header line | 1024 bytes | Section 2.1. |

A sender must not send a body over the limit. A reader checks `Content-Length` before it allocates a buffer, and treats a value over the limit as a framing error. It stops there and does not read the body. The host splits a batch by byte size as well as by document count. One document whose own message would exceed the limit gets the error `message-too-large` for that document, and the host does not send it.

A duplicate key in an object is a framing error in v1, because readers disagree about which value wins.

Numbers follow checked rules in v1. A field the schema types as an integer must parse as an integer: `1.0` and `1e2` are invalid. An integer outside ±(2^53-1), the range that JSON readers in all languages keep exact, is invalid. Signed values are valid where the schema allows them, such as the negative JSON-RPC error `code`. Fields for sizes, counts, spans and finding indices also require 0 or more, and request ids require 1 or more. One out-of-range field therefore invalidates only that message or, for a per-document `error`, only that entry.

A reader converts to its internal type with checked arithmetic, and a failed conversion makes the message invalid. All size and span arithmetic in the host is checked. Overflow is a `plugin-output-invalid` or a framing error, never a wrap.

A fractional or exponent number that no finite 64-bit float holds, such as `1e999`, is valid JSON. It invalidates the one entry that holds it, such as a score, and not the message. It fits no field the reader uses: where the reader expects a number, a string or an object, the entry is invalid. In a field the reader ignores (section 9), such as an unknown key or an `x-` key, it is ignored like any other value.

The same digits inside a JSON string are text. A number that breaks the JSON grammar, such as `01e999`, makes the message invalid.

Before `initialize` completes, no negotiated limit exists. Until then the host applies a 1 MiB body limit and the 10 s `initialize` deadline to everything the plugin sends. The host's own `initialize` request must fit in the same limit. The negotiated limits take effect with the reply, and the host applies them to later messages only.

## 3. Lifecycle

```text
host                                plugin
 |-- spawn ---------------------------->|
 |-- initialize (request) ------------->|
 |<-- initialize (result) --------------|
 |-- initialized (notification) ------->|
 |-- hook requests ... <--> responses ->|
 |-- shutdown (request) --------------->|
 |<-- shutdown (null) ------------------|
 |-- exit (notification) -------------->|
 |                                      | exit status 0
```

1. **Spawn.** The host checks the trusted manifest declaration against the run (section 4.3), then starts the plugin from the verified, trusted copy (section 11.1). It passes the arguments from the plugin manifest and an environment built from an allowlist. It pipes all three standard streams.
2. **Initialize.** The first message from the host must be the `initialize` request. A plugin that gets another request first answers `not-initialized` (-32003). The reply fixes the protocol version, the hooks, the features and the limits. Section 4 describes the negotiation.
3. **Initialized.** The host then sends the `initialized` notification. A plugin must not expect hook requests before it, and must not send a request of its own. The v1 protocol has no plugin-to-host requests.
4. **Work.** The host sends hook requests (section 5).
5. **Shutdown.** The host sends `shutdown`. The plugin finishes or abandons pending work, answers `null`, and answers every later request except `exit` with `invalid-request`. The host then sends `exit`. The plugin exits with status 0 after `shutdown` and `exit`, and with status 1 after `exit` alone.
6. **End of input.** Closing the plugin's standard input has the effect of `exit`. A plugin that sees end of input exits at once.
7. **Kill.** The host kills a plugin that has not exited 2 seconds after `exit`. The kill targets the plugin's process group and the descendants that a walk of the process tree finds, deepest first, then the group and its leader. A descendant that left the group can survive: on macOS and on a Unix without pidfds it is only reported, or not found at all (threat-model.md, section 8, residual risk R2). Native Windows is out of scope for 3.0.

A plugin that exits or crashes mid-run fails all its pending requests with `plugin-exited`. The host reports the exit status and the tail of standard error (section 7). It does not restart the plugin in the same run. The affected operation is incomplete, and the run exits 2.

The host sends `shutdown` and `exit` when the run ends, including after an error. A `lint` run whose inputs take more than one config sends them to the plugins of each config when that config's inputs are done, before the plugins of the next config start (config.md, section 1.3.5). The host uses a drop guard and a signal handler so that a Ctrl-C runs the same kill on each plugin's process group and descendants. A host that is killed outright, such as by `SIGKILL`, runs neither. The plugin then sees end of input (step 6) and must exit, but nothing forces it to. A descendant that escaped the group can outlive the host in any case, as residual risk R2 states.

## 4. Capability negotiation

### 4.1 Versions

`InitializeParams` carries `protocolVersion`, the highest version the host speaks, and `minProtocolVersion`, the lowest. A missing minimum means 1. This pair of fields follows policies.md section 3.4 and adds the lower bound that makes a range.

The plugin picks the highest version both sides support and returns it as `protocolVersion` in `InitializeResult`. The host checks that the value lies in its own range. When the ranges do not overlap, the plugin answers `protocol-version-unsupported` (-32001) with its own range in `data.supported`. The host then does not load the plugin and prints both ranges.

A version is a major version in the sense of policies.md section 3.6. A change within version 1 is additive. Version 1 is the only version in 3.0.

### 4.2 Hooks and features (negotiated)

- The host lists in `capabilities.hooks` the hook kinds it can call. The plugin lists in its reply each hook it implements as a kind and an id. The host calls only declared hooks, and only with a kind in its own list. A hook kind that the host does not know is ignored.
- A hook id is local to the plugin and to its kind. The host qualifies it as `<plugin>:<kind>/<id>` in diagnostics.
- A feature is an optional capability with a name. The host lists the features it offers. The plugin splits the features it wants into `required` and `optional`.
- A required feature that the host lacks stops the load. The host reports `required-feature-missing` (-32002) with the feature name. A missing optional feature is skipped without notice. The plugin finds out from the host's list in `initialize`.
- The registry of v1 holds one feature, `document-path`. With it granted, each `Document` carries a `path` (section 8). Without it the plugin sees no path.
- A name with the prefix `x-` is a private extension. Two parties may agree on one. Everyone else ignores it. A name that is neither registered nor prefixed is ignored as unknown, and as a required feature it stops the load.
- `requiresNetwork` in the reply repeats the manifest declaration (section 4.3). The host checks it against the manifest and grants from the manifest declaration alone. A plugin that declares no network and connects anyway breaks the contract. The host cannot detect that in 3.0 (section 11.2).

### 4.3 Pre-spawn declaration

Anything that decides whether the host may start the plugin comes from the plugin manifest, never from the `initialize` reply. The reply arrives after the process runs, so a decision based on it would come too late.

- The manifest embeds a [`PluginDeclaration`](../../schemas/v3/plugin-protocol.schema.json#/$defs/PluginDeclaration). It states `network`, every hook the plugin may offer, and the features it may require or request. The plugin manifest schema (`plugin-manifest`) references this def. The host reads the declaration from the same bytes that it hashes.
- The manifest is part of the content hash that `slopvac plugins trust` records. A change to the declaration changes the hash and revokes trust.
- Before spawn the host checks: trust for the hash, `network` against offline mode (`--offline`, `SLOPVAC_OFFLINE`, `[network] offline`, and the `offline` state at the call site), and the declared hook kinds against the hooks the command needs. A plugin with `network: true` does not spawn in offline mode. The host prints `offline: <plugin> needs the network` and exits 2 when the user asked for the operation.
- The host also decides from the declaration which features it can grant. It does not spawn a plugin whose declared required feature it lacks.
- After spawn the host compares the reply with the declaration. The reply is valid only when `requiresNetwork` equals `network` and every hook of a known kind in the reply appears in the manifest, whether or not the host calls that kind in this run. The host takes the required features of the reply one at a time, in reply order, and checks the host first and the manifest second for each: a required feature that the host lacks is `required-feature-missing`, even when the manifest does not list it, unless an earlier feature of the reply already failed the manifest check. The reply is also valid only when each required feature appears in the manifest's required list and each optional feature appears in the manifest's optional list. A feature the manifest lists as optional may not become required in the reply. A mismatch is `plugin-declaration-mismatch`. The host kills the plugin and does not reuse it.
- A plugin may offer fewer hooks than it declared. Each hook of a known kind that it offers must match a declared hook: the same kind and id and, for a binary extractor, formats that are among the declared formats. The host ignores a hook of an unknown kind.
- A `tagger` hook lists `tags`, an `extractor` hook lists `suffixes` and a `recipe` hook lists `harnesses` in the manifest, each with at least one value. No two recipe hooks of one plugin list the same harness. A reply that lists a value outside the manifest's list for that hook is `plugin-declaration-mismatch`. A hook that the host routes and the reply omits fails each route to it with `plugin-hook-missing`.

## 5. Hooks

### 5.1 Methods

Each hook kind has one method. The host sends it as a request. The schema holds the parameter and result shapes under the `$defs` below.

<!-- method-table:hooks begin -->
| Kind | Method | Params | Result | Purpose |
|---|---|---|---|---|
| tagger | `tagger/tag` | [`TagParams`](../../schemas/v3/plugin-protocol.schema.json#/$defs/TagParams) | [`TagResult`](../../schemas/v3/plugin-protocol.schema.json#/$defs/TagResult) | Context tags with a span, a confidence and evidence. |
| extractor | `extractor/extract` | [`ExtractParams`](../../schemas/v3/plugin-protocol.schema.json#/$defs/ExtractParams) | [`ExtractResult`](../../schemas/v3/plugin-protocol.schema.json#/$defs/ExtractResult) | Split a format such as AsciiDoc into prose segments. |
| reporter | `reporter/render` | [`RenderParams`](../../schemas/v3/plugin-protocol.schema.json#/$defs/RenderParams) | [`RenderResult`](../../schemas/v3/plugin-protocol.schema.json#/$defs/RenderResult) | Render one lint report as text. |
| fixer | `fixer/fix` | [`FixParams`](../../schemas/v3/plugin-protocol.schema.json#/$defs/FixParams) | [`FixResult`](../../schemas/v3/plugin-protocol.schema.json#/$defs/FixResult) | Propose edits for findings. |
| scorer | `scorer/score` | [`ScoreParams`](../../schemas/v3/plugin-protocol.schema.json#/$defs/ScoreParams) | [`ScoreResult`](../../schemas/v3/plugin-protocol.schema.json#/$defs/ScoreResult) | Compute a score per document. |
| provider | `provider/complete` | [`CompleteParams`](../../schemas/v3/plugin-protocol.schema.json#/$defs/CompleteParams) | [`CompleteResult`](../../schemas/v3/plugin-protocol.schema.json#/$defs/CompleteResult) | Ask a model for a review. |
| recipe | `recipe/plan` | [`RecipeParams`](../../schemas/v3/plugin-protocol.schema.json#/$defs/RecipeParams) | [`RecipeResult`](../../schemas/v3/plugin-protocol.schema.json#/$defs/RecipeResult) | Plan the files that set up an agent harness. |
| binary-extractor | `binary-extractor/extract` | [`BinaryExtractParams`](../../schemas/v3/plugin-protocol.schema.json#/$defs/BinaryExtractParams) | [`BinaryExtractResult`](../../schemas/v3/plugin-protocol.schema.json#/$defs/BinaryExtractResult) | Read prose out of a binary file such as a docx file or a draw.io PNG (section 5.5). |
<!-- method-table:hooks end -->

The lifecycle methods are `initialize`, `initialized`, `shutdown`, `exit` and `$/cancelRequest`. A method with the prefix `$/` is optional protocol traffic. A reader drops an unknown `$/` notification and answers an unknown `$/` request with `method-not-found`. Any other unknown notification is dropped, and an unknown request gets `method-not-found` (-32601).

### 5.2 Semantics that every hook shares

- **Hooks are pure.** A hook reads the request and returns a result. It may keep a cache, but its result for a request must not depend on earlier requests. The host may retry or reorder requests, or skip them on a cache hit.
- **Taggers, extractors, binary extractors, fixers and scorers are deterministic.** The same request gets the same result. Run-to-run differences would break the golden suite and the cache. A provider is the one exception.
- **A provider is the only hook that may use the network.** Slopvac core calls a provider only from `slopvac review`, and `lint` leaves all providers idle. The call needs a plugin that the user trusted and named under `[review] provider`. The host sends the text the review type needs and no more (policies.md section 1.5). The `model` in each result entry is the name the provider reports. The host compares it with the author model and the requested reviewer model, and adds the notices in policies.md section 1.5.
- **A fixer works inside host-authorized envelopes.** The request holds only the findings the user selected. Each edit names one of them by index in `finding` and must lie inside that finding's span, endpoints included. A zero-width edit at the start or end of the span counts as inside. The host rejects every edit of a document when one edit names a missing finding, lies outside its finding span, or overlaps another edit. It reports that document as failed with `plugin-output-invalid`. v1 has no approval path for wider edits, so a fixer that needs a wider range reports the finding unfixed. The host applies accepted edits atomically per file (section 11.2). The host requests fixer edits against the text that it read and linted for the write, and commits them with that text as the expected original. A plugin fix passes the same checks as a built-in fix. It is skipped whole when an edit touches a protected region or overlaps an accepted edit. Under `--diff-base` or `--diff-working-tree`, it is also skipped when an edit touches a line that did not change. Two insertions at one offset overlap. The host accepts at most 1,000 edits and 1 MiB of inserted text per result and per document across all fixers. A result that would pass a limit across fixers is dropped whole with the `fix-plugin-budget` notice. A file read through an extractor gets no fixer request.
- **A recipe returns a plan, and the host applies it.** The host checks each path, shows the plan, and applies it only when the command allows writes (section 8.2).
- **A reporter returns text.** It does not write files. The host writes `output` unchanged only to the file that `--out` names. Before it writes `output` to standard output, it escapes every control character other than newline and tab as `\u{..}`, each backslash as `\\`, each `::` at a line start and each `##[`. The host writes the same bytes whatever the result's `media_type`.

### 5.3 Batching

Every hook that works on documents takes a `documents` array. The host sends all the documents of one request in one message, up to `maxBatchDocuments` and `maxMessageBytes`. A result holds exactly one entry per document, and each entry echoes the document `id`. Order does not matter, because the host matches by id. A missing or extra entry, or a duplicate id, makes the whole result invalid (`plugin-output-invalid`).

A provider result follows the same rule with the item id. The `item` of each entry must match exactly one requested item. A missing, extra, or duplicate item makes the whole result invalid, and the host does not guess a match by position or text. An entry without `error` must carry `text` and `model`. The `review` command reports a refused provider result as `review-provider-reply-invalid`. That code is the one exception to the generic `plugin-output-invalid`.

A document entry may carry `error`. That error fails the one document, and the run exits 2 for it. Other documents in the batch stand. A request-level error fails the whole batch.

Each request names one hook id, so a batch holds documents for a single hook.

### 5.4 Positions

The rules below cover hooks that receive a UTF-8 `PluginDocument`. Spans from a binary extractor follow section 5.5.3 instead.

Spans use the [`WireSpan`](../../schemas/v3/plugin-protocol.schema.json#/$defs/WireSpan) def in `plugin-protocol.schema.json`. Like all protocol messages (section 9), a `WireSpan` is open: the host ignores a key other than `start` and `end`. The closed `Span` def in `common.schema.json` stays the span of the lint report. Spans are half-open byte ranges into the UTF-8 `text` of the document in the same request. A span must lie inside the text and on character boundaries. The host drops a span that does not. It counts that as `plugin-output-invalid`, which makes the run incomplete. Semantics for line and column conversion are in the position rules in [positions.md](positions.md). A plugin reports spans in bytes.

The segments of one document must be in source order and must not overlap. A segment may start where the one before it ends. A list that breaks this rule is `plugin-output-invalid` for that document.

A segment from an extractor keeps the span of the source it came from. When the converted `text` differs from the source, a finding inside it maps to the whole segment span. Finer mapping is outside v1.

### 5.5 Binary extraction

The `binary-extractor` kind reads a file that is not UTF-8 text and returns its prose as segments. This contract covers binary extraction. Sections 5.5.1 to 5.5.5 hold for each binary extractor, wherever it runs. First-party extractors run inside the host through a native adapter, and plugins run through the wire adapter. Both adapters pass extractor output through one shared validator. The shared validator reports a failure as `extract-output-invalid` for the output of a first-party (built-in) extractor only. Output from a third-party plugin keeps `plugin-output-invalid`. Both are host-only codes in section 10 with no numeric code, and the two never share a meaning. Below, `plugin-output-invalid` stands for both. Section 5.5.6 applies to the wire only. The conformance suite also runs the first-party extractors through the wire adapter.

#### 5.5.1 Formats and eligibility

A format is an id from a closed list. The 3.0 list holds these ids:

- Office Open XML: `docx`, `docm`, `dotx`, `dotm`, `pptx`, `pptm`, `ppsx`, `ppsm`, `potx`, `potm`, `xlsx`, `xlsm`, `xltx` and `xltm`. Macro, slide-show and template variants are read as documents, and the extractor never runs a macro. The main content type in `[Content_Types].xml` tells the variants apart.
- OpenDocument: `odt`, `odp` and `ods`.
- PNG with an embedded diagram source: `drawio-png`, `excalidraw-png` and `plantuml-png`.

Plugin-defined formats are not part of 3.0. A hook may declare only ids from this list. The host validates the manifest before spawn and refuses a manifest that declares any other id, because the host's list is the authority. The list is extensible (section 9), so a later release may add ids without a new protocol version.

The host sends a file to a binary extractor only under these rules:

- A `binary-extractor` hook lists the formats it reads in `HookDecl.formats`, both in the manifest and in the `initialize` reply. The list is required for this kind. A reply that lists a format the manifest does not list for the same hook is `plugin-declaration-mismatch` (section 4.3).
- The host decides the format from the bytes first. A PNG signature means a PNG format. A ZIP local file header with a `[Content_Types].xml` entry means Office Open XML, and a stored `mimetype` entry means OpenDocument. The file name then picks the variant. The [Format ids](#format-ids) subsection below maps names to ids and holds the detection rules. Discovery itself belongs to the discovery contract.
- An encrypted Office Open XML package is an OLE compound file, not a ZIP. When a file with an Office Open XML name starts with the compound file signature `D0 CF 11 E0 A1 B1 1A E1`, the host sends it to no extractor and reports `binary-encrypted` (section 5.5.4).
- When the signature and the name disagree in any other way, the host sends the file to no extractor. It reports `binary-format-mismatch`, and the run exits 2.
- Discovery selects only files of the listed formats, so it skips EPUB, PDF and every other format slopvac does not read. When the user names such a file explicitly, or names a file of a listed format that no enabled extractor reads, the host sends it to no extractor. It reports `input-unsupported`, `data.format` names the detected format, such as `epub`, `pdf` or a listed id, and the run exits 2. Routing and discovery stay with the CLI.
- The host sends a format only to a hook that declared it, and sends each document to one binary extractor only.
- A plugin or other reader that receives a format id it does not know treats the document as unsupported. It declines that document with the per-document error -32008 `binary-input-declined` and `data.reason` `unknown-format`, answers the other documents, and does not fail the request. The host adds `binary-input-declined` to that document's `unchecked`, and the run exits 2. The vectors in [`binary-unknown-format.json`](../../schemas/v3/conformance/plugin-protocol/binary-unknown-format.json) show the rule.
- No hook wins a format by default, because load order and plugin order carry no intent. When two or more enabled hooks list a format, built-in extractors included, a mapping in the user's config picks one, such as `[formats] pptx = "<plugin>:<hook>"`, or `core:<hook>` for a built-in extractor (config.md, section 1.3.3). Without a mapping, the host sends files of that format to no extractor. It reports `binary-format-ambiguous`, names every hook that claims the format and the config key that resolves it, and the run exits 2.
- Standard input is never a binary document in 3.0.

##### Format ids

The host maps a file name to a candidate format by its suffix. A suffix matches ASCII case-insensitively at the end of the name, and the longest suffix wins, so `.drawio.png` wins over `.png`. The bytes must then agree with the candidate.

| Suffix | Format id | The bytes must hold |
|---|---|---|
| `.docx`, `.docm`, `.dotx`, `.dotm`, `.pptx`, `.pptm`, `.ppsx`, `.ppsm`, `.potx`, `.potm`, `.xlsx`, `.xlsm`, `.xltx`, `.xltm` | The suffix without its dot. | A ZIP package with `[Content_Types].xml`, no stored `mimetype`, and the main content type of the variant (below). |
| `.odt`, `.ott` | `odt` | A ZIP package with a stored `mimetype` of `application/vnd.oasis.opendocument.text` or `application/vnd.oasis.opendocument.text-template`. |
| `.odp`, `.otp` | `odp` | A ZIP package with a stored `mimetype` of `application/vnd.oasis.opendocument.presentation` or `application/vnd.oasis.opendocument.presentation-template`. |
| `.ods`, `.ots` | `ods` | A ZIP package with a stored `mimetype` of `application/vnd.oasis.opendocument.spreadsheet` or `application/vnd.oasis.opendocument.spreadsheet-template`. |
| `.drawio.png` | `drawio-png` | A PNG signature. |
| `.excalidraw.png` | `excalidraw-png` | A PNG signature. |
| `.png` | Decided by a text-chunk keyword. | A PNG signature. |
| `.epub` | None. `data.format` is `epub`. | A ZIP package with a stored `mimetype` of `application/epub+zip`, or with neither marker. A stored EPUB `mimetype` gives `epub` under every suffix in this table, also when the package holds `[Content_Types].xml`. |
| `.pdf` | None. `data.format` is `pdf`. | The header `%PDF-`. |

A name with no suffix in the table is not a binary input, and the text pipeline decides what to do with it. The OpenDocument template suffixes and `-template` mimetypes map to the id of the document form, because the extractor reads both the same way.

Detection follows these rules:

- Office Open XML: the main content type in `[Content_Types].xml` must be the one for the variant that the name gives, compared ASCII case-insensitively. The type strings are those of ECMA-376 Part 1 and, for the macro-enabled variants, of the Office macro-enabled file format (MS-OFFMACRO). Any other main content type is `binary-format-mismatch`. Only a main content type that the host read selects a format. When `[Content_Types].xml` names no main content type, or the host did not read it because an entry is encrypted, the result is `binary-format-mismatch`. When the hardened reader refuses the package (a broken directory, a duplicate or overlapping entry, a local/central mismatch, an unparsable `[Content_Types].xml` or a spent budget) under an Office Open XML or OpenDocument name, the result is `extract-malformed`, or `extract-budget` for a spent limit. Under a PDF, PNG or EPUB name the same package stays `binary-format-mismatch`.

  | Id | Main content type |
  |---|---|
  | `docx` | `application/vnd.openxmlformats-officedocument.wordprocessingml.document.main+xml` |
  | `docm` | `application/vnd.ms-word.document.macroEnabled.main+xml` |
  | `dotx` | `application/vnd.openxmlformats-officedocument.wordprocessingml.template.main+xml` |
  | `dotm` | `application/vnd.ms-word.template.macroEnabledTemplate.main+xml` |
  | `pptx` | `application/vnd.openxmlformats-officedocument.presentationml.presentation.main+xml` |
  | `pptm` | `application/vnd.ms-powerpoint.presentation.macroEnabled.main+xml` |
  | `ppsx` | `application/vnd.openxmlformats-officedocument.presentationml.slideshow.main+xml` |
  | `ppsm` | `application/vnd.ms-powerpoint.slideshow.macroEnabled.main+xml` |
  | `potx` | `application/vnd.openxmlformats-officedocument.presentationml.template.main+xml` |
  | `potm` | `application/vnd.ms-powerpoint.template.macroEnabled.main+xml` |
  | `xlsx` | `application/vnd.openxmlformats-officedocument.spreadsheetml.sheet.main+xml` |
  | `xlsm` | `application/vnd.ms-excel.sheet.macroEnabled.main+xml` |
  | `xltx` | `application/vnd.openxmlformats-officedocument.spreadsheetml.template.main+xml` |
  | `xltm` | `application/vnd.ms-excel.template.macroEnabled.main+xml` |

- OpenDocument: the stored `mimetype` decides. It must name the format that the name gives, compared exactly. Any other value is `binary-format-mismatch`, except the EPUB `mimetype` of the next rule.
- The bytes decide for EPUB. A ZIP package with a stored `mimetype` of `application/epub+zip` is `input-unsupported` with `data.format` `epub` under every name in the table, Office Open XML and OpenDocument names included, and the run exits 2. The stored EPUB `mimetype` wins over `[Content_Types].xml` and over the name, so a package that holds both markers is `input-unsupported`, not `binary-format-mismatch`. A name with no suffix in the table is not a binary input, even when its bytes are EPUB.
- An Office Open XML or OpenDocument name on a ZIP package with neither marker, or with the marker of the other family, is `binary-format-mismatch`, except the stored EPUB `mimetype` of the rule above.
- An `.epub` name on a ZIP package with neither marker, or a `.pdf` name on bytes with the header `%PDF-`, is `input-unsupported` with the `data.format` shown, and the run exits 2. Any other bytes under these names are `binary-format-mismatch`, except the stored EPUB `mimetype`, which gives `epub`.
- A `.drawio.png` or `.excalidraw.png` name needs only the PNG signature. The name promises a source, so when the extractor finds none, the `no-source` outcome adds `binary-no-source` to the document's `unchecked`, and the run exits 2 (section 5.5.4).
- A plain `.png` is a binary input only when the user names it, because only its bytes say whether it holds a source. The suffix decides first, so this rule applies only when no longer suffix matched. The host then reads the PNG text chunks in order, and the first known keyword selects the format: `mxfile` gives `drawio-png`, `application/vnd.excalidraw+json` gives `excalidraw-png` and `plantuml` gives `plantuml-png`. A PNG with no known keyword gets the `info` notice `binary-no-source`, and the run exits 0. A malformed PNG, or a budget that runs out while the host reads the chunks, leaves the document incomplete with the `malformed` or `budget` outcome of section 5.5.4, and the run exits 2.
- Detection reads only the stored `mimetype` entry and `[Content_Types].xml` of a ZIP package, and only the text-chunk keywords of a PNG. It reads no other entry or chunk.

#### 5.5.2 Request

A [`BinaryDocument`](../../schemas/v3/plugin-protocol.schema.json#/$defs/BinaryDocument) carries the whole file inline. `bytes` holds standard base64 (RFC 4648 section 4) with padding and no line breaks, and `byte_length` holds the decoded length. Inline bytes keep the protocol free of a shared file system, and they close the race between a check of the file and its use. A plugin answers `invalid-params` for the whole request when `bytes` does not decode, or decodes to a length other than `byte_length`. `path` follows the `document-path` rule of section 8.1.

The plugin gets every byte of the file (section 11.2). Those bytes include images, revision history, comments, embedded objects and metadata.

#### 5.5.3 Segments

A [`BinarySegment`](../../schemas/v3/plugin-protocol.schema.json#/$defs/BinarySegment) has six required fields and one optional field, `kind`:

| Field | Meaning |
|---|---|
| `part` | The container member that holds the text. For a ZIP container, it is the entry name as stored, such as `word/document.xml`. For a PNG, it names the chunk, such as `tEXt:mxfile`. |
| `locator` | The place of the text inside the part, such as `w:p[@w14:paraId=3F2A0B1C]`, `Sheet1!B4` or `drawio/Page-1/label[node-7]`. The format's extractor fixes the grammar. |
| `span` | Physical provenance: a byte range into the decoded file. |
| `text` | The extracted prose in UTF-8, at least one character long. Rules match this text. |
| `context` | A context tag, as for `extractor`. |
| `role` | The structural role, such as `body` or `comment`. It is a slug of at most 64 characters. |
| `kind` | Optional. What the locator names: `resource` for a container part, or `element` for an XML element. The set is closed. |

The host copies a segment's `kind` into the `origin.kind` of each finding in that segment, and the SARIF report writes it as the kind of the logical location ([positions](positions.md#binary-hosts)). Any other value, `null` included, is `plugin-output-invalid`. A segment that yields no finding never becomes an origin: the host still validates its `kind`, and the kind then has no effect.

The optional `media_type` of a BinaryDocument and of a BinaryUnsupported entry is at most 1024 characters, the bound that `part` uses. A longer value fails schema validation.

The span is a [`BinarySpan`](../../schemas/v3/plugin-protocol.schema.json#/$defs/BinarySpan). The schema defines it locally because the common `Span` does not fit:

- The common `Span` is closed and requires character boundaries. A binary span indexes raw bytes, so it has no boundary rule, and it is an open object like all protocol messages (section 9).
- `start` is at most `end`, and `end` is at most `byte_length`. The host checks both bounds, and a breach is `plugin-output-invalid`.
- The span is the smallest range the extractor can name that holds the source. For a stored entry, that is the bytes of the text. For a deflated entry or a compressed chunk, it is the whole compressed data. Two or more segments may share one span, and spans may overlap.
- The span is provenance only. Matching, contexts, exclusions, fingerprints and rendered positions use byte offsets into `text`. A finding shows the locator and a line and column inside the segment, never a position in the container. Positions follow the positions contract, and the finding's `origin` follows the lint-report contract.

Identity and order follow these rules:

- The locator alone identifies a segment. It is unique within one document result, across all parts, because the report's `origin.locator` carries the locator without the part. A duplicate is `plugin-output-invalid`. When a format's ids repeat across parts, the extractor folds the part into the locator, such as `word/document.xml#w:p[@w14:paraId=3F2A0B1C]`.
- The host numbers the segments of a document with the ids `s1` to `sN` in reading order, where N is the number of segments. The report's `origin.segment` carries the id. The same bytes give the same ids.
- `part` and `locator` each hold 1 to 1024 characters (section 5.5.5). Neither may hold a control character (U+0000 to U+001F, U+007F to U+009F) or a bidirectional control (U+061C, U+200E, U+200F, U+202A to U+202E, U+2066 to U+2069). The host still escapes both before it shows them.
- A locator comes only from the structure of the file: ids stored in it, cell references and ordinal positions. A counter across documents, a clock or a random value is not an input, so the same bytes give the same locators.
- Segments arrive in the reading order of the format, which the format's extractor defines. The host keeps that order. The same bytes give the same order.

The 3.0 roles are `body`, `heading`, `list-item`, `table-cell`, `caption`, `text-box`, `header`, `footer`, `footnote`, `endnote`, `comment`, `notes`, `cell` and `label`. The set is extensible (section 9), and a reader keeps a role it does not know. In 3.0 no rule depends on the role. It labels where a finding comes from.

#### 5.5.4 Outcomes

Each document ends in exactly one outcome. The last column gives what the host adds to the lint report: a notice in the root `notices`, or an entry in the document's `unchecked`. A run whose documents add nothing to `unchecked` exits 0, or 1 when a finding fails a gate.

| Outcome | Meaning | Wire form | Report and exit |
|---|---|---|---|
| `extracted` | The file holds prose. | `outcome` `extracted` with one or more segments. | Complete. |
| `empty` | A valid file of the format with no prose, such as a docx file with no text. | `outcome` `empty`, no segments. | Complete with no findings. |
| `no-source` | A valid container with no embedded source for the format, such as a PNG without a draw.io chunk. | `outcome` `no-source`, no segments. | The host decides from the name. `.drawio.png` and `.excalidraw.png` promise a source, so the host adds `binary-no-source` to `unchecked`, and the run exits 2. Every other name, such as an explicitly included plain `.png`, promises none: the host adds an `info` notice `binary-no-source`, and the run exits 0. |
| `declined` | The extractor reads none of the document. `data.reason` says why: `unknown-format` for a format id it does not know (section 5.5.1), or `variant-unsupported` for a listed format in a variant it does not handle, such as a Strict Open XML document. | Error -32008 `binary-input-declined` with `data.reason`. | `binary-input-declined` in `unchecked`. The run exits 2. |
| `encrypted` | The container is encrypted or protected by a password. | Error -32011 `binary-encrypted`. | `binary-encrypted` in `unchecked`. The run exits 2. |
| `malformed` | Bytes that break the format: a bad CRC, a broken ZIP directory, XML that does not parse, or an embedded payload that does not decode. | Error -32009 `extract-malformed`. | `extract-malformed` in `unchecked`. The run exits 2. |
| `budget` | The extractor hit a limit of section 5.5.5 or of its own. | Error -32010 `extract-budget`. | `extract-budget` in `unchecked`. The run exits 2. |

- An SVG file is UTF-8 text, so it never reaches a binary extractor. `lint` reads no SVG file. A plain `.svg` or a `.drawio.svg` that the user names gets no document, like a named `.drawio` file. The host adds one root `warning` notice `input-unsupported` at its path, with no `data.format`. The run exits 2. A directory walk passes over both. The draw.io reader of the `slopvac-diagrams` library reads `.drawio.svg` source, but no `lint` input reaches it.
- Content that the extractor skips inside a document it reads is not an outcome. An embedded object or a part type it does not handle goes in the result's `unsupported` list ([`BinaryUnsupported`](../../schemas/v3/plugin-protocol.schema.json#/$defs/BinaryUnsupported)), next to `extracted` or `empty`. The host adds one `info` notice `extract-unsupported` for each entry to the root `notices`, names the part, and never adds it to `unchecked`. The run exits 0, or 1 when a finding fails a gate. `extract-unsupported` always means a skipped part. It is never a per-document error, and the schema rejects it as one.
- An encrypted container gets the dedicated code `binary-encrypted`, rather than `extract-malformed` with a detail field. The file is valid, so "malformed" would tell the user to repair a file that is not broken. The remedy is to remove the protection or exclude the file. Consumers branch on the code, never on other data (lint-report.md, section Read a report), so the distinction belongs in the code.
- `binary-encrypted` keeps the wire number -32011 because a plugin can raise it. The host detects an encrypted Office Open XML package from its signature (section 5.5.1). An encrypted OpenDocument package is an ordinary ZIP. Its `META-INF/manifest.xml` marks the encrypted entries, and only the extractor reads that file.
- A plugin declines a whole document with the per-document error -32008, not with an outcome value. An outcome means that the extractor read the document. A per-document error already means what the host needs (section 5.3): that document fails, the other documents stand, and the run exits 2. The reasons form the closed [`BinaryDeclineReason`](../../schemas/v3/plugin-protocol.schema.json#/$defs/BinaryDeclineReason) enum. A reason outside it is a protocol violation, and the host reports `plugin-output-invalid`. The host writes its own description for each reason and never shows the plugin's string. A new reason is a contract change.

  | `data.reason` | Host description in the report |
  |---|---|
  | `unknown-format` | The extractor does not read this format. |
  | `variant-unsupported` | The extractor reads this format, but not this variant of it. |

- Extraction of a failed document is all or nothing. It returns no segments, and v1 has no partial result.
- A malformed payload in a named format is `malformed`. It is never `empty` or `no-source`, so a broken file never passes as clean.
- The native adapter returns the same outcomes with the same codes.
- The vectors in [`binary-outcomes.json`](../../schemas/v3/conformance/plugin-protocol/binary-outcomes.json) give the report and the exit for each outcome. They also cover the inputs that the host decides alone: an explicitly named EPUB or PDF file (`input-unsupported`), an encrypted Office Open XML package, and a named plain or `.drawio.svg` SVG file (`input-unsupported`).

Every machine output format carries each `extract-unsupported` notice with its code, its `info` level and a message that names the skipped part: JSON (root `notices`), SARIF, `rdjsonl`, `codeclimate`, `junit`, `checkstyle`, `github`, `markdown` and `html`. Each format maps the notice to its own lowest severity or informational form.

JSON, `rdjsonl`, `codeclimate`, `junit`, `checkstyle` and `github` also place the notice at the document's path. `github` writes a `::notice` annotation on line 1 of the file, with the code as its title.

SARIF, `markdown` and `html` carry no path for it. SARIF writes a tool notification with no location, and `markdown` and `html` write a line in the notices list (lint-report.md, section Root notices in other formats). The notice never changes the exit code. Host row H46 checks all formats. The language server lints no binary container, so it never publishes `extract-unsupported`: it publishes one `lsp-binary-unchecked` warning on the document instead and reads none of its parts.

#### 5.5.5 Limits

These budgets hold for all binary extractors. They are fixed host constants, and `initialize` does not negotiate them. A later raise is additive. A cut breaks compatibility, and policies.md section 3.6 applies.

| `data.budget` | Budget | Value | Unit of `data.limit` |
|---|---|---|---|
| `segments` | Segments | 1,000,000 per document | Count of segments |
| `part` | Part name | 1024 characters | Unicode code points |
| `locator` | Locator | 1024 characters as sent, and 3072 characters once escaped | Unicode code points of the form that breached |
| `text` | Extracted text | 32 MiB (33554432 bytes) of UTF-8 per document, across all segments | UTF-8 bytes of extracted text |
| `in-flight` | Request buffers in flight | 64 MiB (67108864 bytes) across all plugins (section 5.5.6) | Bytes |

The `data.budget` names and units match the list that [lint-report.md](lint-report.md#notice-data) gives for `extract-budget`.

A breach of any budget is `extract-budget` (-32010). `data.budget` names the budget, and `data.limit` holds its value from the table. Both are named fields in the error data, and a reader never parses them from the message. The schema def [`BinaryBudget`](../../schemas/v3/plugin-protocol.schema.json#/$defs/BinaryBudget) is the one list of names. It carries `x-slopvac-extensible`, so a later release may add a budget, and a reader keeps a name it does not know.

The host checks a locator against two limits, in this order:

1. The locator is at most 1024 characters as the extractor sent it. A longer one breaches `locator` with `data.limit` 1024.
2. The host percent-escapes the locator as [lint-report.md](lint-report.md#locator) describes, before it builds the finding. The escaped form is at most 3072 characters, the bound of the report's `origin.locator`. A longer one breaches `locator` with `data.limit` 3072.

A percent sign or an ASCII control character becomes 3 characters, and U+2028 becomes 9, so 1024 characters can escape to 9216. The host refuses the segment's document with `extract-budget` and `data.budget` `locator`, and the run exits 2. Every locator written to the report holds the full escaped value, and the report stays valid. The vectors in [`binary-locator-escape.json`](../../schemas/v3/conformance/plugin-protocol/binary-locator-escape.json) hold the boundary cases.

An extractor that reaches an output budget reports `extract-budget` itself. When its output still exceeds a budget, the validator fails that document with `extract-budget`. The schema pattern also bounds `part` and `locator`, but the host checks the budgets first. The vectors in [`binary-caps.json`](../../schemas/v3/conformance/plugin-protocol/binary-caps.json) hold a case at and over each output budget.

The 30 s hook timeout of section 6.3 also applies, and its expiry is `plugin-timeout`. A first-party extractor checks its deadline between parts, so the check is cooperative.

Plugin output also counts against the whole-run plugin budget. Every host read of a binary file has a bound: the CLI reads each binary file whole under its 64 MiB document cap before it passes the bytes to an adapter. The wire adapter then admits the request under section 5.5.6, and the native adapter refuses bytes over its input limit. The first-party input limit of 256 MiB and the limits for ZIP containers, XML and PNG chunks belong to the threat model.

#### 5.5.6 Frames on the wire

The negotiated `maxMessageBytes` of section 2.2 bounds both directions. v1 has no chunking and no path fallback.

**Base64 growth.** A file of n bytes encodes to 4 × ⌈n / 3⌉ characters. A 12,582,912-byte file encodes to 16,777,216 characters, which is the whole default limit before any JSON, so that file never fits. The largest file that fits is about 3 × ⌊(`maxMessageBytes` − envelope) / 4⌋ bytes. The envelope is the size of the same request with an empty `bytes` string. The vectors in [`binary-frames.json`](../../schemas/v3/conformance/plugin-protocol/binary-frames.json) fix the exact boundary.

**Requests.** The host builds each request in the order below, so a large file costs no base64 or frame buffer before it is admitted (CWE-770). The raw bytes are not covered when the host already holds them before step 1, as the slopvac host does (see the residual below). A document that fails step 1, 4 or 5 gets `message-too-large`. The host does not send a failed document, and the run exits 2. All size arithmetic is checked (section 2.2).

1. **Preflight.** The host takes n from the file metadata, or from the length of the bytes it already holds, and serializes the envelope, which is small. It computes 4 × ⌈n / 3⌉ plus the envelope size and compares the sum with `maxMessageBytes`. It encodes nothing before this check passes, and a host that reads the file itself reads nothing before it.
2. **Reservation.** The host reserves n, plus the base64 length, plus the preflight size from one in-flight budget for binary requests. The budget is 64 MiB (67108864 bytes) across all plugins, and it covers the raw bytes, the base64 text and the JSON frame. A request waits until its reservation fits. A reservation larger than the whole budget fails at once with `extract-budget`, budget `in-flight`. The host releases the reservation when the frame is written or the request fails. The reservation is accounting: it caps the buffers that admitted requests hold, and it caps peak memory only for bytes that the host reads after the reservation. Bytes the host read before it lie outside the budget.
3. **Bounded read.** A host that reads the file after the reservation reads at most n + 1 bytes. A file that holds more than n bytes changed after the preflight. The host stops reading and reports `binary-input-changed`. A file that holds fewer bytes is sent with its real length. The 3.0 CLI has no such read, as the residual below says, so it never reports `binary-input-changed`.
4. **Capped serialization.** The host encodes into a buffer of exactly the base64 length. It serializes into a writer that stops at `maxMessageBytes`, so escaping in other fields cannot grow the frame past the limit.
5. **Final gate.** The host sends the frame only when its exact serialized size is at most `maxMessageBytes`. The size counts the bytes the host writes, so its serializer choices count too.

Residual of the CLI: `slopvac lint` reads a binary file whole, capped at 64 MiB, before it hands the bytes to a mapped plugin hook. Steps 1 and 2 then run over the bytes in memory: n is their length, not the file metadata, and no bounded read follows the reservation. A request that waits for its reservation keeps its raw bytes in memory outside the in-flight budget, so the budget does not cap the peak of raw bytes across documents. The threat model names this residual in sections 5.6 and 6.8.

**Replies.** The reply must fit the limit as well, and JSON escaping can make it larger than the extracted text. A plugin whose reply would not fit answers one or more documents with `message-too-large` (-32004) in place of their segments, until the reply fits. Each segment it sends is complete. The host reads the reply under the limit of section 2.2.

## 6. Requests in flight, cancellation and timeouts

### 6.1 Concurrency

- Request ids are integers from 1 to 2^53-1. The host counts up from 1 and never reuses an id on a connection, including the ids of finished and cancelled requests. A late answer to a cancelled request then cannot match a newer request. When the counter reaches the maximum, the host treats it as a fatal host error (`request-id-exhausted`), shuts the plugin down, and does not wrap.
- A plugin states `maxInFlight` in its reply. The host keeps at most that many requests pending. The host also has ceilings of its own: `maxInFlight` 16, `maxBatchDocuments` as proposed in `initialize`, and `maxMessageBytes` as proposed. A reply value above a host ceiling is `plugin-output-invalid`, and the host does not clamp it silently. The default plugin value in the Python SDK is 1.
- A host that sends a hook request while `maxInFlight` requests are pending breaks the protocol. The plugin treats it as a host fault, as it treats a framing error from the host: it exits with status 1. A request that the plugin answered, `request-cancelled` included (section 6.2), is no longer pending. The Python and TypeScript SDKs, which are built on the `slopvac-plugin` core, follow this rule.
- A host that keeps sending while it reads none of the plugin's output also breaks the protocol. A plugin may hold a bounded number of unwritten answers of its own, such as error replies and early `request-cancelled` answers. When one more answer does not fit, the plugin treats it as a host fault and exits with status 1. It does not wait for the host to read. The bound is the plugin's own resource limit, not a protocol value. The SDKs built on the `slopvac-plugin` core hold 256 such answers.
- A plugin may answer in any order.
- A response with an id that matches no pending request is ignored and logged. Two responses to one id: the second is ignored.

### 6.2 Cancellation

The host sends `$/cancelRequest` with the `id` it does not want. The plugin should stop work on that request and answer it, with the result or with `request-cancelled` (-32005). The host discards either answer. The timeout rule covers a plugin that does not reply.

A plugin may answer `request-cancelled` as soon as the cancel arrives, before its handler returns. It then sends no other response for that id and drops any result the handler returns later. The host takes the early answer like any other answer, and it ignores a later response to the same id (section 6.1).

A plugin that holds too many cancelled handlers may answer later with the result instead. The request then stays pending and counts toward `maxInFlight` until that answer, and the host's request deadline still applies. How many is too many is the plugin's own resource limit, not a protocol value. An SDK may report the case as a plugin-side failure in its log; the host is not at fault, and the plugin keeps running.

Cancellation is advisory. A cancel for an unknown or finished id is ignored. The cancel does not change a deadline outcome. A request that passed its deadline is a `plugin-timeout` and exits 2, whatever the plugin answers to the cancel afterwards. The host sends a cancel when a deadline passes, when the user interrupts the run, and when another failure makes the result useless.

### 6.3 Timeouts

The host owns all timeouts. The plugin has no way to ask for more time.

| Timer | Default | On expiry |
|---|---|---|
| `initialize` reply | 10 s | The host kills the plugin and reports `plugin-timeout`. |
| Hook request | 30 s | The host sends `$/cancelRequest`. |
| `provider/complete` | 120 s | Same. |
| Cancel grace | 2 s | The host kills the plugin if it has not answered the cancelled request. It reports `plugin-timeout`. |
| `shutdown` reply | 3 s | The host sends `exit` and goes on to the kill rule. |
| Exit after `exit` | 2 s | The host kills the process group. |

Every deadline is wall-clock time from the moment the host starts the operation. It covers the write of the request, the plugin's work, and the read of the reply. A frame that arrives only in part when the deadline passes counts as no reply. A write to a full input pipe counts the same way. The host writes on its own thread, and a blocked write ends at the deadline with a kill. A stalled frame outside any request, with no bytes for 10 s, is a `plugin-protocol-violation`.

In 3.0 the defaults in the table apply, and the config sets no timeout. A plugin killed by a timeout serves no further request of any kind in the run, and its pending requests fail with `plugin-timeout`. A run with a timeout exits 2. A timeout never changes a lint verdict into a pass.

## 7. Standard error

- The host reads standard error on its own thread from the moment of spawn. A full pipe would stall the plugin, so the host never leaves the stream unread.
- The host keeps the last 64 KiB in a ring buffer and discards the rest. It treats the bytes as untrusted text.
- Standard error is a log for people. It carries no protocol traffic, and the host never parses it.
- The host shows it in two cases.
  - Under `SLOPVAC_LOG` it logs each line at debug level, under the logging rules of policies.md section 1.7.
  - After a plugin fails, it shows the last 4 KiB in the error and replaces control characters other than newline and tab.
- A plugin that receives a variable that the project config allows can echo it. For that plugin the host keeps no byte of standard error. The debug log shows each line by its length only. An error after a failure says that standard error was withheld only when the plugin wrote to it; when it wrote nothing there, the error has no stderr line (H15).
- A plugin must not write the text of a document or a finding, or a secret, to standard error. The host cannot redact free text, so the rule rests on the plugin.

## 8. Paths and files

### 8.1 Paths the plugin sees

The `path` field of a hook request is present only when the plugin required or asked for `document-path` and the host granted it. A reporter is the exception to this rule. Its `reporter/render` request carries the whole JSON lint report (lint-report.md), with or without `document-path`. So a reporter always receives the document paths, the notices and the config sources that the report holds.

A granted `path` field is relative to the project root. For standard input it is `<stdin>`, and for a file outside the root it is `<external>/<file name>`, as in policies.md section 1.7. It is relative, and has no `..` segment, no drive letter and no backslash. The host omits the project root, the home directory and the cache directory. For a label that breaks these rules, such as a file name with a backslash, a drive-letter start or a `..` segment, the host sends the document without `path`.

These rules bind the `path` field of a hook request, not the report that a reporter receives. That report labels its paths as lint-report.md and config.md say. A config file label, such as `config_sources[].file`, follows config.md section 1.4.1. A config file in the same repository but outside the config root shows relative to the root, with a `..` for each directory it climbs out of. So a nested config that extends a sibling in the same repository gives the label `../shared/base.toml`. Any other config file shows as `<external>/<file name>`, as config.md section 1.4.1 lists. When two such labels share a file name, the later one is `<external>/<n>/<file name>`. The labels are display strings, not paths to open. No label in the report carries an absolute path or the directories above the repository. A relative label can still start with what reads as a drive letter, such as `C:/notes.md` for a file in a directory named `C:` on Linux. A reporter must accept a `..` label in the report.

The working directory of the plugin is its private copy of the installed tree (threat-model.md, P11), not the project. This working directory sets only where relative paths resolve. It is not containment: 3.0 ships no sandbox, and a plugin can read any file the user can (threat-model.md, residual risk R1).

### 8.2 Paths the plugin returns

Only recipes return paths. Each is relative to the project root with the same restrictions. The host also refuses a path that is empty or longer than 1024 bytes, has more than 32 segments, or holds a control character or any of `:<>"|?*`. It refuses a segment that is empty, `.` or `..`, or that ends in a dot or a space. It also refuses a segment whose name before the first dot is a Windows device name such as `con`, `nul`, `com1` or `lpt1`. A path that ends in `/` has an empty last segment. The host also resolves symlinks and refuses any path that leaves the root, and refuses to write through a symlink that points out of it. Schema patterns are a first filter and not a boundary. The host check is the boundary.

## 9. Compatibility rules

- A reader ignores a field it does not know, in each message and at each depth. It may log the field at debug level.
- A key with the prefix `x-` is ignored everywhere. Its meaning stays undefined. A plugin or host may use one for private data.
- The schema leaves `additionalProperties` open on all protocol messages. This openness differs from user-written files, where an unknown key is an error (policies.md section 3.3).
- A reader ignores an enum value it does not know only where the schema marks the enum as extensible. In v1 those are hook kinds, feature names, segment roles, binary format ids and binary budget names (section 5.5). The schema marks an extensible enum with `x-slopvac-extensible: true`, and `BinaryFormat` and `BinaryBudget` carry it. Closed enums such as `task`, `action` and `severity` stay closed, so a new value needs a new protocol version.
- A required field that is missing or has the wrong type makes the message invalid, however lenient the rest of the rules are.
- Additive changes within version 1 are: a new optional field, a new hook kind, a new feature, a new optional notification. Everything else needs version 2.

The Python SDK ships Pydantic models of these messages in `slopvac_plugin.models`, behind the `models` extra (`pip install "slopvac-plugin[models]"`). The models need Pydantic 2.5 or later in the 2.x line, and the import fails with that message on an earlier or later release. The core SDK needs no third-party Python package at run time: it runs on the standard library and the native driver `slopvac_plugin._core`, which each platform wheel carries. It does not need the models. A pinned datamodel-code-generator writes the models from this schema, and CI fails when the committed models differ from a fresh run. Each `$defs` entry has a model with the same name. The models check shapes and field constraints, but not the conditional rules (`if`/`then`), so a full check of a message still validates it against the JSON Schema. Integer, string and boolean fields are strict, as JSON types are: `RequestId.model_validate("1")` fails instead of giving 1. A number field still takes an integer.

## 10. Error codes

Errors use the JSON-RPC error object. `code` is numeric. `data.slopvac_code` is the stable kebab-case string that policies.md section 3.5 requires, and the schema requires it on every error a plugin sends. A numeric code never changes meaning. Messages are not an interface. Both tables below are generated from the host's code table in `crates/slopvac-plugins/src/error_codes.rs`. A test fails when this text differs from it, so change the table in that file and paste the text the test prints.

<!-- generated:rpc-codes begin -->
| Code | `slopvac_code` | Meaning |
|---|---|---|
| -32700 | `parse-error` | The body is not valid JSON. |
| -32600 | `invalid-request` | The body is not a valid message, or it is a batch array, or the plugin is shut down. |
| -32601 | `method-not-found` | Unknown method, or a hook the plugin did not declare. |
| -32602 | `invalid-params` | Params do not match the schema, or name an unknown hook id. |
| -32603 | `internal-error` | The plugin failed. |
| -32001 | `protocol-version-unsupported` | No common version. `data.supported` holds the plugin range. |
| -32002 | `required-feature-missing` | The host lacks a feature the plugin requires. |
| -32003 | `not-initialized` | A request arrived before `initialize` finished. |
| -32004 | `message-too-large` | A message exceeds `maxMessageBytes`. |
| -32005 | `request-cancelled` | The plugin stopped a request after a cancel. |
| -32006 | `document-invalid` | The plugin cannot process this document, for example binary content. |
| -32007 | `offline` | A provider refused the call because offline mode is on. |
| -32008 | `binary-input-declined` | A binary extractor declines this whole document. -32008 has no other meaning. `extract-unsupported` is a host notice with no number, and a plugin never sends it as an error. A plugin sends this number with `data.reason` `unknown-format` or `variant-unsupported` (section 5.5.4). |
| -32009 | `extract-malformed` | The bytes break the format, or an embedded payload does not decode. |
| -32010 | `extract-budget` | A binary extractor hit a limit. |
| -32011 | `binary-encrypted` | The container is encrypted or protected by a password. A plugin sends it for an encrypted OpenDocument package, and the host raises it for an encrypted Office Open XML package (section 5.5.4). |
<!-- generated:rpc-codes end -->

The range -32099 to -32000 is the slopvac range. The plugin may add codes from -32050 to -32099 for its own use if it also sets `data.slopvac_code`, and the host treats them as `internal-error`. The host reserves the rest of the range.

The host raises these codes in its own diagnostics. They have no numeric code, because no message carries them:

<!-- generated:host-codes begin -->
| `slopvac_code` | Cause |
|---|---|
| `plugin-untrusted` | The content hash has no recorded trust. For a plugin that the config lists, the message ends with the trust command for that plugin. For a plugin that only a listed plugin requires, or one whose launch no trust can cover, it names no command. |
| `trust-key-missing` | Trust records exist but the key they were made under is gone. |
| `trust-key-mismatch` | The trust records were made under another key than the store's. |
| `trust-key-unusable` | The trust key file is not private to the user or does not hold a key. |
| `plugin-hash-mismatch` | The installed tree hash, which covers paths and executable flags, differs from the hash that trust recorded. The same code covers a tree snapshot or verification that does not succeed (an unreadable root or directory, or a refused entry), a mismatched launch directory, and a failed managed Python environment check. |
| `plugin-lock-changed` | The plugin's lock entry differs from the one the run checked before it linted, because the lock changed in between. A lock without the entry, or with it as a data plugin, counts as changed. |
| `plugin-launch-changed` | The trust hash of the prepared launch differs from the one the run checked before it linted. The program, its arguments, the managed environment, the tree location, `PATH` or a committed environment variable changed in between. |
| `plugin-not-code` | A command that would start a plugin process named a data plugin, which runs no code. |
| `plugin-timeout` | A timer in section 6.3 expired. |
| `plugin-exited` | The process ended with requests pending. |
| `plugin-cleanup-incomplete` | The plugin shut down cleanly (section 3), but the host's own cleanup after the exit, such as the removal of the plugin's run copy, did not end within the host's wait for it. A run copy that is left behind stays for a later sweep. |
| `plugin-protocol-violation` | A framing error, a limit breach or a duplicate key. |
| `plugin-output-invalid` | A result does not match its schema, or breaks a rule such as span bounds. |
| `plugin-spawn-failed` | The program did not start. A missing `#!` interpreter does not get this code, because the launcher's `exec` fails after the launcher has started. It gets `plugin-exited`, as a file in a format the system does not run does. The standard error tail then carries the launcher's cause, except for a plugin that receives a variable, whose standard error the host withholds (section 7). |
| `launcher-not-installed` | The running program did not install the plugin launcher, so the host cannot start a plugin or a git plugin source. Nothing was spawned. |
| `plugin-declaration-mismatch` | The reply disagrees with the hashed manifest (section 4.3). |
| `request-id-exhausted` | The request counter reached 2^53-1. |
| `offline-network-needed` | A command that needs the network ran in offline mode. The update commands share this code. |
| `plugin-usage` | The plugin host refused to start the plugin, or the caller used it wrongly. A program file that the tree snapshot rejects, such as a symlink, reports `plugin-hash-mismatch` instead. Once the snapshot passes, the launch spec can still refuse a program file that is missing, is a symlink or is not a file in the plugin tree. It also refuses an environment variable name that is empty, repeated or can load code into the plugin, and a `PATH` that is empty or holds a relative entry. These refusals report this code before spawn. After start, the code covers wrong use of an open plugin, such as an undeclared hook or a request to a plugin that has shut down. |
| `binary-format-mismatch` | The signature and the name of a file disagree about its format (section 5.5.1). |
| `binary-no-source` | A binary extractor found no embedded source in a valid container. The level depends on the name (section 5.5.4). |
| `binary-input-changed` | A binary file grew between the preflight and the read (section 5.5.6). The 3.0 CLI reads the file before the preflight, so it never reports this code. |
| `binary-format-ambiguous` | Two or more enabled hooks claim a format, and the config maps it to none of them (section 5.5.1). |
| `input-unsupported` | The host's existing code for a named input that it does not lint. It also covers a file the user named whose format no enabled extractor reads, such as EPUB or PDF: that document goes in `unchecked`, and `data.format` names the detected format (section 5.5.1). A named file that never reaches an extractor, such as a `.svg` or `.drawio` file, gets no document: one root warning names its path, with no `data.format`. Either way the run exits 2. The binary extraction contract adds no code of its own for it. |
| `extract-unsupported` | An `info` notice for content that an extractor skipped inside a document it read (section 5.5.4). A plugin lists the content in the result's `unsupported` field and sends no error number. The notice itself leaves the run complete; the exit code comes from the rest of the run. |
| `extract-output-invalid` | The host validator rejects the output of a first-party (built-in) extractor (section 5.5). Output from a third-party plugin gets `plugin-output-invalid` instead. The cause is a slopvac bug, and the message points to the issue tracker. It is separate from `plugin-output-invalid`, which covers plugin output, and has the same severity and exit. |
<!-- generated:host-codes end -->

Binary extraction has four *shared* codes: `extract-unsupported`, `extract-malformed`, `extract-budget` and `extract-output-invalid`. Plugins, the native adapter and the host use the same strings. `binary-encrypted` and `binary-input-declined` sit outside that family, next to `binary-no-source`, `binary-format-mismatch` and `binary-format-ambiguous`.

Exit codes stay as policies.md section 3.5 defines them. The run exits 2 whenever any plugin failure remains, even when findings would also fail a gate. A failing finding leaves an incomplete run at exit 2. The `run_cases` entry `failure-and-failing-finding` in `binary-outcomes.json` shows this.

## 11. Security

The following hand-offs go to the threat model ([threat-model.md](threat-model.md)), which sets the final controls. The list says what the protocol exposes and what the host design has to settle. Items marked "3.0 gap" have no control yet.

### 11.1 What the protocol fixes

- The trust check runs before spawn. It looks up a trust hash that `slopvac plugins trust` recorded in the user's trust store, or that CI names in `SLOPVAC_TRUST`. No message, flag or prompt records it. A grant approves one trust hash, which threat-model.md, section 5.4, defines. The hash covers the plugin id, the verified tree at its canonical path, the declaration, and the program and its arguments. It also covers the environment names and values, the `PATH` the plugin gets, the manifest digest and the publisher key fingerprint. For a managed Python environment it also covers the recorded interpreter identity and a digest of the dependency lock, the interpreter request and the recorded environment listing. An existing grant does not cover a launch in which any of these differs, so that launch needs its own grant. The change does not revoke the old grant: a launch that returns to the approved settings matches it again. At spawn the host compares the managed environment and its interpreter with the recorded ones by metadata only, and it hashes their contents in `plugins trust`, `plugins status` and `doctor` (threat-model.md, section 6.6, Y5). A grant names no author, even for an unsigned local tree. The signature check against a pinned or compiled key is a separate step (threat-model.md, section 5.2), and a grant does not replace it. Trust is not containment: a trusted plugin still runs with the user's rights.
- Spawn-gating facts come from the hashed manifest (section 4.3), not from the reply.
- The plugin runs from a private copy of the bytes the host verified. The host takes one snapshot of the tree. It refuses the spawn with `plugin-hash-mismatch` when the snapshot cannot be read, when it refuses an entry, or when its hash differs from the verified hash. It writes the snapshot's bytes to a new, randomly named directory in a per-user run directory, so a later edit to the store tree cannot change the bytes the plugin runs. The host creates a missing run directory with mode 0700, less the umask. It refuses a run directory that the user does not own or that gives group or others any access. In the copy, directories are 0700, files 0400 and executables 0500. The spawn takes its working directory from the copy, and its program too when the program is inside the tree. An honest mistake, a crash or an ordinary concurrent edit by a process of the same user stays in scope, and R6 does not exempt it. A deliberate change to the copy or its ancestors by a same-user process (actor T6) before the exec is out of scope, as THREAT_MODEL.md sets out: residual risk R6 accepts it. Threat register rows P10 and P11 hold the controls (threat-model.md, sections 6.1 and 8).
- The environment is an allowlist: the host's baseline and the variables that the plugin manifest names and the project config allows (config.md, section 1.3.1). The baseline is constants that the host sets, with one inherited value: `PATH=/usr/bin:/bin` and `LANG=C.UTF-8` on Unix. On Windows the host copies `SystemRoot` from its own environment, the one value it inherits, because it names the system directory, and sets `PATH` to the `System32` directory under it. `slopvac plugins trust` checks and records the `PATH` of its own platform, and the spawn uses that value. No grant can set a baseline name. With no grant there are no tokens, no `HOME` and no CI variables. A provider that needs a key gets it by an explicit config entry.
- All file descriptors other than the three standard streams are closed in the child.
- The host sends only document text, findings and options. A binary extractor is one exception: it gets every byte of the file (section 5.5.2). A reporter is another: it gets the whole lint report, with its document paths, notices and config sources (section 8.1). A hook's `path` field is present only when `document-path` is granted, and it has no `..` segment. The report's path labels follow lint-report.md and config.md, section 1.4.1, so a config file label can climb out of the config root with `..`. No path the host sends is absolute.
- The host validates every result before use and never executes any part of it.

### 11.2 Hand-offs to the threat model

| Area | Question for the threat model | Starting position |
|---|---|---|
| Resource limits | CPU time, memory, process count, open files and disk use of a plugin. | 3.0 gap. The protocol sets timeouts and sizes only. Candidate controls: `setrlimit` on Unix, job objects on Windows, a wall-clock cap per run, a cap on total output bytes per plugin. |
| Subprocess containment | Whether a plugin can read the user's files, call the network, or start further programs. | 3.0 gap. Plugins run with the user's rights. policies.md section 1.2 records the network risk. Candidates: macOS `sandbox-exec`, Linux Landlock and seccomp, Windows AppContainer. The kill path covers process groups only. |
| Message size and shape | Memory exhaustion by a large body, deep nesting, many small messages, a flood of responses or of standard error. | Section 2.2 limits size, depth and header size. The threat model sets the per-plugin message rate and the total bytes a run accepts. |
| Path exposure | Whether `document-path` leaks names, and whether recipe paths can write outside the project. | Sections 8.1 and 8.2. The model should check Windows path forms, case-insensitive file systems, and symlink and rename races during `recipe/plan` application. |
| Trust scope | What the hash covers: the entry file only, or the whole directory, interpreter and dependencies. Python plugins run in their own environment. | The hash must cover everything that executes. Open for Python environments built at install time. |
| Output as input | Terminal escape injection through a reporter or an error, and Markdown or HTML injection in reports. | The host strips control characters from terminal output (sections 5.2 and 7). The model reviews the other formats. |
| Provider data flow | What leaves the machine, and whether a plugin can read secrets from the environment. | policies.md section 1.5 limits the text. The allowlist in section 11.1 limits the environment. The plugin can still send any text it receives. |
| Malicious plugin | A plugin that lies about `network: false`, reports false spans, or stalls. | Spans are checked, stalls hit timeouts. A reply that disagrees with the manifest is rejected. A false `network: false` is a 3.0 gap until containment exists. |
| Trust is not containment | What a trusted plugin can still do. | A grant approves contents and launch settings (section 11.1). It identifies no author. Every control in this table must hold against a trusted plugin that turns hostile after an update the user approved. |
| Channels and output volume | Unbounded queues between the reader thread and workers, aggregate output per plugin and per run, message rate, and stderr draining. | Use bounded `crossbeam-channel` queues with backpressure. Cap bytes and messages per plugin and per run. Drain stderr on its own thread (section 7). The threat model sets the numbers. |
| Atomic application | Torn or raced writes when the host applies fixer edits and recipe plans. | Apply per file with a temporary file in the same directory and an atomic rename. Check the file did not change since the read. The model reviews hardlinks (refuse files with a link count above 1), rename races and time-of-check to time-of-use gaps. |
| Sensitive in-project targets | Recipe or fixer targets such as `.git/`, `.slopvac/` state and trust files, CI workflows, hooks, `.env` files and the config. | Section 6.3 of the hook wiring design holds the deny list, the `--allow-path` rows and the protected `extends` graph, matched per component after NFC case folding and by device and inode. Every recipe commit and removal walks the path without following links and checks them again against the config it loaded. Ownership is proven only by the per-user journal of that checkout, by inode and hash, never by a file in the project. Section 11.3 specifies the journal: its fields, where it may live, the order of its updates and recovery. A fixer writes only the linted file, and it writes no protected target. |
| Plugin text in output | Terminal escapes, Markdown, HTML and SARIF injection through reporter output, finding messages, recipe content and stderr. | The host strips control characters for terminals (sections 5.2 and 7). The threat model sets escaping for the Markdown, HTML and SARIF renderers and for text that the host embeds from a plugin. |
| Provider disclosure | Which text leaves the machine, credential handling for providers, and prompt injection from documents into the provider and back into recipe, fixer or review output. | policies.md section 1.5 limits the text. The threat model sets how provider credentials reach the plugin, how provider output is marked as untrusted, and whether provider output may feed a fixer or recipe at all. |
| Declaration drift | The manifest declaration against the reply, and against later updates. | Section 4.3 rejects a reply wider than the manifest. A manifest change changes the hash. |
| Fixer envelope | Whether the finding-span rule is tight enough, for example a fixer that rewrites a whole sentence through many one-finding edits. | Section 5.2. The model sets per-document limits on edit count and inserted bytes. |
| Duplicate keys and parser differences | Ambiguity between the host parser and the plugin parser. | Section 2.2 rejects duplicate keys. |
| Log leakage | Plugin standard error in host logs. | Section 7. The host cannot redact free text. |
| Binary documents | What a binary extractor learns from a whole file, and what a hostile file can make it do. | Section 5.5. The plugin sees images, revision history, embedded objects and metadata. Extractors fetch no external relationship and run no embedded content. The threat model sets the container limits and the threat rows. |

### 11.3 Setup journal

The setup journal is the per-user record of what a plugin recipe wrote in one checkout. It alone proves that `slopvac setup` owns a file. It is private state that only slopvac writes and reads, so no published schema describes it; [engineering, approved departures](../engineering.md#approved-departures) records why it is a Serde type and not a TypeSpec model.

#### Location and lock

The journal of a checkout is `<state_dir>/setup-journal/<key>.json`, where `state_dir` is the directory of the trust store. `key` is the lowercase hex SHA-256 of the text `<device>:<inode>:<path>` of the project root, where `path` is the canonical root path as UTF-8 text, with each invalid byte replaced by U+FFFD.

The host opens the journal only when every check below holds:

1. Neither the state directory nor any directory above it is the root directory. The host compares device and inode, never path text. Before it creates a missing state directory, it runs the same check on the nearest directory that exists, so a refused location gets no new directory. It runs the check again on the resolved state directory after it is created.
2. The state directory belongs to the effective user, and neither its group nor others can write it. Group write would let a member rename `setup-journal`, so two runs could lock different directories.
3. `setup-journal` is created with mode 0700 and opened without following a link. It must be a directory of the effective user that gives group and others no access.
4. The lock `<key>.lock` and the journal `<key>.json` are opened through that one directory handle without following a link. Each must be a regular file of the effective user that neither group nor others can write.

`--apply` and `--remove` take an exclusive `flock` on the lock before they read the journal, and they hold it until the last update.

#### Fields

The journal is one JSON object:

| Field | Value |
|---|---|
| `schema_version` | `1`. Another value refuses the journal. |
| `root` | The `device`, `inode` and `path` of the root, as the key uses them. |
| `entries` | One entry per path, in the order they were first written. |

Each entry has these fields:

| Field | Value |
|---|---|
| `plugin`, `harness`, `trust_hash` | The recipe that wrote the entry. `trust_hash` is the trust hash of the launch whose plan the entry carries out, so a plugin that changed and was trusted again records another one. |
| `path` | The target, relative to the root. |
| `action` | `create`, `replace`, `merge`, `remove` or `unmerge`. |
| `state` | `pending`, `done` or `abandoned`. |
| `before` | The file identity the target had when the change was validated, or `null` when it was absent. |
| `staged` | The temporary file: its file identity and a flat `name` field beside it. `null` for `remove`. |
| `created_file` | `true` when setup created the target file. |
| `created_dirs` | Each directory setup created, as `path`, `device` and `inode`, parents first. |
| `prior` | For a pending change of a file that a `done` entry owns, that entry's `action`, `staged` and `created_file`, else `null`. |

A file identity holds `device`, `inode`, `length` and `sha256`. Only a `done` entry owns a file: the file whose identity is its `staged` identity, because a rename keeps the staged file's inode. A `pending` or `abandoned` entry owns nothing.

A journal whose `root` differs from the open root in any of its three values is read as an empty journal, so a copied, cloned or moved checkout owns nothing. The next save replaces it.

#### Durability order

Every journal update rewrites the whole file atomically and syncs it and its directory before the next step.

A write takes these steps:

1. It creates the missing parent directories and records them in `created_dirs`.
2. It stages the bytes in a temporary file beside the target and syncs the file.
3. It saves the entry as `pending`, with `before`, `staged` and `prior`.
4. It checks the path and the target identity again.
5. It renames the temporary file over the target and syncs the directory.
6. It saves the entry as `done` with `prior` cleared. An `unmerge` drops the entry instead.

A removal takes these steps:

1. It saves the entry as a `pending` `remove`. The owned identity becomes `before`, and the `done` entry becomes `prior`.
2. It checks the path and the target identity again.
3. It unlinks the target and syncs the directory.
4. It drops the entry and prunes `created_dirs`.
5. It saves the journal.

A write whose check or rename fails restores `prior`, or drops the entry when there is none. A removal whose check fails restores it too. After any other failure the entry stays `pending` for recovery.

Pruning removes each created directory, deepest first, when it still has its recorded device and inode and is empty, and syncs its parent. A created directory that stays, because it is not empty or its removal failed, moves to the first entry that is not `abandoned` and lies below it, so that entry's removal prunes it. When no such entry exists, the directory holds only files setup did not write, so its record is dropped and the directory stays.

#### Recovery

`--apply` and `--remove` resolve every `pending` entry first. Recovery compares the identity at `path` with the entry. A link, another file type or a path that does not walk has no identity that can match.

| Entry | Target now | Result |
|---|---|---|
| Not `remove` | The `staged` identity | Sync the target's directory, then mark the entry `done` and clear `prior`. For `unmerge`, drop the entry instead. |
| Not `remove` | The `before` identity, or absent when `before` is `null` | Delete the temporary file only while it still has the `staged` identity. Restore `prior`, or drop the entry when there is none. |
| `remove` | Absent | Sync the directory that held the target, then drop the entry and prune `created_dirs`. |
| `remove` | The `before` identity | Restore `prior`. |
| Any | Anything else | Mark the entry `abandoned`, report `recipe-target-changed` (`recipe-remove-changed` for a `remove`), and leave the target alone. |

Each result is saved before the next entry. When the directory sync or a save fails, the entry stays `pending`. The command then stops with `setup-io` before it validates or changes anything else, and the next run tries again.

A later `--remove` reports each entry of its plugin and harness that was `abandoned` before it started as `recipe-remove-changed`, drops it from the journal and keeps its file. An entry that the same run's recovery abandons stays until the next removal.

#### Refusals

| Code | When |
|---|---|
| `recipe-journal-busy` | Another `--apply` or `--remove` holds the lock. |
| `recipe-journal-invalid` | A check above failed, or the journal cannot be read. Nothing is read or written. |
| `setup-io` | An I/O step failed, including a directory sync or a save during recovery. |

`recipe-journal-invalid` gives one of these literal reasons:

| Reason id | Text |
|---|---|
| `recipe-journal-why-in-checkout` | the state directory is inside the checkout, so a file there proves nothing; set XDG_STATE_HOME to a directory outside it |
| `recipe-journal-why-not-private` | the state directory, the journal directory or a journal file belongs to another user or is writable by its group or others |
| `recipe-journal-why-link` | the journal directory or a journal file is a symbolic link, and setup follows no link |
| `recipe-journal-why-not-regular` | the journal or its lock is not a regular file |
| `recipe-journal-why-schema` | its schema_version is not one this slopvac reads |
| `recipe-journal-why-malformed` | it is not a valid setup journal |

## 12. Conformance test outline

The schema and the instances under `schemas/v3/conformance/plugin-protocol/` check message shapes. The tests below check behavior. Policies.md tests V3, V4, N8 and N12 depend on the rows marked with them.

A host passes when it satisfies all H tests against a scripted fake plugin. A plugin passes when it satisfies all P tests against a scripted fake host. Both suites replay the schema instances first and treat any message that fails the schema as a failure.

### 12.1 Host

| ID | Setup | Expected |
|---|---|---|
| H1 | Plugin sends a body of exactly `maxMessageBytes`, then one byte more. Before `initialize` completes, the same test uses the 1 MiB limit. | The first passes. The second is a `plugin-protocol-violation` and a kill, before the body is read. |
| H2 | Frames with a bad `Content-Length` (sign, hex, leading zero, missing, duplicate with equal or different values, a value above 2^64 or above the platform size), a bare `\n`, a header line with no colon, a long header line. | Each is a framing error. |
| H3 | Stray text on plugin standard output before a frame. | Framing error and kill. |
| H4 | Plugin stays silent after `initialize`. | Kill after 10 s, `plugin-timeout`. |
| H5 | Plugin returns a version outside the host range. | Not loaded, both ranges printed. (V4) |
| H6 | Plugin requires an unknown feature, or lists an unknown `x-` feature as optional. | The first stops the load with an error that names it. The second loads. (V4) |
| H7 | Plugin declares a hook kind the host does not know. | Ignored. The known hooks work. |
| H8 | The config names a hook the plugin did not declare. | The host reports the config error and skips the hook. |
| H9 | Result with unknown fields and `x-` keys at every depth. | Accepted, extras ignored. (V3) |
| H10 | Result with a missing document, an extra one, a duplicate id. | `plugin-output-invalid`, whole result rejected. |
| H11 | Result with a span past the text end, or inside a multi-byte character. | `plugin-output-invalid`. |
| H12 | Per-document `error` in a batch of three. | The other two stand. The run exits 2. |
| H13 | Plugin takes longer than the hook timeout, then ignores `$/cancelRequest`. | Cancel sent, kill after the 2 s grace, `plugin-timeout`, plugin not reused, run exits 2. |
| H14 | The host cancels a request for a reason other than a deadline, and the plugin answers `request-cancelled`. Then repeat with a request past its deadline, answered with `request-cancelled` after the cancel. | The first answer is discarded with no diagnostic. In the second case the answer suppresses only the extra cancellation diagnostic. `plugin-timeout` stands and the run exits 2. |
| H15 | Plugin exits mid-request. | Pending requests fail with `plugin-exited`. The exit status and stderr tail are shown. For a plugin that receives an environment variable, a withholding marker stands in place of the stderr tail when the plugin wrote to standard error, and no stderr line follows the status when it wrote nothing (config.md, section 1.3.1). No restart. |
| H16 | Plugin writes 10 MiB to standard error. | The host keeps reading. Only the last 64 KiB is kept. |
| H17 | Plugin ignores `shutdown`. | `exit` after 3 s, kill 2 s later, the process group is gone. |
| H18 | The run is interrupted by a signal. | Process groups are killed. |
| H19 | Manifest `network: true` with offline mode on, by flag, environment, config, and a sticky unset attempt. | The plugin does not spawn: a process probe shows no start. Message `offline: <plugin> needs the network`. (N12) |
| H26 | Manifest `network: false`, reply `requiresNetwork: true`. Also a reply hook missing from the manifest, whether or not the host calls that kind in this run, and a required feature missing from it. | `plugin-declaration-mismatch`, kill, no reuse. |
| H27 | Edit in a fixer result outside its finding span, with a missing finding index, with an index past the findings, and a whole-file edit. | The whole document's edits are rejected as `plugin-output-invalid`. Nothing is applied. Other documents stand. |
| H28 | Two fixer edits that overlap, from different findings. | Same as H27. |
| H29 | Zero-width edits at the start and the end of a finding span, and one byte outside. | The first two are accepted. The third is rejected. |
| H30 | Reply limits above the host ceilings. | `plugin-output-invalid`. The host does not clamp. |
| H31 | Provider result with a missing, an extra, and a duplicate `item`. | Whole result rejected. |
| H32 | A write to a plugin that does not read its input, with a request larger than the pipe buffer. | The deadline expires, the host kills the plugin, `plugin-timeout`. The host threads stay unblocked. |
| H33 | A frame whose body stops halfway. | The request deadline expires, `plugin-timeout`. |
| H34 | Request ids after completion and after cancel. | No id repeats. At the maximum id the host reports `request-id-exhausted` and sends no wrapped id. |
| H35 | Integer fields given as `1.0`, `1e2` and `9007199254740992`. | Rejected. |
| H20 | A listed plugin with no trust, and a trusted plugin whose installed tree changes before the spawn gate rechecks it. | No spawn. The first case is `plugin-untrusted` and the second is `plugin-hash-mismatch`. Each error names `slopvac plugins trust`. (N8) |
| H21 | A document with a path outside the root, and `document-path` granted. | The plugin sees `<external>/<file name>`. |
| H22 | A recipe returns an absolute path, a `..` path, and a symlink target outside the root. | All three are refused. Nothing is written. |
| H23 | Two documents whose batch exceeds `maxMessageBytes`. | The host sends two messages. |
| H24 | A response with an unknown id, and a second response to a finished id. | Ignored and logged. |
| H25 | The plugin sends a top-level array, a duplicate key, a nesting depth of 65. | Each is a framing error. |
| H36 | `binary-extractor/extract` requests built from every `frames` and `preflight` case in `binary-frames.json`. | The host sends exactly the cases marked admissible. Each other document gets `message-too-large`, and the run exits 2. For a case that fails the preflight, the host reads and encodes no byte of the file. |
| H37 | A binary result entry with both `outcome` and `error`, `extracted` with no segments, `empty` with segments, a span past `byte_length`, a duplicate `part` and `locator`, and a locator with a control or bidirectional character. | `plugin-output-invalid` for each. |
| H38 | Binary documents built from every case in `binary-outcomes.json`: skipped content, `empty`, `no-source` under a plain and a promising name, and `binary-input-declined` for each reason. The cases also include `binary-encrypted`, `extract-malformed` and `extract-budget`, plus the `run_cases` run with one plugin failure and one finding that fails a gate. | Each case adds exactly the listed notices and `unchecked` codes, and the run exits as listed. Skipped content is an `info` notice, never `unchecked`, and exits 0. The mixed run exits 2. A `binary-input-declined` reply with a `data.reason` outside the enum is `plugin-output-invalid`, and the host never shows the plugin's string. |
| H39 | A file whose signature and name disagree, the `host_cases` in `binary-outcomes.json` (an explicitly named EPUB and PDF file, an encrypted Office Open XML package, and named SVG files with and without a promising name), and a format that no extractor lists. The `signature-name-mismatch` and `unclaimed-format` host cases cover the last two. | `binary-format-mismatch` with exit 2. Each host case adds exactly its listed notices and `unchecked` codes, sends no file to an extractor, and exits as listed. The EPUB, PDF, SVG and unlisted files get `input-unsupported` and exit 2. The EPUB, PDF and unlisted files get it in the document's `unchecked` with `data.format`. The SVG files get no document and one root `warning` notice with no `data.format`. |
| H40 | A reply whose `binary-extractor` hook lists a format the manifest does not list. | `plugin-declaration-mismatch`, kill, no reuse. |
| H41 | The first-party extractors, run through the wire adapter. | They pass H36 to H38 and P20 to P24. |
| H42 | Concurrent binary requests whose reservations exceed the in-flight budget, and a file that grows after the preflight. | The later requests wait, and the reservations in flight never exceed the budget. The budget covers the buffers of admitted requests. Raw bytes that the host read before the reservation lie outside it. A host with the bounded read of section 5.5.6 gives the grown file `binary-input-changed`, and the run exits 2. The 3.0 CLI measures bytes it read before the preflight, so the request carries the file as read. |
| H43 | Two enabled hooks list one format: two plugins, and a plugin with a built-in extractor. Run with and without a config mapping, with the cases in [`binary-format-routing.json`](../../schemas/v3/conformance/plugin-protocol/binary-format-routing.json). | Without a mapping, the host reports `binary-format-ambiguous`, names both hooks and the config key, gives no extractor the file, and exits 2. With a mapping, only the mapped hook gets the file. |
| H44 | A manifest whose `binary-extractor` hook lists a format outside the 3.0 list. | The manifest is refused before spawn. |
| H45 | Results built from every case in `binary-caps.json`, and the `validator_cases` in `binary-outcomes.json`: a first-party extractor and a plugin whose output fails the validator. | Over-budget cases fail with `extract-budget`, `data.budget` names the budget, and `data.limit` holds its value. At-budget cases pass. The first-party failure is `extract-output-invalid`, and the plugin failure is `plugin-output-invalid`. |
| H46 | A run whose only documents are a docx file with one skipped embedded object, rendered in every output format, and the same file opened in the language server, as in [`binary-render-surfaces.json`](../../schemas/v3/conformance/plugin-protocol/binary-render-surfaces.json). | JSON, SARIF, `rdjsonl`, `codeclimate`, `junit`, `checkstyle`, `github`, `markdown` and `html` each carry the `extract-unsupported` notice with its code, its `info` level and the part name in its message. JSON, `rdjsonl`, `codeclimate`, `junit`, `checkstyle` and `github` also carry the document path, and SARIF, `markdown` and `html` carry none (section 5.5.4). The language server publishes one `lsp-binary-unchecked` warning on the document and no `extract-unsupported` diagnostic. The run exits 0. |

### 12.2 Plugin

| ID | Setup | Expected |
|---|---|---|
| P1 | Host sends `initialize` with a range that includes 1. | The reply lists hooks, features, limits and `protocolVersion` 1, and validates against `InitializeResult`. |
| P2 | Range 2 to 3. | `protocol-version-unsupported` with `data.supported`. |
| P3 | A request before `initialize`. | `not-initialized`. |
| P4 | Unknown method as request, and as notification. | `method-not-found`, and silence. |
| P5 | Params with unknown fields, `x-` keys, and unknown hook kinds in the host's list. | Processed normally. |
| P6 | A request for a hook id the plugin never declared. | `invalid-params`. |
| P7 | A batch with a document of invalid content. | One entry has `error`. The others stand. |
| P8 | The same request twice. | Equal results (pure and deterministic hooks). |
| P9 | `$/cancelRequest` for a running request, and for an unknown id. | Answer or `request-cancelled` within the grace period, and silence. |
| P10 | `shutdown`, then a request, then `exit`. | `null`, `invalid-request`, exit status 0. |
| P11 | `exit` with no `shutdown`. | Exit status 1. |
| P12 | End of input. | Exit at once. |
| P13 | A body at `maxMessageBytes` plus one. | The plugin does not read it as a message. It exits with status 1 and no partial output. |
| P14 | A run that logs a lot. | Standard output holds frames only. |
| P15 | Every non-error result. | Validates against its `$defs`. Spans are in range, on boundaries. |
| P16 | `offline: true` in `initialize` with a provider plugin. | The provider answers `offline` (-32007) and opens no connection. |
| P17 | A recipe plan. | Relative paths only. No write by the plugin. |
| P18 | A fixer request with selected findings. | Every edit names a finding index and lies inside that finding's span. |
| P19 | An initialize reply compared with the manifest. | Hooks, network and features are a subset of the manifest declaration. |
| P20 | A `binary-extractor/extract` request for each declared format, sent twice. | Each entry has one outcome. Spans lie inside `byte_length`, locators are unique within each result, and both results are equal. |
| P21 | A corrupt file in a declared format, an encrypted container, a declared format in a variant the plugin does not handle, and a valid container with no embedded source. The inputs are in [`binary-extractor-inputs.json`](../../schemas/v3/conformance/plugin-protocol/binary-extractor-inputs.json). | `extract-malformed`, `binary-encrypted`, `binary-input-declined` with `data.reason` `variant-unsupported`, and `no-source`. None is `empty`, and none is `extract-unsupported`. |
| P22 | A document whose segments do not fit `maxMessageBytes`. | That document gets `message-too-large`. The reply fits, and no segment is truncated. |
| P23 | The request in `binary-unknown-format.json`: one known format and one id the plugin does not know. | The plugin declines the unknown document with -32008 `binary-input-declined` and `data.reason` `unknown-format`, and answers the other. It does not answer `invalid-params`. |
| P24 | A file in a declared format with an embedded object the plugin does not read. | The result is `extracted` or `empty` with the object in `unsupported`. It carries no error number, and the host reports an `info` notice `extract-unsupported`. |
