# Documentation site

The reference documentation is generated, so it cannot drift from the code and data it describes. The guides are the exception: you write them in `docs/guides/`, and the build copies each one to the site. Links in a guide to files that the site does not publish become links to the file on GitHub. This page records where it is published and how to build it.

## Hosting

The site is served from GitHub Pages at `https://slopvac.dev/`, a custom domain behind Cloudflare. The address, including the base path, is one value: `site_url` in `docs/site.toml`. No generator or test writes the host name. The rule links in `slopvac` output use the same value, which `crates/slopvac-report/build.rs` compiles in.

The schema `$id` prefix is a separate key, `schema_base`, because a v3 `$id` is fixed within its version ([policies.md](contract/policies.md), section 3.2). `crates/slopvac-model/build.rs` reads it, so `python3 scripts/generated.py` writes it into every committed schema under `schemas/v3/`. The build publishes the committed schemas byte for byte and fails when their `$id` prefix is not `schema_base`. A published schema file is therefore at the path that its `$id` names. `task docs-check` and the test suite fail when a published `$id` does not equal `schema_base` plus the file name.

Before the move to slopvac.dev the site was served at `legacy_url`, `https://slopvac.github.io/slopvac/`. With the custom domain set, GitHub Pages sends that address to the same path on slopvac.dev. `scripts/docs/pages_artifact.py` keeps that path working: under `/slopvac/` it writes a byte-identical copy of each schema and of the `llms` files, and a redirect page for each page. A short inline script on that page keeps the fragment of an old deep link, such as a rustdoc method anchor or a guide heading. Without JavaScript, a meta refresh moves the reader to the page top. It also writes `CNAME`. It deletes and rewrites only the `/slopvac/` tree. It refuses a `legacy_url` path with an empty, `.` or `..` segment, or one with a link in any of its segments, before it writes or deletes anything. Removing `legacy_url` ends the redirect window.

After a deploy, `scripts/docs/probe_site.py` fetches the home page, a rule page, `llms.txt` and every schema at the new address. It checks for status 200 and for the `$id` from `schema_base`. At the old address it fetches every schema and checks that its bytes equal the copy at the new address. It also fetches an old rule page and checks that the page reaches the same page at the new address. A meta refresh on the fetched page decides: it must name the expected page, whatever URL the fetch ended on. Without a refresh, the check passes when the fetch ends on that page after HTTP redirects, comparing host, path and query and ignoring the scheme. A failure names the refresh target, or the final URL without its credentials, query and fragment. Each fetch has a fixed time for the whole response. A fetch that runs out of time, fails in transport or gets a body shorter than its `Content-Length` counts as failed, and a failed round is retried. Each round logs every failed URL, and the run stops at an eight-minute deadline, before the job timeout. The deploy workflow runs it, and you can run it by hand with `python3 scripts/docs/probe_site.py`.

The site generator is Starlight (Astro), in `site/`. The build first writes plain Markdown with no framework front matter into a neutral directory. `--starlight site` then adapts that tree: the title moves into front matter, and links become route-relative so that they work under any base path. Generated content goes to `site/src/content/docs/v3/` and raw schemas to `site/public/schemas/v3/`. Both are ignored by git.

The base path comes from `site_url`. `DOCS_BASE` overrides it for a preview build or for the subpath link check.

## Landing page

The site root, `/`, is a Starlight splash page that `scripts/docs/landing.py` assembles during `--starlight site`. It writes `site/src/content/docs/index.mdx`, which git ignores. The hand-written copy is `docs/landing.md`. Its top-level heading is the headline, the only place that string is written. The paragraph under it is the tagline, and the first link list holds the hero buttons.

Each `##` heading after that opens a section. The sections `Functionality`, `Tooling` and `Architecture` become cards in one card grid, each with its title as an `h2` heading, and `Read next` becomes link cards. Each of them holds only list items of the form `- [label](page): text`, and the build stops when one of them is not there or holds anything else. `site/src/styles/landing.css` styles the example panel and the overview cards with Starlight's own colour and type tokens. Each `<!-- landing: NAME -->` marker becomes a generated part:

- `example`: The `quick-start` scenario, run against the checkout's binary. The panel shows the scenario's sentence with each matched span marked, the rules that matched and the rewrite. The build stops when the rewrite has a finding or exits other than 0, or when the run differs from the fixture.
- `catalog`: One list item with the counts of the core rules that have pages: rules, categories and judgment rules. A rule whose category is not in the catalog stops the build.
- `install`: The install command. A production build, the Pages deploy, pins the newest wheel that PyPI lists and has not yanked, looked up when the site is built. When the lookup fails, the command leaves out the pin (`uv tool install --prerelease allow slopvac`). Any other build is a preview: it pins the version in `Cargo.toml`, in PEP 440 form, and says that the version may not be published yet. Select the mode with `build_site.py --install published|preview`.
- `harnesses`: The agent harness item. It lists the harnesses with steering, with skills and with reviewer agents, from the registry in `crates/slopvac-agents/src/harness.rs`.
- `plugins`: The plugin item, with every hook kind of `HookKind::ALL` by wire name, binary extractors included.

`scripts/docs/landing-facts.json` holds the data of the last two. `scripts/generated.py` writes it from the Rust code (`cargo run -p slopvac --example landing-facts`), and its drift check fails when the file is stale.

A link in `docs/landing.md` names a page of the neutral tree, such as `guides/ci.md`, and the build rewrites it to its route. The build stops on a link to a page that does not exist, an absolute URL, an image or raw HTML, so the copy cannot add an external resource. After `astro build`, the docs-site job runs `scripts/docs/landing.py` on `site/dist`, which stops unless the built `h2` headings are the sections of `docs/landing.md` in order. The lychee check reads the built pages with `--include-fragments=anchor-only`, so a link to a heading that Astro did not render fails. `scripts/docs/lint_guides.py` lints the assembled page with the repository's `slopvac.toml`, together with the guides, and the lychee check reads the built `index.html`.

## URL layout

Everything below the API major lives under `/v3/`, so a future major version gets its own tree.

| Path | Content |
| --- | --- |
| `/v3/rules/<category>/<rule>/` | One page per rule of the built-in `core` plugin. Outputs link here. A rule of another plugin has no page, and its output carries no link. |
| `/v3/rules/<category>/` | Category index. |
| `/v3/guides/<slug>/` | One page per hand-written guide in `docs/guides/`. `/v3/guides/` lists them. |
| `/v3/styles/`, `/v3/genres/` | Style presets and genres. |
| `/v3/plugins/protocol/` | Plugin protocol v1 reference. |
| `/v3/plugins/bundled/` | Reference pages for the bundled plugins. |
| `/schemas/v3/<name>.schema.json` | Published JSON Schema files. |
| `/v3/sdk/<language>/` | One section per SDK language, and `/v3/sdk/` lists them. A section exists only while its language is set to `true` under `[sdk]` in `docs/site.toml`. |
| `/api/` | Rustdoc for the workspace crates. |
| `/api/python/` | The Python plugin SDK reference, which pdoc renders from the `slopvac_plugin` docstrings and stubs (`scripts/docs/python_api.sh`). |

## Build

Run `task docs` to write the Markdown source tree to `build/site-src`. Nothing generated is committed. CI generates the pages, lints that Markdown with slopvac, builds the site from it, and publishes that same artifact.

Run `task docs-check` locally after `task docs` to check that `build/site-src` matches a fresh build. It builds the tree in memory, compares paths and contents, and reports each missing, changed, or obsolete file. It changes nothing. It is a local consistency check, not protection against drift in committed output, because no generated output is committed. Both commands fail on a broken link or a schema with the wrong `$id`.

Run `task docs-site` to build the Starlight site in `site/dist` and copy the rustdoc output to `site/dist/api`. It needs Node from `mise.toml`. Renovate watches `site/package.json`.

GitHub Pages publishes the site from `.github/workflows/docs-deploy.yml` on pushes to `main`. It calls `.github/workflows/docs-site.yml`, which also runs from `test.yml` on pull requests when the `docs-site` path class matches. A pull request builds everything and deploys nothing. The build steps are:

1. Build the `slopvac` binary, which the generator runs for the rule listing.
2. Run the host tests that gate the recipe guide (`docs/host-gates.toml`) with nextest's `ci` profile, and run the generator tests. The deploy build runs the host tests too, on the tree it publishes. A push from `test.yml` skips both, because the merge-group run already ran them on the same tree. The scenarios that run a code plugin cannot use a user namespace (bead slopvac-8l4.23.201), so the job runs them as the runner user behind an egress deny. `scripts/docs/egress.py` installs iptables and ip6tables rules, tagged `slopvac-docs-egress` and scoped to that user's UID. They reject every new connection except on loopback. Before the runner starts a plugin scenario, it checks with `iptables -C` and `ip6tables -C` that the rules are at the head of `OUTPUT`. A TCP and DNS probe only corroborates them. The job removes the rules afterwards and fails when a deletion fails or a tagged rule remains.
3. Generate the pages into a temporary directory. A recipe section of the guides appears only when the report named by `--host-tests-junit REPORT` (or the `SLOPVAC_HOST_TESTS_JUNIT` variable) shows its host tests passing. A missing report leaves the section out. A report that cannot be parsed, or that lists one test twice, stops the build.
4. Lint the generated Markdown with slopvac. `docs/site-lint.toml` holds the gate settings.
5. Build the Starlight site.
6. Build rustdoc with warnings denied and copy it to `dist/api`.
7. Write `CNAME` and the `/slopvac/` copies and redirect pages (`scripts/docs/pages_artifact.py`).
8. Check internal links with lychee at the root base, then build the site again at the `/slopvac/` subpath and check it there too.
9. In a run of `docs-deploy.yml`, upload the root-base site as the Pages artifact. That includes a manual run on another ref. Only a run on `main` deploys the artifact, and a probe job then checks the live site.

Guides link to other guides and docs with plain relative Markdown paths. The build refuses an angle-bracket destination such as `[text](<file.md>)` and names the guide. A root-relative link is kept as written, so it must include the site base, for example `/v3/cli/`.

The repository publishes with the GitHub Actions source. Changing the source in the repository settings stops deployment.

The SDK sections come from the code that ships: the Rust section links the rustdoc of `slopvac_plugin` and shows a compiled example of the crate, the Python section links the pdoc reference and shows the committed `_core.pyi` stub, and the TypeScript section shows the public declaration files in `packages/slopvac-plugin-ts/api/`, including `protocol.d.ts`, which `python3 scripts/generated.py` writes from a clean `tsc` emit, so a declaration whose source is gone shows as drift. The preview tree gets the same `/api/` artifacts as the main tree, and `tests/docs/test_site_link_check.py` runs lychee at both bases over every SDK section. The `[sdk]` table is the per-language publication gate: a language that is not `true` has no section, no entry in `llms.txt`, and its guard in `scripts/docs/llms.py` still refuses a guide that names its SDK or its package path (`packages/slopvac-plugin` for Python, `packages/slopvac-plugin-ts` for TypeScript, each lifted by its own flag). The build fails when a section and its flag disagree.

The generator takes each reference from the data that ships:

- The rule pages come from the typed output of `slopvac rules --format json`. The generator builds the `slopvac` binary with cargo from the checkout and runs it. It needs the Rust toolchain.
- The style, term and genre pages come from the `reference` example of the crate that owns them. The generator runs each example through cargo.
- The command line and error code pages come from examples of the `slopvac` crate.
- The plugin protocol, plugin manifest and configuration pages come from the committed schemas. The protocol page also reads its error codes from `docs/reference/plugin-protocol-codes.json`. The bundled plugin pages come from the plugin manifests under `packages/slopvac-plugin/examples`.
