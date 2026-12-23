// Runs site/src/scripts/landing.js against a small stand-in for the DOM and reports what each
// copy button shows after a click. tests/docs/test_landing.py feeds it the generated markup's
// labels and reads the JSON it prints. It needs no browser and no package.
//
// argv[2] is JSON: {script, buttons: [{label, aria, target}], clipboard: "ok"|"refuse"|"missing"}.
import vm from 'node:vm';

const { script, buttons, clipboard } = JSON.parse(process.argv[2]);

const element = (props = {}) => ({
  textContent: '',
  dataset: {},
  attrs: {},
  listeners: {},
  addEventListener(type, handler) { this.listeners[type] = handler; },
  setAttribute(name, value) { this.attrs[name] = value; },
  querySelector() { return null; },
  ...props,
});

const status = element();
const sources = {};
const nodes = buttons.map((b) => {
  sources[b.target] = element({ textContent: `  text of ${b.target}\n` });
  const label = element({ textContent: b.label });
  const result = element();
  return element({
    dataset: { copy: b.target },
    attrs: { 'aria-label': b.aria },
    label,
    result,
    querySelector(selector) {
      return { span: label, '.copy-label': label, '.copy-result': result }[selector] ?? null;
    },
  });
});

const timers = [];
const written = [];
const navigator = {};
if (clipboard !== 'missing') {
  navigator.clipboard = {
    writeText: async (text) => {
      if (clipboard === 'refuse') throw new Error('denied');
      written.push(text);
    },
  };
}

const document = {
  getElementById: (id) => (id === 'copy-status' ? status : sources[id] ?? null),
  querySelectorAll: (selector) => (selector === 'button[data-copy]' ? nodes : []),
};

vm.runInNewContext(script, {
  document,
  navigator,
  setTimeout: (fn, ms) => { timers.push({ fn, ms }); },
});

const snapshot = (button) => ({
  label: button.label.textContent,
  name: button.attrs['aria-label'],
  result: button.result.textContent,
  state: button.dataset.state ?? null,
  status: status.textContent,
});

const settle = () => new Promise((resolve) => setImmediate(resolve));
const out = [];
for (const button of nodes) {
  button.listeners.click();
  await settle();
  const clicked = snapshot(button);
  const pending = timers.splice(0);
  for (const t of pending.filter((t) => t.ms < 1000)) t.fn();
  const shown = snapshot(button);
  for (const t of pending.filter((t) => t.ms >= 1000)) t.fn();
  out.push({ clicked, shown, reset: snapshot(button), written: [...written] });
}
console.log(JSON.stringify(out));
