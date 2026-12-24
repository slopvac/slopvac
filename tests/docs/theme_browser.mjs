// Drives a built docs page in Chromium and prints what the theme code did, as JSON.
// Usage: node theme_browser.mjs <playwright-package-dir> <page-url>
// Each scenario is a fresh browser context with a dark OS preference unless it says otherwise.
import { createRequire } from "node:module";

const [, , playwrightDir, url] = process.argv;
const { chromium } = createRequire(`${playwrightDir}/`)("playwright");

// Every denial is defined on one page by its own init script. Nothing patches the shared
// Storage prototype, so a scenario cannot leak into another page (docs/engineering.md:151).
const getterThrows = () => {
  Object.defineProperty(window, "localStorage", {
    configurable: true,
    get() {
      throw new DOMException("denied", "SecurityError");
    },
  });
};
// A readable store that refuses every write, as a full quota does.
const writesRefused = () => {
  const refuse = () => {
    throw new DOMException("denied", "QuotaExceededError");
  };
  Object.defineProperty(window, "localStorage", {
    configurable: true,
    value: { getItem: () => null, setItem: refuse, removeItem: () => {} },
  });
};
// Records the theme at the moment the switcher element is defined, which is just before it
// upgrades and reads storage. Only the head script has run by then.
const snapshotBeforeUpgrade = () => {
  const define = customElements.define.bind(customElements);
  customElements.define = (name, ctor, options) => {
    if (name === "starlight-theme-select") {
      window.__beforeUpgrade = document.documentElement.dataset.theme ?? null;
    }
    return define(name, ctor, options);
  };
};
const store = (value) => `localStorage.setItem("starlight-theme", ${JSON.stringify(value)});`;

const SCENARIOS = {
  first_visit: { os: "dark" },
  first_visit_os_light: { os: "light" },
  writes_denied: { os: "dark", init: `(${writesRefused})()` },
  reads_and_writes_denied: { os: "dark", init: `(${getterThrows})()` },
  stored_dark: { os: "light", init: store("dark") },
  stored_light: { os: "dark", init: store("light") },
  stored_auto_os_dark: { os: "dark", init: store("") },
  stored_auto_os_light: { os: "light", init: store("") },
  // No seeding: the choice made on the first load has to survive a reload on its own.
  choice_survives_reload: { os: "light", reload: true },
};

const browser = await chromium.launch();
const out = {};
try {
  for (const [name, { os, init, reload }] of Object.entries(SCENARIOS)) {
    const context = await browser.newContext({ colorScheme: os });
    const page = await context.newPage();
    const errors = [];
    page.on("pageerror", (error) => errors.push(String(error)));
    await page.addInitScript(`(${snapshotBeforeUpgrade})()`);
    if (init) await page.addInitScript(init);
    await page.goto(url);
    await page.waitForFunction(() => customElements.get("starlight-theme-select") !== undefined);
    const read = () =>
      page.evaluate(() => ({
        theme: document.documentElement.dataset.theme,
        selector: document.querySelector("starlight-theme-select select")?.value ?? null,
      }));
    const result = { initial: await read() };
    result.beforeUpgrade = await page.evaluate(() => window.__beforeUpgrade ?? null);
    const stored = () => page.evaluate(() => window.localStorage.getItem("starlight-theme"));
    result.storedInitial = await stored();
    if (reload) {
      await page.locator("starlight-theme-select select").and(page.locator(":visible")).selectOption("dark");
      await page.reload();
      await page.waitForFunction(() => customElements.get("starlight-theme-select") !== undefined);
      result.reloaded = await read();
      result.reloadedBeforeUpgrade = await page.evaluate(() => window.__beforeUpgrade ?? null);
      result.storedReloaded = await stored();
    }
    await page.locator("starlight-theme-select select").and(page.locator(":visible")).selectOption("auto");
    result.auto = await read();
    await page.emulateMedia({ colorScheme: os === "dark" ? "light" : "dark" });
    // The change event is asynchronous; a page that ignores it stays as it was.
    await page
      .waitForFunction((was) => document.documentElement.dataset.theme !== was, result.auto.theme, {
        timeout: 2000,
      })
      .catch(() => {});
    result.storedAfterAuto = await stored();
    result.afterOsChange = await read();
    result.errors = errors;
    out[name] = result;
    await context.close();
  }
} finally {
  await browser.close();
}
process.stdout.write(JSON.stringify(out));
