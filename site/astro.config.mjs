import { copyFileSync, mkdirSync, readFileSync } from 'node:fs';
import { fileURLToPath } from 'node:url';
import { defineConfig } from 'astro/config';
import starlight from '@astrojs/starlight';
import { CSP } from './src/csp.mjs';

// site and base come from docs/site.toml through the generated site/generated/site.json.
// DOCS_BASE overrides the base path, for example for a preview or a custom domain.
const { site, base } = JSON.parse(readFileSync(new URL('./generated/site.json', import.meta.url), 'utf8'));

export default defineConfig({
  site,
  base: process.env.DOCS_BASE ?? base,
  trailingSlash: 'always',
  integrations: [
    {
      // The OFL requires the licence text to travel with the fonts, which the build emits
      // into _astro/. scripts/docs/landing.py check_fonts fails the build without it.
      name: 'publish-font-licence',
      hooks: {
        'astro:build:done': ({ dir }) => {
          const out = new URL('_astro/', dir);
          mkdirSync(fileURLToPath(out), { recursive: true });
          copyFileSync(
            new URL('./src/fonts/OFL.txt', import.meta.url),
            new URL('OFL.txt', out),
          );
        },
      },
    },
    starlight({
      title: 'slopvac',
      // The policy lives in src/csp.mjs, which the landing page reads too.
      head: [{ tag: 'meta', attrs: { 'http-equiv': 'Content-Security-Policy', content: CSP } }],
      social: [{ icon: 'github', label: 'GitHub', href: 'https://github.com/slopvac/slopvac' }],
      sidebar: [
        { label: 'Reference (v3)', items: [{ autogenerate: { directory: 'v3' } }] },
      ],
    }),
  ],
});
