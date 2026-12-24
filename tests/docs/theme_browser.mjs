// Drives a built docs page in Chromium and prints what the theme code did, as JSON.
// Usage: node theme_browser.mjs <playwright-package-dir> <page-url>
// Each scenario is a fresh browser context with a dark OS preference unless it says otherwise.
import { createRequire } from "node:module";

const [, , playwrightDir, url] = process.argv;
const { chromium } = createRequire(`${playwrightDir}/`)("playwright");

const denyWrites = () => {
  Storage.prototype.setItem = () => {
    throw new DOMException("denied", "QuotaExceededError");
  };
};
const denyAll = () => {
  Storage.prototype.setItem = () => {
    throw new DOMException("denied", "QuotaExceededError");
  };
  Storage.prototype.getItem = () => {
    throw new DOMException("denied", "SecurityError");
  };
};
const store = (value) => `localStorage.setItem("starlight-theme", ${JSON.stringify(value)});`;

const SCENARIOS = {
  first_visit: { os: "dark" },
  first_visit_os_light: { os: "light" },
  writes_denied: { os: "dark", init: `(${denyWrites})()` },
  reads_and_writes_denied: { os: "dark", init: `(${denyAll})()` },
  stored_dark: { os: "light", init: store("dark") },
  stored_light: { os: "dark", init: store("light") },
  stored_auto_os_dark: { os: "dark", init: store("") },
  stored_auto_os_light: { os: "light", init: store("") },
};

const browser = await chromium.launch();
const out = {};
try {
  for (const [name, { os, init }] of Object.entries(SCENARIOS)) {
    const context = await browser.newContext({ colorScheme: os });
    const page = await context.newPage();
    const errors = [];
    page.on("pageerror", (error) => errors.push(String(error)));
    if (init) await page.addInitScript(init);
    await page.goto(url);
    await page.waitForFunction(() => customElements.get("starlight-theme-select") !== undefined);
    const read = () =>
      page.evaluate(() => ({
        theme: document.documentElement.dataset.theme,
        selector: document.querySelector("starlight-theme-select select")?.value ?? null,
      }));
    const result = { initial: await read() };
    await page.locator("starlight-theme-select select").and(page.locator(":visible")).selectOption("auto");
    result.auto = await read();
    await page.emulateMedia({ colorScheme: os === "dark" ? "light" : "dark" });
    // The change event is asynchronous; a page that ignores it stays as it was.
    await page
      .waitForFunction((was) => document.documentElement.dataset.theme !== was, result.auto.theme, {
        timeout: 2000,
      })
      .catch(() => {});
    result.afterOsChange = await read();
    result.errors = errors;
    out[name] = result;
    await context.close();
  }
} finally {
  await browser.close();
}
process.stdout.write(JSON.stringify(out));
