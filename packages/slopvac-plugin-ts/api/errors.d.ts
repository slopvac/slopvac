import type { BinaryBudget } from "./types";
/**
 * `document-invalid`: the plugin cannot process this input. It fails this document or item,
 * and the others of the request stand. For a reporter or a recipe it fails the request.
 */
export declare class DocumentInvalid extends Error {
    readonly name = "DocumentInvalid";
}
/**
 * A plugin code from -32050 to -32099 with a kebab-case `slopvacCode` (section 10). The host
 * treats it as `internal-error`. A code outside that range or a slug that is not kebab-case
 * becomes `internal-error`.
 */
export declare class PluginError extends Error {
    readonly code: number;
    readonly slopvacCode: string;
    readonly name = "PluginError";
    constructor(code: number, slopvacCode: string, message: string);
}
/** The handler stopped after a cancel. The request is answered `request-cancelled`. */
export declare class Cancelled extends Error {
    readonly name = "Cancelled";
    constructor();
}
/**
 * Binary extractor: `binary-input-declined` with reason `variant-unsupported`, a listed format
 * in a variant the extractor does not handle. The driver declines an unknown format itself.
 */
export declare class VariantUnsupported extends Error {
    readonly name = "VariantUnsupported";
}
/** Binary extractor: `binary-encrypted`, the container is encrypted or password-protected. */
export declare class Encrypted extends Error {
    readonly name = "Encrypted";
}
/** Binary extractor: `extract-malformed`, the bytes break the format. */
export declare class Malformed extends Error {
    readonly name = "Malformed";
}
/** Binary extractor: `extract-budget`, the extractor hit a limit of section 5.5.5. */
export declare class BudgetExceeded extends Error {
    readonly budget: BinaryBudget;
    readonly limit: number;
    readonly name = "BudgetExceeded";
    constructor(budget: BinaryBudget, limit: number);
}
/** The section 10 code a stray throw answers, as `slopvac-plugin`'s `codes.rs` registers it. */
export declare const INTERNAL_ERROR: {
    readonly number: -32603;
    readonly name: "internal-error";
};
/** The JSON the addon reads for a throw that is no known error. */
export declare const INTERNAL = "{\"kind\":\"internal\"}";
/** The JSON the addon reads for a thrown value: a known error, or `internal`. */
export declare function encodeThrown(thrown: unknown): string;
