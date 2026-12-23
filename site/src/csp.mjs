// The Content-Security-Policy of every page: the Starlight pages get it through
// astro.config.mjs, and the landing page, src/pages/index.astro, sets it itself.
// Static site: no framing, no plugins, no external fetches. Starlight and Pagefind need
// inline scripts and styles, and Pagefind loads WebAssembly.
export const CSP = [
  "default-src 'self'",
  "script-src 'self' 'unsafe-inline' 'wasm-unsafe-eval'",
  "style-src 'self' 'unsafe-inline'",
  "img-src 'self' data:",
  "font-src 'self'",
  "connect-src 'self'",
  "object-src 'none'",
  "base-uri 'self'",
  "form-action 'self'",
].join('; ');
