// Runs axe-core on the pages of the built docs site at a phone and a desktop viewport, with
// the tags check-report.mjs uses.
//
// Usage: node check-site.mjs <site-dir>
// Checks every .html file below <site-dir> except the generated API reference under api/:
// the rustdoc and pdoc templates fail axe on their own.
// Exit 0: no violation. Exit 1: at least one violation. Exit 2: setup error, which
// includes a site with no page and a request for a file that the site does not have.
import { existsSync } from "node:fs";
import { readdir } from "node:fs/promises";
import { availableParallelism } from "node:os";
import path from "node:path";

import { AxeBuilder } from "@axe-core/playwright";
import { chromium } from "playwright";

import { TAGS } from "./check-report.mjs";

// No server listens here: every request is answered from <site-dir> or aborted.
const ORIGIN = "http://site.invalid";
const VIEWPORTS = [
  { width: 375, height: 812 },
  { width: 1280, height: 800 },
];
const EXCLUDED = "api/";

class SetupError extends Error {}

async function listRoutes(site) {
  let files;
  try {
    files = await readdir(site, { recursive: true });
  } catch (error) {
    throw new SetupError(`cannot read ${site}: ${error.message}`);
  }
  const pages = files.filter((file) => file.endsWith(".html") && !file.startsWith(EXCLUDED));
  if (pages.length === 0) throw new SetupError(`${site} holds no page`);
  return pages.map((file) => `/${file}`.replace(/\/index\.html$/, "/")).sort();
}

async function checkPage(browser, site, route, viewport, missing) {
  const context = await browser.newContext({ viewport });
  try {
    await context.route("**/*", (request) => {
      const url = new URL(request.request().url());
      if (url.origin !== ORIGIN) return request.abort();
      const name = decodeURIComponent(url.pathname);
      const file = path.join(site, name.endsWith("/") ? `${name}index.html` : name);
      if (!existsSync(file)) {
        missing.add(name);
        return request.abort();
      }
      return request.fulfill({ path: file });
    });
    const page = await context.newPage();
    // The page scripts set attributes after load; wait until the page is quiet.
    await page.goto(ORIGIN + route, { waitUntil: "networkidle" });
    await page.evaluate(() => document.fonts.ready);
    const results = await new AxeBuilder({ page }).withTags(TAGS).analyze();
    return results.violations;
  } finally {
    await context.close();
  }
}

async function main(site) {
  const routes = await listRoutes(site);
  const runs = routes.flatMap((route) => VIEWPORTS.map((viewport) => ({ route, viewport })));
  const queue = [...runs];
  const missing = new Set();
  const browser = await chromium.launch();
  try {
    const worker = async () => {
      for (let run = queue.shift(); run; run = queue.shift()) {
        run.violations = await checkPage(browser, site, run.route, run.viewport, missing);
      }
    };
    await Promise.all(Array.from({ length: Math.min(8, availableParallelism()) }, worker));
  } finally {
    await browser.close();
  }
  let violations = 0;
  for (const run of runs) {
    for (const v of run.violations) {
      violations += 1;
      for (const node of v.nodes) {
        const where = `${run.route} [${run.viewport.width}x${run.viewport.height}]`;
        console.log(`${where} ${v.id} (${v.impact}) ${node.target.join(" ")}: ${v.help}`);
      }
    }
  }
  console.log(
    `${routes.length} page(s), ${runs.length} run(s), ${violations} violation(s). ` +
      `The generated API reference under ${EXCLUDED} is not checked.`,
  );
  if (missing.size > 0) {
    throw new SetupError(`the site lacks files its pages load:\n${[...missing].join("\n")}`);
  }
  return violations === 0 ? 0 : 1;
}

const [site] = process.argv.slice(2);
try {
  if (!site) throw new SetupError("usage: node check-site.mjs <site-dir>");
  process.exitCode = await main(path.resolve(site));
} catch (error) {
  console.error(`setup error: ${error.message}`);
  process.exitCode = 2;
}
