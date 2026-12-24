// Runs the inline script of site/src/components/ThemeProvider.astro against a stub
// browser and prints the resulting state as JSON. argv[2]: the component path;
// argv[3]: JSON {stored: string|null, osLight: bool, blocked: bool}.
import { readFileSync } from 'node:fs';
import vm from 'node:vm';

const source = readFileSync(process.argv[2], 'utf8');
const script = source.split('<script is:inline>')[1].split('</script>')[0];
const { stored, osLight, blocked } = JSON.parse(process.argv[3]);
const store = new Map(stored === null ? [] : [['starlight-theme', stored]]);
const documentElement = { dataset: {} };
const localStorage = blocked
  ? { getItem() { throw new Error('blocked'); }, setItem() { throw new Error('blocked'); } }
  : { getItem: (k) => (store.has(k) ? store.get(k) : null), setItem: (k, v) => store.set(k, v) };
vm.runInNewContext(script, {
  localStorage,
  window: { matchMedia: () => ({ matches: osLight }) },
  document: { documentElement },
});
console.log(JSON.stringify({ theme: documentElement.dataset.theme, stored: store.get('starlight-theme') ?? null }));
