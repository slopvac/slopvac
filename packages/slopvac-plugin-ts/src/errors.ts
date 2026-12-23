// The errors a handler throws to fail one document or item, or its request. Any other
// throw becomes `internal-error`.

import type { BinaryBudget } from "./types";

/**
 * `document-invalid`: the plugin cannot process this input. It fails this document or item,
 * and the others of the request stand. For a reporter or a recipe it fails the request.
 */
export class DocumentInvalid extends Error {
  override readonly name = "DocumentInvalid";
}

/**
 * A plugin code from -32050 to -32099 with a kebab-case `slopvacCode` (section 10). The host
 * treats it as `internal-error`. A code outside that range or a slug that is not kebab-case
 * becomes `internal-error`.
 */
export class PluginError extends Error {
  override readonly name = "PluginError";
  constructor(
    readonly code: number,
    readonly slopvacCode: string,
    message: string,
  ) {
    super(message);
  }
}

/** The handler stopped after a cancel. The request is answered `request-cancelled`. */
export class Cancelled extends Error {
  override readonly name = "Cancelled";
  constructor() {
    super("request cancelled");
  }
}

/**
 * Binary extractor: `binary-input-declined` with reason `variant-unsupported`, a listed format
 * in a variant the extractor does not handle. The driver declines an unknown format itself.
 */
export class VariantUnsupported extends Error {
  override readonly name = "VariantUnsupported";
}

/** Binary extractor: `binary-encrypted`, the container is encrypted or password-protected. */
export class Encrypted extends Error {
  override readonly name = "Encrypted";
}

/** Binary extractor: `extract-malformed`, the bytes break the format. */
export class Malformed extends Error {
  override readonly name = "Malformed";
}

/** Binary extractor: `extract-budget`, the extractor hit a limit of section 5.5.5. */
export class BudgetExceeded extends Error {
  override readonly name = "BudgetExceeded";
  constructor(
    readonly budget: BinaryBudget,
    readonly limit: number,
  ) {
    super(`budget ${budget} at ${limit}`);
  }
}

/** The section 10 code a stray throw answers, as `slopvac-plugin`'s `codes.rs` registers it. */
export const INTERNAL_ERROR = { number: -32603, name: "internal-error" } as const;

/** The JSON the addon reads for a throw that is no known error. */
export const INTERNAL = '{"kind":"internal"}';

/** The JSON the addon reads for a thrown value: a known error, or `internal`. */
export function encodeThrown(thrown: unknown): string {
  if (thrown instanceof DocumentInvalid) {
    return JSON.stringify({ kind: "document-invalid", message: thrown.message });
  }
  if (thrown instanceof PluginError) {
    return JSON.stringify({
      kind: "plugin",
      code: thrown.code,
      slopvacCode: thrown.slopvacCode,
      message: thrown.message,
    });
  }
  if (thrown instanceof Cancelled) {
    return '{"kind":"cancelled"}';
  }
  if (thrown instanceof VariantUnsupported) {
    return '{"kind":"variant-unsupported"}';
  }
  if (thrown instanceof Encrypted) {
    return '{"kind":"encrypted"}';
  }
  if (thrown instanceof Malformed) {
    return '{"kind":"malformed"}';
  }
  if (thrown instanceof BudgetExceeded) {
    return JSON.stringify({ kind: "budget", budget: thrown.budget, limit: thrown.limit });
  }
  return INTERNAL;
}
