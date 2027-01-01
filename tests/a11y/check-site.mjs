// Runs axe-core on the listed pages of the built docs site at a phone and a desktop viewport,
// with the tags check-report.mjs uses. The phone run is a mobile context, and a page that does
// not lay out at the phone's width there is a violation.
//
// Usage: node check-site.mjs <site-dir> <route>...
// A route is a path below the site root; one that ends in / names its index.html. The caller
// lists one page for each layout (.github/workflows/docs-site.yml).
// Exit 0: no violation. Exit 1: at least one violation. Exit 2: setup error, which includes
// a listed page or a file a page loads that the site does not have.
import { availableParallelism } from "node:os";
import path from "node:path";

import { AxeBuilder } from "@axe-core/playwright";
import { chromium } from "playwright";

import { TAGS } from "./check-report.mjs";
import { siteFile } from "./site-file.mjs";

// No server listens here: every request is answered from <site-dir> or aborted.
const ORIGIN = "http://site.invalid";
const VIEWPORTS = [
  { width: 375, height: 812, mobile: true },
  { width: 1280, height: 800, mobile: false },
];
class SetupError extends Error {}

// A mobile browser lays a page without a width=device-width viewport meta out wider than the
// screen and scales it down, so its targets are smaller than a narrow desktop window shows.
function layoutViolation(layout, width) {
  return {
    id: "layout-width",
    impact: "serious",
    help: `the page lays out at ${layout} CSS px on a ${width} CSS px phone`,
    nodes: [{ target: ["html"] }],
  };
}

async function checkPage(browser, site, route, { width, height, mobile }, missing) {
  const context = await browser.newContext({
    viewport: { width, height },
    isMobile: mobile,
    hasTouch: mobile,
  });
  try {
    await context.route("**/*", (request) => {
      const url = new URL(request.request().url());
      if (url.origin !== ORIGIN) return request.abort();
      const name = decodeURIComponent(url.pathname);
      const file = siteFile(site, name);
      if (file === null) {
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
    const layout = await page.evaluate(() => document.documentElement.clientWidth);
    if (mobile && layout !== width) {
      return [...results.violations, layoutViolation(layout, width)];
    }
    return results.violations;
  } finally {
    await context.close();
  }
}

async function main(site, routes) {
  const absent = routes.filter((route) => siteFile(site, route) === null);
  if (absent.length > 0) {
    throw new SetupError(`${site} lacks listed pages:\n${absent.join("\n")}`);
  }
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
  console.log(`${routes.length} page(s), ${runs.length} run(s), ${violations} violation(s).`);
  if (missing.size > 0) {
    throw new SetupError(`the site lacks files its pages load:\n${[...missing].join("\n")}`);
  }
  return violations === 0 ? 0 : 1;
}

const [site, ...routes] = process.argv.slice(2);
try {
  if (routes.length === 0) throw new SetupError("usage: node check-site.mjs <site-dir> <route>...");
  process.exitCode = await main(path.resolve(site), routes);
} catch (error) {
  console.error(`setup error: ${error.message}`);
  process.exitCode = 2;
}
