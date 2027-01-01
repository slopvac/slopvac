/**
 * One JSON-RPC 2.0 message of plugin protocol v1, as carried in the body of a Content-Length frame. The root validates a whole message: a request or notification is dispatched on method, a response is checked as a success or an error. Result shapes are separate $defs because a response names no method; validate one against the def of the method it answers. No object here sets additionalProperties false: a reader ignores unknown fields, and keys with the prefix x- never carry meaning. Semantics are in docs/contract/plugin-protocol.md.
 */
export type SlopvacPluginProtocolV1 = {
    jsonrpc: "2.0";
};
/**
 * The budget an extract-budget error names in data.budget. This def is the one list of allowed values; docs/contract/plugin-protocol.md section 5.5.5 gives each value its limit, which an extract-budget error carries in data.limit in the unit of that table. The enum is extensible (x-slopvac-extensible): a reader keeps a value it does not know.
 *
 * This interface was referenced by `undefined`'s JSON-Schema
 * via the `definition` "BinaryBudget".
 */
export type BinaryBudget = "segments" | "part" | "locator" | "text" | "in-flight";
/**
 * Why a binary extractor declines a whole document with binary-input-declined (-32008), carried in data.reason. unknown-format: the format id is not one the extractor knows (plugin-protocol.md section 5.5.1). variant-unsupported: the format is one it lists, but this variant is one it does not handle. The enum is closed: any other value is a protocol violation (plugin-output-invalid). The host renders its own description for each reason and never shows the plugin's string. A new reason is a contract change.
 *
 * This interface was referenced by `undefined`'s JSON-Schema
 * via the `definition` "BinaryDeclineReason".
 */
export type BinaryDeclineReason = "unknown-format" | "variant-unsupported";
/**
 * Format id of a binary document, from the 3.0 list in docs/contract/plugin-protocol.md section 5.5.1. The enum is extensible (x-slopvac-extensible): a later release may add ids without a new protocol version. A plugin or reader that receives an id it does not know declines that document with binary-input-declined, reason unknown-format, and does not fail the request. Manifest validation applies the list strictly: the host refuses a manifest that declares an id outside its own list.
 *
 * This interface was referenced by `undefined`'s JSON-Schema
 * via the `definition` "BinaryFormat".
 */
export type BinaryFormat = "docx" | "docm" | "dotx" | "dotm" | "pptx" | "pptm" | "ppsx" | "ppsm" | "potx" | "potm" | "xlsx" | "xlsm" | "xltx" | "xltm" | "odt" | "odp" | "ods" | "drawio-png" | "excalidraw-png" | "plantuml-png";
/**
 * Plugin-local hook identifier. The host qualifies it with the plugin name. Each hook kind has its own id space.
 *
 * This interface was referenced by `undefined`'s JSON-Schema
 * via the `definition` "HookId".
 */
export type HookId = string;
/**
 * A request or notification, dispatched on method. A request carries an id and a notification does not. An unknown method is not a schema error: a reader answers -32601 to a request and drops a notification.
 *
 * This interface was referenced by `undefined`'s JSON-Schema
 * via the `definition` "Call".
 */
export type Call = {
    method: string;
};
/**
 * Request id. Integers from 1 to 2^53-1, unique among the requests of one connection and never reused after completion or cancellation. Strings, null, fractions and larger values are invalid in v1.
 *
 * This interface was referenced by `undefined`'s JSON-Schema
 * via the `definition` "RequestId".
 */
export type RequestId = number;
/**
 * Batch of documents for one request. The host splits a batch to stay under the limits agreed in initialize. Ids are unique within the array.
 *
 * @minItems 1
 *
 * This interface was referenced by `undefined`'s JSON-Schema
 * via the `definition` "Documents".
 */
export type Documents = [PluginDocument, ...PluginDocument[]];
/**
 * Optional capability name. The v1 registry holds one name, document-path. A name with the prefix x- is a private extension and a reader ignores it unless it understands it.
 *
 * This interface was referenced by `undefined`'s JSON-Schema
 * via the `definition` "FeatureName".
 */
export type FeatureName = string;
/**
 * One hook a plugin implements. The host calls only declared hooks. A binary-extractor hook must list the formats it reads, at least one and without duplicates. For other kinds formats is an unknown field and a reader ignores it.
 *
 * This interface was referenced by `undefined`'s JSON-Schema
 * via the `definition` "HookDecl".
 */
export type HookDecl = {
    id: HookId;
    kind: HookKind;
};
/**
 * Hook point name. The v1 kinds are tagger, extractor, binary-extractor, reporter, fixer, scorer, provider and recipe. A reader ignores a kind it does not know, so the schema fixes only the form.
 *
 * This interface was referenced by `undefined`'s JSON-Schema
 * via the `definition` "HookKind".
 */
export type HookKind = string;
/**
 * Protocol version. An integer of 1 or more, with no upper bound.
 *
 * This interface was referenced by `undefined`'s JSON-Schema
 * via the `definition` "ProtocolVersion".
 */
export type ProtocolVersion = number;
/**
 * One binary document in a batch. bytes is the whole file in standard base64 (RFC 4648 section 4) with padding and no line breaks; byte_length is the decoded length. format is the id the host detected. path follows PluginDocument.path and the document-path feature. Every BinarySpan in the result indexes the decoded bytes.
 *
 * This interface was referenced by `undefined`'s JSON-Schema
 * via the `definition` "BinaryDocument".
 */
export interface BinaryDocument {
    byte_length: number;
    bytes: string;
    format: BinaryFormat;
    id: string;
    media_type?: string;
    path?: string;
}
/**
 * binary-extractor/extract. Extract the prose of each binary document. The host admits a request by a length preflight before it encodes the file, accounts for its buffers against the in-flight budget, and sends it only when the exact serialized size fits the negotiated maxMessageBytes (plugin-protocol.md section 5.5.6).
 *
 * This interface was referenced by `undefined`'s JSON-Schema
 * via the `definition` "BinaryExtractParams".
 */
export interface BinaryExtractParams {
    /**
     * @minItems 1
     */
    documents: [BinaryDocument, ...BinaryDocument[]];
    extractor: HookId;
}
/**
 * One entry per requested document. Each entry carries exactly one of outcome or error. outcome extracted carries one or more segments in reading order; empty and no-source carry none. An entry with an outcome may list skipped content in unsupported, which the host reports as extract-unsupported notices; an entry with an error may not. extract-unsupported is never a per-document error. A document the extractor declines, an encrypted container, a malformed file and a budget breach travel as a per-document error: binary-input-declined (-32008) with data.reason, binary-encrypted (-32011), extract-malformed (-32009) and extract-budget (-32010) with data.budget and data.limit. A reader never parses these fields from the message. The reply must fit maxMessageBytes; a document whose segments do not fit gets the error message-too-large instead.
 *
 * This interface was referenced by `undefined`'s JSON-Schema
 * via the `definition` "BinaryExtractResult".
 */
export interface BinaryExtractResult {
    results: (DocumentResult & ({
        error?: {
            data?: {
                slopvac_code?: {
                    [k: string]: unknown | undefined;
                };
            };
        };
    } & {
        [k: string]: unknown | undefined;
    } & {
        outcome?: "extracted" | "empty" | "no-source";
        segments?: BinarySegment[];
        /**
         * @minItems 1
         */
        unsupported?: [BinaryUnsupported, ...BinaryUnsupported[]];
    }))[];
}
/**
 * Fields shared by every per-document result. document echoes a Document id. error marks only this document as failed; the host reports the run as incomplete (exit 2) and keeps the other documents.
 *
 * This interface was referenced by `undefined`'s JSON-Schema
 * via the `definition` "DocumentResult".
 */
export interface DocumentResult {
    document: string;
    error?: ErrorObject;
}
/**
 * JSON-RPC error. code follows docs/contract/plugin-protocol.md, section Error codes. data.slopvac_code is the stable kebab-case string code that policies.md section 3.5 requires. A code from -32099 to -32000 is slopvac-defined.
 *
 * This interface was referenced by `undefined`'s JSON-Schema
 * via the `definition` "ErrorObject".
 */
export interface ErrorObject {
    code: number;
    data: {
        slopvac_code: string;
    };
    message: string;
}
/**
 * A region of prose that a binary extractor hands to the rules. part names the container member, locator the place inside it. The locator alone identifies the segment and is unique within one document result, across all parts; when a format's ids repeat across parts, the extractor folds the part into the locator. Both hold 1 to 1024 characters with no control or bidirectional-control characters. The 1024-character bound is a fixed host cap: the host reports a longer value as extract-budget, and the pattern bound is a backstop for other readers. span is physical provenance only. text is the extracted UTF-8 prose that rules match; findings use offsets into it. context is a context tag. role is the structural role, from an extensible set. kind, which is optional, is what the locator names: resource for a container part or element for an XML element; the host copies it into the origin.kind of each finding in the segment (plugin-protocol.md section 5.5.3).
 *
 * This interface was referenced by `undefined`'s JSON-Schema
 * via the `definition` "BinarySegment".
 */
export interface BinarySegment {
    /**
     * Text-context label such as prose or code.
     */
    context: string;
    kind?: "resource" | "element";
    locator: string;
    part: string;
    role: string;
    span: BinarySpan;
    text: string;
}
/**
 * Physical provenance of a segment: a half-open range [start, end) of byte offsets into the decoded bytes of the document, with start at most end and end at most byte_length. The host checks the bounds. It has no character-boundary rule, and unlike common Span it is an open object (plugin-protocol.md section 9). Matching and rendered positions never use it; they use offsets into the segment text.
 *
 * This interface was referenced by `undefined`'s JSON-Schema
 * via the `definition` "BinarySpan".
 */
export interface BinarySpan {
    end: number;
    start: number;
}
/**
 * Content that a binary extractor skipped inside a document it reads, such as an embedded object or a part type it does not handle. part names the container member and locator, when present, the place inside it; both follow the BinarySegment length and character rules. media_type is the content type the container declares for it, when it declares one. The host reports each entry as an info notice extract-unsupported in the root notices of the lint report, and the run still exits 0 (plugin-protocol.md section 5.5.4). Entries count against the segments budget.
 *
 * This interface was referenced by `undefined`'s JSON-Schema
 * via the `definition` "BinaryUnsupported".
 */
export interface BinaryUnsupported {
    locator?: string;
    media_type?: string;
    part: string;
}
/**
 * Parameters of $/cancelRequest. id names a request the sender no longer wants answered.
 *
 * This interface was referenced by `undefined`'s JSON-Schema
 * via the `definition` "CancelParams".
 */
export interface CancelParams {
    id: RequestId;
}
/**
 * provider/complete. Ask a model provider about each item. task names the review type. The host sends only the text the task needs. model is the model name from the config. A provider that cannot use it answers with an error.
 *
 * This interface was referenced by `undefined`'s JSON-Schema
 * via the `definition` "CompleteParams".
 */
export interface CompleteParams {
    /**
     * @minItems 1
     */
    items: [
        {
            id: string;
            instruction?: string;
            text: string;
        },
        ...{
            id: string;
            instruction?: string;
            text: string;
        }[]
    ];
    model: string;
    provider: HookId;
    task: "fact-check" | "update" | "rewrite";
    minItems?: 0;
}
/**
 * One entry per requested item. model is the model name the provider reports. The host compares it with the author model, as policies.md section 1.5 requires.
 *
 * This interface was referenced by `undefined`'s JSON-Schema
 * via the `definition` "CompleteResult".
 */
export interface CompleteResult {
    results: {
        error?: ErrorObject;
        item: string;
        model?: string;
        text?: string;
    }[];
}
/**
 * One document in a batch. text is the full UTF-8 source. Every span in a result is a byte range into this text. path is present only when the plugin requested the document-path feature and the host granted it. It is relative to the project root, or <stdin>, or <external>/<file name>. It is never absolute.
 *
 * This interface was referenced by `undefined`'s JSON-Schema
 * via the `definition` "PluginDocument".
 */
export interface PluginDocument {
    id: string;
    media_type?: string;
    path?: string;
    text: string;
}
/**
 * Response that carries an error. id is null only when the sender could not read the request id, for example after a parse error.
 *
 * This interface was referenced by `undefined`'s JSON-Schema
 * via the `definition` "ErrorResponse".
 */
export interface ErrorResponse {
    error: ErrorObject;
    id: RequestId | null;
    jsonrpc: "2.0";
}
/**
 * extractor/extract. Split each document into segments.
 *
 * This interface was referenced by `undefined`'s JSON-Schema
 * via the `definition` "ExtractParams".
 */
export interface ExtractParams {
    documents: Documents;
    extractor: HookId;
}
/**
 * One entry per requested document. Segments are in source order and do not overlap.
 *
 * This interface was referenced by `undefined`'s JSON-Schema
 * via the `definition` "ExtractResult".
 */
export interface ExtractResult {
    results: (DocumentResult & {
        segments?: Segment[];
    })[];
}
/**
 * A region of prose that the extractor hands to the rules. span is the source range it came from. text is the converted text when it differs from the source bytes in span; a finding in converted text maps to the whole span. context labels the region, for example prose or code.
 *
 * This interface was referenced by `undefined`'s JSON-Schema
 * via the `definition` "Segment".
 */
export interface Segment {
    /**
     * Text-context label such as prose or code.
     */
    context: string;
    span: WireSpan;
    text?: string;
}
/**
 * Half-open range [start, end) of byte offsets into the original file bytes, BOM included. The end is exclusive, start is at most end, and both offsets fall on code point boundaries and never between the CR and LF of one CRLF. See docs/contract/positions.md. Unlike common Span, this object is open (section 9).
 *
 * This interface was referenced by `undefined`'s JSON-Schema
 * via the `definition` "WireSpan".
 */
export interface WireSpan {
    end: number;
    start: number;
}
/**
 * An edit with the finding that authorizes it. finding is the zero-based index into the findings array of the same document in the request. The host accepts the edit only when span lies inside the span of that finding, endpoints included. A zero-width span is an insertion and follows the same rule.
 *
 * This interface was referenced by `undefined`'s JSON-Schema
 * via the `definition` "FixEdit".
 */
export interface FixEdit {
    finding: number;
    span: WireSpan;
    text: string;
}
/**
 * fixer/fix. Propose edits for the selected findings of each document. findings holds only the findings the user selected to fix. They define the envelope of what edits may touch.
 *
 * This interface was referenced by `undefined`'s JSON-Schema
 * via the `definition` "FixParams".
 */
export interface FixParams {
    /**
     * @minItems 1
     */
    documents: [
        PluginDocument & {
            findings: PluginFinding[];
        },
        ...(PluginDocument & {
            findings: PluginFinding[];
        })[]
    ];
    fixer: HookId;
}
/**
 * A finding as passed to fixers and scorers. Spans index the text of the document that carries the finding.
 *
 * This interface was referenced by `undefined`'s JSON-Schema
 * via the `definition` "PluginFinding".
 */
export interface PluginFinding {
    message: string;
    /**
     * Qualified rule identifier `<plugin>:<id>`. A rule from a category file has the id `<category>.<rule>`, for example `core:prose-craft.acronym-periods`; a rule a plugin reports may use a bare id such as `core:passive-voice`. Short names resolve in configuration only where they are unambiguous; every output carries the qualified form.
     */
    rule: string;
    /**
     * Finding severity. Excludes off: 2.x config accepts off to disable a rule, so off belongs to config, not to findings.
     */
    severity: "suggestion" | "warning" | "error";
    span: WireSpan;
}
/**
 * One entry per requested document. Each edit names the selected finding that authorizes it. The host rejects every edit of a document, and reports that document as failed with plugin-output-invalid, when any edit lies outside its finding span, names no valid finding, or overlaps another edit. v1 has no approval path for broader edits. Edits apply to the text the host sent.
 *
 * This interface was referenced by `undefined`'s JSON-Schema
 * via the `definition` "FixResult".
 */
export interface FixResult {
    results: (DocumentResult & {
        edits?: FixEdit[];
    })[];
}
/**
 * First request, from host to plugin. protocolVersion is the highest version the host speaks and minProtocolVersion the lowest (default 1). hooks lists the kinds the host can call. features lists optional capabilities the host offers. offline is true when sticky offline mode is on. limits are the host's ceilings.
 *
 * This interface was referenced by `undefined`'s JSON-Schema
 * via the `definition` "InitializeParams".
 */
export interface InitializeParams {
    capabilities: {
        features: FeatureName[];
        hooks: HookKind[];
    };
    hostInfo: Name;
    limits: {
        maxBatchDocuments: number;
        maxMessageBytes: number;
    };
    minProtocolVersion?: ProtocolVersion;
    offline: boolean;
    protocolVersion: ProtocolVersion;
}
/**
 * Program name and version of the host or the plugin. For logs only; never branch on it.
 *
 * This interface was referenced by `undefined`'s JSON-Schema
 * via the `definition` "Name".
 */
export interface Name {
    name: string;
    version: string;
}
/**
 * Reply to initialize. protocolVersion is the negotiated version: the highest version both sides support. It must lie in the host's range. capabilities repeat the pre-spawn declaration: the host compares them with the manifest and rejects the reply, with plugin-declaration-mismatch, when requiresNetwork differs, a hook of a known kind matches none in the manifest, or a required feature is absent from it. A hook of an unknown kind is ignored. features.required names features the plugin cannot work without; the host stops the load if it lacks one. The host checks the required features in reply order: for each one, host support comes before the manifest check, so a required feature that the host lacks is reported as required-feature-missing even when the manifest does not list it, unless an earlier feature of the reply fails the manifest check first. limits.maxMessageBytes, maxBatchDocuments and maxInFlight may lower the host ceilings but not raise them; a higher value is plugin-output-invalid.
 *
 * This interface was referenced by `undefined`'s JSON-Schema
 * via the `definition` "InitializeResult".
 */
export interface InitializeResult {
    capabilities: {
        features: {
            optional: FeatureName[];
            required: FeatureName[];
        };
        hooks: HookDecl[];
        /**
         * Must equal PluginDeclaration.network. It informs and cannot grant anything.
         */
        requiresNetwork: boolean;
    };
    limits: {
        maxBatchDocuments: number;
        maxInFlight: number;
        maxMessageBytes: number;
    };
    pluginInfo: Name;
    protocolVersion: ProtocolVersion;
}
/**
 * Pre-spawn declaration. The plugin manifest embeds it, and the manifest is part of the content that `slopvac plugins trust` hashes (plugin-manifest schema). The host decides whether to spawn from this declaration, never from the initialize reply. network true declares that the plugin needs the network: in offline mode the host does not spawn it. That check runs before the spawn only. Nothing is enforced after launch, and a plugin that starts is not network-sandboxed, whatever it declares. hooks lists every hook the plugin may offer. features lists the features it may require or request. The initialize reply must stay inside the declaration.
 *
 * This interface was referenced by `undefined`'s JSON-Schema
 * via the `definition` "PluginDeclaration".
 */
export interface PluginDeclaration {
    features: {
        optional: FeatureName[];
        required: FeatureName[];
    };
    hooks: HookDecl[];
    network: boolean;
}
/**
 * One file operation in a recipe. path is relative to the project root, with no .. segment, no drive letter and no backslash. write creates or replaces the file. merge replaces a block that carries a slopvac marker, appends a managed block to an existing file that has none, and creates the file when it does not exist. remove deletes the file or the block. content is required for write and merge.
 *
 * This interface was referenced by `undefined`'s JSON-Schema
 * via the `definition` "RecipeFile".
 */
export interface RecipeFile {
    action: "write" | "merge" | "remove";
    content?: string;
    path: string;
}
/**
 * recipe/plan. Plan the files that set up one agent harness. The plugin writes nothing; the host applies the plan. options holds the flags of the setup command.
 *
 * This interface was referenced by `undefined`'s JSON-Schema
 * via the `definition` "RecipeParams".
 */
export interface RecipeParams {
    harness: string;
    options?: {};
    recipe: HookId;
}
/**
 * The plan. The host shows it, checks every path against the project root after symlink resolution, and applies it only when the command allows writes.
 *
 * This interface was referenced by `undefined`'s JSON-Schema
 * via the `definition` "RecipeResult".
 */
export interface RecipeResult {
    files: RecipeFile[];
}
/**
 * reporter/render. report is one lint report with schema_version 3. Its shape is the lint-report schema; this schema checks only the version so that the two schemas can evolve apart. options holds reporter-specific settings from the config.
 *
 * This interface was referenced by `undefined`'s JSON-Schema
 * via the `definition` "RenderParams".
 */
export interface RenderParams {
    options?: {};
    report: {
        /**
         * Root artifact schema version.
         */
        schema_version: 3;
    };
    reporter: HookId;
}
/**
 * Rendered text. The host writes it to stdout or to the file the user named. The host strips terminal control characters other than newline and tab before it writes to a terminal.
 *
 * This interface was referenced by `undefined`'s JSON-Schema
 * via the `definition` "RenderResult".
 */
export interface RenderResult {
    media_type: string;
    output: string;
}
/**
 * Success or error response.
 *
 * This interface was referenced by `undefined`'s JSON-Schema
 * via the `definition` "Response".
 */
export interface Response {
    [k: string]: unknown | undefined;
}
/**
 * scorer/score. Compute a score for each document from its findings. The scorer may also read the text.
 *
 * This interface was referenced by `undefined`'s JSON-Schema
 * via the `definition` "ScoreParams".
 */
export interface ScoreParams {
    /**
     * @minItems 1
     */
    documents: [
        PluginDocument & {
            findings: PluginFinding[];
        },
        ...(PluginDocument & {
            findings: PluginFinding[];
        })[]
    ];
    scorer: HookId;
}
/**
 * One entry per requested document. score is finite and at least 0. The scale belongs to the scorer; the host applies the gate thresholds from the config.
 *
 * This interface was referenced by `undefined`'s JSON-Schema
 * via the `definition` "ScoreResult".
 */
export interface ScoreResult {
    results: (DocumentResult & {
        score?: number;
    })[];
}
/**
 * Response that carries a result. The shape of result depends on the method of the request with the same id.
 *
 * This interface was referenced by `undefined`'s JSON-Schema
 * via the `definition` "SuccessResponse".
 */
export interface SuccessResponse {
    id: RequestId;
    jsonrpc: "2.0";
    result: unknown;
}
/**
 * A context tag: kind, span, confidence and evidence, as the plan defines for taggers.
 *
 * This interface was referenced by `undefined`'s JSON-Schema
 * via the `definition` "Tag".
 */
export interface Tag {
    confidence: number;
    evidence: string;
    /**
     * Text-context label such as prose or code.
     */
    kind: string;
    span: WireSpan;
}
/**
 * tagger/tag. Run the named tagger over each document.
 *
 * This interface was referenced by `undefined`'s JSON-Schema
 * via the `definition` "TagParams".
 */
export interface TagParams {
    documents: Documents;
    tagger: HookId;
}
/**
 * One entry per requested document. Tags may overlap and may arrive in any order.
 *
 * This interface was referenced by `undefined`'s JSON-Schema
 * via the `definition` "TagResult".
 */
export interface TagResult {
    results: (DocumentResult & {
        tags?: Tag[];
    })[];
}
