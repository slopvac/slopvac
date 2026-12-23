// The web and Bun globals the TypeScript validation plugins use, which the ES2022 library
// leaves out. The SDK declares `require` itself.

declare class TextDecoder {
  constructor(label?: string, options?: { fatal?: boolean });
  decode(input?: Uint8Array): string;
}
