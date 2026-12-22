# Protocol acceptance map

This page maps sentences of [plugin-protocol.md](../contract/plugin-protocol.md) to the cases of the protocol acceptance corpus. The corpus is the data under `crates/slopvac-plugins/tests/fixtures/protocol-acceptance/`. The harness is `crates/slopvac-plugins/tests/protocol_acceptance.rs`. Each case is a `.bin` file of raw bytes and a `.json` sidecar with the `kind`, the `expect` outcome and the quoted `contract` sentence.

The corpus holds what the contract says a reader accepts and refuses. It checks that moving the protocol codec, the strict JSON reader, the wire types and the reply validators into the `slopvac-plugin` crate changes no behaviour. The new crate implements `ProtocolReader`, and the corpus runs against it unchanged.

## Reading a sidecar

- `expect: accept` means the reader yields a valid result. `expect: refuse` names the `code` of the refusal. A per-document error counts as a refusal that carries the code of that error.
- `expect: host-disagrees` records `contract_says` and `host`, the host's outcome today. A reader that replaces the host's must give the `host` outcome. The disagreement itself goes to the contract owner (last section).
- `kind` is `frame`, `message` or `reply:<hook-kind>`. Four more kinds cover other contract shapes: `reply:error`, `reply:initialize`, `declaration`, and `path:document` with `path:resolve`.

## What the corpus does not cover

- The request id of a response against the pending request. The harness reads messages and results, not a live connection.
- The handshake checks that need a process for each case: the version range, the limit ceilings and the manifest comparison.
- Timers, cancellation and process teardown (H13 to H18, H32 and H33).
- Host-built requests, such as the base64 frame sizes of section 5.5.6.

## Framing (section 2.1)

64 cases.

| Contract sentence | Cases |
|---|---|
| `Content-Length` counts the body bytes. | `basic-frame`, `length-counts-bytes-not-chars`, `length-counts-chars-is-short`, `two-frames-in-one-read` |
| A reader accepts and ignores every header other than `Content-Length`. | `extra-header-before-length`, `extra-header-content-type`, `extra-header-empty-value`, `extra-header-unknown-name`, `three-frames-mixed-headers` |
| Lines end in `\r\n`. A bare `\n` is a framing error. | `header-bare-lf-all`, `header-bare-lf-blank-line`, `header-bare-lf-extra-line` |
| A header line has at most 1024 bytes, and a header block has at most 8 lines. | `header-block-8-lines-length-last`, `header-block-8-lines`, `header-block-9-lines-length-last`, `header-block-9-lines`, `header-line-1024-bytes`, `header-line-1025-bytes`, `header-line-2000-bytes` |
| Header names compare without regard to case. | `header-name-case-1`, `header-name-case-2`, `header-name-case-3` |
| A header line with no colon is a framing error. | `header-no-colon-first`, `header-no-colon` |
| A value that overflows either conversion, or that exceeds the limit, is a framing error. | `length-2-pow-32-small-limit`, `length-2-pow-63`, `length-many-digits`, `length-overflow-u64`, `length-u64-max` |
| `Content-Length` is required. It is a decimal number with no sign and no leading zeros, except for the single digit 0. | `length-arabic-indic-digit`, `length-decimal-point`, `length-double-zero`, `length-empty`, `length-exponent`, `length-fullwidth-digit`, `length-hex`, `length-inner-space`, `length-leading-zero`, `length-letters`, `length-minus-sign`, `length-minus-zero`, `length-plus-sign`, `length-plus-zero`, `length-underscore`, `zero-length-body` |
| A second `Content-Length` header, even with the same value, is a framing error. | `length-duplicate-different`, `length-duplicate-other-case`, `length-duplicate-same` |
| `Content-Length` is required. | `length-missing-empty-block`, `length-missing`, `two-frames-second-lacks-length` |
| A frame that arrives only in part when the deadline passes counts as no reply. | `partial-body-empty`, `partial-body-half`, `partial-body-one-byte-short`, `partial-header-mid-name`, `partial-header-no-blank-line`, `partial-header-no-final-lf`, `two-frames-second-is-partial` |
| The plugin writes nothing but frames to standard output. Any other byte there is a framing error. | `stray-blank-line-before-frame`, `stray-byte-after-frame`, `stray-crlf-after-frame`, `stray-nul-after-frame`, `stray-text-before-frame-no-eol`, `stray-text-before-frame` |

## Size cap (section 2.2)

15 cases.

| Contract sentence | Cases |
|---|---|
| \| `maxMessageBytes` \| 16 MiB (16777216) \| Body size. | `default-header-16-mib-plus-1` |
| A value that overflows either conversion, or that exceeds the limit, is a framing error. | `default-header-u64-max` |
| The floor is 64 KiB (65536). | `floor-body-at-65536`, `floor-header-65537-with-body`, `floor-header-65537` |
| A reader checks `Content-Length` before it allocates a buffer, and treats a value over the limit as a framing error. It stops there and does not read the body. | `limit-exact-small`, `limit-one-over-small`, `limit-zero-length-at-zero`, `pre-init-header-1-mib-plus-1` |
| A header line has at most 1024 bytes | `limit-ignores-headers` |
| the plugin may lower it in its reply, not raise it. The lower value binds both directions. | `lowered-limit-at-limit`, `lowered-limit-binds-reader` |
| Before `initialize` completes, no negotiated limit exists. Until then the host applies a 1 MiB body limit | `pre-init-body-at-1-mib`, `pre-init-header-1-mib-plus-1-with-body`, `pre-init-header-16-mib` |

## Strict JSON (section 2.1 and 2.2)

86 cases.

| Contract sentence | Cases |
|---|---|
| \| -32700 \| `parse-error` \| The body is not valid JSON. \| | `bad-escape`, `block-comment`, `empty-body`, `leading-comma`, `line-comment`, `missing-comma`, `raw-newline-in-string`, `raw-nul-in-string`, `raw-tab-in-string`, `short-unicode-escape`, `single-quoted-string`, `trailing-comma-array`, `trailing-comma-inner-object`, `trailing-comma-object`, `trailing-garbage`, `truncated-object`, `truncated-string`, `two-values`, `unquoted-key`, `whitespace-only-body` |
| The body is one JSON value in UTF-8 without a byte order mark. | `bom-char-inside-string`, `utf8-bom-prefix-and-space`, `utf8-bom-prefix` |
| \| JSON nesting depth \| 64 \| A reader rejects deeper values as a framing error. \| | `depth-5000-arrays`, `depth-5000-objects`, `depth-64-exact`, `depth-64-objects`, `depth-65-objects`, `depth-65`, `depth-unterminated-deep` |
| A duplicate key in an object is a framing error in v1, because readers disagree about which value wins. | `dup-key-by-escape`, `dup-key-deeply-nested`, `dup-key-different-case-is-not-a-dup`, `dup-key-empty-name`, `dup-key-in-array-element`, `dup-key-in-error-data`, `dup-key-in-result`, `dup-key-same-value`, `dup-key-top-level`, `same-key-in-sibling-objects-is-not-a-dup` |
| An integer outside ±(2^53-1), the range that JSON readers in every language keep exact, is invalid. | `integer-2-pow-53-minus-1`, `integer-2-pow-53`, `integer-2-pow-63`, `integer-beyond-i64`, `integer-beyond-u64`, `integer-digits-inside-string-are-text`, `integer-negative-2-pow-53-minus-1`, `integer-negative-2-pow-53`, `integer-out-of-range-error-code`, `integer-out-of-range-in-nested-array`, `integer-twenty-three-digits` |
| Signed values are valid where the schema allows them, such as the negative JSON-RPC error `code`. | `integer-negative-error-code-is-valid`, `plain-error-response` |
| The body is one JSON value in UTF-8 | `invalid-utf8-0xff`, `invalid-utf8-above-10ffff`, `invalid-utf8-in-key`, `invalid-utf8-lone-continuation`, `invalid-utf8-outside-strings`, `invalid-utf8-overlong-slash`, `invalid-utf8-overlong-three-byte`, `invalid-utf8-surrogate-encoded`, `invalid-utf8-truncated-sequence`, `plain-result`, `unicode-strings-and-escapes`, `utf16be-bom`, `utf16le-bom`, `utf16le-without-bom`, `utf32le-bom`, `valid-utf8-four-byte`, `valid-utf8-max-codepoint`, `whitespace-between-tokens` |
| score is finite and at least 0. | `number-bare-minus-in-result`, `number-exponent-no-digits-in-result`, `number-hex-in-result`, `number-huge-finite-float`, `number-infinity-in-result`, `number-leading-dot-in-result`, `number-leading-zero-in-result`, `number-lowercase-nan-in-result`, `number-nan-in-result`, `number-negative-infinity-in-result`, `number-negative-overflows`, `number-overflows-to-infinity`, `number-plus-sign-in-result`, `number-trailing-dot-in-result` |
| A field the schema types as an integer must parse as an integer: `1.0` and `1e2` are invalid. | `number-float-at-any-position-parses` |

## JSON-RPC envelope and methods (section 2 and 5.1)

54 cases.

| Contract sentence | Cases |
|---|---|
| Success or error response. | `error-null-is-not-an-error-object`, `id-missing-with-error`, `id-missing-with-result`, `neither-result-nor-error`, `result-and-error-together`, `result-response`, `result-scalar-is-valid-envelope` |
| Strings, null, fractions and larger values are invalid in v1. | `id-2-pow-53`, `id-array`, `id-bool`, `id-float`, `id-object`, `id-string` |
| `1.0` and `1e2` are invalid. | `id-exponent`, `id-float-one-point-zero` |
| Request ids are integers from 1 to 2^53-1. | `id-max-safe-integer`, `id-negative`, `id-one`, `id-zero` |
| id is null only when the sender could not read the request id, for example after a parse error. | `id-null-error-response` |
| A response with an id that matches no pending request is ignored and logged. | `id-null-with-result` |
| speaks JSON-RPC 2.0 to it over the plugin's standard input and output | `jsonrpc-1-0`, `jsonrpc-missing`, `jsonrpc-number`, `jsonrpc-wrong-case` |
| The v1 protocol has no plugin-to-host requests. | `method-binary-extractor-from-plugin-is-dropped`, `method-extractor-from-plugin-is-dropped`, `method-fixer-from-plugin-is-dropped`, `method-provider-from-plugin-is-dropped`, `method-recipe-from-plugin-is-dropped`, `method-reporter-from-plugin-is-dropped`, `method-scorer-from-plugin-is-dropped`, `method-tagger-from-plugin-is-dropped` |
| The lifecycle methods are `initialize`, `initialized`, `shutdown`, `exit` and `$/cancelRequest`. | `method-initialize-from-plugin-is-dropped`, `method-shutdown-from-plugin-is-dropped`, `notification-cancel-request-is-dropped`, `notification-exit-is-dropped`, `notification-initialized-is-dropped`, `notification-with-null-id`, `notification-without-params` |
| A key with the prefix `x-` is ignored everywhere. | `notification-private-x-method` |
| A reader drops an unknown `$/` notification and answers an unknown `$/` request with `method-not-found`. | `notification-unknown-dollar-is-dropped`, `request-unknown-dollar` |
| Any other unknown notification is dropped, and an unknown request gets `method-not-found` (-32601). | `notification-unknown-is-dropped`, `request-unknown-method` |
| The plugin finishes or abandons pending work, answers `null` | `result-null-is-valid` |
| \| H25 \| A top-level array, a duplicate key, a nesting depth of 65. \| Each is a framing error. \| | `top-level-array-batch-contract-text` |
| The body is a JSON object. | `top-level-array-batch`, `top-level-array-empty`, `top-level-array-of-two`, `top-level-scalar-null`, `top-level-scalar-number`, `top-level-scalar-string`, `top-level-scalar-true` |

## Ignored fields and `x-` keys (section 9)

36 cases.

| Contract sentence | Cases |
|---|---|
| A reason outside it is a protocol violation, and the host reports `plugin-output-invalid`. | `binary-decline-reason-closed-enum` |
| A breach of any budget is `extract-budget` (-32010). | `binary-error-known-budget-name` |
| It carries `x-slopvac-extensible`, so a later release may add a budget, and a reader keeps a name it does not know. | `binary-error-unknown-budget-name-is-kept` |
| Each document ends in exactly one outcome. | `binary-outcome-closed-enum` |
| Any other value, `null` included, is `plugin-output-invalid`. | `binary-segment-kind-closed-enum` |
| or `element` for an XML element. The set is closed. | `binary-segment-kind-element`, `binary-segment-kind-resource` |
| It is a slug of at most 64 characters. | `binary-segment-role-64-chars`, `binary-segment-role-65-chars`, `binary-segment-role-empty`, `binary-segment-role-uppercase` |
| The set is extensible (section 9), and a reader keeps a role it does not know. | `binary-segment-role-future-name-is-kept`, `binary-segment-role-unknown-is-kept` |
| A reader ignores a field it does not know, in every message and at every depth. | `binary-unknown-fields-everywhere`, `binary-unknown-fields-in-unsupported`, `declaration-unknown-fields-everywhere`, `extractor-unknown-fields-everywhere`, `fixer-unknown-fields-everywhere`, `message-unknown-fields-in-error-object`, `message-unknown-top-level-fields`, `provider-unknown-fields-everywhere`, `provider-unknown-fields-in-error-entry`, `recipe-unknown-fields-everywhere`, `reporter-unknown-fields`, `scorer-unknown-fields-everywhere`, `tagger-unknown-fields-everywhere` |
| A key with the prefix `x-` is ignored everywhere. | `binary-x-keys-in-error-entry`, `message-x-key-top-level`, `tagger-x-key-in-span-is-allowed`, `tagger-x-keys-everywhere` |
| it is an open object like every protocol message (section 9). | `binary-x-keys-in-span` |
| Half-open range [start, end) of byte offsets into the original file bytes, BOM included. | `extractor-span-with-unknown-key`, `fixer-span-with-unknown-key`, `tagger-span-with-unknown-key` |
| Any other unknown notification is dropped | `message-unknown-notification-with-params` |
| Closed enums such as `task`, `action` and `severity` stay closed, so a new value needs a new protocol version. | `recipe-action-closed-enum` |

## Absent against null (section 9 and 5.5.3)

29 cases.

| Contract sentence | Cases |
|---|---|
| A required field that is missing or has the wrong type makes the message invalid, however lenient the rest of the rules are. | `binary-error-null-with-outcome`, `binary-outcome-null`, `binary-segments-null-for-empty`, `binary-unsupported-locator-null`, `binary-unsupported-media-type-null`, `binary-unsupported-null`, `document-error-key-null`, `edits-key-null`, `recipe-content-null-for-remove`, `score-key-null`, `segment-text-null`, `segments-key-null`, `tags-key-null` |
| has six required fields and one optional field, `kind` | `binary-segment-kind-absent` |
| Any other value, `null` included, is `plugin-output-invalid`. | `binary-segment-kind-null` |
| empty and no-source carry none. | `binary-segments-absent-for-empty` |
| An entry with an outcome may list skipped content in unsupported | `binary-unsupported-absent` |
| locator, when present, the place inside it | `binary-unsupported-locator-absent` |
| media_type is the content type the container declares for it, when it declares one. | `binary-unsupported-media-type-absent` |
| A document entry may carry `error`. That fails the one document, and the run exits 2 for it. Other documents in the batch stand. | `document-error-key-absent` |
| Edits apply to the text the host sent. | `edits-key-absent` |
| An entry without `error` must carry `text` and `model`. | `provider-model-absent-with-error` |
| remove deletes the file or the block. | `recipe-content-absent-for-remove` |
| content is required for write and merge. | `recipe-content-empty-string-for-write`, `recipe-content-null-for-write` |
| score is finite and at least 0. The scale belongs to the scorer | `score-key-absent` |
| text is the converted text when it differs from the source bytes in span | `segment-text-absent` |
| Segments are in source order and do not overlap. | `segments-key-absent` |
| Context tags with a span, a confidence and evidence. | `tags-key-absent` |

## Method and result shapes (section 4 and 5.1)

157 cases.

| Contract sentence | Cases |
|---|---|
| A required field that is missing or has the wrong type makes the message invalid, however lenient the rest of the rules are. | `declaration-as-positional-array`, `extractor-segment-as-positional-array`, `extractor-segment-missing-context`, `extractor-segment-missing-span`, `extractor-segment-text-number`, `extractor-segments-not-array`, `fixer-edit-as-positional-array`, `fixer-edit-not-an-object`, `fixer-edits-not-array`, `initialize-result-hook-missing-id`, `initialize-result-hook-missing-kind`, `initialize-result-hooks-not-array`, `initialize-result-missing-capabilities-features-optional`, `initialize-result-missing-capabilities-features-required`, `initialize-result-missing-capabilities-features`, `initialize-result-missing-capabilities-hooks`, `initialize-result-missing-capabilities-requiresnetwork`, `initialize-result-missing-capabilities`, `initialize-result-missing-limits-maxbatchdocuments`, `initialize-result-missing-limits-maxinflight`, `initialize-result-missing-limits-maxmessagebytes`, `initialize-result-missing-limits`, `initialize-result-missing-plugininfo-name`, `initialize-result-missing-plugininfo-version`, `initialize-result-missing-plugininfo`, `initialize-result-missing-protocolversion`, `initialize-result-plugin-info-as-positional-array`, `initialize-result-required-features-null`, `provider-entry-error-malformed`, `provider-result-not-an-object`, `provider-results-missing`, `recipe-action-missing`, `recipe-file-as-positional-array`, `recipe-files-missing`, `recipe-files-not-array`, `recipe-path-missing`, `recipe-path-not-string`, `reporter-missing-media-type`, `reporter-missing-output`, `reporter-output-not-string`, `reporter-output-null`, `reporter-result-array`, `reporter-result-as-positional-array`, `reporter-result-empty-object`, `scorer-results-missing`, `tagger-confidence-array`, `tagger-confidence-bool`, `tagger-confidence-null`, `tagger-confidence-string`, `tagger-result-array`, `tagger-result-not-an-object`, `tagger-result-null`, `tagger-results-missing`, `tagger-results-not-array`, `tagger-tag-as-positional-array`, `tagger-tag-evidence-not-string`, `tagger-tag-missing-confidence`, `tagger-tag-missing-evidence`, `tagger-tag-missing-kind`, `tagger-tag-missing-span`, `tagger-tag-not-an-object` |
| It states `network`, every hook the plugin may offer, and the features it may require or request. | `declaration-binary-extractor-formats`, `declaration-minimal`, `declaration-missing-features`, `declaration-missing-hooks`, `declaration-missing-network`, `declaration-network-null` |
| The list is required for this kind. | `declaration-binary-extractor-without-formats`, `initialize-result-binary-hook-formats-duplicate`, `initialize-result-binary-hook-formats-empty`, `initialize-result-binary-hook-formats-missing`, `initialize-result-binary-hook-formats-not-strings`, `initialize-result-binary-hook-formats-null`, `initialize-result-binary-hook-formats-number`, `initialize-result-binary-hook-formats-string`, `initialize-result-hook-formats-null-on-binary` |
| A reader ignores a field it does not know, in every message and at every depth. | `declaration-unknown-fields-ignored`, `initialize-result-unknown-fields-everywhere` |
| Plugin-defined formats are not part of 3.0. A hook may declare only ids from this list. The host validates the manifest before spawn and refuses a manifest that declares any other id | `declaration-unlisted-format` |
| A hook may declare only ids from this list. | `declaration-uppercase-format` |
| Segments are in source order and do not overlap. | `extractor-empty-segments`, `extractor-two-segments-in-source-order` |
| context labels the region, for example prose or code. | `extractor-segment-context-uppercase`, `tagger-tag-kind-empty`, `tagger-tag-kind-leading-digit`, `tagger-tag-kind-uppercase`, `tagger-tag-kind-with-hyphen-and-digit` |
| text is the converted text when it differs from the source bytes in span | `extractor-segment-empty-text-is-text`, `extractor-segment-with-text`, `extractor-segment-without-text` |
| Edits apply to the text the host sent. | `fixer-empty-edits`, `fixer-no-edits-key`, `fixer-one-edit` |
| The reply fixes the protocol version, the hooks, the features and the limits. | `initialize-result-all-hook-kinds`, `initialize-result-features`, `initialize-result-minimal` |
| Optional capability name. | `initialize-result-feature-name-uppercase`, `initialize-result-feature-names-duplicate` |
| For other kinds formats is an unknown field and a reader ignores it. | `initialize-result-hook-formats-null-on-other`, `initialize-result-other-hook-formats-duplicate-is-ignored`, `initialize-result-other-hook-formats-empty-is-ignored`, `initialize-result-other-hook-formats-missing-is-ignored`, `initialize-result-other-hook-formats-null-is-ignored`, `initialize-result-other-hook-formats-number-is-ignored` |
| Plugin-local hook identifier. | `initialize-result-hook-id-empty`, `initialize-result-hook-id-uppercase` |
| A field the schema types as an integer must parse as an integer | `initialize-result-limit-float`, `initialize-result-version-float` |
| The floor is 64 KiB (65536). | `initialize-result-limit-max-batch-documents-zero`, `initialize-result-limit-max-in-flight-zero`, `initialize-result-limit-max-message-bytes-below-floor` |
| Fields for sizes, counts, spans and finding indices also require 0 or more | `initialize-result-limit-negative` |
| Integer, string and boolean fields are strict, as JSON types are | `initialize-result-network-string`, `initialize-result-version-string` |
| Program name and version of the host or the plugin. | `initialize-result-plugin-name-empty` |
| Protocol version. An integer of 1 or more, with no upper bound. | `initialize-result-protocol-version-negative`, `initialize-result-protocol-version-zero` |
| A name that is neither registered nor prefixed is ignored as unknown, and as a required feature it stops the load. | `initialize-result-unknown-feature-name-shape` |
| A reply that lists a format the manifest does not list for the same hook is `plugin-declaration-mismatch` (section 4.3). | `initialize-result-unknown-format-id-is-decoded` |
| A hook kind that the host does not know is ignored. | `initialize-result-unknown-hook-kind-is-ignored` |
| A name with the prefix `x-` is a private extension. Two parties may agree on one. | `initialize-result-x-feature-names` |
| An entry without `error` must carry `text` and `model`. | `provider-completion-empty-model`, `provider-completion-empty-text`, `provider-completion-missing-model`, `provider-completion-missing-text`, `provider-completion-model-not-string`, `provider-completion-model-null`, `provider-completion-text-not-string`, `provider-entry-with-error-and-text`, `provider-one-completion` |
| A provider refused the call because offline mode is on. | `provider-entry-with-error-needs-no-text` |
| Closed enums such as `task`, `action` and `severity` stay closed, so a new value needs a new protocol version. | `recipe-action-unknown`, `recipe-action-uppercase` |
| The plan. | `recipe-empty-plan`, `recipe-write-file` |
| merge replaces a block that carries a slopvac marker and creates the file otherwise. | `recipe-merge-with-content` |
| content is required for write and merge. | `recipe-merge-without-content`, `recipe-write-without-content` |
| remove deletes the file or the block. | `recipe-remove-with-content-is-allowed`, `recipe-remove-without-content` |
| Rendered text. | `reporter-empty-output`, `reporter-output-and-media-type` |
| score is finite and at least 0. The scale belongs to the scorer | `scorer-no-score`, `scorer-one-score` |
| Context tags with a span, a confidence and evidence. | `tagger-confidence-0-5`, `tagger-confidence-0`, `tagger-confidence-1-0001`, `tagger-confidence-1`, `tagger-confidence-100`, `tagger-confidence-1e300`, `tagger-confidence-2`, `tagger-confidence-neg-0-0001`, `tagger-confidence-neg-1`, `tagger-empty-tags`, `tagger-tag-all-fields` |
| A missing or extra entry, or a duplicate id, makes the whole result invalid (`plugin-output-invalid`). | `tagger-results-empty-for-one-document` |
| Tags may overlap and may arrive in any order. | `tagger-two-tags-overlapping` |

## Binary-extractor shapes (section 5.5)

148 cases.

| Contract sentence | Cases |
|---|---|
| A required field that is missing or has the wrong type makes the message invalid, however lenient the rest of the rules are. | `binary-span-as-positional-array`, `context-missing`, `error-object-malformed`, `error-object-not-an-object`, `locator-missing`, `part-missing`, `role-missing`, `span-missing-end`, `span-missing`, `span-string-start`, `text-missing`, `unsupported-entry-without-part` |
| `context` \| A context tag, as for `extractor`. | `context-empty`, `context-uppercase` |
| outcome extracted carries one or more segments in reading order; empty and no-source carry none. | `empty-with-empty-segments-array`, `empty-with-segments`, `extracted-with-empty-segments`, `extracted-without-segments-key`, `no-source-with-empty-segments-array`, `no-source-with-segments` |
| An entry with an outcome may list skipped content in unsupported, which the host reports as extract-unsupported notices; an entry with an error may not. | `empty-with-unsupported`, `entry-with-unsupported-and-error`, `extracted-with-unsupported`, `unsupported-empty-array` |
| \| `empty` \| A valid file of the format with no prose, such as a docx file with no text. \| | `empty` |
| Each entry carries exactly one of outcome or error. | `entry-with-neither-outcome-nor-error`, `entry-with-only-segments`, `entry-with-outcome-and-error`, `entry-with-segments-and-error`, `error-with-segments-sibling-is-mixed` |
| `data.budget` names the budget, and `data.limit` holds its value from the table. | `error-budget-in-flight`, `error-budget-locator`, `error-budget-part`, `error-budget-segments`, `error-budget-text` |
| Both are named fields in the error data, and a reader never parses them from the message. | `error-budget-limit-negative`, `error-budget-limit-string`, `error-budget-missing-data`, `error-budget-missing-limit`, `error-budget-missing-name` |
| The escaped form is at most 3072 characters, the bound of the report's `origin.locator`. A longer one breaches `locator` with `data.limit` 3072. | `error-budget-locator-escaped-limit`, `locator-1024-percent-escapes-to-3072`, `locator-escaped-3069-chars`, `locator-escaped-3072-chars-exactly`, `locator-escaped-3078-chars` |
| A reason outside it is a protocol violation, and the host reports `plugin-output-invalid`. | `error-declined-reason-case`, `error-declined-reason-null`, `error-declined-reason-number`, `error-declined-reason-unknown` |
| The reasons form the closed [`BinaryDeclineReason`](../../schemas/v3/plugin-protocol.schema.json#/$defs/BinaryDeclineReason) enum. | `error-declined-reason-missing` |
| \| `declined` \| The extractor reads none of the document. | `error-declined-unknown-format` |
| `variant-unsupported` for a listed format in a variant it does not handle | `error-declined-variant-unsupported` |
| \| -32006 \| `document-invalid` \| | `error-document-invalid` |
| \| `encrypted` \| The container is encrypted or protected by a password. | `error-encrypted` |
| `extract-unsupported` always means a skipped part. It is never a per-document error, and the schema rejects it as one. | `error-extract-unsupported-is-never-an-error`, `error-extract-unsupported-with-budget-number` |
| \| -32603 \| `internal-error` \| | `error-internal` |
| A numeric code never changes meaning. | `error-label-without-number-meaning`, `error-number-decides-not-label` |
| \| `malformed` \| Bytes that break the format | `error-malformed` |
| A plugin whose reply would not fit answers one or more documents with `message-too-large` (-32004) in place of their segments | `error-message-too-large` |
| The plugin may add codes from -32050 to -32099 for its own use if it also sets `data.slopvac_code`, and the host treats them as `internal-error`. | `error-plugin-range-is-internal` |
| \| -32005 \| `request-cancelled` \| | `error-request-cancelled` |
| A reader ignores a field it does not know, in every message and at every depth. | `error-with-extra-data-fields-still-fails-the-document` |
| \| `extracted` \| The file holds prose. \| | `extracted-one-segment` |
| Segments arrive in the reading order of the format | `extracted-two-segments` |
| The locator is at most 1024 characters as the extractor sent it. A longer one breaches `locator` with `data.limit` 1024. | `locator-1024-chars`, `locator-1025-chars` |
| Unicode code points of the form that breached | `locator-1024-multibyte-chars`, `locator-1025-multibyte-chars` |
| The locator alone identifies a segment. It is unique within one document result, across all parts | `locator-duplicate-different-part`, `locator-duplicate-same-part`, `part-duplicate-with-different-locator-is-fine` |
| `part` and `locator` each hold 1 to 1024 characters (section 5.5.5). | `locator-empty`, `part-empty` |
| A percent sign or an ASCII control character becomes 3 characters, and U+2028 becomes 9 | `locator-percent-and-line-separators-under-the-cap` |
| the extractor folds the part into the locator | `locator-same-with-folded-part-is-unique` |
| Neither may hold a control character (U+0000 to U+001F, U+007F to U+009F) or a bidirectional control (U+061C, U+200E, U+200F, U+202A to U+202E, U+2066 to U+2069). | `locator-with-allowed-after-pdi`, `locator-with-allowed-before-lre`, `locator-with-allowed-last-c1-neighbour`, `locator-with-allowed-line-separator`, `locator-with-allowed-nbsp`, `locator-with-allowed-percent`, `locator-with-allowed-space`, `locator-with-allowed-zero-width-space`, `locator-with-alm`, `locator-with-c1-end`, `locator-with-c1-start`, `locator-with-del`, `locator-with-lre`, `locator-with-lri`, `locator-with-lrm`, `locator-with-nel`, `locator-with-newline`, `locator-with-nul`, `locator-with-pdi`, `locator-with-rlm`, `locator-with-rlo`, `locator-with-soh`, `locator-with-tab`, `locator-with-us`, `part-with-alm`, `part-with-c1-end`, `part-with-c1-start`, `part-with-del`, `part-with-lre`, `part-with-lri`, `part-with-lrm`, `part-with-nel`, `part-with-newline`, `part-with-nul`, `part-with-pdi`, `part-with-rlm`, `part-with-rlo`, `part-with-soh`, `part-with-tab`, `part-with-us` |
| \| `no-source` \| A valid container with no embedded source for the format | `no-source` |
| \| `part` \| Part name \| 1024 characters \| Unicode code points \| | `part-1024-chars`, `part-1025-chars`, `part-1025-multibyte-chars` |
| `start` is at most `end`, and `end` is at most `byte_length`. The host checks both bounds, and a breach is `plugin-output-invalid`. | `span-byte-length-1000-end-1000`, `span-byte-length-zero-empty-span`, `span-byte-length-zero-one-byte`, `span-empty-at-end`, `span-empty-at-start`, `span-end-max-safe-integer`, `span-end-one-past`, `span-middle`, `span-second-segment-out-of-bounds`, `span-start-after-end`, `span-start-one-after-end`, `span-start-past-file`, `span-whole-file` |
| A field the schema types as an integer must parse as an integer | `span-float-end` |
| Fields for sizes, counts, spans and finding indices also require 0 or more | `span-negative-end`, `span-negative-start` |
| `1.0` and `1e2` are invalid. | `span-one-point-zero` |
| Two or more segments may share one span, and spans may overlap. | `span-overlapping-segments`, `span-shared-by-two-segments` |
| at least one character long. | `text-empty`, `text-single-character` |
| both follow the BinarySegment length and character rules. | `unsupported-locator-control-char`, `unsupported-part-1025-chars`, `unsupported-part-empty` |
| The optional `media_type` of a BinaryDocument and of a BinaryUnsupported entry is at most 1024 characters | `unsupported-media-type-1024-chars` |
| A longer value fails schema validation. | `unsupported-media-type-1025-chars` |
| media_type is the content type the container declares for it, when it declares one. | `unsupported-media-type-empty` |

## Id echo (section 5.3)

42 cases.

| Contract sentence | Cases |
|---|---|
| A missing or extra entry, or a duplicate id, makes the whole result invalid (`plugin-output-invalid`). | `all-documents-missing`, `binary-no-entry`, `binary-two-entries-for-one-document`, `duplicate-document-id`, `duplicate-id-instead-of-second`, `extra-document`, `one-document-missing`, `one-unrequested-instead-of-requested` |
| A result holds exactly one entry per document, and each entry echoes the document `id`. | `binary-document-id-other-than-requested`, `binary-id-echoed`, `id-case-differs`, `id-echoed-for-extractor`, `id-echoed-for-fixer`, `id-echoed-for-scorer`, `id-empty`, `id-key-named-id`, `id-missing`, `id-null`, `id-number`, `id-with-trailing-space`, `two-documents-in-order` |
| A document entry may carry `error`. That fails the one document, and the run exits 2 for it. Other documents in the batch stand. | `document-error-malformed-object`, `document-error-with-tags-still-fails`, `one-document-fails-others-stand` |
| \| -32007 \| `offline` \| | `document-error-offline-code` |
| \| -32004 \| `message-too-large` \| | `document-error-too-large` |
| \| -32006 \| `document-invalid` \| | `document-error-with-binary-code` |
| The host rejects every edit of a document when one edit names a missing finding, lies outside its finding span, or overlaps another edit. | `fixer-one-document-edits-rejected-others-stand` |
| Other documents in the batch stand. | `one-document-output-invalid-others-stand` |
| \| H12 \| Per-document `error` in a batch of three. \| The other two stand. The run exits 2. \| | `one-of-three-fails-two-stand` |
| The `item` of each entry must match exactly one requested item. A missing, extra, or duplicate item makes the whole result invalid | `provider-item-duplicate-with-third`, `provider-item-duplicate`, `provider-item-empty`, `provider-item-extra`, `provider-item-key-absent`, `provider-item-missing`, `provider-item-number`, `provider-one-item-fails-other-stands`, `provider-two-items-in-order`, `provider-two-items-reversed` |
| the host does not guess a match by position or text. | `provider-item-matched-by-text-not-position` |
| Order does not matter, because the host matches by id. | `two-documents-reversed` |

## Spans (section 5.4)

73 cases.

| Contract sentence | Cases |
|---|---|
| Segments are in source order and do not overlap. | `extractor-segments-identical-spans`, `extractor-segments-out-of-order`, `extractor-segments-overlapping` |
| A span must lie inside the text and on character boundaries. The host drops a span that does not. It counts that as `plugin-output-invalid` | `segment-span-empty`, `segment-span-inside-char`, `segment-span-past-end`, `segment-span-whole-text`, `tag-span-bom-not-at-start-is-text`, `tag-span-bom-not-at-start-whole-char`, `tag-span-both-inside-char`, `tag-span-empty-at-end`, `tag-span-empty-at-start`, `tag-span-empty-on-boundary`, `tag-span-end-far-past-text`, `tag-span-end-inside-char`, `tag-span-end-past-text`, `tag-span-four-byte-char-0-0`, `tag-span-four-byte-char-0-2`, `tag-span-four-byte-char-0-4`, `tag-span-four-byte-char-1-4`, `tag-span-four-byte-char-2-2`, `tag-span-four-byte-char-4-4`, `tag-span-on-empty-text-empty`, `tag-span-on-empty-text-past`, `tag-span-on-multibyte-char`, `tag-span-start-inside-char`, `tag-span-start-past-text`, `tag-span-three-byte-char-0-3`, `tag-span-three-byte-char-1-1`, `tag-span-three-byte-char-2-3`, `tag-span-two-tags-one-bad`, `tag-span-whole-text` |
| It does not fall between the CR and LF of one CRLF. | `segment-span-inside-crlf`, `tag-span-cr-then-crlf-between-cr-cr-ok`, `tag-span-cr-then-crlf-between-cr-lf`, `tag-span-crlf-0-1`, `tag-span-crlf-0-2`, `tag-span-crlf-0-3`, `tag-span-crlf-0-4`, `tag-span-crlf-1-2`, `tag-span-crlf-1-3`, `tag-span-crlf-2-2`, `tag-span-crlf-2-3`, `tag-span-crlf-2-4`, `tag-span-crlf-3-4`, `tag-span-crlf-empty-between-cr-lf`, `tag-span-crlf-pairs-boundary`, `tag-span-crlf-second-pair-inside`, `tag-span-crlf-whole`, `tag-span-lf-then-cr-between-ok`, `tag-span-lone-cr-end` |
| `start <= end`, and both are valid offsets. | `segment-span-start-after-end`, `tag-span-start-after-end` |
| It is not inside the BOM (offsets 1 and 2 of a BOM file). | `tag-span-bom-0-1`, `tag-span-bom-0-2`, `tag-span-bom-0-3`, `tag-span-bom-0-4`, `tag-span-bom-1-1`, `tag-span-bom-1-4`, `tag-span-bom-2-2`, `tag-span-bom-2-4`, `tag-span-bom-3-3`, `tag-span-bom-3-4` |
| A combining mark is its own code point. | `tag-span-combining-mark-split-is-valid` |
| A field the schema types as an integer must parse as an integer | `tag-span-float-end` |
| `1.0` and `1e2` are invalid. | `tag-span-float-one-point-zero` |
| A required field that is missing or has the wrong type makes the message invalid, however lenient the rest of the rules are. | `tag-span-missing-end`, `tag-span-missing-start`, `tag-span-null-start`, `tag-span-string-end`, `tagger-span-as-positional-array` |
| Fields for sizes, counts, spans and finding indices also require 0 or more | `tag-span-negative-end`, `tag-span-negative-start` |

## Edits outside the finding envelope (section 5.2)

47 cases.

| Contract sentence | Cases |
|---|---|
| Each edit names one of them by index in `finding` and must lie inside that finding's span, endpoints included. A zero-width edit at the start or end of the span counts as inside. | `edit-covers-its-finding`, `edit-in-both-findings`, `edit-inside-its-finding`, `edit-on-finding-that-ends-at-text-end`, `edit-one-byte-before-start`, `edit-one-byte-past-end`, `edit-second-finding`, `edit-span-past-the-text`, `edit-text-empty-is-a-deletion`, `edits-disjoint-in-the-same-finding`, `edits-out-of-order-but-disjoint`, `finding-with-empty-span-allows-zero-width-edit`, `finding-with-empty-span-refuses-wider-edit`, `two-zero-width-edits-in-different-places`, `zero-width-edit-at-finding-end`, `zero-width-edit-at-finding-start`, `zero-width-edit-inside-finding`, `zero-width-edit-one-byte-after-end`, `zero-width-edit-one-byte-before-start`, `zero-width-edit-second-finding-start` |
| \| H27 \| Edit in a fixer result outside its finding span, with a missing finding index, with an index past the findings, and a whole-file edit. | `edit-covers-the-whole-file` |
| The host rejects every edit of a document when one edit names a missing finding, lies outside its finding span, or overlaps another edit. | `edit-finding-index-far-past`, `edit-finding-index-past-the-findings`, `edit-in-the-other-finding`, `edits-adjacent-do-not-overlap`, `edits-from-two-findings-overlap`, `edits-from-two-findings-that-overlap-are-in-envelope-individually`, `edits-identical-span`, `edits-nested`, `edits-overlap`, `no-findings-sent-any-edit-is-refused`, `no-findings-sent-no-edits`, `one-bad-edit-last-rejects-every-edit`, `one-bad-edit-rejects-every-edit` |
| A field the schema types as an integer must parse as an integer | `edit-finding-index-float` |
| A required field that is missing or has the wrong type makes the message invalid, however lenient the rest of the rules are. | `edit-finding-index-missing`, `edit-finding-index-string`, `edit-span-missing`, `edit-text-missing`, `edit-text-null` |
| Fields for sizes, counts, spans and finding indices also require 0 or more | `edit-finding-index-negative` |
| `1.0` and `1e2` are invalid. | `edit-finding-index-one-point-zero` |
| A span must lie inside the text and on character boundaries. The host drops a span that does not. It counts that as `plugin-output-invalid` | `edit-span-inside-a-character-1`, `edit-span-on-character-boundary` |
| It does not fall between the CR and LF of one CRLF. | `edit-span-inside-crlf` |
| `start <= end`, and both are valid offsets. | `edit-span-start-after-end` |
| A key with the prefix `x-` is ignored everywhere. | `edit-x-key-in-span-is-ignored` |

## Path checks (section 8)

59 cases.

| Contract sentence | Cases |
|---|---|
| It is relative, and has no `..` segment, no drive letter and no backslash. | `document-path-dotdot-escape`, `document-path-dotdot-inside`, `recipe-path-refused-backslash-dotdot`, `recipe-path-refused-backslash-leading`, `recipe-path-refused-backslash`, `recipe-path-refused-dotdot-after-dot`, `recipe-path-refused-dotdot-leading`, `recipe-path-refused-dotdot-middle`, `recipe-path-refused-dotdot-trailing`, `recipe-path-refused-dotdot-twice`, `recipe-path-refused-dotdot`, `recipe-path-refused-drive-backslash`, `recipe-path-refused-drive-lowercase`, `recipe-path-refused-drive-relative`, `recipe-path-refused-drive-slash`, `recipe-path-refused-empty`, `recipe-path-refused-unc`, `resolve-backslash`, `resolve-drive-letter` |
| A granted `path` is relative to the project root. For standard input it is `<stdin>`, and for a file outside the root it is `<external>/<file name>` | `document-path-inside-root-nested`, `document-path-inside-root`, `document-path-root-with-trailing-name-only`, `document-path-sibling-with-shared-prefix`, `document-path-stdin` |
| The host omits the project root, the home directory and the cache directory. | `document-path-never-shows-the-root` |
| \| H21 \| A document with a path outside the root, and `document-path` granted. \| The plugin sees `<external>/<file name>`. \| | `document-path-outside-root` |
| Schema patterns are a first filter and not a boundary. The host check is the boundary. | `recipe-path-host-stricter-colon-inside-name`, `recipe-path-host-stricter-dot-segment-middle`, `recipe-path-host-stricter-dot-segment`, `recipe-path-host-stricter-empty-segment`, `recipe-path-host-stricter-reserved-device-name`, `recipe-path-host-stricter-trailing-dot`, `recipe-path-host-stricter-trailing-slash`, `recipe-path-host-stricter-trailing-space` |
| Only recipes return paths. Each is relative to the project root with the same restrictions. | `recipe-path-ok-bare-name`, `recipe-path-ok-deep`, `recipe-path-ok-digits`, `recipe-path-ok-dot-directory`, `recipe-path-ok-dotfile`, `recipe-path-ok-double-dot-inside-name`, `recipe-path-ok-double-dot-suffix-name`, `recipe-path-ok-long-segment`, `recipe-path-ok-nested`, `recipe-path-ok-spaces`, `recipe-path-ok-two-files`, `recipe-path-ok-unicode`, `recipe-path-ok-uppercase` |
| \| H22 \| A recipe returns an absolute path, a `..` path, and a symlink target outside the root. \| All three are refused. Nothing is written. \| | `recipe-path-refused-absolute`, `recipe-path-refused-root-only`, `recipe-path-refused-when-one-of-two-bad`, `resolve-absolute-path`, `resolve-dotdot-through-existing-dir`, `resolve-dotdot`, `resolve-symlink-leaving-the-root` |
| The host also resolves symlinks and refuses any path that leaves the root, and refuses to write through a symlink that points out of it. | `resolve-inside-new-file`, `resolve-symlink-itself-leaving-the-root`, `resolve-symlink-leaving-deep`, `resolve-symlink-staying-inside`, `resolve-top-level-new-file` |

## Score range (section the ScoreResult schema)

41 cases.

| Contract sentence | Cases |
|---|---|
| score is finite and at least 0. The scale belongs to the scorer | `score-absent`, `score-array`, `score-exponent-form`, `score-false`, `score-fifty`, `score-fraction`, `score-in-message-infinity`, `score-in-message-nan`, `score-in-message-negative-infinity`, `score-in-message-overflow`, `score-just-above-one-hundred`, `score-large-float`, `score-max-safe-integer`, `score-million`, `score-minus-hundred`, `score-minus-large-float`, `score-minus-max-safe`, `score-minus-million`, `score-minus-one`, `score-minus-point-five`, `score-minus-tiny`, `score-negative-zero-int`, `score-negative-zero`, `score-ninety-nine-point-nine`, `score-null`, `score-object`, `score-one-hundred-float`, `score-one-hundred-one`, `score-one-hundred`, `score-one`, `score-string-empty`, `score-string`, `score-thousand`, `score-tiny-positive`, `score-true`, `score-two-documents-one-above-hundred`, `score-zero` |
| Other documents in the batch stand. | `score-two-documents-one-negative` |
| A document entry may carry `error`. That fails the one document, and the run exits 2 for it. Other documents in the batch stand. | `score-with-document-error-instead`, `score-with-error-and-score`, `score-with-negative-and-error` |

## Error objects (section 10)

54 cases.

| Contract sentence | Cases |
|---|---|
| Errors use the JSON-RPC error object. | `error-array`, `error-message-missing`, `error-message-not-string`, `error-not-an-object` |
| \| -32001 \| `protocol-version-unsupported` \| | `error-code-32001-protocol-version-unsupported` |
| \| -32002 \| `required-feature-missing` \| | `error-code-32002-required-feature-missing` |
| \| -32003 \| `not-initialized` \| | `error-code-32003-not-initialized` |
| \| -32004 \| `message-too-large` \| | `error-code-32004-message-too-large` |
| \| -32005 \| `request-cancelled` \| | `error-code-32005-request-cancelled` |
| \| -32006 \| `document-invalid` \| | `error-code-32006-document-invalid` |
| \| -32007 \| `offline` \| | `error-code-32007-offline` |
| \| -32008 \| `binary-input-declined` \| | `error-code-32008-binary-input-declined` |
| \| -32009 \| `extract-malformed` \| | `error-code-32009-extract-malformed` |
| \| -32010 \| `extract-budget` \| | `error-code-32010-extract-budget` |
| \| -32011 \| `binary-encrypted` \| | `error-code-32011-binary-encrypted` |
| The plugin may add codes from -32050 to -32099 for its own use if it also sets `data.slopvac_code`, and the host treats them as `internal-error`. | `error-code-32050-plugin-range`, `error-code-32075-plugin-range`, `error-code-32099-plugin-range` |
| \| -32600 \| `invalid-request` \| | `error-code-32600-invalid-request` |
| \| -32601 \| `method-not-found` \| | `error-code-32601-method-not-found` |
| \| -32602 \| `invalid-params` \| | `error-code-32602-invalid-params` |
| \| -32603 \| `internal-error` \| | `error-code-32603-internal-error` |
| \| -32700 \| `parse-error` \| | `error-code-32700-parse-error` |
| A field the schema types as an integer must parse as an integer | `error-code-float` |
| Errors use the JSON-RPC error object. `code` is numeric. | `error-code-missing`, `error-code-null`, `error-code-string` |
| A numeric code never changes meaning. | `error-code-outside-slopvac-range`, `error-code-positive`, `error-label-lies-about-number`, `error-numeric-code-beats-plugin-label` |
| The host reserves the rest of the range. | `error-code-unlisted-in-slopvac-range` |
| `data.slopvac_code` is the stable kebab-case string that policies.md section 3.5 requires, and the schema requires it on every error a plugin sends. | `error-data-array`, `error-data-missing`, `error-data-not-object`, `error-data-null`, `error-label-double-hyphen`, `error-label-empty`, `error-label-leading-digit`, `error-label-leading-hyphen-segment`, `error-label-leading-hyphen`, `error-label-missing`, `error-label-newline`, `error-label-non-ascii`, `error-label-not-a-string`, `error-label-space`, `error-label-trailing-hyphen`, `error-label-underscore`, `error-label-uppercase` |
| A reader ignores a field it does not know, in every message and at every depth. | `error-data-extra-fields-ignored` |
| A duplicate key in an object is a framing error in v1, because readers disagree about which value wins. | `error-duplicate-key-is-framing` |
| `data.slopvac_code` is the stable kebab-case string | `error-label-with-digits`, `error-label-x-prefix-kebab` |
| Messages are not an interface. | `error-message-empty-is-fine` |

## Host disagreements

Every case below has `expect: host-disagrees`.

| Case | Contract says | Host does | Note |
|---|---|---|---|
| `binary-span-as-positional-array` | refuse plugin-output-invalid | accept | The shape is an object (`type: object` in the schema), but the host decodes its typed messages with serde derive, which also takes the positional array form, so this array is accepted. |
| `declaration-as-positional-array` | refuse plugin-output-invalid | accept | The shape is an object (`type: object` in the schema), but the host decodes its typed messages with serde derive, which also takes the positional array form, so this array is accepted. |
| `extractor-segment-as-positional-array` | refuse plugin-output-invalid | accept | The shape is an object (`type: object` in the schema), but the host decodes its typed messages with serde derive, which also takes the positional array form, so this array is accepted. |
| `extractor-segments-identical-spans` | refuse plugin-output-invalid | accept | The schema states the order and non-overlap of an extractor's segments as a fact about its result. The host does not check either. |
| `extractor-segments-out-of-order` | refuse plugin-output-invalid | accept | The schema states the order and non-overlap of an extractor's segments as a fact about its result. The host does not check either. |
| `extractor-segments-overlapping` | refuse plugin-output-invalid | accept | The schema states the order and non-overlap of an extractor's segments as a fact about its result. The host does not check either. |
| `extractor-span-with-unknown-key` | refuse plugin-output-invalid | accept | common.schema.json defines Span with additionalProperties false (only `x-` keys are allowed), and the BinarySpan description calls the binary span 'open' by contrast. Section 9 says a reader ignores unknown fields 'in every message and at every depth'. The two contract texts disagree; the host ignores the key. |
| `fixer-edit-as-positional-array` | refuse plugin-output-invalid | accept | The shape is an object (`type: object` in the schema), but the host decodes its typed messages with serde derive, which also takes the positional array form, so this array is accepted. |
| `fixer-span-with-unknown-key` | refuse plugin-output-invalid | accept | common.schema.json defines Span with additionalProperties false (only `x-` keys are allowed), and the BinarySpan description calls the binary span 'open' by contrast. Section 9 says a reader ignores unknown fields 'in every message and at every depth'. The two contract texts disagree; the host ignores the key. |
| `initialize-result-feature-name-uppercase` | refuse plugin-output-invalid | accept | FeatureName is `^[a-z][a-z0-9-]*` or `^x-[a-z0-9-]+`. The host compares names with the manifest later. |
| `initialize-result-feature-names-duplicate` | refuse plugin-output-invalid | accept | The schema sets uniqueItems on both feature lists; the host does not check. |
| `initialize-result-hook-id-empty` | refuse plugin-output-invalid | accept | As initialize-result-hook-id-uppercase. |
| `initialize-result-hook-id-uppercase` | refuse plugin-output-invalid | accept | HookId is `^[a-z][a-z0-9-]*`. The host matches the id against the manifest later, so a wrong id fails there as a declaration mismatch. |
| `initialize-result-limit-max-batch-documents-zero` | refuse plugin-output-invalid | accept | The schema bounds this value. The host decodes the shape and checks the value when it negotiates the handshake, which this corpus does not run. |
| `initialize-result-limit-max-in-flight-zero` | refuse plugin-output-invalid | accept | The schema bounds this value. The host decodes the shape and checks the value when it negotiates the handshake, which this corpus does not run. |
| `initialize-result-limit-max-message-bytes-below-floor` | refuse plugin-output-invalid | accept | The schema bounds this value. The host decodes the shape and checks the value when it negotiates the handshake, which this corpus does not run. |
| `initialize-result-plugin-info-as-positional-array` | refuse plugin-output-invalid | accept | The shape is an object (`type: object` in the schema), but the host decodes its typed messages with serde derive, which also takes the positional array form, so this array is accepted. |
| `initialize-result-plugin-name-empty` | refuse plugin-output-invalid | accept | The schema gives Name.name and Name.version minLength 1; the host does not check it. Both are for logs only. |
| `initialize-result-protocol-version-zero` | refuse plugin-output-invalid | accept | The schema bounds this value. The host decodes the shape and checks the value when it negotiates the handshake, which this corpus does not run. |
| `recipe-file-as-positional-array` | refuse plugin-output-invalid | accept | The shape is an object (`type: object` in the schema), but the host decodes its typed messages with serde derive, which also takes the positional array form, so this array is accepted. |
| `recipe-path-host-stricter-colon-inside-name` | accept | refuse plugin-output-invalid | The schema pattern allows this path, which has no `..` segment, no drive letter and no backslash. The contract leaves the extra checks to the host ('The host check is the boundary'), so this is a gap in the contract text, not a host bug. |
| `recipe-path-host-stricter-dot-segment-middle` | accept | refuse plugin-output-invalid | The schema pattern allows this path, which has no `..` segment, no drive letter and no backslash. The contract leaves the extra checks to the host ('The host check is the boundary'), so this is a gap in the contract text, not a host bug. |
| `recipe-path-host-stricter-dot-segment` | accept | refuse plugin-output-invalid | The schema pattern allows this path, which has no `..` segment, no drive letter and no backslash. The contract leaves the extra checks to the host ('The host check is the boundary'), so this is a gap in the contract text, not a host bug. |
| `recipe-path-host-stricter-empty-segment` | accept | refuse plugin-output-invalid | The schema pattern allows this path, which has no `..` segment, no drive letter and no backslash. The contract leaves the extra checks to the host ('The host check is the boundary'), so this is a gap in the contract text, not a host bug. |
| `recipe-path-host-stricter-reserved-device-name` | accept | refuse plugin-output-invalid | The schema pattern allows this path, which has no `..` segment, no drive letter and no backslash. The contract leaves the extra checks to the host ('The host check is the boundary'), so this is a gap in the contract text, not a host bug. |
| `recipe-path-host-stricter-trailing-dot` | accept | refuse plugin-output-invalid | The schema pattern allows this path, which has no `..` segment, no drive letter and no backslash. The contract leaves the extra checks to the host ('The host check is the boundary'), so this is a gap in the contract text, not a host bug. |
| `recipe-path-host-stricter-trailing-slash` | accept | refuse plugin-output-invalid | The schema pattern allows this path, which has no `..` segment, no drive letter and no backslash. The contract leaves the extra checks to the host ('The host check is the boundary'), so this is a gap in the contract text, not a host bug. |
| `recipe-path-host-stricter-trailing-space` | accept | refuse plugin-output-invalid | The schema pattern allows this path, which has no `..` segment, no drive letter and no backslash. The contract leaves the extra checks to the host ('The host check is the boundary'), so this is a gap in the contract text, not a host bug. |
| `reporter-result-as-positional-array` | refuse plugin-output-invalid | accept | The shape is an object (`type: object` in the schema), but the host decodes its typed messages with serde derive, which also takes the positional array form, so this array is accepted. |
| `tagger-span-as-positional-array` | refuse plugin-output-invalid | accept | The shape is an object (`type: object` in the schema), but the host decodes its typed messages with serde derive, which also takes the positional array form, so this array is accepted. The array is read as [end, start]. |
| `tagger-span-with-unknown-key` | refuse plugin-output-invalid | accept | common.schema.json defines Span with additionalProperties false (only `x-` keys are allowed), and the BinarySpan description calls the binary span 'open' by contrast. Section 9 says a reader ignores unknown fields 'in every message and at every depth'. The two contract texts disagree; the host ignores the key. |
| `tagger-tag-as-positional-array` | refuse plugin-output-invalid | accept | The shape is an object (`type: object` in the schema), but the host decodes its typed messages with serde derive, which also takes the positional array form, so this array is accepted. |
