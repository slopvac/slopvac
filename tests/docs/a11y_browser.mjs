// Drives built docs pages in Chromium and prints what site/src/scripts/a11y.js did, as JSON.
// Usage: node a11y_browser.mjs <playwright-package-dir> <site-url> <route>...
// Each route is read at a narrow viewport and again after it is widened.
import { createRequire } from "node:module";

const [, , playwrightDir, site, ...routes] = process.argv;
const { chromium } = createRequire(`${playwrightDir}/`)("playwright");

const blocks = () =>
  [...document.querySelectorAll(".sl-markdown-content :is(pre, table)")].map((block) => ({
    tag: block.tagName.toLowerCase(),
    scrolls: block.scrollWidth > block.clientWidth,
    tabindex: block.getAttribute("tabindex"),
    role: block.getAttribute("role"),
    name: block.getAttribute("aria-label"),
  }));

const browser = await chromium.launch();
const out = {};
try {
  const page = await browser.newPage();
  for (const route of routes) {
    const result = {};
    for (const [label, width] of [["narrow", 320], ["wide", 1920]]) {
      await page.setViewportSize({ width, height: 800 });
      if (label === "narrow") await page.goto(site + route);
      // Resize observers are asynchronous; a page that never settles is read as it is.
      await page
        .waitForFunction(
          () =>
            [...document.querySelectorAll(".sl-markdown-content :is(pre, table)")].every(
              (b) => (b.scrollWidth > b.clientWidth) === b.hasAttribute("tabindex"),
            ),
          null,
          { timeout: 2000 },
        )
        .catch(() => {});
      result[label] = await page.evaluate(blocks);
    }
    result.search = await page.evaluate(() => {
      const button = document.querySelector("button[data-open-modal]");
      return {
        name: button.getAttribute("aria-label"),
        keys: [...button.querySelectorAll("kbd kbd")].map((key) => key.textContent),
      };
    });
    out[route] = result;
  }
} finally {
  await browser.close();
}
process.stdout.write(JSON.stringify(out));
