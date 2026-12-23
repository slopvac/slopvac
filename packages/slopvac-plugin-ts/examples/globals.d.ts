// The web globals the examples use, which the ES2022 library leaves out.

declare class TextDecoder {
  constructor(label?: string, options?: { fatal?: boolean });
  decode(input?: Uint8Array): string;
}

declare function setTimeout(callback: (value?: unknown) => void, ms?: number): unknown;

declare const console: { log(...data: unknown[]): void };
