// Runs axe-core on the HTML report in the light and the dark colour scheme.
//
// Usage: node check-report.mjs [file ...]
//   With no file, checks the two reviewed insta snapshots of the HTML report.
//   A file that starts with an insta header (`---`) has the header stripped.
// Exit 0: no violation. Exit 1: at least one violation. Exit 2: setup error, which
// includes a missing or empty input and any attempt to reach the network.
import { readFile } from "node:fs/promises";
import { fileURLToPath } from "node:url";
import path from "node:path";

import { AxeBuilder } from "@axe-core/playwright";
import { chromium } from "playwright";

const here = path.dirname(fileURLToPath(import.meta.url));
const snapshots = path.join(here, "..", "..", "crates", "slopvac-report", "tests", "it", "snapshots");
const DEFAULT_INPUTS = [
  path.join(snapshots, "it__snapshots_all_formats__html.snap"),
  path.join(snapshots, "it__snapshots_all_formats__binary_html.snap"),
];
export const TAGS = ["wcag2a", "wcag2aa", "wcag21a", "wcag21aa", "wcag22aa", "best-practice"];
const SCHEMES = ["light", "dark"];

class SetupError extends Error {}

/** Drops the insta header, the text up to and including the second `---` line. */
export function stripInstaHeader(text) {
  const lines = text.split("\n");
  if (lines[0] !== "---") return text;
  const end = lines.indexOf("---", 1);
  if (end < 0) throw new SetupError("insta header has no closing ---");
  return lines.slice(end + 1).join("\n");
}

async function loadHtml(file) {
  let raw;
  try {
    raw = await readFile(file, "utf8");
  } catch (error) {
    throw new SetupError(`cannot read ${file}: ${error.message}`);
  }
  const html = stripInstaHeader(raw);
  if (html.trim() === "") throw new SetupError(`${file} holds no HTML`);
  return html;
}

async function checkPage(browser, file, html, scheme, attempts) {
  const context = await browser.newContext({ colorScheme: scheme });
  try {
    const page = await context.newPage();
    await page.route("**/*", (route) => {
      attempts.push(`${file} (${scheme}): ${route.request().url()}`);
      return route.abort();
    });
    await page.emulateMedia({ colorScheme: scheme });
    await page.setContent(html, { waitUntil: "load" });
    const results = await new AxeBuilder({ page }).withTags(TAGS).analyze();
    return results.violations;
  } finally {
    await context.close();
  }
}

async function main(inputs) {
  const loaded = [];
  for (const file of inputs) loaded.push([file, await loadHtml(file)]);
  const attempts = [];
  let violations = 0;
  const browser = await chromium.launch();
  try {
    for (const [file, html] of loaded) {
      for (const scheme of SCHEMES) {
        const found = await checkPage(browser, file, html, scheme, attempts);
        console.log(`${path.relative(process.cwd(), file)} [${scheme}]: ${found.length} violation(s)`);
        for (const v of found) {
          violations += 1;
          for (const node of v.nodes) {
            console.log(`  ${v.id} (${v.impact}) ${node.target.join(" ")}: ${v.help}`);
          }
        }
      }
    }
  } finally {
    await browser.close();
  }
  if (attempts.length > 0) {
    throw new SetupError(`the report tried to reach the network:\n${attempts.join("\n")}`);
  }
  return violations === 0 ? 0 : 1;
}

if (process.argv[1] === fileURLToPath(import.meta.url)) {
  const args = process.argv.slice(2);
  main(args.length > 0 ? args.map((a) => path.resolve(a)) : DEFAULT_INPUTS).then(
    (code) => process.exit(code),
    (error) => {
      console.error(`setup error: ${error.message}`);
      process.exit(2);
    },
  );
}
