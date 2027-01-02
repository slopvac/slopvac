# Documentation site

The reference pages are generated from the code and data they describe. The text inside the generators is written by hand, and it can drift. The guides are the exception: you write them in `docs/guides/`, and the build copies each one to the site. Links in a guide to files that the site does not publish become links to the file on GitHub.

## Hosting

The site is served from GitHub Pages at `https://slopvac.dev/`, a custom domain behind Cloudflare. The address, including the base path, is one value: `site_url` in `docs/site.toml`. The generators take the host name from `site_url`. The rule links in `slopvac` output use the same value, which `crates/slopvac-report/build.rs` compiles in.

The schema `$id` prefix is a separate key, `schema_base`, because a v3 `$id` is fixed within its version ([policies.md](contract/policies.md), section 3.2). `crates/slopvac-model/build.rs` reads it, so `python3 scripts/generated.py` writes it into every committed schema under `schemas/v3/`. The build publishes the committed schemas byte for byte and fails when their `$id` prefix is not `schema_base`. A published schema file is therefore at the path that its `$id` names. `task docs-check` and the test suite fail when a published `$id` does not equal `schema_base` plus the file name.

Before the move to slopvac.dev the site was served at `legacy_url`, `https://slopvac.github.io/slopvac/`. With the custom domain set, GitHub Pages sends that address to the same path on slopvac.dev.

`scripts/docs/pages_artifact.py` keeps that path working: under `/slopvac/` it writes a byte-identical copy of each schema and of the `llms` files, and a redirect page for each page. A short inline script on that page keeps the fragment of an old deep link, such as a rustdoc method anchor or a guide heading. Without JavaScript, a meta refresh moves the reader to the page top. The script also writes `CNAME`, and `api/index.html` when the build has none.

It refuses to finish when `api/` holds a staging file, when the file system has no hard links, or when `api` or `api/index.html` is a link. It deletes and rewrites only the `/slopvac/` tree. It refuses a `legacy_url` path with an empty, `.` or `..` segment, or one with a link in any of its segments, before it writes or deletes anything. Removing `legacy_url` ends the redirect window.

After a deploy, `scripts/docs/probe_site.py` fetches the home page, a rule page, `llms.txt` and every schema at the new address. It checks for status 200 and for the `$id` from `schema_base`. At the old address it fetches every schema and checks that its bytes equal the copy at the new address. It also fetches an old rule page and checks that the page reaches the same page at the new address. A meta refresh on the fetched page decides: it must name the expected page, whatever URL the fetch ended on. Without a refresh, the check passes when the fetch ends on that page after HTTP redirects. It compares host, path and query, and ignores the scheme. A failure names the refresh target, or the final URL without its credentials, query and fragment.

Each fetch has a fixed time for the whole response. A fetch that runs out of time, fails in transport or gets a body shorter than its `Content-Length` counts as failed. A failed round is retried. Each round logs every failed URL. The run stops at an eight-minute deadline, before the job timeout. The deploy workflow runs it, and you can run it by hand with `python3 scripts/docs/probe_site.py`.

The site generator is Starlight (Astro), in `site/`. The build first writes plain Markdown with no framework front matter into a neutral directory. `--starlight site` then adapts that tree: the title moves into front matter, and links become route-relative so that they work under any base path. Generated content goes to `site/src/content/docs/v3/` and raw schemas to `site/public/schemas/v3/`. Both are ignored by git.

The base path comes from `site_url`. `DOCS_BASE` overrides it for a preview build or for the subpath link check.

## Landing page

The site root, `/`, is a standalone Astro page outside Starlight's layout. `scripts/docs/landing.py` assembles it during `--starlight site`, and `scripts/docs/starlight.py` writes it to `site/src/pages/index.astro`, which git ignores. `site/src/styles/landing.css` and `fonts.css` style it, `site/src/scripts/landing.js` runs the copy buttons and the before-and-after switch, and `site/src/csp.mjs` holds the Content-Security-Policy that it shares with the Starlight pages. The fonts in `site/src/fonts/` are Fraunces, Source Serif 4 and Courier Prime, bundled under the SIL Open Font License 1.1 (`site/src/fonts/OFL.txt`).

The hand-written copy is `docs/landing.md`. Its top-level heading is the headline, the only place that string is written. Under it come the lede, the two hero links, the agent's prompt as a block quote and the caption of the rewrite. Each `##` heading after that opens a section, and its first line names the section's layout, `<!-- landing: inputs -->`, `agents`, `runs`, `tune`, `plugins` or `next`, in that order. A `<!-- landing: footer -->` line opens the footer. Each layout reads a fixed set of blocks: paragraphs, one-line list items, `###` headings, block quotes and fences. The build stops when a block is missing or left over.

No number or format list on the page is typed by hand:

- A `{{name}}` placeholder in the copy expands to a count or a list from the code. `landing.build` names each one; among them are the rules and categories of the `core` data plugin, the harnesses and the agent-setup URL from `docs/site.toml`. An unknown or unused placeholder stops the build.
- The sentence with its findings, score and exit codes, the house-style files with their findings and the plugin transcript come from `tests/docs/scenarios/landing.toml`, run against the checkout's binary. The build stops when the run differs from the fixture.
- The format columns, the harness names and the hook kinds come from `scripts/docs/landing-facts.json`. `scripts/generated.py` writes it from the Rust registries (`cargo run -p slopvac --example landing-facts`), and its drift check fails when the file is stale. `landing.py` gives each registry id its words on the page. An id without words, or words for an id the registry lacks, stops the build.
- The install command is the fixed line `uv tool install slopvac`. It names no version, and the build makes no lookup and takes no switch for it.

A link in `docs/landing.md` names a page of the neutral tree, such as `guides/ci.md`, an API reference that the site build adds or one of the addresses that `landing.py` lists. The build rewrites a page link to its route, and stops on any other link, an image or raw HTML. After `astro build`, the docs-site job runs `scripts/docs/landing.py` on `site/dist`, which stops unless the built page holds one `h1` and its `h2` headings are the sections of `docs/landing.md` in order. The lychee check reads the built `index.html` with `--include-fragments=anchor-only`. `scripts/docs/lint_guides.py` lints the assembled page as plain Markdown with the repository's `slopvac.toml`, together with the guides.

## URL layout

Everything below the API major lives under `/v3/`, so a future major version gets its own tree.

| Path | Content |
| --- | --- |
| `/v3/rules/<category>/<rule>/` | One page per rule of the built-in `core` plugin. Outputs link here. A rule of another plugin has no page, and its output carries no link. |
| `/v3/rules/<category>/` | Category index. |
| `/v3/guides/<slug>/` | One page per hand-written guide in `docs/guides/`. `/v3/guides/` lists them. |
| `/v3/guides/validation-plugins/` | Generated from `examples/validation-plugins/index.toml`, with no file in `docs/guides/`. It has one table per SDK language that is `true` under `[sdk]`, then a data-only packs section, and it names each other language as not published yet. When no SDK is published, the build writes no page. |
| `/v3/styles/`, `/v3/genres/` | Style presets and genres. |
| `/v3/plugins/protocol/` | Plugin protocol v1 reference. |
| `/v3/plugins/bundled/` | Reference pages for the bundled plugins. |
| `/schemas/v3/<name>.schema.json` | Published JSON Schema files. |
| `/v3/sdk/<language>/` | One section per SDK language, and `/v3/sdk/` lists them. A section exists only while its language is set to `true` under `[sdk]` in `docs/site.toml`. |
| `/api/` | Rustdoc for the workspace crates. |
| `/api/python/` | The Python plugin SDK reference, which pdoc renders from the `slopvac_plugin` docstrings and stubs (`scripts/docs/python_api.sh`). |

## Build

Run `task docs` to write the Markdown source tree to `build/site-src`. Nothing generated is committed. CI generates the pages, lints that Markdown with slopvac, builds the site from it, and publishes that same artifact.

Run `task docs-check` locally after `task docs` to check that `build/site-src` matches a fresh build. It builds the tree in memory, compares paths and contents, and reports each missing, changed, or obsolete file. It is a local consistency check, not protection against drift in committed output, because no generated output is committed. Both commands fail on a relative link that names no generated page and on a schema with the wrong `$id`. They do not check a `#fragment` or a link to a file on GitHub. The docs-site job checks the fragments of the built site with lychee.

`task docs`, `task docs-check`, and `task docs-site` build the CLI into the default `target` directory (`scripts/docs/build_site.py`), which can replace the binary that concurrent tests use. Do not run them while nextest runs.

Run `task docs-site` to build the Starlight site in `site/dist`. It copies the rustdoc output to `site/dist/api` and renders the Python SDK reference with pdoc into `site/dist/api/python`. It needs Node from `mise.toml`. Renovate watches `site/package.json`.

GitHub Pages publishes the site from `.github/workflows/docs-deploy.yml` on pushes to `main` that change a path in the [`paths` list of the workflow](../.github/workflows/docs-deploy.yml). The list holds `docs/guides/`, `action.yml`, `examples/` and the other inputs of the generators. Of the Python SDK package it holds `packages/slopvac-plugin/src/` and the examples, so a docstring change deploys the pdoc reference at `/api/python/`. The site links repository files at the tag `v<release>`. Before the deploy, `scripts/docs/release_tag.py` checks that this tag is on `origin`. Without it, the run skips the deploy job, prints a notice and leaves the live site as it is. It also skips the deploy of a `main` tree at a candidate version whose release tag exists. The release commit carries `X.Y.Z` and is the tagged commit, so such a tree predates the release, as a re-run of an old deploy does.

The push of a release commit to `main` can run before its tag exists, and `main` can move on while the release publishes. So once a stable release has created its tag, [`release-after.yml`](../.github/workflows/release-after.yml) runs `gh workflow run docs-deploy.yml --ref main -f tag=vX.Y.Z`, and a candidate starts no deploy. That run builds the commit of the tag, not `main`: `release_tag.py --tag` requires the checkout to be the commit that the tag names on `origin`, at the version `X.Y.Z`, and fails the run otherwise. In both paths the script also requires the site to be built from the commit it checked.

Runs of `docs-deploy.yml` share one concurrency group with `queue: max`. They run one at a time, oldest first, and none is cancelled. So a push to `main` cannot replace the pending post-release run, and the Pages site takes one write at a time. A push that reaches the queue after the post-release run deploys after it. That push publishes only at the released version, a newer tree than the tag. The reverse order has a gap: a push to `main` at the released version that deploys before the post-release run is replaced by the older tree of the tag, until the next deploy from `main`.

`docs-deploy.yml` calls `.github/workflows/docs-site.yml`, which also runs from `test.yml` on pull requests when the `docs-site` path class matches. A pull request builds everything and stops before the deploy. The build steps are:

1. Build the `slopvac` binary, which the generator runs for the rule listing.
2. Run the host tests that gate the recipe guide (`docs/host-gates.toml`) with nextest's `ci` profile, and run the generator tests. The deploy build runs the host tests too, on the tree it publishes. A push from `test.yml` skips both, because the merge-group run already ran them on the same tree. The scenarios that run a code plugin cannot use a user namespace, so the job runs them as the runner user behind an egress deny. `scripts/docs/egress.py` installs iptables and ip6tables rules, tagged `slopvac-docs-egress` and scoped to that user's UID. They reject every new connection except on loopback. Before the runner starts a plugin scenario, it checks with `iptables -C` and `ip6tables -C` that every rule exists, and with `-S OUTPUT` that the tagged rules head `OUTPUT`. A TCP and DNS probe adds evidence, and these two checks decide. The job removes the rules afterwards and fails when a deletion fails or a tagged rule remains.
3. Generate the pages into a temporary directory. A recipe section of the guides appears only when the report named by `--host-tests-junit REPORT` (or the `SLOPVAC_HOST_TESTS_JUNIT` variable) shows its host tests passing. A missing report leaves the section out. A report that cannot be parsed, or that lists one test twice, stops the build.
4. Lint the generated Markdown with slopvac. `docs/site-lint.toml` holds the gate settings. The gate lints a copy made by `scripts/docs/site_gate.py`. The generator records the lines of each example fence on a rule page (`--specimens`), and the copy blanks only those lines, so the gate reads the text the page itself states. A fence on any other page is linted as written.
5. Build the Starlight site.
6. Build rustdoc with warnings denied and copy it to `dist/api`.
7. Write `CNAME` and the `/slopvac/` copies and redirect pages (`scripts/docs/pages_artifact.py`).
8. Check internal links with lychee at the root base, then build the site again at the `/slopvac/` subpath and check it there too.
9. In a run of `docs-deploy.yml`, upload the root-base site as the Pages artifact. The upload includes a manual run on another ref. Only a run on `main` deploys the artifact, once the release tag exists, and a probe job then checks the live site.

Guides link to other guides and docs with plain relative Markdown paths. The build refuses an angle-bracket destination such as `[text](<file.md>)` and names the guide. A root-relative link is kept as written, so it must include the site base, for example `/v3/cli/`.

The repository publishes with the GitHub Actions source. Changing the source in the repository settings stops deployment.

The SDK sections come from the code that ships. The Rust section links the rustdoc of `slopvac_plugin` and shows a compiled example of the crate. The Python section links the pdoc reference and shows the committed `_core.pyi` stub. The TypeScript section shows the public declaration files in `packages/slopvac-plugin-ts/api/`, including `protocol.d.ts`. `python3 scripts/generated.py` writes that file from a clean `tsc` emit, so a declaration whose source is gone shows as drift. The preview tree gets the same `/api/` artifacts as the main tree, and `tests/docs/test_site_link_check.py` runs lychee at both bases over every SDK section. The `[sdk]` table is the per-language publication gate. A language that is not `true` has no section and no entry in `llms.txt`. Its guard in `scripts/docs/llms.py` still refuses a guide that names its SDK or its package path (`packages/slopvac-plugin` for Python, `packages/slopvac-plugin-ts` for TypeScript, each lifted by its own flag). The build fails when a section and its flag disagree.

The generator takes each reference from the data that ships:

- The rule pages come from the typed output of `slopvac rules --format json`. The generator builds the `slopvac` binary with cargo from the checkout and runs it. It needs the Rust toolchain.
- The style, term and genre pages come from the `slopvac_styles_reference`, `slopvac_terms_reference` and `slopvac_context_reference` examples of the crates that own them. The generator runs each example through cargo.
- The command line and error code pages come from examples of the `slopvac` crate.
- The plugin protocol, plugin manifest and configuration pages come from the committed schemas. The protocol page also reads its error codes from `docs/reference/plugin-protocol-codes.json`. The bundled plugin pages come from the plugin manifests under `packages/slopvac-plugin/examples` and `plugins/`, and from the `core` plugin in `crates/slopvac-plugin-loader/core`, with its style presets, genres and taggers from `slopvac-styles` and `slopvac-context`.
