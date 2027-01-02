# Engineering standards

This page lists the requirements every change to the Rust code in `crates/` must meet. Reviewers, human and agent, check a change against it.

- A rule marked "target: after `<bead>`" is not met by the whole code base yet. New code follows it. Existing code moves when the named bead lands.
- A rule without a marker holds now.
- To deviate from a rule, follow [How to request a departure](#how-to-request-a-departure).

Each rule gives a source. A repository source is a link. A source written as skill `<id>` is a coding-agent standard, not a repository file. Skill ids refer to the team's OpenCode plugin standards.

## Errors

- Libraries define one `thiserror` enum per module and a `Result` alias. Derive `Error`, do not write `Display` by hand, and size each enum to its operation. Exception: a `Display` that must sanitize text. Why: callers match on variants, and the derive keeps messages and sources in sync. Target: after `slopvac-8l4.3.50` (engine) and `slopvac-8l4.2.32` (contract and plugins), because `slopvac-engine`, `slopvac-plugins` and `slopvac-rules` still use error structs or hand-written `Display`. Sources: [architecture record, decision 10](design/0001-slopvac-3-architecture.md#10-error-and-diagnostic-rendering-thiserror-anyhow-annotate-snippets), skill `lang-rust-libraries`.
- The binary reports failures through the typed `CliError`. Each error carries a stable kebab-case code. Text output renders `error[<code>]: <message>`. Why: codes are part of the interface and message text is not. Sources: [`errors.rs`](../crates/slopvac/src/errors.rs), [policies, error codes](contract/policies.md#35-error-codes).
- Take every code from one registry. No free-string code at a call site. Target: after `slopvac-8l4.21.6`.
- Never reuse a code and never change its meaning. A retired code stays in the generated docs, marked retired. Source: [policies, error codes](contract/policies.md#35-error-codes).
- Use only exit codes 0 (pass), 1 (a gate failed) and 2 (run incomplete). Treat exit 2 as incomplete. An uncontained panic on the main thread exits 101. In the language server, a panic on the lint worker is joined and reported as `lsp-worker-panicked` with exit 2. Keep panics out of library code. Source: [policies, error codes](contract/policies.md#35-error-codes).

## Logging and output

- Every user-facing message comes from one message registry. The registry covers CLI output, error and diagnostic messages, notices, help text, and language server and report text. No literal message at a call site. Each stable error code maps to a message template with named parameters. The docs generator reads the same registry, and a CI check rejects bypassing literals. Why: one source keeps wording, codes and generated docs in step. Target: after `slopvac-8l4.21.6`. Source: [policies, error codes](contract/policies.md#35-error-codes).
- These exemptions apply, per the design on `slopvac-8l4.21.6`:
  - Clap's built-in text (usage errors and section headings) stays with clap.
  - Prose on generated reference pages is exempt because the prose gate covers it, and so is the code that writes those pages, such as `slopvac-context/src/reference.rs` and `crates/slopvac/src/reference.rs`. So are the comments of the starter config `crates/slopvac/templates/slopvac.toml`, which come from the config schema and which the prose gate covers.
  - `frontmatter-spans` takes no registry dependency because its callers wrap its errors.
  - The refusals of `action.yml` that run before the install step, such as the removed-input check, are inline text: they run before slopvac is installed, when no registry exists yet.
  - The `ValueError` and `RuntimeError` text of the Python plugin SDK (`packages/slopvac-plugin`) is exempt. The binding raises the `Display` text of the core's typed `SetupError`, and a Python author reads it as a Python exception, not as slopvac output. That wording is not a contract: a test of an SDK refusal asserts the exception type, not its text.
  - Text that only contributors see is exempt. The exemption covers the compile errors of `slopvac-messages-derive`, the lock audit that `check_lock` in `slopvac/src/messages.rs` returns to the registry tests, and the output and the error text of the `slopvac-schemas` generator.
- The `evidence` of a context tag takes its text from the registry. The built-in context evidence strings (`slopvac-context/src/builtin/sentence.rs`) use the registry but stay internal, and two of them, the negated literal and the mechanism clause, keep the matched text. Context-tag evidence in a log, a report or stderr must not show the matched text (policies section 1.7).
- Apart from the exemptions above, the message registry follows these rules, so a later move to Fluent needs no rewrite. Every message code is a valid Fluent message id. Parameters are named, never positional. All rendering goes through one function in `slopvac-messages`, never through per-variant `Display` bodies. Parameter types are plain values (strings, numbers, redacted paths), and counts are marked for later plural selection. Keep text out of code where possible, and add a test that exports the whole catalog as `.ftl` to prove compatibility. Add no Fluent dependency now. Target: after `slopvac-8l4.21.6`.
- Libraries stay silent. No `println!`, `eprintln!` or `dbg!` in a library crate. They emit `tracing` events and spans and return values. Why: the binary owns the streams. The workspace lints `print_stdout` and `print_stderr` enforce it, and the three binaries opt out with a reasoned allow. Existing violations carry a crate-level `TEMPORARY` allow, and the standards-migration beads `slopvac-8l4.12.33`, `slopvac-8l4.2.32`, `slopvac-8l4.14.26` and `slopvac-8l4.3.50` track the burn-down. Source: skill `lang-rust-libraries`.
- The binary installs one stderr subscriber, and `SLOPVAC_LOG` turns it on. Logging is off when the variable is unset, and no log file exists. Sources: [`logging.rs`](../crates/slopvac/src/logging.rs), [policies, logging](contract/policies.md#17-logging-and-redaction).
- The language server writes only protocol frames to stdout. Why: stdout is the transport. Source: [plan, Language and runtime](design/slopvac-3.md#language-and-runtime).
- Logs, panics and error chains never carry document text, matched spans, front matter values, terms, credentials or `Authorization` headers. Show paths relative to the project root, `<external>/<file name>` outside it, and `<stdin>` for stdin. Strip URL user-info before logging. Source: [policies, logging](contract/policies.md#17-logging-and-redaction).
- Escape output through `slopvac-sanitize` only. Do not write another escaper for terminal, XML, GitHub or HTML output. Why: escaping defects are injection defects. Target: after `slopvac-8l4.2.32`, because `slopvac-report` still has its own escapers. `slopvac-sanitize` already offers terminal, HTML and workflow escaping, but it has no XML-specific coverage (the XML 1.0 character rule) for the report formats. Sources: [threat model](contract/threat-model.md) (O1 to O4), [`slopvac-sanitize`](../crates/slopvac-sanitize/src/lib.rs).
- Build every JSON document slopvac writes from a typed model: a Rust type that derives `Serialize`. For a format that slopvac defines, the type also derives `JsonSchema`, and `slopvac-schemas` generates its schema. Do not assemble output with `serde_json::json!`, with a `serde_json::Map` filled key by key, or with a string that holds JSON. Write schema fragments with `schemars::json_schema!`. Tests, benches, examples and `cfg(test)` code are exempt. Why: a hand-built document drifts from its published schema, and nothing checks it. A typed model makes the generator and the conformance tests check every key. The ast-grep rule `no-hand-json` catches `json!` and JSON built in a string. Its allow list is empty and can only be extended with the maintainer's sign-off. The rule cannot see a `serde_json::Map` filled key by key, so reviewers check that form. CI runs the rule through `scripts/ci/check_no_hand_json.py`. An allow-list entry names a file and a category, with no count, so a new finding in a listed file passes the checker and reviewers check it. On a pull request, the checker also compares the allow list with the base: a new permanent entry needs the maintainer's `no-hand-json-growth` label, and a new `TEMPORARY` entry never passes. Clippy's `disallowed-macros` is not used for this, because it cannot see JSON built in a string. A document in an external format (SARIF, Code Climate, reviewdog) comes from a typed model too, but it has no generated schema. A test validates it against a schema pinned under `crates/slopvac-report/tests/fixtures`: the published schema for SARIF, and a transcription of the pinned specification for Code Climate and reviewdog, which publish none. Sources: [policies, schema source](contract/policies.md#39-schema-source), [`no-hand-json.yml`](../ast-grep/rules/no-hand-json.yml).

## Panics and lints

- No `unwrap()` in library code. The workspace lint `unwrap_used` enforces it. Existing violations carry a crate-level `TEMPORARY` allow, and the standards-migration beads `slopvac-8l4.12.33`, `slopvac-8l4.2.32`, `slopvac-8l4.14.26` and `slopvac-8l4.3.50` track the burn-down. Source: skill `lang-rust-quality`.
- Use `expect` only for an invariant from local construction or bundled data (a regex literal, an embedded table). Mark the site `#[expect(clippy::expect_used, reason = "...")]`. Do not call `expect` on input from a file, the network, a plugin or the user. Return an error. The workspace lint `expect_used` enforces it. Existing violations carry a crate-level `TEMPORARY` allow, and the standards-migration beads `slopvac-8l4.12.33`, `slopvac-8l4.2.32`, `slopvac-8l4.14.26` and `slopvac-8l4.3.50` track the burn-down.
- Every `#[allow]` and `#[expect]` has a `reason`. Use `#[expect(..., reason = "...")]` for a local suppression, so a stale one fails. A workspace-level allow carries `reason = "..."`. A crate-level temporary allow names the burn-down bead in its reason. The workspace lint `allow_attributes_without_reason` enforces it. Existing violations carry a crate-level `TEMPORARY` allow, and the standards-migration beads `slopvac-8l4.12.33`, `slopvac-8l4.2.32`, `slopvac-8l4.14.26` and `slopvac-8l4.3.50` track the burn-down.
- Use a module-level `#![allow(dead_code, unreachable_pub, missing_docs, reason = "...")]` only in test-support modules shared across more than one test binary (for example `tests/common/mod.rs`). Give each a reason. Never use one in production code, and never mark one temporary. No lint enforces this rule, so reviewers check it.
- An integration-test binary under `crates/*/tests/` may keep a file-wide `#![allow(clippy::unwrap_used, clippy::expect_used, clippy::panic, reason = "...")]` only where one already exists; see the approved departures. A new integration-test file puts a scoped `#[expect(...)]` or `#[cfg(test)]` on the helpers that need those three lints instead. No lint enforces this rule, so reviewers check it.
- Never discard a `#[must_use]` result with `.ok()`. Handle or propagate it. Where ignoring is right, write `let _ = ...` with a comment, or `#[expect(clippy::let_underscore_must_use, reason = "...")]` that names why failure is harmless. Use `map_err` in a way that keeps the source error. Narrow numbers with `try_from` and return an error, never with silent saturation. Use saturating helpers only for lossless widening. Writes into a `String` cannot fail, so route them through a small per-crate infallible helper with one scoped `#[expect(clippy::let_underscore_must_use, reason = "...")]`, never a file-wide or crate-wide expect. No workspace lint enforces this rule yet, so reviewers check it. Source: skill `lang-rust-quality`.
- Set `[workspace.lints.clippy]` to `pedantic = warn`. CI denies warnings through `-D warnings`. Add these restriction and nursery lints at least: `unwrap_used`, `expect_used`, `panic`, `todo`, `unimplemented`, `dbg_macro`, `allow_attributes_without_reason`, `undocumented_unsafe_blocks` and `clone_on_ref_ptr`. Add `print_stdout` and `print_stderr` for library crates, and `indexing_slicing` and `string_slice` for parser crates. Why: a reviewer cannot check by eye what a lint can check on every build. The root `Cargo.toml` sets all of these except the parser pair. The three binaries (`slopvac`, `slopvac-schemas` and the plugin launcher) opt out of the print lints with a reasoned allow, and each parser crate opts in from its `lib.rs`, because a crate that sets `workspace = true` cannot add lints. Existing violations carry a crate-level `TEMPORARY` allow that names the burn-down bead. Source: skill `lang-rust-quality`.
- `unsafe` is forbidden. The workspace sets `unsafe_code = "forbid"`. Three crates are exceptions. `slopvac-pcre2` wraps the PCRE2 C library, and `slopvac-plugin-node` is the Node-API addon of the TypeScript SDK; each sets `unsafe_code = "deny"`, and only its `src/ffi.rs` opts in. `slopvac-fs` reads the macOS access control list through the open descriptor; it sets `unsafe_code = "deny"`, and only `src/acl/ffi.rs` opts in. See the [approved departures](#approved-departures). Sources: [`Cargo.toml`](../Cargo.toml), [`slopvac-pcre2/Cargo.toml`](../crates/slopvac-pcre2/Cargo.toml), [`slopvac-plugin-node/Cargo.toml`](../crates/slopvac-plugin-node/Cargo.toml), [`slopvac-fs/Cargo.toml`](../crates/slopvac-fs/Cargo.toml).
- The plugin protocol core in `slopvac-plugin` has no `unsafe` and keeps the workspace `forbid`, with the `driver` feature on or off. The SDK bindings that wrap it (PyO3 for Python, napi-rs for TypeScript) are separate crates, and each one needs its own recorded departure and an audit of the generated code for each pinned version before it lands. No binding may move `unsafe` into the core. Source: [`slopvac-plugin/Cargo.toml`](../crates/slopvac-plugin/Cargo.toml).
- Code builds clean under the workspace lints. `cargo clippy --workspace --all-targets --all-features -- -D warnings` passes. Source: [CONTRIBUTING, Rust workspace](../CONTRIBUTING.md#rust-workspace).

## Workspace and manifests

- Declare every dependency version once under `[workspace.dependencies]` and use `dep.workspace = true` in the crate. The rule also covers dev-dependencies, patch pins and feature sets. Source: skill `lang-rust-packaging`.
- Every crate except `slopvac-pcre2`, `slopvac-plugin-node` and `slopvac-fs` sets `[lints] workspace = true`. Each of the three repeats the workspace lints with `unsafe_code = "deny"`, so only its FFI module can opt in; the `slopvac-fs` exception, for `src/acl/ffi.rs`, is the one the owner approved on 2026-12-25 (see the approved departures). Every crate inherits `version`, `edition`, `rust-version` and `license` from `[workspace.package]`. The one exception is the `license` of the `slopvac` crate. `scripts/third_party_notices.py` writes it, with the `license` of `crates/slopvac/pyproject.toml`, as the licences of everything the binary embeds (`crates/slopvac/THIRD-PARTY-NOTICES`). The `third-party-notices` entry of `scripts/generated.py` fails when either differs. Source: [`Cargo.toml`](../Cargo.toml), [`crates/slopvac/Cargo.toml`](../crates/slopvac/Cargo.toml).
- Keep the toolchain pin and the `rust-version` floor. `rust-toolchain.toml` pins the dev toolchain. `mise.toml` repeats its version, components and profile, so a global mise config does not override it. A global override file still wins. Bump both together. The `Rust pins agree` step of the `Fast checks` job fails when they differ. `rust-version` in `Cargo.toml` trails stable by two minor releases. Raise it only with a recorded reason. Normal CI builds and tests use the pinned toolchain, and sanitizer fuzzing in `rust-fuzz.yml` uses a dated nightly. No CI job checks the `rust-version` floor. Source: [`Cargo.toml`](../Cargo.toml).
- Pin a dependency only with a comment that gives the reason. Source: [`Cargo.toml`](../Cargo.toml) (`pcre2-sys`, `saphyr-parser`).
- A new crate needs a `Cargo.lock` entry in `extra-files` of `release-please-config.json`. Run `task sync-release-please`. Source: [CONTRIBUTING, Rust workspace](../CONTRIBUTING.md#rust-workspace).

## API surface

- `lib.rs` is a thin facade. Declare modules private, mark items `pub(crate)` by default, and re-export a curated list with `pub use`. Why: every `pub` item is a promise. Target: after `slopvac-8l4.12.33` (CLI), `slopvac-8l4.3.50` (engine) and `slopvac-8l4.2.32` (contract and plugins), because `slopvac`, `slopvac-config`, `slopvac-agents`, `slopvac-plugins` and `slopvac-update` still expose many public modules. Source: skill `lang-rust-packaging`.
- No glob re-exports (`pub use x::*`). Target: after `slopvac-8l4.3.50`, because `slopvac-rules` still re-exports `slopvac-model` with a glob. Source: skill `lang-rust-packaging`.
- Public contract types are `#[non_exhaustive]` and have constructors. The rule covers the types in `slopvac-model` and the plugin protocol messages. Why: adding a field or variant must not break callers. Target: after `slopvac-8l4.3.50` (model) and `slopvac-8l4.2.32` (protocol).
- Every public item has docs, and every `lib.rs` opens with a one-sentence purpose. The workspace denies broken intra-doc links and warns on missing docs. Sources: [`Cargo.toml`](../Cargo.toml), [3.0 plan, generated reference files](design/slopvac-3.md#generated-documentation).

## Dependencies and crate layout

### Layering rules

- Dependencies point downward. A leaf crate depends on no crate above it. The `slopvac` binary wires the libraries together. Dev-dependency cycles are also not allowed. Target for the existing `slopvac-migrate` to `slopvac-agents` dev cycle: after `slopvac-8l4.14.26`. Source: skill `lang-rust-packaging`.
- Build command trees with the clap builder API (`Command`, `Arg`) only. Why: one style, trees built by each library's `command()`, and no unused proc-macro build cost. The `clap` entry in [`Cargo.toml`](../Cargo.toml) enables no `derive` feature.
- No async runtime. Use rayon for CPU work, and threads with crossbeam-channel for waiting work. `tokio` and `async-std` are banned in `deny.toml`. Sources: [architecture record, decision 3](design/0001-slopvac-3-architecture.md#3-no-async-runtime), [`deny.toml`](../deny.toml).
- One cohesive theme per crate, named for the theme. Never name a crate or module `util`, `common`, `misc`, `helpers` or `shared`. Open the `lib.rs` docs with a one-sentence purpose. Source: skill `lang-rust-packaging`.
- A helper with one user stays in that crate. Create a shared crate only when at least two dependants share its theme. Source: skill `quality-code-policy`.
- A shared crate holds no slopvac domain types, depends only on `std` and vetted crates, and never depends upward. Source: skill `lang-rust-packaging`.
- A library may expose a clap `command()` and `run()` for the CLI to wire. The CLI relies on that pattern. Sources: [`cli.rs`](../crates/slopvac/src/cli.rs), bead `slopvac-8l4.12.13`.

### Crate edges and dependencies

Each heading names the crate or edge that a rule covers.

#### slopvac-agents to slopvac-sanitize and slopvac-fs

`slopvac-agents` depends on `slopvac-sanitize` to escape the project's `.slopvac/PRIME.md` notes for the terminal before `prime` prints them, and on `slopvac-fs` for the confined, capped read. Both are leaf crates below it, and neither adds a new layer. Source: [`prime.rs`](../crates/slopvac-agents/src/prime.rs).

#### slopvac-agents to slopvac-plugin-loader

`slopvac-agents` depends on `slopvac-plugin-loader` for `Plugins`, and `slopvac-plugin-loader` depends on `slopvac-config`, so the edges run agents, then plugins, then config. `Guidance::load` builds `Plugins::core()` to read the project's `slopvac.toml`. Tests that need real packs live in `slopvac-agents`, because `slopvac-config` cannot depend on the loader above it. Its `tests/plugin_presets.rs` checks the layer stack against the embedded core plugin. `slopvac prime` builds `Plugins::core()` once, so the guidance loader keeps no cache of it. Source: [`guidance.rs`](../crates/slopvac-agents/src/guidance.rs), [`plugin_presets.rs`](../crates/slopvac-agents/tests/it/plugin_presets.rs).

#### slopvac-lsp to slopvac-fs

`slopvac-lsp` depends on `slopvac-fs` for `MAX_DOCUMENT_BYTES`, so the frame cap is the 64 MiB document cap and no second constant exists. `slopvac-fs` is a leaf crate below it, so the edge points downward and adds no layer. `FrameError` carries an error kind and never client bytes, so a frame error cannot leak document text into a message or log (policies section 1.7). Source: [`frame.rs`](../crates/slopvac-lsp/src/frame.rs), [`Cargo.toml`](../crates/slopvac-lsp/Cargo.toml).

#### slopvac-engine to slopvac-comments

`slopvac-engine` depends on `slopvac-comments` so code-comment mode (`Input::comments`, `fix_document`) reads the comments of a source file, and `EngineError::Comments` holds the `slopvac_comments::ExtractError` as its source. `slopvac-comments` is a leaf crate below the engine: it depends on no slopvac crate, so the edge points downward. Source: [`comments.rs`](../crates/slopvac-engine/src/comments.rs), [`Cargo.toml`](../crates/slopvac-comments/Cargo.toml).

#### slopvac-engine to slopvac-report

`slopvac-engine` depends on `slopvac-report` so the `cases` command prints its notice with the report's own text line, `notice[<code>]: <message>`, through `slopvac_report::render_notice`. The shared renderer keeps one wording and one escaping path for a notice in text output. `slopvac-report` depends only on `slopvac-messages`, `slopvac-model` and `slopvac-sanitize`, and never on the engine, so the edge points downward. Source: [`render_notice`](../crates/slopvac-report/src/lib.rs), [`Cargo.toml`](../crates/slopvac-report/Cargo.toml).

#### slopvac-plugin-loader

##### Reading plugin trees

- `slopvac-plugin-loader` loads the core plugin and the synced plugins.
- It reads the lock and the store from `slopvac-plugins`, so it sits above that crate.
- It finds each tree through `Store::installed_tree`: a directory that sync used in place is read from the project, and every other source from the store.
- The lock pins the path of that directory and not its content, so the hash is that of the tree as it is now.
- A path that does not exist, or that names something other than a directory, goes to the store.
- A path that cannot be read is refused with `plugin-store-unreadable`.

##### Trust

- Each load also takes the caller's trust answer for each code plugin.
- It refuses a code plugin that is not trusted (`plugin-untrusted`) or whose trust store cannot answer (`plugins-store-failed`).
- A code plugin that provides only `prime` snippets, or no file at all, needs no trust answer.
- A load reads no snippet, so it neither expands nor counts the `prime` entries.
- The trust check runs before any parsing past the manifest, compiling, registering or budget charge, but not before the integrity pass reads the files from disk.

##### Revocation

- Before any other check of a locked plugin, the load reads the cached revocation list.
- It reads only the cache and never fetches the list.
- It refuses a plugin whose locked digest or signing key the list names with `plugin-revoked`, also when its hash is trusted.
- A cached list that does not verify or cannot be read stops the load with `revocation-cache-invalid`, and the refusal names no path.
- When the list was never fetched, the load goes on without this check.
- An unreadable file in an untrusted plugin reports `SyncedError::StoreUnreadable`, because the install is damaged whatever its trust state.

##### Parsing and budgets

- It uses `globset` to parse `provides` globs and builds each regex itself under `regex` nesting and size limits, so a hostile glob is a typed refusal and never a panic.
- It charges the X3 budgets while it loads: manifest and file bytes, rules, and the compiled size of each pattern as PCRE2 reports it, which stops the load before the next pattern compiles.
- Each pattern of a tagger is reserved and settled the same way, so a tagger stops compiling at the first pattern that crosses the budget.
- Every refusal has the code `rules-budget-exceeded`, and the binary registers its message catalog.
- A budget refusal names the plugin whose load crossed it.

##### Collisions

- A synced plugin's taggers register after the core's, under the same pattern cap, and its patterns count toward the run's compiled-pattern budget.
- A tagger that takes the id of another tagger, or emits a tag that a core tagger emits, is refused.
- The built-in ids and tags include the declared-context tagger's id and the context tags of the built-in genres, which `slopvac-context` reports.
- The `Plugins` constructors that can take a plugin (`new`, `new_within`, `with_synced`, `with_synced_within` and `with_synced_charging`) require a reserved set of the context tags that the caller's config declares for its genres.
- Each of these refusals is `PluginLoadError::TaggerCollision`, with the code `plugin-tagger-collision`, and its message names the plugin and the tagger id, never a pattern.
- A plugin whose rule has the id of a core one, or whose qualified rule id another plugin supplies, is refused with `plugin-rule-id-collision`.
- A plugin category may share a bare id with a core category, because the engine keys categories by plugin and id, so the code `plugin-category-id-collision` is retired.
- The core rule ids are collected before any plugin is checked.
- They include the ids of the rule sets that the binary ships beside the core plugin, such as the term-casing rules, which `with_synced_within` takes.
- A core clash outranks a duplicate qualified id.
- Within each class, the refusal names the lowest qualified id `<plugin>:<category>.<rule>`, compared as the whole text byte by byte.
- The plugin and rule it names are then the same for any reordering of the same loaded entries, whether the entries are plugins or the categories inside them.
- Two plugins may share a bare rule id because plugin ids qualify them.

##### File size limits

- A file in a plugin directory may hold up to 2 MiB, and a larger one is refused with `rules-file-too-large`.
- A style file is the exception: it may hold up to 1 MiB, and a larger one is refused with `style-too-large`, before its bytes are decoded.
- A source that is not a directory, such as the embedded core, caps only rule and category files (2 MiB, `rules-file-too-large`) and style files (1 MiB).
- The byte budgets bound its other files.

##### Use in lint and the tag registry

- `slopvac lint` loads the plugins that the root config lists, once per run, and hands their rules to the engine.
- In a data-plugin run (config.md, section 1.3.5) it loads the plugins of each input's nearest config instead, once per config.
- The loads of a run all charge one rule-load budget. `Plugins::with_synced_charging` takes it, and charges the embedded core once.
- The reserved tags are the context tags that the run's genres declare.
- The trust store decides whether each code plugin loads.
- `Plugins::tag_registry` hands the run's taggers to the engine.
- It lists the built-in taggers first, then each synced plugin's declarative taggers in load order, under their bare ids.
- Each plugin tagger is the one that the load compiled.
- When the run lists a synced plugin, the binary keeps that registry in the run's `RunContext`, and the lint engines, genre probes and language server engines of that load all share it.
- Without a synced plugin, each engine builds the built-in registry.

- Source: [`synced.rs`](../crates/slopvac-plugin-loader/src/synced.rs), [`expand.rs`](../crates/slopvac-plugin-loader/src/expand.rs), [`verified.rs`](../crates/slopvac-plugins/src/sync/verified.rs).

#### slopvac-schemas: the generator

- `slopvac-schemas` generates the `schemas/v3` files from the Rust types, so it depends on the crates that own those types.
- The crates are `slopvac-model` and `slopvac-rules`, and the crates that hold wire types: `slopvac-config` (config), `slopvac-context` (taggers and genres) and `slopvac-terms` (terms and blocklists).
- The others are `slopvac-agents` (the claims report and the review plan), `slopvac-plugin-loader` (the plugin manifest) and `slopvac-update` (the `--version --json` document type).
- It also depends on `slopvac`, the CLI library crate.
- From it the generator takes the doctor report type, the explain-config document type, the rules and explain output types and the code list of the message registry, which it writes as `docs/reference/error-codes.json`.
- It depends on `slopvac-sanitize`, a leaf crate, so the lock `source` pattern excludes the code points that `slopvac_sanitize::is_unsafe` flags, taken from `slopvac_sanitize::unsafe_ranges` and never copied.
- The plugin index and the lockfile have typed models in `slopvac-plugins` (`Index` and `Lockfile`).
- They are validated domain types that hand-written parsers build, not wire models, so a derive from them would not describe the documents.
- Schema-only helper types in this crate describe the documents instead, and the conformance corpus runs through both: both validators accept the `valid/` fixtures and refuse the `invalid/` fixtures.
- The plugin index has two intentional exception directories.
- In `reader-only/` (`unsorted-entries.json` and `repeated-pair.json`) the schema accepts and the reader refuses, because JSON Schema cannot enforce the sort by namespace and id or the uniqueness of that pair.
- In `schema-only/` (`source-byte-order-mark.json` and `source-control-1c.json`) the schema refuses and the reader accepts, because the `source` pattern excludes U+FEFF and U+001C, which the reader's `char::is_whitespace` check lets through.
- `test_reader_only_instance_is_accepted_by_the_schema` and `test_schema_only_instance_fails_at_declared_pointer` in `tests/contract/test_schemas.py` check the schema side.
- `every_reader_only_conformance_document_fails_at_exactly_its_pointer` in `crates/slopvac-plugins/tests/it/index.rs` checks the reader side of `reader-only/`.
- No reader test reads `schema-only/`.
- `slopvac-agents` derives `JsonSchema` on `claims::Report` and `review::Plan` through `schemars`, a workspace dependency, and names the review `Scope` `ReviewScope` in the schema, because `rule.schema.json` already owns the `Scope` definition.
- `slopvac-agents` and `slopvac-update` depend on no crate that depends on `slopvac-schemas`.
- `crates/slopvac-agents/src/schema.rs` holds the schema-side invariants of the claims and review-plan outputs: the `allOf` conditions that the `#[schemars(transform = ...)]` attributes on those types attach, which state what the producers already keep by construction.
- Nothing depends on `slopvac-schemas`, so no edge forms a cycle.
- It is the top-level generator crate: it depends on the libraries whose types it renders, and no library depends on it, so its edges all point downward.
- `slopvac-plugin-loader` stays free of schema code beyond `schemars` attributes and schema-only helper types that the generator reads.
- Source: [`artifacts.rs`](../crates/slopvac-schemas/src/artifacts.rs), [`Cargo.toml`](../crates/slopvac-schemas/Cargo.toml).

#### slopvac-schemas to slopvac-plugins

`slopvac-schemas` depends on `slopvac-plugins`. The generator reads the plugin host's section 10 code table through `slopvac_plugins::protocol_codes` and writes it as `docs/reference/plugin-protocol-codes.json`, with the schema `schemas/v3/plugin-protocol-codes.schema.json` generated from the same serde model. The docs site reads that data and parses no Markdown. The test `tests/unsafe_source.rs` also calls the lock reader (`Source` parsing) and checks that it refuses the same characters as the generated lock `source` pattern. `slopvac-plugins` does not depend on `slopvac-schemas`, so the edge points downward and forms no cycle. `slopvac-plugins` has `schemars` for that model, and its drift test compares the Markdown tables in `docs/contract/plugin-protocol.md` with the same table. Source: [`artifacts.rs`](../crates/slopvac-schemas/src/artifacts.rs), [`error_codes.rs`](../crates/slopvac-plugins/src/error_codes.rs), [`unsafe_source.rs`](../crates/slopvac-schemas/tests/unsafe_source.rs).

#### slopvac-update

`slopvac-update` depends on `slopvac-model` for the shared `SchemaVersion` of its `--version --json` document, and on `schemars` to derive that document's schema. `slopvac-model` depends only on `slopvac-messages` and external crates. `schemars` is a workspace dependency. Both edges point downward. Source: [`document.rs`](../crates/slopvac-update/src/document.rs), [`Cargo.toml`](../crates/slopvac-update/Cargo.toml).

#### slopvac-extract

- `slopvac-extract` is a leaf crate that holds the extraction contract all binary extractors share.
- It depends on `slopvac-messages`, `slopvac-model`, `thiserror` and the plugin protocol core `slopvac-plugin`, which depends on no slopvac crate, so the edge points downward.
- `slopvac`, `slopvac-engine` and `slopvac-lsp` depend on it.
- So do `slopvac-office` and `slopvac-plugins`.
- It must not depend on any of them.
- The core owns the closed list of binary formats (`BinaryFormat`, `Family`, `UnsupportedFormat`), the caps and the locator escaping, and the rules of a reply (`check_extraction`, in `binary/check.rs`).
- `slopvac-extract` re-exports them, and its `validate.rs` calls `check_extraction` on its own segment types.
- The SDK driver and the host therefore check a reply by the same function.
- Two functions call it.
- [`Engine::read`](../crates/slopvac-engine/src/binary.rs) validates all replies the engine reads, native and plugin alike, because the plugin extractor in [`formats.rs`](../crates/slopvac/src/rule_catalog/formats.rs) implements `try_extract` of the same trait.
- [`checked`](../crates/slopvac-plugins/src/binary.rs) validates a plugin's wire reply inside the wire adapter, so the host refuses a bad reply before it reaches the engine.
- A plugin reply therefore meets the same rules as a first-party one, and `slopvac-plugins` carries no copy of them.
- `slopvac-plugins` depends on `slopvac-extract` because the wire adapter calls the validator, and because the hook format list comes from the core through `slopvac_extract::BinaryFormat` ([`protocol.rs`](../crates/slopvac-plugins/src/protocol.rs)).
- Source: [`Cargo.toml`](../crates/slopvac-extract/Cargo.toml), [`validate.rs`](../crates/slopvac-extract/src/validate.rs).

#### slopvac-plugin

- `slopvac-plugin` is the plugin protocol core, so the codec and the wire rules exist once.
- The host uses it, and so do both plugin SDKs: the Rust SDK is its `driver` feature, and the Python SDK is `slopvac-plugin-py`, a PyO3 binding over that driver.
- It depends on `serde`, `serde_json` and `thiserror`, and on the case-folding and normalization crates that the recipe collision keys need (`caseless`, `regex`, `unicode-normalization`).
- It depends on no slopvac crate, so it is a leaf.
- The optional `schema` feature adds `schemars`.
- It holds the hook wire types with their per-hook validators (`hooks`), the binary extractor contract (`binary`) and the lifecycle names (`protocol`).
- `slopvac-extract` depends on it for the binary format list and the reply rules.
- It holds the Content-Length codec, the strict JSON reader with its out-of-range number side-channel and the object-only typed decode.
- It also holds the JSON-RPC envelope check and the checks that all replies share: the error object, the id echo of a batch and span bounds.
- The section 10 code numbers, the shared limits and the in-flight table for the plugin side of the section 6 cancel rules sit there too.
- Its errors are typed and carry no registry text.
- The host renders each one through its own registry, so the host's diagnostics and codes are the same as before the move.
- Protocol message text that goes on the wire, such as the `message` of a `request-cancelled` answer, is a wire constant and is exempt from the registry.
- The `driver` feature is on by default.
- It adds the plugin side: one trait per hook kind, the `Plugin` builder and the threaded stdin and stdout driver behind `Plugin::run`.
- The driver runs on std threads with no async runtime.
- With the feature on, the crate also depends on `rustix` with `stdio`, which points descriptor 1 at standard error so that only frames reach the host (P14).
- `crates/slopvac-plugin/examples` holds one plugin per hook kind, and `tests/conformance.rs` runs the pure-Python conformance suite against them.
- `slopvac-plugins` depends on the core with `default-features = false` (the `[workspace.dependencies]` entry sets it) and turns on `schema`, which it needs to generate the protocol schema.
- The guard `tests/core_driver_edge.rs` runs `cargo tree` for the `slopvac` package over its normal and build edges.
- It fails when the features Cargo resolves for `slopvac-plugin` in that graph are anything other than `schema`.
- A positive control checks that the core on its own resolves `default` and `driver`.
- It checks only the production binary's graph: a dev-dependency or another workspace package, such as a future SDK, may turn `driver` on for its own build.
- The move happens in two phases.
- Phase 1 moved the parts above.
- The protocol acceptance harness runs the `frame`, `message` and `reply:error` cases through both the core and the host.
- It runs the `requests` cases, the plugin side of section 6, through the core only; host tests cover the host side.
- It runs the other kinds through the host only.
- `tests/protocol_host_text.rs` compares the host's outcome and text for each host-read case with one snapshot recorded from the merge-base host by `scripts/record_protocol_host_text.sh`.
- Phase 2, bead `slopvac-8l4.9.216.19`, moved the per-hook validators, the wire types, the schema derives, the binary validator and the recipe collision keys into the core.
- The SDK driver keeps its own order of checks where it reports several faults of one output, so what it logs to standard error is unchanged.
- The `driver/hooks.rs` tests pin both that order and the error object.
- One change is intended: a recipe plan now meets the host's path rules and collision keys in the driver.
- A path the host would refuse, or two paths that fold to one key, fails with `plugins-hooks-recipe-path` or `plugins-hooks-recipe-path-twice` before the plan is sent.
- Source: [`slopvac-plugin/src/lib.rs`](../crates/slopvac-plugin/src/lib.rs), [`protocol_acceptance.rs`](../crates/slopvac-plugins/tests/it/protocol_acceptance.rs).

#### slopvac-plugin-py

- `slopvac-plugin-py` is the Python plugin SDK's native module, `slopvac_plugin._core`. maturin builds it from `packages/slopvac-plugin/pyproject.toml` into one abi3 wheel per release target (CPython 3.11 and later).
- It depends on `slopvac-plugin` with the `driver` feature, on `pyo3`, on `pyo3-introspection` and on `serde_json`, and nothing depends on it, so it sits at the top of its own stack.
- The `stub-gen` feature turns on pyo3's `experimental-inspect`, which embeds a description of the module in the cdylib, and builds the `stub_gen` binary that `scripts/generated.py` runs (entry `py-sdk-stub`).
- The binary builds that cdylib and has `pyo3-introspection` (MIT or Apache-2.0, pinned to 0.30.1 with pyo3) write `_core.pyi` from it; the maturin wheel build leaves the feature off, while CI's `--all-features` runs turn it on ([`test.yml`](../.github/workflows/test.yml)).
- The crate's build script adds the macOS `-undefined dynamic_lookup` link flags through `pyo3_build_config::add_extension_module_link_args`, so the generator's plain `cargo build` links on macOS as maturin's does.
- Only a macOS host verifies that link.
- Its library target is a `cdylib` with no Rust tests, because a test binary would need libpython.
- `tests/conformance.rs` runs the pure-Python conformance suite against the SDK's example plugins, and the SDK's pytest suite drives the module.
- The driver's reader and writer threads do not attach to the interpreter.
- `Builder.run` serves detached and exits the process from the reader thread, and a worker attaches only to call a Python bridge function (`slopvac_plugin/_bridge.py`) and convert plain values.
- The bridge builds the value dataclasses, which `scripts/gen_sdk_models.py` generates from `schemas/v3` into `_values.py`, so no value type is written by hand.
- The rules of a reply are all the driver's.
- Source: [`lib.rs`](../crates/slopvac-plugin-py/src/lib.rs), [`_bridge.py`](../packages/slopvac-plugin/src/slopvac_plugin/_bridge.py).

#### slopvac-office

- `slopvac-office` is the hardened ZIP and XML reader plus the OOXML (docx, pptx, xlsx) and ODF (odt, odp, ods) extractors.
- It exposes its formats as `slopvac_office::FORMATS` for the engine, and `slopvac-engine` already calls its `probe_markers`, and registers it as a built-in extractor in `Extractors::builtin()`.
- Its XML reader skips one well-formed prolog DOCTYPE without an internal subset and never reads the external DTD.
- It refuses any other DOCTYPE as `xml-dtd`.
- It depends on `slopvac-extract`, `thiserror`, `zip`, `flate2` and `quick-xml`, all below it.
- `zip` is built with no default features, so the crate takes only ZIP metadata and header checks from it.
- It inflates entries itself with `flate2` and its Rust backend, and reads only the stored and deflate methods.
- `quick-xml` supplies the tokenizer and also builds with no default features.
- A preflight reads the end-of-central-directory record (ZIP64 included) and the central directory and bounds their counts and sizes before `zip::ZipArchive::new` runs, because that constructor reserves memory from counts the file declares.
- The XML path builds its own bounded tree on top of the `quick-xml` tokenizer, and the `slopvac-office` tree builder charges each element, attribute and text run against the budget before it stores it.
- A tree builder such as `roxmltree` reserves capacity from raw `<` and `=` counts before any budget can apply (lead ruling 2026-12-02).
- The readers enforce the applicable ZIP and XML budgets of threat-model section 5.6.
- Sources: [`Cargo.toml`](../crates/slopvac-office/Cargo.toml), [`eocd.rs`](../crates/slopvac-office/src/eocd.rs), [`central.rs`](../crates/slopvac-office/src/central.rs), [`limits.rs`](../crates/slopvac-office/src/limits.rs), [`package.rs`](../crates/slopvac-office/src/package.rs), [`xml.rs`](../crates/slopvac-office/src/xml.rs).

#### The command preflight

The command preflight in the `slopvac` crate resolves the configuration once for the working directory, through `slopvac-config`, before a command runs (config.md, section 2.2).

- Network: the `[network]` settings come from that resolution, and the binary passes them to `slopvac-update`, which takes them as arguments and has no `toml` dependency.
- Per-input commands: for `lint`, `genre` and `review` the preflight is `Mode::PerInput`. Each command resolves the config of its inputs itself, so a broken config of the working directory stops only the inputs under it. A `lint` or `genre` run replaces the preflight's `[network]` settings with the policy of the configs its inputs use, since each input takes all its keys from its own nearest config. `review` takes `[review]` and offline mode from the `--config` file or the config of the revised file, and shows no update notice.
- Mode: `mode` is file-local too, and `--mode` overrides it for all inputs. Without the flag, discovery lists the files of either mode. `engine.rs` keeps each named or walked file that the `mode` of its own nearest config selects, read once for each directory.
- Standard input: it takes the `mode` of the `--config` file. Without that flag, it takes the `mode` of the config nearest its `--stdin-filename` identity, or of the config nearest the working directory when it has no identity. When neither walk finds a config, standard input is prose. `run.rs` resolves `--stdin-filename` once and carries the result to the mode, the `--out` check and the engine request.

Source: [`preflight.rs`](../crates/slopvac/src/preflight.rs), [`run.rs`](../crates/slopvac/src/run.rs), [`engine.rs`](../crates/slopvac/src/engine.rs), [`Cargo.toml`](../crates/slopvac-update/Cargo.toml).

#### slopvac-agents to slopvac-context

`slopvac-agents` depends on `slopvac-context` so that `claims` splits a paragraph under the same sentence budget as a lint run, through `slopvac_context::sentence_budget`, and reports an overrun as `slopvac_context::Error::SentenceLimit`. The alignment of the two texts has a budget of its own, on the steps it takes, and reports an overrun as `AgentsError::WorkBudget`, which reuses the `context-budget-exceeded` code. `slopvac-context` depends on none of the crates above it, so the edge points downward. Source: [`claims.rs`](../crates/slopvac-agents/src/claims.rs), [`Cargo.toml`](../crates/slopvac-agents/Cargo.toml). It depends on `aho-corasick` so that `claims` finds all literals of the unaligned sentences in the revision in one pass, not one search for each literal. The automaton is built only after its worst-case size is charged to the same work meter.

#### slopvac-plugins and regex

`slopvac-plugins` uses `regex` (already a workspace dependency) for one pattern, `\p{Default_Ignorable_Code_Point}`, in `collision_keys`. The crate adds no hand-maintained default-ignorable table, because `regex` supplies it. It still uses the case-fold tables of `caseless` and the normalization tables of `unicode-normalization`. The deny list in `apply/sensitive.rs` classifies from those same keys, so the fold lives in one place. Source: [`extract.rs`](../crates/slopvac-plugins/src/extract.rs), [`sensitive.rs`](../crates/slopvac-plugins/src/apply/sensitive.rs).

#### slopvac-plugins and the manifest head

- `slopvac-plugins` reads fields of a plugin manifest itself, in `manifest_head.rs`: `id`, `version`, `kind`, `slopvac_api` and `requires`, and `runtime` and `command` in the `[plugin]` table.
- Sync compares `kind`, `slopvac_api` and the ids in `requires` against the lock.
- `plugins update` checks `id`, `version` and `kind`, and records `slopvac_api` and `requires` in the lock.
- Extraction derives the executable set of an archive from `runtime` and `command`.
- `slopvac-plugin-loader` owns the full validation, and `slopvac-plugins` cannot depend on it, because `slopvac-plugin-loader` depends on `slopvac-plugins`.
- The test `slopvac-plugin-loader/tests/manifest_head_agreement.rs` runs the manifest corpus through both readers and requires equal values for `kind`, `runtime` and `command`.
- The managed Python runtime reads no manifest in `slopvac-plugins`: `load_code_plugin` in `slopvac-plugin-loader` sets `VerifiedPlugin::runtime` from the manifest it parsed.
- Sync and status take the runtime through the `ManifestReader` trait, and `slopvac_plugin_loader::ManifestRuntimes` implements it with the same reader.
- The test `slopvac-plugin-loader/tests/python_runtime.rs` holds both paths to the same runtime for the same bytes.

#### slopvac-terms wire types

- `slopvac-terms` holds schema-only wire types in `wire.rs` that describe the terms file and the word blocklist for the generator, and `terms_schema()` and `blocklist_schema()` return their schemas.
- No code reads a value of them.
- The readers (`TermsFile::parse` and `Blocklist::parse`) keep their own checks, because each error names an entry number and a coded reason.
- The casing defaults, the length floor and the list of part-of-speech spellings are constants in `shape.rs` and `blocklist.rs` that the readers and the wire types both read.
- The schema version is `SchemaVersion::VALUE` in [`ids.rs`](../crates/slopvac-model/src/ids.rs) (line 306), which both readers and the wire types use.
- `Pos::parse` reads the same table that writes the schema's `enum`.
- The kind pattern and the non-blank pattern stay with their predicates, each bound to its pattern by a property test in `tests/schema_patterns.rs`, and `slopvac-schemas/tests/terms_agreement.rs` runs the conformance corpus through the readers and the schemas.
- `slopvac-terms` depends on `slopvac-model` and `schemars` for this, both below it.
- Source: [`wire.rs`](../crates/slopvac-terms/src/wire.rs), [`schema_patterns.rs`](../crates/slopvac-terms/tests/schema_patterns.rs), [`terms_agreement.rs`](../crates/slopvac-schemas/tests/terms_agreement.rs).

#### slopvac-model and regex

`slopvac-model` takes `regex` (already a workspace dependency) as a dev-dependency, for the tests in [`schema.rs`](../crates/slopvac-model/src/schema.rs) that match the generated number pattern against values. The edge is external and test-only, so the crate's normal dependencies and its layer stay the same. Source: [`Cargo.toml`](../crates/slopvac-model/Cargo.toml).

#### slopvac-terms and cap

`slopvac-terms` takes `cap` as a dev-dependency, for `tests/token_memory.rs`, which counts the bytes that the token check allocates over a few MiB of one token. `cap` is a workspace dependency that `slopvac-diagrams`, `slopvac-office` and `slopvac-report` already use. The edge points to an external crate and adds no cycle. Source: [`token_memory.rs`](../crates/slopvac-terms/tests/token_memory.rs).

#### slopvac-terms to slopvac-parse

`slopvac-terms` depends on `slopvac-parse` so `terms suggest` reads evidence from HTML the way a reader sees it. `slopvac_parse::HtmlView::editable` says which element text is visible, so a comment, an attribute, a `script` or `style` body and a `pre` or `code` body give no evidence. A second HTML reader with its own rules is not needed. `slopvac-parse` depends only on `slopvac-messages` and `slopvac-model`, and never on `slopvac-terms`, so the edge points downward and adds no cycle. The fuzz lockfile carries the edge too, since the locked fuzz build refuses a stale lock. Source: [`suggest.rs`](../crates/slopvac-terms/src/suggest.rs), [`Cargo.toml`](../crates/slopvac-terms/Cargo.toml), [`fuzz/Cargo.lock`](../fuzz/Cargo.lock).

#### slopvac-terms to slopvac-sanitize

`slopvac-terms` depends on `slopvac-sanitize` so `terms list --patterns` escapes each field of a row with `slopvac_sanitize::line`, as the escaping rule above requires, and has no escaper of its own. `slopvac-sanitize` has no normal dependencies, so the edge points downward and adds no cycle. The fuzz lockfile carries the edge too. Source: [`cli.rs`](../crates/slopvac-terms/src/cli.rs), [`Cargo.toml`](../crates/slopvac-terms/Cargo.toml), [`fuzz/Cargo.lock`](../fuzz/Cargo.lock).

#### slopvac-rules to frontmatter-spans

`slopvac-rules` depends on `frontmatter-spans` to report where a rule file goes wrong. For a file that does not parse, `parse_error.rs` turns the byte offset the parser reports into a line and column with `frontmatter_spans::LineIndex`. For an unknown or misspelled key, the loader uses the offset of that key when it can locate it. `frontmatter-spans` depends on no slopvac crate, so the edge points downward. Source: [`parse_error.rs`](../crates/slopvac-rules/src/parse_error.rs), [`Cargo.toml`](../crates/slopvac-rules/Cargo.toml).

#### slopvac-rules to slopvac-diagrams

`slopvac-rules` depends on `slopvac-diagrams` for its signal registry, `slopvac_diagrams::Signal`. Loading fails for a rule whose scope does not fit its check. Only the registry says which check reads the labels of a diagram and which reads the prose next to it (`Signal::reads_labels`). The loader and the `allOf` conditions of `rule.schema.json` take the check names from the registry, so a new signal needs no second list. `slopvac-diagrams` depends only on `slopvac-messages`, `slopvac-model` and `slopvac-parse`. None of them depends on `slopvac-rules`, so the edge points downward and adds no cycle. Source: [`scope.rs`](../crates/slopvac-rules/src/scope.rs), [`Cargo.toml`](../crates/slopvac-rules/Cargo.toml).

#### slopvac-messages and strsim

`slopvac-messages` owns `strsim`. Its `closest` function is the one place that picks the nearest valid name for a misspelled one. `slopvac-config` and `slopvac-rules` call it, and no other crate depends on `strsim`. Source: [`suggest.rs`](../crates/slopvac-messages/src/suggest.rs), [`Cargo.toml`](../crates/slopvac-messages/Cargo.toml).

#### slopvac-config wire types

- `slopvac-config` holds schema-only wire types in `wire.rs` that describe `slopvac.toml`, the front-matter block and a style preset for the generator, and `config_schema()`, `frontmatter_schema()` and `style_schema()` return their schemas.
- No code reads a value of them.
- The reader keeps validating with the `Shape` tree, because that tree gives each value its file, line and column.
- The enum lists, the numeric and string minimums, the budget sentinel and the defaults for mode, front matter, guidance, network and locale are constants in `schema.rs`.
- The reader, the resolver and the wire types read them.
- The default profile name (`DEFAULT_PROFILE`) and the default exclude list (`DEFAULT_EXCLUDE`) are constants in `schema.rs` too, and `resolve.rs` reads them.
- `Guidance::default()` in `slopvac-agents` reads the guidance defaults through `LoadedConfig::project_value`, so it shares them with a loaded config.
- Each name predicate stays a function, bound to its pattern by a property test in `schema/patterns.rs` that checks both on any string, and `tests/schema_agreement.rs` runs the conformance corpus through the reader and the schema.
- The crate `slopvac-context` keeps `CategorySettings` as its own domain type and re-exports the `Level` enum of `slopvac-config` as `RuleLevel`, and `wire.rs` holds the schema-only copies of both.
- The style preset shares four values with `slopvac-styles`, which reads them from `slopvac-config`: the levels, the budget sentinel (`BUDGET_NONE`), the budget minimum (`BUDGET_MINIMUM`) and the `genre_settings` default (`DEFAULT_GENRE_SETTINGS`).
- The `Level` enum in `slopvac-config` is the one declaration of the levels.
- `Level::as_str` returns the spelling, `Level::ALL` is the ordered list, and `RULE_LEVELS` is the list of spellings that the reader and the schema read.
- `slopvac-styles` re-exports `Level` and declares no level of its own.
- The resolver decodes and prints levels through `Level` as well, so `ConfigLevel` holds no spelling, and tests in `slopvac-styles/tests/stack.rs` resolve a style's rule level, category level and floor for each value of `Level::ALL`.
- The two budget values are documented `pub const` items in `lib.rs` over the internal constants in `schema.rs`.
- The schema version and the string floor have one source each too.
- `SUPPORTED` in `slopvac-config` takes `SchemaVersion::VALUE`, so the config-side reader, the style loader and the schema agree.
- The three string fields of a style (`description`, `terms.allow` entries and `terms.blocklists` paths) use `MIN_STRING` in the schema and in the readers.
- The schema reaches it through two schema-only wire types: `MinString` for `description` and `terms.allow` entries, and `RelPath` for `terms.blocklists` paths.
- `NonEmptyString` in `slopvac-model` keeps its own literal 1.
- `tests/level.rs` in `slopvac-config` holds `RULE_LEVELS` equal to the spellings of `Level::ALL` and checks that each spelling parses back, and `tests/style_agreement.rs` holds the level enum of the generated schema equal to `Level::ALL`.
- The messages that name the schema version take it from `SUPPORTED` as a named parameter.
- The relative-path pattern (`REL_PATH_PATTERN`) has one reader, `validate_style`, and its property test and the published-pattern cases in `schema/patterns.rs` bind the two, including the line-feed gap in the published pattern.
- `slopvac-schemas` has `slopvac-styles` as a dev-dependency, so `tests/style_agreement.rs` runs the style corpus through `validate_style`, `Style::parse` and the schema.
- Source: [`wire.rs`](../crates/slopvac-config/src/wire.rs), [`schema_agreement.rs`](../crates/slopvac-config/tests/it/schema_agreement.rs), [`style_agreement.rs`](../crates/slopvac-schemas/tests/style_agreement.rs), [`level.rs`](../crates/slopvac-config/tests/it/level.rs).

#### slopvac and caseless

`slopvac` uses `caseless` (already a workspace dependency, used by `slopvac-plugins`) to compare the titles of the duplicate check of `report --unattended` by Unicode full case folding, which `str::to_lowercase` is not. Source: [`unattended.rs`](../crates/slopvac/src/report/unattended.rs), [`Cargo.toml`](../crates/slopvac/Cargo.toml).

#### slopvac-agents and caseless

`slopvac-agents` uses `caseless` to fold each name of the paths that the `init` preflight compares, so names that a case-folding file system takes as one file share a key. A name that is not UTF-8 is compared as its bytes. Source: [`landing.rs`](../crates/slopvac-agents/src/setup/landing.rs), [`Cargo.toml`](../crates/slopvac-agents/Cargo.toml).

#### slopvac and gh

- `slopvac` runs `gh` for `report` in a process group of its own and reads its standard output on a thread, for waiting work as the standard above asks.
- The thread hands its answer over a `crossbeam-channel`, and the caller waits on it with a bound.
- `slopvac_plugins::process::leader`, the one home of the process-group calls, waits for the exit without reaping it and signals the group's current members at the deadline.
- The signal is best effort, since the call can fail, for example with a permission error.
- The bounded receive in `gh.rs` is what bounds the run: if a descendant survives and holds the output open, the wait ends at its deadline with an error instead of hanging.
- The code has no `unsafe` and no async runtime.
- Source: [`gh.rs`](../crates/slopvac/src/report/gh.rs).

#### slopvac-model reserved names

`slopvac-model` owns the reserved plugin names in `reserved.rs`: `core` is the reserved id and namespace, and `slopvac` is the only first-party namespace. `slopvac-config`, `slopvac-schemas` and `slopvac-plugins` read them, so `slopvac-plugins` depends on `slopvac-model`, and the edge points downward. `slopvac_plugins::sign` re-exports them, so its public path stays the same. The config schema builds the extra-index name pattern from the same list, so no copy exists. `PluginId`, the schema name of `PackId` in [`ids.rs`](../crates/slopvac-model/src/ids.rs), is the general plugin id and allows `core`. `ExternalPluginId`, in `reserved.rs`, refuses the reserved id, and the install and publish references use it. Source: [`reserved.rs`](../crates/slopvac-model/src/reserved.rs), [`sign.rs`](../crates/slopvac-plugins/src/sign.rs).

#### slopvac-context wire types

- `slopvac-context` holds schema-only wire types in `wire.rs` that describe a genre file for the generator, and `genre_schema()` returns their schema.
- No code reads a value of them, and `GenreSpec` stays the only reader, because its errors name the genre and the failed check.
- `Profile` derives `JsonSchema`, so its list is the enum itself.
- `SignalKind` writes its `JsonSchema` and `Deserialize` by hand from one list of names, so its schema list and its reader share one spelling.
- The exclusive minimum of a weight and of `min_score`, their defaults and the least number of signals are constants in `schema.rs`, and the reader and the wire types both read them.
- What each kind of signal needs and refuses is one table, `SIGNAL_RULES` in `genre.rs`, which the reader checks and the schema's per-kind `allOf` conditions both read.
- The budget minimum and the budget sentinel are `BUDGET_MINIMUM` and `BUDGET_NONE` from `slopvac-config`.
- The `Ref`, `RuleKey`, `RuleLevel` and `CategorySettings` definitions come from `slopvac_config::config_schema()`, so their patterns, level list and dials have one source and the generator links them to `config.schema.json`.
- The three name checks are `slopvac_model::is_slug` (the one slug check in `slopvac-config` and `slopvac-context`), `slopvac_config::is_ref` and `is_rule_key`, which `slopvac-context` calls and does not copy.
- A property test for each in `schema/patterns.rs` holds it to the published pattern on any string, with explicit U+FEFF and U+0085 cases.
- `genre_schema()` returns `GenreSchemaError` when the config schema lacks a definition it takes, or when the schema or one of those definitions is no schema, so a missing one cannot become an unrestricted local definition.
- The error keeps the conversion error as its source, and `slopvac-schemas` carries it in `Error::Build`.
- The budget sentinel reads `BUDGET_NONE`, and the schema version reads `SchemaVersion::VALUE`.
- Each signal kind has one spelling, `SignalKind::as_str`, which the reader, the schema's list of kinds and its per-kind conditions all read.
- `RuleLevel` is `slopvac_config::Level`, so the genre code has no level enum or name list of its own, and all string floors are `slopvac_config::has_min_length` or `MinString`.
- The reader still takes a level, a signal kind and the budget sentinel as a plain name or as a one-entry map with a null value, through `schema::unit_variant`.
- The schema and the config reader take the plain name only, so the reader accepts more than the schema and refuses nothing valid.
- Bead `slopvac-wrz4` makes the reader refuse the map form at enum fields.
- `tests/genre_yaml_forms.rs` pins the acceptance, and `genre_agreement.rs` lists it as the one known exception.
- `slopvac-schemas/tests/genre_agreement.rs` runs the conformance corpus through the reader and through the generated and committed schemas.
- `slopvac-context` already depends on `slopvac-config` and `slopvac-model`, and the change makes `serde_json` (a workspace dependency, a dev-dependency before) a normal dependency, because `GenreSchemaError` types its conversion cause as `serde_json::Error`.
- It adds no edge between crates.
- Source: [`wire.rs`](../crates/slopvac-context/src/wire.rs), [`patterns.rs`](../crates/slopvac-context/src/schema/patterns.rs), [`shared_values.rs`](../crates/slopvac-context/tests/it/shared_values.rs), [`genre_yaml_forms.rs`](../crates/slopvac-context/tests/it/genre_yaml_forms.rs), [`genre_agreement.rs`](../crates/slopvac-schemas/tests/genre_agreement.rs).

#### The plugins command group

- `slopvac-plugins` exposes the `plugins` group this way.
- The binary builds one `Runner`.
- Its inputs are the plugin store (in the data directory) and the trust store (in the state directory).
- They also include the network mode, the keys, the revocation source and the config ranges.
- It also supplies a `PluginLoader`, which the `slopvac` crate implements over the installed trees (`plugin_loader.rs`).
- The loader returns a `LoadError`, a closed enum whose text comes from the message catalog.
- A `StoreUnreadable` value reaches the command under its own code, `plugin-store-unreadable`.
- A `ManifestMismatch` value also keeps its own code, `plugin-manifest-mismatch`.
- The installed manifest differs from the lock entry in its id, version, kind, `slopvac_api` or `requires`, and the text names the plugin and that field.
- A `KeyRefused` value is a refusal of the load's signature check.
- Either the signing key has no pin for the entry's registry host and namespace, the pair pins another key, or the cached signature is missing or does not verify.
- It keeps the code of that refusal, and its text when the text names the next step, and `plugins trust` reports it as the load gave it.
- Any other value is opaque, because its detail can name a path.
- Three cases make `plugins trust` report `plugins-trust-inputs-failed`: an opaque `LoadError`, a tree that differs, and a cached signature file with the wrong digest.
- In `status`, the trust state is unknown when `load` returns an error.
- It does not check the cached signature files again.
- The commands `list`, `add`, `status`, `sync`, `outdated`, `update`, `trust`, `untrust`, `pin` and `rotate` run on it.
- The binary runs `search` before it builds a runner, through `plugin_search`.
- It takes the configured indexes and the index cache in the per-user cache directory.
- The binary reads the key policy's pinned keys from the trust store, keyed by registry host and namespace, when it builds the runner, so before any runner command runs.
- `publish` reads them for its own check.
- A store whose pins it cannot read stops those commands with its error code, such as `plugins-store-failed`.
- `search` and the authoring commands read no pins.
- `pin` and `rotate` read only the files that the user names and the cached revocation list, and use no network.
- The binary runs `new`, `validate`, `test` and `build` itself, before it builds a runner.
- It runs `publish` itself too, through `run_publish`, with the trust store and the project config.
- The library `run` reports `new`, `validate`, `test`, `build` and `publish` as `command-not-wired`.
- `new` writes the template files.
- `validate` and `test` load the plugin in place.
- `build` loads the files it captured and hands them to `author.rs`.
- The library has no loader for plugin files.
- [`plugin_author.rs`](../crates/slopvac/src/plugin_author.rs) loads the plugin through `Plugins::with_dir_within` (`with_source_within` for `build`), with the built-in rule sets of the rule catalogue.
- The `test` command runs `slopvac_engine::cases::run_cases` over the plugin's rule set.
- The `build` command reads the plugin files and hands them to [`author.rs`](../crates/slopvac-plugins/src/author.rs), which writes the pack layer, the unsigned manifest and the statement as an OCI image layout.
- It uses that crate's OCI and signing types.
- Source: [`cli.rs`](../crates/slopvac-plugins/src/cli.rs), [`build.rs`](../crates/slopvac/src/plugin_author/build.rs).

#### slopvac review

- `slopvac review` asks its model provider through the same `Runner` and loader.
- The binary module `review_provider.rs` implements the `slopvac-agents` trait `ModelProvider` over `Plugin::complete_checked`, and sends the plan's own `request` as it is.
- `run.rs` builds the runner in `with_plugin_runner`, which `slopvac plugins` and the provider share.
- It takes the project config that the command resolved, so a review reads its config files once.
- The provider starts the plugin only when a call is due.
- It checks the declared hooks before the start and uses the provider hook that the handshake offered.
- A refused result is `review-provider-reply-invalid`.
- Every other failure keeps its host code.
- One of them is a shutdown that the plugin did not acknowledge, which carries the failure that kept it from answering.
- An item that the provider failed keeps its code over a bad shutdown.
- A failure whose text can carry what the plugin sent shows only its code, because the plugin's text can quote the document.
- `PluginError::text_is_host_only` decides which failures those are, both in `Runner::start` and in the call.
- `slopvac-agents` escapes the provider's text and the models it reports through `slopvac-sanitize` before they reach the plan.
- Source: [`review_provider.rs`](../crates/slopvac/src/review_provider.rs), [`run.rs`](../crates/slopvac/src/run.rs).

#### slopvac-agents to slopvac-plugins

`slopvac-agents` depends on `slopvac-plugins` for the `provider/complete` types `CompleteRequest`, `CompleteItem` and `ProviderTask`. The review plan's `request` and the call's params are built from those types by one builder, `review::provider_request`, so the dry run prints what a call sends (threat model TM-19). The `review-plan` schema takes its `request` shape from the same types. `slopvac-agents` already reached `slopvac-plugins` through `slopvac-plugin-loader`, and `slopvac-plugins` depends on neither, so the edge points downward. Source: [`review.rs`](../crates/slopvac-agents/src/review.rs), [`hooks.rs`](../crates/slopvac-plugins/src/hooks.rs).

#### Hashing plugin trees once

- The plugin loaders hash a tree once and then use only the bytes that the hash covered.
- Sync hashes the tree of an archive once, as it extracts it.
- A fresh git sync hashes its staged tree before it accepts it, and again before it publishes it, so a change between the two is refused.
- The module [`sync/verified.rs`](../crates/slopvac-plugins/src/sync/verified.rs) derives the trusted tree hash from the lock and the cached archive.
- The store's records are hints and never set that hash.
- `plugins trust` loads the plugin the same way.
- Then `record_trust` hashes the tree again (`verify_tree` in [`trust.rs`](../crates/slopvac-plugins/src/trust.rs)) before it records anything.
- The read paths are `status`, `trust` and the synced-plugin load in `slopvac-plugin-loader`, which `slopvac lint` runs.
- The read paths remove nothing.
- Only `plugins sync` removes a tampered tree or file, and then it fetches the tree again.

#### Sync installs from a private copy

The sync install works from a private copy of the cached archive. The copy is made in `blobs/.tmp` by [`sync/cache.rs`](../crates/slopvac-plugins/src/sync/cache.rs) with an exclusive create, mode 0600 and a no-follow open. The copy is hashed as it is written. Extraction reads that copy, and the cached file is not opened a second time. Sync verifies all locked plugins before it extracts the first one.

#### The trust gate and run copies

- The trust gate starts a code plugin from a private copy of its verified tree, which [`run_copy.rs`](../crates/slopvac-plugins/src/run_copy.rs) makes.
- The copy holds the bytes that the gate's hash pass read.
- The spawn takes its working directory from the copy, and its program too when the program is inside the plugin tree.
- An external interpreter keeps its own path.
- The run directory is `plugin-runs` under `slopvac_fs::cache_dir()`, made absolute when the gate is built.
- The runner's `Dirs::cache_dir` field names the plugin store, not the cache, so the gate does not read it.
- Bead `slopvac-8l4.9.118` tracks that name.
- Slopvac refuses a run directory that is a link, belongs to another user or has a group or other permission bit.
- When the gate is built, it canonicalizes the part of the path that exists and keeps the run directory's own name as given.
- Each spawn opens each directory from the root through its parent's handle without following a link.
- It refuses an ancestor that belongs to a user other than root or the current user, or that a group or other user may write, unless root owns it and it is sticky.
- On macOS it also reads each ancestor's access control list through `slopvac_fs::acl` and refuses an `allow` entry with a write-like right, or an ACL that cannot be read.
- The lookup reads the ACL through the held directory handle.
- A regular file, `.run-lock`, in the run directory holds the lock that orders the creation of copies and the sweep.
- Slopvac opens it without following a link and creates it with mode 0600.
- Each copy and the sweep of ended copies are removed through the run directory handle and a handle on the copy, never by path and never through a link.

#### The fork fence

- [`fork_fence.rs`](../crates/slopvac-fs/src/fork_fence.rs) in `slopvac-fs` keeps each process spawn that goes through it apart from the run copy's writes of executable files.
- A child holds a copy of each descriptor of its parent until its `exec`, and while any process holds a file open for writing, an `exec` of that file fails with `ETXTBSY`.
- The copy holds the fence shared while one executable file is open for writing, and a spawn holds it alone until `Command::spawn` returns.
- The fence relies on the standard library returning from a spawn only after the child ran `exec` or failed: by then the child has closed each copied descriptor, since all are close-on-exec.
- A spawn waits for open writes, and a write waits while a spawn waits.
- The fence's `output` and `status` let it go before they wait for the child, so no caller holds it while a child runs.
- A caller with a time budget spawns through `spawn_by` with that budget's deadline, so a held fence cannot stretch the budget.
- The call then ends with its own timeout result and starts no child, even when the fence is free by then.
- One such caller is the process-table walk of a teardown, which then reports the walk incomplete.
- The others are the installed-version probe, the RST probe and converter, the diff-scope git call, `gh`, and the Python environment's build steps.
- The Windows `taskkill` of a plugin teardown and of an OCI credential helper's cleanup spawns outside the fence, with one documented exemption of the Clippy rule, and ends at its own deadline.
- A cleanup that waited on the fence would give up while a writer held it and leave the tree running, with a reader of its output blocked.
- The race the fence closes is the window between a Unix `fork` and its `exec`, and Windows starts a process without a `fork`.
- The fence covers the whole process only when every spawn takes it, so [`clippy.toml`](../clippy.toml) disallows `Command::spawn`, `Command::output` and `Command::status` outside the fence module; callers use its functions or the `FencedCommand` methods.
- The `spawn-lint` hook ([`check_spawn_lint.py`](../scripts/ci/check_spawn_lint.py)) runs Clippy on a fixture and fails unless each of the three methods is refused.
- The lint checks the resolved standard-library method, so it sees a call through a type alias, but not a spawn inside a dependency.
- A spawn that the lint cannot see is still outside the fence.
- Such spawns are one inside a dependency, an `assert_cmd` or `snapbox` launch in a test, and those of the two fuzz workspaces, which the workspace lint run does not cover.
- Those test and fuzz launches start a separate process that holds none of the run copy's descriptors.
- The launcher on macOS replaces its own process with the plugin through `exec`, so the plugin keeps the launcher's process, and Windows starts a plugin without the launcher.
- For such a fork, the launcher starts a busy plugin file at most six times.
- It doubles a short wait between tries and does not wait after the last; [`launch.rs`](../crates/slopvac-plugins/src/launch.rs) sets the waits.
- The retries are silent: the launcher's only way to the host's log is the plugin's standard error, which the host charges to the plugin's budget and shows in a failed start's error.
- Windows applies the fence too for every other spawn, although no Windows rule needs it.

#### slopvac and thiserror

The `slopvac` crate depends on `thiserror` for its loader refusal type. The crates `slopvac` and `slopvac-plugin-loader` take `flate2` and `tar` as dev-dependencies to build archive fixtures. These edges point downward and add no cycle. The binary keeps the `LoadError` boundary described earlier on this page: the loader's text and code come from the catalog, and the command renders the plugin id from the locked entry.

#### slopvac test dependencies for binary routing

The `slopvac` crate takes `zip` and `crc32fast` as dev-dependencies, for the fixtures of the binary-routing tests. `zip` writes the Office Open XML, `OpenDocument` and EPUB packages, and `crc32fast` computes the checksum of each PNG chunk, so the tests hold no checksum code of their own. `zip` is a workspace dependency that `slopvac-engine` and `slopvac-office` already use. `crc32fast` was already in `Cargo.lock` through `flate2` and `zip`, and the workspace entry marks it test-only. Neither reaches a release build, and both edges point to external crates, so they add no cycle. Source: [`lint_binary_routing.rs`](../crates/slopvac/tests/it/lint_binary_routing.rs), [`Cargo.toml`](../crates/slopvac/Cargo.toml).

#### slopvac test dependency for the in-process language server

The `slopvac` crate takes `lsp-server` as a dev-dependency, for a test in [`lsp_project.rs`](../crates/slopvac/src/lsp_project.rs) that runs the language server over an in-memory connection with the project linter. The test pauses a config read at a named stage, which a test of the binary cannot reach. `lsp-server` is a workspace dependency that `slopvac-lsp` already uses, so the lock file gains no package. The edge is external and test-only, and the binary's normal dependency graph stays as it was.

#### slopvac-plugins test dependencies

The `slopvac-plugins` crate takes `slopvac-engine` and `zip` as dev-dependencies, for the conformance test that runs the first-party extractors through the wire adapter. `slopvac-engine` supplies them through `builtin_binary_extractor`, and `zip` writes the Office Open XML and `OpenDocument` fixtures. `slopvac-engine` has no path to `slopvac-plugins`, so the edge adds no cycle, and neither reaches a release build. Source: [`binary_extract.rs`](../crates/slopvac-plugins/tests/it/binary_extract.rs), [`Cargo.toml`](../crates/slopvac-plugins/Cargo.toml).

#### slopvac-diagrams and thiserror

- `slopvac-diagrams` depends on `thiserror` for the `DecodeError` of its PNG chunk walker, which decodes the source chunk of a draw.io, Excalidraw or `PlantUML` PNG.
- It depends on `quick-xml` (default features off) for the scan that counts the attributes of each element before the draw.io XML parse.
- It takes `proptest` as a dev-dependency for the walker's property tests.
- It also takes `cap` as a dev-dependency, for `tests/it/label_allocation.rs`, which counts the bytes that `check_labels` allocates.
- `cap` is a workspace dependency that `slopvac-office` and `slopvac-report` already use.
- The test measures allocation directly and not through a `test-counters` counter.
- The property is the bytes that any code on the path allocates, and a counter on one function would miss a new allocation elsewhere.
- The test shares the `it` binary with 12 sibling modules, and its counting allocator is global to the process.
- Nextest runs each test in its own process, so no sibling test changes the count. Run the test under nextest. `cargo test` runs the tests of the binary in parallel threads that share its allocator, and an allocation in a sibling test then counts against this one.
- These edges point downward or to external crates and add no cycle.
- Sources: [`png.rs`](../crates/slopvac-diagrams/src/png.rs), [`drawio.rs`](../crates/slopvac-diagrams/src/drawio.rs), [`label_allocation.rs`](../crates/slopvac-diagrams/tests/it/label_allocation.rs).

#### slopvac-plugins and slopvac-plugin-loader self dev-dependency

The crates `slopvac-plugins` and `slopvac-plugin-loader` each list themselves as a dev-dependency with the feature `test-support`. Cargo then enables the seams (read observers, byte counters, lock hooks and write faults) for that package's own test and doc builds only. No release build enables the feature. Another crate turns it on only from its own `test-support` feature or from a dev-dependency. CI checks two literal cases with [`check_test_support_edges.py`](../scripts/ci/check_test_support_edges.py): a normal or build dependency edge whose feature list names `test-support`, and a `default` feature list that holds `test-support`, `<dep>/test-support` or `<dep>?/test-support`. It does not follow a `default` entry that turns the seam on through another feature, so review still checks that case. Sources: [`slopvac-plugins/Cargo.toml`](../crates/slopvac-plugins/Cargo.toml), [`slopvac-plugin-loader/Cargo.toml`](../crates/slopvac-plugin-loader/Cargo.toml).

#### slopvac-migrate lint sides

`slopvac-migrate` lints the before and after sides through the CLI's config resolver, which the CLI passes in through the `Configure` trait. The bridge from a resolved config to engine settings stays in one place, the `slopvac` crate, and migrate never depends on the binary crate. Sources: [`migrate_lint.rs`](../crates/slopvac/src/migrate_lint.rs), [`lint.rs`](../crates/slopvac-migrate/src/lint.rs).

#### slopvac-migrate and the overrides list

`slopvac-migrate` reads the 2.x `overrides` list in one module, [`overrides.rs`](../crates/slopvac-migrate/src/overrides.rs). Its `check` refuses an entry that is not a table, in plain and `--preserve-behavior` runs alike, and names the line of that entry. The rewrites all change the list through the `Checked` value that `check` returns, so none drops an entry it cannot read.

#### slopvac-migrate and slopvac-plugin-loader

`slopvac-migrate` has `slopvac-plugin-loader` as a dev-dependency only. The test `tests/preserve_2x.rs`, contract test M1, loads the core plugin through `Plugins::core` to resolve each file under all genres of that plugin, with its real genre chains. The crate `slopvac-plugin-loader` does not depend on `slopvac-migrate`, so the edge points downward and forms no cycle. Source: [`preserve_2x.rs`](../crates/slopvac-migrate/tests/it/preserve_2x.rs).

#### slopvac-migrate and slopvac-agents to slopvac-parse

- `slopvac-migrate` and `slopvac-agents` depend on `slopvac-parse` for one marker scanner, `slopvac_parse::marker_lines`, so that `migrate` and `setup` agree on which steering markers are prose and which are examples in code.
- An indented example begin marker before a real pair is the one exception.
- `setup` counts the first line of an indented block, so it refuses.
- `migrate` skips the whole block, so it rewrites the real pair.
- A line is code when any of three sources says so.
- The first is the `CommonMark` parser's code blocks.
- The second is the Markdown fences inside raw HTML blocks that `split_fences` finds (`slopvac-engine` shares it).
- The third is a line-based tracker that keeps a backtick or tilde fence open across blank lines and HTML block boundaries until its matching close.
- `slopvac-parse` depends on neither crate, so both edges point downward and form no cycle.
- Source: [`marker.rs`](../crates/slopvac-parse/src/marker.rs), [`steering.rs`](../crates/slopvac-migrate/src/steering.rs), [`block.rs`](../crates/slopvac-agents/src/block.rs).

### Where shared helpers live

| Concern | Home |
|---|---|
| Filesystem and path primitives: normalize, display under the root, redact (policies section 1.7), cache and config directories (XDG rules, UTF-8 only; see approved departures), atomic write with fsync, capped read, program lookup in trusted `PATH` directories | `slopvac-fs`. Target: after `slopvac-8l4.21.2`. Until then, do not add another copy. |
| Regex escaping | `slopvac-text::escape`. `slopvac-rules` and `slopvac-context` both call it, which adds a direct `slopvac-context` to `slopvac-text` dependency. |
| Output escaping | `slopvac-sanitize`. Target: after `slopvac-8l4.2.32`, see Logging and output. |
| Line and column | `frontmatter_spans::LineIndex`. `frontmatter-spans` is a workspace crate in `crates/frontmatter-spans` that is also published to crates.io. Target: a crates.io dependency maintained at `srobroek/frontmatter-spans`, after `slopvac-8l4.13.29.1`. Index lines and columns only through its public `LineIndex` API and add no slopvac-specific code to it. Target: after `slopvac-8l4.2.32`, because `slopvac-config` copies it and `slopvac-terms` has its own. |
| Content digests | One digest type in `slopvac-plugins`. Target: after `slopvac-8l4.2.32`, because the crate has two digest types. |

Why: the audit found five copies of root-relative display, four path normalizers, eight atomic writers and nine capped readers, each with different edge cases. Sources: [policies, logging](contract/policies.md#17-logging-and-redaction), [policies, data written to disk](contract/policies.md#18-data-written-to-disk), [positions contract](contract/positions.md), skill `quality-code-policy`.

## Configuration and paths

- Resolve config through the layer stack in `slopvac-config`. Every value keeps its file, line and column. Sources: [architecture record, decision 6](design/0001-slopvac-3-architecture.md#6-hand-rolled-config-layer-stack-with-provenance), [decision 20](design/0001-slopvac-3-architecture.md#20-config-precedence-nearest-config-and-front-matter).
- Slopvac writes only to the per-user cache, data and state directories, the project's `.slopvac/` directory, and paths the user names. The data directory holds the plugin store. The state directory holds the trust store, the provenance record of locked plugins and the reporting record. Source: [policies, data written to disk](contract/policies.md#18-data-written-to-disk).
- Use no prompt in any code path. Agents and CI cannot answer one. Source: [architecture record, decision 9](design/0001-slopvac-3-architecture.md#9-oci-artifacts-minisign-and-mise-style-trust).
- Write no native Windows code in 3.0. Do not add `cfg(windows)` branches or Windows dependencies. Windows users run the Linux build under WSL. Target for the existing Windows code: removal after `slopvac-8l4.21.5`. Source: [architecture record, decision 26](design/0001-slopvac-3-architecture.md#26-no-native-windows-in-30).

## User-facing text

- Messages, help and docs never name internal IDs, bead IDs, PR numbers or development history. Why: users cannot act on them, and they go stale. Source: the prose rules from `slopvac prime write`. This page is exempt because it is a contributor document.
- Message text may change in any release. Codes, rule IDs and exit codes are the interface. Source: [policies, error codes](contract/policies.md#35-error-codes).

## Testing

Detail and tool choice: [`testing-rust.md`](testing-rust.md).

- Run tests with `cargo nextest run` and run doctests with `cargo test --doc`. nextest skips doctests. Source: [testing, Choose the tool](testing-rust.md#choose-the-tool).
- Pull requests test Rust on `linux-x64` with the `ci-pr` profile, narrowed to the tests the change can affect ([`rust_test_filter.py`](../scripts/ci/rust_test_filter.py)). A pull request narrows to the changed crates and the crates that depend on them only when every changed path is a crate's sources (`crates/<crate>/src/**`). It runs one shard when that selection holds three crates or fewer. Any other path runs every test in six shards: any `Cargo.toml`, a crate's tests, fixtures, benches or build script, `docs/**`, `schemas/**`, root files and anything unknown. The merge queue runs the full `ci` profile in six shards. Each shard restores the warm rust-cache, builds the test binaries of its selection itself and runs its hash partition; a push to `main` runs `Rust cache warm-up`, the one job that saves that cache. `Rust doctests` runs the doctests and the four test binaries that need the build machine: they build code inside the run or read the cargo registry. Both test `linux-x64` only, and pushes to `main` only build the `linux-x64` tests in the warm-up job. The other platform legs (`linux-arm64`, `linux-x64-musl`, `linux-arm64-musl`, and `macos-arm64`) run only the tests of platform-specific code, the OS surface of [testing, OS surface](testing-rust.md#os-surface). The `rust-os` job of `test.yml` runs the blocking legs a change touches: `linux-arm64` and `linux-x64-musl` on a pull request and in the merge queue, `linux-arm64-musl` in the merge queue only. `macos-arm64` runs in `heavy.yml` only, so no pull request or queue entry waits for a macOS runner; `os_surface.py plan` writes `os_legs`, the `rust-os` matrix ([testing, OS surface](testing-rust.md#os-surface)). `heavy.yml` runs the whole workspace on every leg on a manual run of `test.yml` or `nightly.yml`, on a night after `main` moved and on each release candidate (`publish-pypi.yml`). No pull request label starts it. A candidate whose heavy tier fails does not pass. On each Rust change, `Rust musl build` builds and links for `x86_64-unknown-linux-musl`: the affected crates on a scoped pull request, the whole workspace in the merge queue and on `main`. The `Rust macOS cross-check` runs clippy with `-D warnings` for `aarch64-apple-darwin`, the one lint of macOS-only code before merge. Why: the platform legs took 144 of the 244 job-minutes of a merge group. Their runner waits held groups far past the 10-minute budget of sjors-agentic/ci-workflows `docs/test-tiers.md`. Source: [`heavy.yml`](../.github/workflows/heavy.yml), [release candidates](release/candidates.md).
- Write one behavior per test, through the public interface. Work out expected values apart from the code under test. Sources: [testing, Rules](testing-rust.md#rules), skill `quality-testing`.
- Do not mirror the implementation. A refactor leaves tests unchanged. Delete the tests of removed behavior. Do not write a test whose sole check is that code is gone. Source: skill `quality-testing`.
- Parametrize cases that differ only in data with rstest and `#[case::name]`. Source: [testing, Rules](testing-rust.md#rules).
- Use proptest for an invariant over any input (parsers, config merge, span arithmetic). Commit the `.proptest-regressions` files. Source: [testing, Property tests](testing-rust.md#property-tests).
- Review insta snapshots and never auto-accept them. CI fails on a missing or changed snapshot. Source: [testing, Snapshots](testing-rust.md#snapshots).
- Test the CLI with snapbox against the built binary. Target: after `slopvac-8l4.14.26`, because some tests still use `assert_cmd`. Source: [testing, Choose the tool](testing-rust.md#choose-the-tool).
- No `#[ignore]` without a CI job that runs ignored tests. Why: an ignored test that never runs proves nothing. Target: after `slopvac-8l4.14.26`, which adds the job.
- The accessibility checks are the one JavaScript stack in the test suite: Node, axe-core and Playwright, pinned exactly in `tests/a11y/package.json` and its lock file, run by `npm ci --prefix tests/a11y`. They run in CI only, in the digest-pinned Playwright image. The `a11y` workflow, called by the pull-request run and by the release gate, checks the reviewed HTML report snapshots in both colour schemes. A Rust test cannot run axe-core, so this check covers row H1 of the conformance table beside the Rust structure test. The docs site build checks one built page of each layout at a phone and a desktop viewport, with the same tags, and a new layout adds its page to the list in `.github/workflows/docs-site.yml`. Sources: [testing, Conformance tests](testing-rust.md#conformance-tests), [`check-site.mjs`](../tests/a11y/check-site.mjs).
- Fake only at boundaries the project owns (network, process, clock, filesystem). Do not mock a type you do not own. Source: skill `quality-testing`.
- Never weaken an assertion or edit an expected value just to pass. Source: [testing, Rules](testing-rust.md#rules).

## Supply chain and documentation

- `cargo deny check` passes. Licences are permissive, plus MPL-2.0. Any other licence gets a per-crate exception in `deny.toml` with its reason. Never add `CC-BY-SA-4.0` to the global allow list. Scope it to the crate that embeds the model. Sources: [`deny.toml`](../deny.toml), [CONTRIBUTING, Rust checks](../CONTRIBUTING.md#rust-checks).
- `cargo shear`, `cargo sort` and `typos` pass. No unused dependency, sorted manifests. Source: [CONTRIBUTING, Rust checks](../CONTRIBUTING.md#rust-checks).
- `scripts/ci/install-rust-toolchain.sh` bootstraps rustup on a runner that lacks it, such as a self-hosted pool runner. It downloads the `rustup-init` release pinned in the script, checks the sha256 pin for the platform, and runs the installer only on a match. A mismatch or an unpinned platform fails before anything runs. A runner with rustup on PATH skips the bootstrap and still installs the pinned toolchain. When you bump `rustup_version`, replace every sha256 pin with the value from the release's `.sha256` files. Source: [`install-rust-toolchain.sh`](../scripts/ci/install-rust-toolchain.sh), [`test_rust_toolchain_helper.py`](../tests/test_rust_toolchain_helper.py).
- `mise.lock` pins and checksums only the CI-installed tools, on purpose. The pinned tools are `taplo`, `ast-grep`, `actionlint`, `shellcheck` and `task`, and for the hooks part of the `fast-checks` job in `test.yml` also `python`, `uv`, `rust`, `typos`, `cargo-deny` and `cargo-sort`. `cargo-shear` runs in the `hygiene` job, so the lock keeps its entry for local use only. `rust` and `cargo-sort` have a version entry only: rustup installs the toolchain, and cargo builds `cargo-sort` from crates.io. The aqua registry carries no checksum for `taplo` and `ast-grep`, so the lock file is the check. The CI install steps set `MISE_LOCKED=1`, and so does the hooks part of `fast-checks`, so a missing or wrong entry fails the install. The `tooling` lane installs `task` with `mise install --locked task`, so a `task` pin without a lock entry fails before pytest. Rules:
  - The lock file is version 4. CI is tested with mise 2026.11.9; mise 2026.10.19 warns that it cannot read the lock and ignores it.
  - After you change a pin in `mise.toml`, run `mise lock taplo ast-grep actionlint shellcheck task python uv rust typos aqua:EmbarkStudios/cargo-deny github:Boshen/cargo-shear cargo:cargo-sort --platform linux-x64,linux-arm64,macos-arm64` and commit the result.
  - A plain `mise install` of any other tool appends entries for every tool in `mise.toml` to `mise.lock`. Run `git restore mise.lock` (or drop those hunks) before you commit.
  - Trust on first use, for `ast-grep` and `taplo` only: `mise lock` records the checksum of the file it downloads, because upstream publishes no checksum or signature for these assets. `actionlint` and `shellcheck` publish checksums that `mise lock` records. Later installs verify against the committed value, so review a checksum change in `mise.lock` like any other pin change.

  Source: [`mise.lock`](../mise.lock), [`test.yml`](../.github/workflows/test.yml).
- yamllint runs as a `language: system` prek hook through `uvx yamllint==1.37.1`, with the pin in `.pre-commit-config.yaml`, so prek builds no environment and never downloads uv. CI's `hooks` job gets uv from mise. Source: [`.pre-commit-config.yaml`](../.pre-commit-config.yaml), [`test.yml`](../.github/workflows/test.yml).
- The repository-wide CI checks run through shared workflows from `sjors-agentic/ci-workflows`, pinned by commit. They are the runner routers, one `static-checks` job with the secret history, supply-chain and workflow-security scans (the secret history scan runs first), CodeQL and the required `ci-gate`, which judges the heavy tier and the pull request title. The pin is the commit SHA in each workflow's `uses:` line, such as the `ci-gate` job in `test.yml`, and the comment after it names the version. `CIWF_REF` in `Taskfile.yml` pins ci-workflows for the local Task helpers only: changing it does not change CI. The `hygiene` job runs cargo-shear, vulture and the complexity ratchet, all enforced. CI's prek run skips the `cargo-shear` hook (`SKIP=cargo-shear`), so shear runs once and ratcheted against the base; the hook still runs on a local commit. Two `test.yml` jobs report the required `ci-gate / verdict`. The real check, the `ci-gate` job, runs on code events, title and base edits, every removed label and the `ci:heavy` and `no-hand-json-growth` labels. It also runs on every event of a fork pull request or a release PR. The carry, the `ci-gate-carry` job, runs on a body edit or another added label. On those events every other job skips, and the carry reports the verdict of the newest real run for the head commit and checks the title again. The folded title check in `ci-gate` is the title enforcement; a merge group runs it without a title to judge. The main ruleset requires `license/cla`, `ci-gate / verdict` and `TypeScript SDK verdict` only. Since `ci-workflows` v3.10.1 the carry re-checks the live title before a carried pass, so a title edited while a carry runs cannot carry a stale pass. A daily `flake-report.yml` lists flaky tests from the JUnit artifacts. `test.yml` keeps the jobs that run this repository's own steps, the prek hooks among them. The short checks share jobs as parts. `fast-checks` holds the quick checks, the prek hooks, the lint suites and the generated files. `rust-build-checks` holds the musl build and the macOS cross-check, and `pytest` holds the SDK and contracts lanes and the live diagram adapter. A part the change did not select skips inside its job, and each step runs unless the run was cancelled, so a failed part hides no other. The nightly full scans run as one `static-checks` call, and their SARIF uploads and CodeQL run in `nightly.yml`. Source: [`test.yml`](../.github/workflows/test.yml), [`nightly.yml`](../.github/workflows/nightly.yml).
- `test.yml` has two stages in name only (`sjors-agentic/ci-workflows` docs/test-tiers.md, Stages). The fast jobs are the plan keys that `FAST` in `scripts/ci/ci_plan.py` lists. No job gates on them as a stage. The slow jobs start right after `changes`, in parallel with the static checks, and `ci-gate` needs every selected result and reads the stages to name a slow job that a failed fast job skipped. Only the dispatch-only jobs `heavy` and `codeql` need the fast jobs, and they run only when none of them failed. The pytest suite is three lanes (`test-sdk`, `test-tools`, `test-contracts`), whose roots `scripts/ci/pytest_lanes.py` lists: `test-tools` is a job of its own, and the other two are parts of the `pytest` job. A change that matches `code` but no lane class runs all three. On a push to `main`, the jobs that warm the caches run once the fast jobs end, and no gate runs. The main ruleset requires `ci-gate / verdict` and `license/cla`. Source: [`test.yml`](../.github/workflows/test.yml), [`ci_plan.py`](../scripts/ci/ci_plan.py).
- How review rounds, pushes and the merge queue spend CI runs is in [CONTRIBUTING, Review and CI](../CONTRIBUTING.md#review-and-ci).
- Before you push, run each Rust check:
  - `cargo fmt --all --check`
  - `cargo clippy --workspace --all-targets --all-features -- -D warnings`
  - `cargo clippy -p <crate> -- -D warnings`, once for each crate that declares a feature named `test-support` (at this revision `slopvac-plugins` and `slopvac-plugin-loader`), with default features and no target flag, so no dev-dependency turns the seam on. A test seam must be named `test-support`, or this step does not see it. The CI step "Clippy without test-support" runs it, because `--all-features` turns the seams on and hides lints in the build users get.
  - the rustdoc command in [CONTRIBUTING, Rust workspace](../CONTRIBUTING.md#rust-workspace), which is the command and flags that CI runs in `test.yml`, so a broken intra-doc link fails before the push
  - `cargo nextest run --workspace`
  - `cargo test --doc --workspace`
  - `prek run --all-files`, which covers the manifest and spelling hooks and the workflow linters (`actionlint` 1.7.7 with the pinned ShellCheck, and `zizmor` 1.6.0 from hash-checked wheels in `scripts/zizmor-requirements.txt`) but not clippy, rustdoc, nextest or doctests.

  Source: [CONTRIBUTING, Rust workspace](../CONTRIBUTING.md#rust-workspace) and [Rust checks](../CONTRIBUTING.md#rust-checks).
- Lint documentation with the prose gate: `cargo run -p slopvac --target-dir target/prose -- lint <files>`, which builds the 3.x binary from the checkout. Exit 1 is a failed gate and exit 2 is incomplete, not clean. Source: [CONTRIBUTING, Prose checks](../CONTRIBUTING.md#prose-checks).
- CI also lints the guidance text that `slopvac prime write`, `slopvac prime review` and `slopvac prime report` print, because users and agents read it. The step "Gate the rendered prime guidance" runs `scripts/ci/gate_prime_prose.sh` in the `action-test.yml` job, after that job builds the binary. The script renders every CLI-reachable conditional branch of the three topics (19 files) and lints them with `.github/action-fixtures/slopvac-v3.toml`. The binary renders the `report` branch for consent off or unset, which is the same on every channel. The binary takes its channel from its own version, so both consent-on branches, stable and release candidate, come from the example `prime_report` in `slopvac-agents`. The example renders the topic through the library with the channel it is given. Any lint exit above 0 fails it, including exit 2. To run it locally, build the binary and give the script a missing or empty output directory: `cargo build -p slopvac && bash scripts/ci/gate_prime_prose.sh target/debug/slopvac .github/action-fixtures/slopvac-v3.toml /tmp/prime-prose`. The script exits 2 and changes nothing when that path is a symlink, a file, a non-empty directory (an entry named only with newlines counts) or a directory it cannot list and write. It also exits 2 when it cannot create the parent directory, but `mkdir -p` may already have created some leading components of that path. A new branch in a topic needs a new render in the script and an entry in `tests/test_prime_prose_gate.py`. That test compares the conditions in the templates with the keys of a table kept by hand in the test, so a new condition fails it until the table lists it. It does not check renders: review by hand that each key maps to a render in the script, and that a branch reusing a condition already listed has its own render. Source: [`gate_prime_prose.sh`](../scripts/ci/gate_prime_prose.sh), [`action-test.yml`](../.github/workflows/action-test.yml).
- Verify each documentation claim against the code. Source: [`AGENTS.md`](../AGENTS.md).
- `docs/journeys/journeys.py` is a verbatim copy of `scripts/journeys.py` from the `journey-init` skill of the user-journeys package, and `docs/journeys/FORMAT.md` is a verbatim copy of that skill's `templates/FORMAT.md`. Never edit or format either file. To update them, copy the new upstream files over them. The ruff command in CI checks `tests`, `scripts` and `evals`, so it leaves the helper out. After a change under `docs/journeys/`, run `python3 docs/journeys/journeys.py index docs/journeys`, then `python3 docs/journeys/journeys.py lint docs/journeys`, which exits 0 when the structure is valid. Source: [`docs/journeys/README.md`](journeys/README.md).
- CI credentials that write (pushes, releases, packages, settings) come from a GitHub App installation token minted with only the permissions they need. Never use a personal access token. Use `GITHUB_TOKEN` only for reads, except where an approved departure says otherwise. `id-token: write` asks for an OIDC token and is not a repository write, so this rule does not cover it. A repository test, `tests/test_workflow_write_permissions.py`, fails on any other `GITHUB_TOKEN` write. Why: an installation token is short-lived and scoped to named permissions, and a personal token outlives the job and carries its owner's reach. Sources: the maintainer rule on tokens, and the release app in [`release-sign.yml`](../.github/workflows/release-sign.yml), [`release-after.yml`](../.github/workflows/release-after.yml) and [`release-provenance.yml`](../.github/workflows/release-provenance.yml).

## Complexity ratchet

Cognitive complexity is capped at 15 per function. The shared ci-workflows hygiene check (`complexity`) measures every language with one tool each: complexipy for Python, `lizard -Ecognitive` for Rust and the rest. CI runs it at the commit that the `hygiene` job's `uses: …/hygiene.yml@<sha>` line in `test.yml` pins. `task complexity` runs it at `CIWF_REF` in `Taskfile.yml`, a separate pin: bump both together, because changing one leaves the other at its old version. Run `task complexity` before you push a change to code.

- Baseline. `.ciwf/complexity-baseline.json` maps `<file>::<function>` to the score a function above 15 may keep. A function over the limit that is new, or that scores higher than its entry, fails `task hygiene:ci` (`task complexity` and `task hygiene` only report). The file replaced `complexipy-snapshot.json` and `whitelizard.txt`; it holds all the functions they listed, at the same Python scores, and adds the functions the wider scan reads (`docs`, `fuzz`, `examples`, `crates/**/tools`).
- Excluded paths. The `exclude-paths` of the `hygiene` job in `.github/workflows/test.yml` and the `complexity-run` task in `Taskfile.yml` name the same trees: `tests/golden`, every `fixtures` directory, and the three generated files of `slopvac_plugin`.
- Update the baseline only to shrink it. No Taskfile task wraps the writer, because `ciwf-hygiene baseline` truncates the tracked file in place, so an interrupt leaves invalid JSON and loses uncommitted edits. Copy the tracked tree to a temp directory, write there, check the result and move it into place:

  ```sh
  set -euo pipefail
  t=$(mktemp -d)
  trap 'rm -rf "$t"' EXIT
  git ls-files -z | xargs -0 cp --parents -t "$t"
  git -C "$t" init -q
  git -C "$t" add -A
  # The ci-workflows commit that Taskfile.yml pins as CIWF_REF.
  ref=$(sed -n 's/^  CIWF_REF: \([0-9a-f]\{40\}\) # .*/\1/p' Taskfile.yml)
  (cd "$t" && uvx --python 3.12 --from "git+https://github.com/sjors-agentic/ci-workflows@$ref" \
    ciwf-hygiene baseline --limit 15 \
    --exclude 'tests/golden/**' --exclude '**/fixtures/**' \
    --exclude 'packages/slopvac-plugin/src/slopvac_plugin/_models.py' \
    --exclude 'packages/slopvac-plugin/src/slopvac_plugin/_values.py' \
    --exclude 'packages/slopvac-plugin/src/slopvac_plugin/conformance/_unsafe_ranges.py')
  python -m json.tool "$t/.ciwf/complexity-baseline.json" > /dev/null
  # On an unchanged tree the writer must reproduce the checked-in file byte for byte.
  # Set SAME=1 for that run; a different or empty result stops before the file is replaced.
  if [ "${SAME:-0}" = 1 ]; then cmp "$t/.ciwf/complexity-baseline.json" .ciwf/complexity-baseline.json; fi
  cp "$t/.ciwf/complexity-baseline.json" .ciwf/complexity-baseline.json.new
  mv .ciwf/complexity-baseline.json.new .ciwf/complexity-baseline.json
  ```

  The helper accepts only a root inside a git repository and lists tracked files only, hence the `git init` and `git add -A` of the copy; without the `add` it writes an empty baseline. Run the block once with `SAME=1` on a clean tree to prove it reproduces the file, then again after you simplify a function.

  Check in `git diff` that no score rose and no entry appeared, and commit the file. Add an entry only with `--grow "<reason>"` (after `baseline`) and a reviewer's agreement.
- What CI enforces. The `hygiene` job fails on cargo-shear, vulture and complexity findings (`enforce: shear vulture complexity`). On a pull request it fails only on a finding new to the base; a merge group and a dispatch judge all findings. The lizard step in `.github/workflows/test.yml` (lint suite `complexity`) now measures only the Go tables generator, because the frozen 2.x package is gone.
- Scan excludes and finding suppression. `exclude-paths` drops files from the file list that the checks read. Vulture still reads an excluded file inside a `vulture-paths` root and the helper drops its findings afterwards, so the exclude suppresses findings and does not narrow the scan. The roots include `crates/slopvac-engine/src/rst/driver.py`, the Python that the Rust engine embeds and runs.

## Approved departures

Each departure from a standard below has a recorded reason. Where a reason is not recorded in code yet, a bead tracks it.

### Typed CliError instead of anyhow

- Departure: Typed `CliError` instead of `anyhow` in the binary
- Standard: [Architecture record, decision 10](design/0001-slopvac-3-architecture.md#10-error-and-diagnostic-rendering-thiserror-anyhow-annotate-snippets)
- Reason: Error codes are a contract, and `anyhow` has no typed code. A later change amends the architecture record.
- Source: [`errors.rs`](../crates/slopvac/src/errors.rs), [policies, error codes](contract/policies.md#35-error-codes)

### File locking from the standard library instead of fs4

- Departure: `std::fs::File` locking instead of `fs4`
- Standard: [Policies, data written to disk](contract/policies.md#18-data-written-to-disk), [plan library table](design/slopvac-3.md#language-and-runtime)
- Reason: The standard library provides file locks, so `fs4` adds a dependency for no gain. A later change amends the plan and the threat model.
- Source: [Threat model](contract/threat-model.md) (E9)

### No axoupdater

- Departure: No `axoupdater`
- Standard: [Plan library table](design/slopvac-3.md#language-and-runtime)
- Reason: It downloads and runs the installer script, so no point exists between download and replace to check the minisign signature.
- Source: [`slopvac-update/src/lib.rs`](../crates/slopvac-update/src/lib.rs)

### Hand-rolled update check instead of update-informer

- Departure: Hand-rolled update check instead of `update-informer`
- Standard: [Plan library table](design/slopvac-3.md#language-and-runtime)
- Reason: The check follows the install method, the update policy and the 24-hour notice cache. The code does not yet record this reason.
- Source: [`notice.rs`](../crates/slopvac-update/src/notice.rs), [policies, inventory](contract/policies.md#12-inventory-of-network-features)

### Resolved --files targets in slopvac terms

- Departure: `slopvac terms` resolves the symlinks of a `--files` target before its confined write
- Standard: `slopvac-fs` filesystem primitives
- Reason:
  - A terms file that `--files` names is the user's own choice of target, and a symlinked terms file was supported before the writer moved to `slopvac-fs`: the link survives and its target changes.
  - So `terms_write.rs` resolves the target's existing part first and confines the write to the directory that holds the resolved file.
  - The default file `.slopvac/terms.toml` resolves too, but must stay under the root of its config, so a symlinked file or `.slopvac` directory that leads outside is refused with `terms-write-unsafe`.
  - Whether a target is named or the default comes from the command's `--files` flag, carried in the write target, never from comparing its path with the default file's.
  - The write itself, the random temporary name, the permission copy and the refusal of a symlink destination come from `slopvac_fs::write_atomic_if`. Its guard compares the file with the text the edit read, so a change made since is refused with `terms-write-conflict`.
  - The read, the edit, the compare and the rename of an existing file run under an exclusive `flock` on `.<name>.lock` beside the file. A file that does not exist yet is locked at its save, so a refused command creates no lock file or directory for it. The lock is opened through `slopvac_fs::owned::open_lock_file`, as the recipe journal opens its lock. A second `slopvac terms` writer that finds it held is refused with `terms-write-conflict`, so two writers from one snapshot never both commit. The OS releases the lock when its holder exits, so the next writer takes the lock of a lock file left behind. A lock that cannot be opened or taken is `terms-io`, and the file is not written.
  - An editor that rewrites the file without taking the lock is not ordered by it: the compare refuses a rewrite made before it, and a rewrite between the compare and the rename is lost.
  - The resolved path is checked once and opened later; a same-user process that retargets a link in that gap is residual risk R6.
- Source: [`terms_write.rs`](../crates/slopvac/src/owners/terms_write.rs)

### Handle-relative link resolution in slopvac-agents

- Departure: `cap-std` handle-relative link resolution and confined reads in `slopvac-agents`
- Standard: `slopvac-fs` filesystem primitives
- Reason:
  - The steering files follow symlinks that stay inside the project and apply the `.md` and no-`.git` policy, which `slopvac-fs` does not do: its writer refuses a symlinked ancestor.
  - So `fsx.rs` resolves each link through a `cap-std` directory handle opened once, and then hands the resolved path to `slopvac_fs::write_atomic_if`.
  - The write itself, the random temporary name, the permission copy and the refusal of a symlink, FIFO or socket destination come from `slopvac-fs`.
  - The compare-and-swap check stays in agents as the commit guard.
  - It runs after the temporary file is synced and before the rename, so a change another writer makes while the file is staged is kept.
  - The resolved path is checked once and opened later.
  - Neither the write nor the read follows a swapped ancestor, because the shared helpers open each ancestor without following links (`io.rs`, `open_parent`).
  - The only operation that can follow one is the delete, which opens the parent through the `cap-std` handle.
  - A same-user process that rewrites links in the project between the check and the open can aim a component at `.git`.
  - That process can write `.git` directly, so the check guards against mistakes and is not a sandbox.
  - The delete (remove the file, then prune an empty parent) still calls `cap-std` directly, because `slopvac-fs` has no delete.
  - Revisit when `slopvac-fs` gains link-following resolution under a policy hook.
- Source: [`fsx.rs`](../crates/slopvac-agents/src/fsx.rs), [`io.rs`](../crates/slopvac-fs/src/io.rs)

### Ambient link landing for the init preflight in slopvac-agents

- Departure: a second link resolver in `slopvac-agents`, on ambient absolute paths, beside the handle-relative one in `fsx.rs`
- Standard: [Handle-relative link resolution in slopvac-agents](#handle-relative-link-resolution-in-slopvac-agents), the one resolver for setup's targets
- Reason:
  - The `init` preflight compares the targets of several harnesses and the config before any of them exists. So it must follow all links, also a dangling one, an absolute one and one that leaves the project. `Project::resolve` refuses the last two by policy, and `Project::retained_identity` sees only files that exist.
  - So `landing.rs` walks the absolute path one name at a time and follows each link it finds. Link metadata and link text are all that it reads.
  - A lookup that fails for any reason but a missing name refuses with `setup-io`. A name below a file that is no directory counts as missing, as in `retained_path_identity`. The refusal covers a path past `PATH_MAX` and a permission error. Such a name could still be a link, so the walk never takes it for a plain name. A project root deep enough that a target passes `PATH_MAX` therefore refuses `init`, even where the handle-relative install would succeed.
  - The walk reads the tree once. Each install still checks its own targets through `fsx.rs` before it writes, and that check is the write guard.
  - Revisit when `slopvac-fs` gains link-following resolution under a policy hook. Then one resolver with an unconfined policy can serve both callers.
- Source: [`landing.rs`](../crates/slopvac-agents/src/setup/landing.rs), [`setup.rs`](../crates/slopvac-agents/src/setup.rs)

### Hand-rolled config layer stack with provenance

- Departure: Hand-rolled config layer stack with provenance
- Standard: Use `schematic`
- Reason: `schematic` has no per-list-element provenance, no spans for YAML errors, reports the first error only and overflows the stack on a cyclic `extends`.
- Source: [Architecture record, decision 6](design/0001-slopvac-3-architecture.md#6-hand-rolled-config-layer-stack-with-provenance)

### Hand-rolled OCI client on ureq

- Departure: Hand-rolled OCI client on `ureq`
- Standard: Use `oci-client`
- Reason: `oci-client` needs Tokio and adds 180 dependencies and 5.4 MB, against 42 dependencies and 1.67 MB for the client on `ureq`. No async runtime is allowed.
- Source: [Architecture record, decision 3](design/0001-slopvac-3-architecture.md#3-no-async-runtime)

### cargo shear instead of cargo machete

- Departure: `cargo shear` for unused dependencies
- Standard: `cargo machete`
- Reason: The plan names `cargo shear` in its hygiene list. No document or commit records a comparison with `cargo machete`.
- Source: [Plan, Quality](design/slopvac-3.md#quality), [CONTRIBUTING, Rust checks](../CONTRIBUTING.md#rust-checks)

### Span-keeping JSON reader in slopvac-diagrams

- Departure: Span-keeping JSON reader in `slopvac-diagrams`
- Standard: `serde_json`
- Reason: `serde_json` gives no byte offsets, and the extractors need them to report spans.
- Source: [`json.rs`](../crates/slopvac-diagrams/src/json.rs)

### Own lint table in slopvac-pcre2

- Departure: `slopvac-pcre2` sets its own `[lints]` with `unsafe_code = "deny"` and allows `unsafe` in `src/ffi.rs`
- Standard: Workspace `unsafe_code = "forbid"` and `lints.workspace = true`
- Reason: The crate wraps the PCRE2 C library through FFI. `forbid` cannot be overridden, so the crate cannot inherit the workspace table. It repeats the other workspace lints, and only `src/ffi.rs` opts in with `#![allow(unsafe_code)]`. Residual risk: the table can drift from the root. Revisit if the FFI layer is replaced.
- Source: [`slopvac-pcre2/Cargo.toml`](../crates/slopvac-pcre2/Cargo.toml), [`ffi.rs`](../crates/slopvac-pcre2/src/ffi.rs)

### Own lint table in slopvac-plugin-node

- Departure: `slopvac-plugin-node` sets its own `[lints]` with `unsafe_code = "deny"` and allows `unsafe` in `src/ffi.rs`
- Standard: Workspace `unsafe_code = "forbid"` and `lints.workspace = true`
- Reason:
  - The owner chose napi-rs over the Rust driver for the TypeScript SDK on 2026-12-22, with the same departure as PyO3.
  - The `#[napi]` macros expand to `unsafe` Node-API calls.
  - Every `#[napi]` item sits in `src/ffi.rs`.
  - The module's one hand-written `unsafe` is a `safe fn` declaration of the C library's `_exit`.
  - It is the process exit on both paths (`src/stdio.rs`): the JavaScript thread calls it on a protocol exit, and a native thread calls it for a handler that blocks that thread.
  - It runs no `process.on("exit")` listener, so no JavaScript code can change the driver's status.
  - `std::process::exit` on a native thread runs exit handlers that race the runtime's teardown.
  - The addon depends on no crate that wraps `_exit` safely.
  - The audit read the expansion of napi 3.18.0 and napi-derive 3.9.0 from `cargo rustc -- -Zunpretty=expanded`.
  - The expansion holds 24 `unsafe` blocks.
  - They wrap the `Call` class, check its type, read callback arguments and register the module.
  - They also reborrow the wrapped `Call` as `&self` behind the borrow barrier of napi-rs.
  - No `#[napi]` method takes `&mut self`.
  - A new pin of either crate needs a new audit.
  - The `tokio_rt` and `async` features stay off, so `cargo deny` finds no async runtime.
  - Residual risk: the lint table can drift from the root, and a person reads the glue; no tool checks it.
- Source: [`slopvac-plugin-node/Cargo.toml`](../crates/slopvac-plugin-node/Cargo.toml), [`ffi.rs`](../crates/slopvac-plugin-node/src/ffi.rs)

### Generated unsafe in slopvac-plugin-py

- Departure: `slopvac-plugin-py`, the Python SDK binding, carries the `unsafe` that the PyO3 0.30.1 macros emit
- Standard: Workspace `unsafe_code = "forbid"` and "no `unsafe` outside `src/ffi.rs` in `slopvac-pcre2`"
- Reason:
  - The owner chose PyO3 for the Python SDK (2026-12-22): the SDKs all wrap the one Rust driver, and Python loads it as an abi3 extension module.
  - The crate's own source has no `unsafe` and keeps `lints.workspace = true`, so `forbid` holds for it; the lint does not see the expansion of an external proc macro.
  - Audit of PyO3 =0.30.1 (`RUSTC_BOOTSTRAP=1 cargo rustc -p slopvac-plugin-py --lib -- -Zunpretty=expanded`, 2026-12-22): 23 `unsafe` sites, all generated. 2 `unsafe impl PyTypeInfo`, one per `#[pyclass]` (`Builder`, `Request`), return PyO3's lazily built type object. 8 `unsafe fn` trampolines, one per method, getter and constructor, take the `self`, argument and keyword pointers the interpreter passes. 10 `unsafe` blocks inside them call PyO3's `extract_arguments_fastcall`, `extract_pyclass_ref_trusted` and `tp_new_impl` on those pointers. 2 `unsafe extern "C" fn` and 1 `#[unsafe(export_name = "PyInit__core")]` are the module's init and exec slots.
  - No site takes a pointer from this crate's code, and no `unsafe` reaches `slopvac-plugin`, which keeps `forbid`.
  - Residual risk: a PyO3 soundness bug in that generated code.
  - The pin is exact, and a bump repeats this audit.
  - Scope: `crates/slopvac-plugin-py`.
  - Revisit when a PyO3 release changes its macro output or the binding gains a class or method.
- Source: [`slopvac-plugin-py/src/lib.rs`](../crates/slopvac-plugin-py/src/lib.rs), [`Cargo.toml`](../Cargo.toml) (`pyo3`)

### No schema for the revocation cache and floor

- Departure: Revocation cache `revocations.json` and rollback floor `revocations.floor` have no generated schema
- Standard: Build every JSON document slopvac writes from a typed model whose format slopvac defines derives `JsonSchema`
- Reason: Both files are private state that only `slopvac-plugins` writes and reads, with `deny_unknown_fields` and a `schema_version` of 1 checked on read. No other tool reads them, so a published schema has no consumer. Revisit if another tool reads them.
- Source: [`revoke.rs`](../crates/slopvac-plugins/src/revoke.rs)

### RenamedRuleNoticeData without a TypeSpec model

- Departure: `RenamedRuleNoticeData` (the data of the `config-renamed-rule` notice) is a Rust type that `schemars` turns into its schema, not a TypeSpec model
- Standard: A TypeSpec policy for notice-data shapes. The standard is the external `quality-code-policy` skill's TypeSpec requirement for wire shapes. This repository holds no `.tsp` file; its own rule, [policies, schema source](contract/policies.md#39-schema-source), is what the Rust and `schemars` implementation follows.
- Reason: The notice-data types in `slopvac-model` are Rust types that derive `JsonSchema`, and `slopvac-schemas` generates `schemas/v3/` from them, as section 3.9 requires. A TypeSpec model would be a second source for the same shape. The type follows the neighbouring notice-data types. Revisit if the repository adopts TypeSpec.
- Source: [`notice_data.rs`](../crates/slopvac-model/src/notice_data.rs), [policies, schema source](contract/policies.md#39-schema-source)

### Finding `help_url` without a TypeSpec model

- Departure: The `help_url` field of a finding in the JSON report is a field of the Rust `Finding` wire type that `schemars` turns into its schema, not a field of a TypeSpec model
- Standard: The external `quality-code-policy` skill's TypeSpec requirement for wire shapes. This repository holds no `.tsp` file; its own rule, [policies, schema source](contract/policies.md#39-schema-source), is what the Rust and `schemars` implementation follows.
- Reason: The report types in `slopvac-model` derive `JsonSchema`, and `slopvac-schemas` generates `schemas/v3/` from them, as section 3.9 requires. A TypeSpec model would be a second source for the same shape. The field is additive within schema 3 and follows the neighbouring optional `why` field. Residual risk: the field's shape lives only in the Rust type and its generated schema. A consumer that expects a TypeSpec model finds none, and a later move to TypeSpec must re-derive this field. The generated schema and the contract in the lint report document are the checks until then. Revisit if the repository adopts TypeSpec.
- Source: [`report.rs`](../crates/slopvac-model/src/report.rs), [policies, schema source](contract/policies.md#39-schema-source)

### Setup journal without a TypeSpec model or schema

- Departure: The setup journal (`setup-journal/<key>.json`) is a private Serde type with no TypeSpec model and no generated schema
- Standard: The external `quality-code-policy` skill's TypeSpec requirement for wire shapes, and building every JSON document slopvac writes from a typed model that derives `JsonSchema`
- Reason: The journal is per-user state that only `slopvac-agents` writes and reads, under an exclusive lock, with a `schema_version` of 1 checked on read. No other tool reads it, so a published schema has no consumer, and [plugin protocol, section 11.3](contract/plugin-protocol.md#113-setup-journal) specifies its fields. Revisit if another tool reads it.
- Source: [`journal.rs`](../crates/slopvac-agents/src/recipe/journal.rs)

### pcre2-sys pinned to an exact version

- Departure: `pcre2-sys` pinned to `=0.2.10`
- Standard: Floating dependency version
- Reason: Version 0.2.10 vendors PCRE2 10.46, and the rules need 10.43 or later. The root
  `[patch.crates-io]` replaces it with `vendor/pcre2-sys`, the same crate with PCRE2 10.50
  (`vendor/pcre2-sys/VENDOR.md`).
- Source: [`Cargo.toml`](../Cargo.toml), [`VENDOR.md`](../vendor/pcre2-sys/VENDOR.md)

### PCRE2 with a slopvac patch

- Departure: The PCRE2 10.50 sources in `vendor/pcre2-sys/upstream/` carry a slopvac patch to `pcre2_match.c` (`vendor/pcre2-sys/patches/`), not the release source as PCRE2 published it
- Standard: Third-party code comes unmodified from its upstream release (`deny.toml`, `[sources]`)
- Reason:
  - When one case was absent, the interpreter's caseless search for the first or required code unit read to the end of the subject on each `pcre2_match()` call. A caseless `find_all` over a large text then took quadratic time. PCRE2 10.50, the vendored release, still searches that way.
  - `update-pcre2` applies the patch without fuzz and leaves `upstream/` unchanged when the patch does not apply.
  - Residual risk: the patch must be ported to each PCRE2 release, or dropped once upstream fixes the search. The `start_scan` test of `slopvac-pcre2` fails when the patch is lost.
  - Revisit when a PCRE2 release searches both cases in one pass.
- Source: [`VENDOR.md`](../vendor/pcre2-sys/VENDOR.md), [`pcre2_match.c`](../vendor/pcre2-sys/upstream/src/pcre2_match.c)

### markdown from a vendored copy

- Departure: `markdown` 1.0.0 is built from `vendor/markdown` through `[patch.crates-io]` in the root `Cargo.toml` and `fuzz/Cargo.toml`, not from the crates.io archive
- Standard: Third-party crates come unmodified from crates.io (`deny.toml`, `[sources]`)
- Reason:
  - markdown 1.0.0 panics on small MDX inputs, and the upstream fixes are open pull requests with no release (`vendor/markdown/VENDOR.md` lists each change and its upstream pull request).
  - A contained panic still fails the file with `lint-failed` and exit 2.
  - No crate that depends on `markdown` is published (`publish = false`), so all builds of this repository use the copy.
  - Alternatives considered: wait for a release (each panic stays a `lint-failed` file until then), or a git dependency on a fork (`deny.toml` allows no git source).
  - Residual risk: the copy does not follow upstream; a markdown-rs release must be checked against `VENDOR.md` before the copy is dropped.
  - Revisit when a markdown-rs release carries all the changes in `VENDOR.md`.
- Source: [`Cargo.toml`](../Cargo.toml), [`VENDOR.md`](../vendor/markdown/VENDOR.md)

### jsonschema without default features

- Departure: `jsonschema` with `default-features = false`
- Standard: Default features
- Reason: The default features pull in a transitive async runtime (Tokio), and `deny.toml` bans `tokio`, `async-std` and OpenSSL.
- Source: [`Cargo.toml`](../Cargo.toml), [`deny.toml`](../deny.toml)

### Scrubbed io source in slopvac-fs errors

- Departure: `slopvac-fs` path-bearing errors scrub the wrapped `io` source to its kind and raw OS code
- Standard: "`map_err` keeps the source error"
- Reason: Policies section 1.7 forbids paths outside the root in error chains, and an `io` source can carry one. The path stays reachable through `Error::path()`. Scope: `slopvac-fs` only. Revisit if policies section 1.7 changes or the crate stops wrapping `io` errors.
- Source: [`slopvac-fs/src/error.rs`](../crates/slopvac-fs/src/error.rs), [policies, logging](contract/policies.md#17-logging-and-redaction)

### Scrubbed io source in the plugin stores

- Departure: `slopvac-plugins` `TrustError::Io`, `PyEnvError::Io` and `SyncError::Source` keep an `io` source with only the kind and the raw OS code (`scrub_io` in `error.rs`)
- Standard: "`map_err` keeps the source error"
- Reason:
  - Reason: the trust store and the Python environment store sit in per-user directories outside all projects.
  - A `tempfile` error names the directory it failed in.
  - Policies section 1.7 forbids such a path in an error chain.
  - The scrubbed source's `Display` names no path, and the error's own text names the operation and, when it includes a path, shows the file as `<external>/<file name>`.
  - Some write and persist errors name only the operation.
  - Writes to a temporary file go to the file itself (`write_temp` in `error.rs`).
  - The `Write` impl of `tempfile`'s `NamedTempFile` wraps a failure in its own error, which carries the path and drops the raw OS code.
  - A failure to create a temporary file keeps only its kind: `tempfile` 3 wraps it in the same way and does not expose the underlying `io` error.
  - Alternatives considered: (1) keep the `io::Error` as it came, rejected because the chain could print the path.
  - (2) Keep the kind only, as `TrustError::TreeUnresolved` does, rejected because these errors print their cause, and the OS code tells a full disk from a refused write.
  - Residual risk: a caller loses any detail beyond the kind and the OS code, and a temporary file that cannot be created loses its OS code as well.
  - Scope: `io_err`, the writes and the `persist` sites in `trust.rs` and `trust/key.rs`, and `PyEnvError::io` and `write_record` in `pyenv/mod.rs`, and every `SyncError::Source` built by `SyncError::source_io` in `sync/error.rs`.
  - The `SyncError::Source` sites cover each I/O failure on a path source.
  - One is the in-place metadata read in `sync/verified.rs`.
  - The others are in `sync/mod.rs`: the segment walk and root check in `confined_path`, the cache-hit hash in `acquire_path`, and the open and copy in `copy_path`.
  - The same helper applies, so one redaction policy covers all three stores.
  - Revisit if policies section 1.7 changes, when `tempfile` exposes the underlying error, or when both stores write through `slopvac-fs`.
- Source: [`error.rs`](../crates/slopvac-plugins/src/error.rs), [`trust.rs`](../crates/slopvac-plugins/src/trust.rs), [`pyenv/mod.rs`](../crates/slopvac-plugins/src/pyenv/mod.rs), [policies, logging](contract/policies.md#17-logging-and-redaction)

### TrustError::TreeUnresolved keeps only a kind

- Departure: `TrustError::TreeUnresolved` keeps only the `io::ErrorKind` of a failed `canonicalize` and has no source
- Standard: "`map_err` keeps the source error"
- Reason:
  - Reason: the trust hash binds the canonical path of the plugin tree in the plugin store, which can sit outside the project root.
  - Policies section 1.7 forbids such a path in an error chain, and a `canonicalize` error can carry the path it failed on.
  - The kind still tells the cause, and the message names no path.
  - Alternatives considered: (1) keep the `io::Error` as the source, rejected because the chain could print the path.
  - (2) A scrubbed `io::Error` with the kind and raw OS code, as `slopvac-fs` does, rejected because no caller needs the OS code.
  - Such an error renders the operating system's own description and the code, for example `Permission denied (os error 13)`, where the kind alone renders `permission denied`.
  - Neither form names a path.
  - Residual risk: a caller loses the raw OS code and any detail beyond the kind.
  - Scope: `TrustError::TreeUnresolved` in `trust.rs` only.
  - Revisit if policies section 1.7 changes, or when the trust gate resolves the tree through `slopvac-fs`.
- Source: [`trust.rs`](../crates/slopvac-plugins/src/trust.rs), [policies, logging](contract/policies.md#17-logging-and-redaction)

### Key and rotation file refusals keep a kind-only cause

- Departure: The `plugins pin` and `plugins rotate` refusals for a named file (`TrustError::KeyInvalid` and `TrustError::RotationFile`) keep a `FileCause` source, not the `slopvac_fs::Error` or the key parse error. The refusal of a rotation statement (`TrustError::RotationStatement`) keeps a `RotationCause` source, not the statement parser's `SignError`. A damaged trust store (`TrustError::Corrupt`) keeps a fixed reason, not the JSON or key parser's error
- Standard: "`map_err` keeps the source error"
- Reason:
  - Reason: a `slopvac_fs::Error` keeps the path the user named, which can be outside the project, and the key parse error can quote the file.
  - Policies section 1.7 forbids both in error chains.
  - `FileCause` keeps the cause as a kind only: the `InputKind` of the confined read, the `io::ErrorKind` of another read failure, or "no minisign public key".
  - The refusal's own text names the file under the project root or as `<external>/<file name>`.
  - Alternatives considered: (1) keep the `slopvac_fs::Error` as the source, rejected because its path is reachable from the chain; (2) drop the source, rejected because callers lose the cause, as the review found.
  - `RotationCause` keeps the kind of a statement that cannot be a rotation: too large, not canonical, not a version 1 rotation, or a `newKey` that is not a minisign key.
  - The statement parser's text can quote the statement, so `rotation_new_key` in `sign.rs` maps each parse failure to its kind and drops the parser's error.
  - The store reader drops the JSON parser's error and the key parser's error, because both can quote the store file, and the `Corrupt` text names the store as `<external>/trust.json`.
  - Residual risk: a caller loses the raw OS code and the parser's wording.
  - Scope: `read_named`, `pin_key_file` and `read_rotation_file` in `trust.rs`, `rotation_new_key` in `sign.rs`, and the store reader in `trust.rs` (`parse_store_file`, `update_held`, `rotate_held` and `pinned_map`).
  - The confined read follows links in the directories above a named file but refuses a link at the file itself.
  - The user therefore names the key or rotation file itself, not a link to it.
  - Revisit if policies section 1.7 changes or `slopvac-fs` offers a path-free error.
- Source: [`trust.rs`](../crates/slopvac-plugins/src/trust.rs), [policies, logging](contract/policies.md#17-logging-and-redaction)

### UTF-8-only per-user directories in slopvac-fs

- Departure: `slopvac-fs` per-user directory functions accept UTF-8 only and fail on a non-UTF-8 variable
- Standard: Platform path handling (`OsString`), and the `etcetera` behaviour
- Reason:
  - Directory paths come from configuration and output that must be UTF-8, so a non-UTF-8 value has nowhere to go.
  - The functions return a typed error that names the variable and never its value.
  - They apply the XDG rules to an injected lookup and are not an `etcetera` equivalent.
  - Residual risk: a user with a non-UTF-8 `HOME` or `XDG_*` value cannot run.
  - Revisit if configuration or output stops requiring UTF-8.
- Source: [`slopvac-fs/src/dirs.rs`](../crates/slopvac-fs/src/dirs.rs)

### SyncError::ManifestNoKind drops the TOML error

- Departure: `SyncError::ManifestNoKind` in `slopvac-plugins` drops the TOML error and keeps only its `NoKind` reason. A manifest that is not UTF-8 is `ManifestNotUtf8`, which keeps its `Utf8Error` as the source.
- Standard: "`map_err` keeps the source error".
- Reason:
  - Reason: the `toml` error prints the offending source line.
  - That line is manifest text.
  - Policies section 1.7 forbids document text in error chains.
  - The contract ruling for this refusal also says that its text carries no manifest content.
  - Alternative one: keep the `toml::de::Error` as the source.
  - Rejected: the chain would print the manifest text.
  - Alternative two: keep only the line and column, as `TomlCause` does.
  - Rejected: the user cannot act on the position.
  - The next step is the same for all manifests that name no kind, and only the publisher can fix the published tree.
  - Residual risk: a caller loses the wording and the position of the TOML failure.
  - Scope: the TOML error in `ManifestHead::parse` in `manifest_head.rs` and `SyncError::ManifestNoKind` in `sync/error.rs` only.
  - Revisit if `toml` stops printing the source line, or if policies section 1.7 changes.
- Source: [`manifest_head.rs`](../crates/slopvac-plugins/src/manifest_head.rs), [`sync/error.rs`](../crates/slopvac-plugins/src/sync/error.rs), [policies, logging](contract/policies.md#17-logging-and-redaction)

### Fingerprint refusal for an unparsable OCI source

- Departure: For a signed entry whose OCI source does not parse, `fingerprint` in `plugin_loader.rs` returns `LoadRefusal::SourceUnparsed`, and the data plugin loader in `slopvac-plugin-loader` returns `SyncedError::SourceUnparsed`. Each keeps a `SourceCause` source with only the kind of the parse failure, not the `OciError`. `SourceCause` lives in `slopvac-plugin-loader`, and both loaders use it
- Standard: "`map_err` keeps the source error"
- Reason:
  - Reason: the text of an `OciError` can name the registry and the source, and slopvac-8l4.9.114 tracks that leak.
  - Policies section 1.7 forbids that text in error chains.
  - `SourceCause` keeps the kind only: an invalid reference, or another failure.
  - The refusal's own text and code are those of a plugin that is not installed, `plugin-not-installed`.
  - Alternatives considered: (1) keep the `OciError` as the source, rejected because its text names the registry and the source; (2) drop the source, rejected because callers lose the kind.
  - Residual risk: a caller loses the parser's wording, such as which part of the reference is malformed.
  - Scope: `fingerprint` in `plugin_loader.rs`, and the signature check in `load_inner` in `slopvac-plugin-loader/src/synced.rs`.
  - Revisit when slopvac-8l4.9.114 lands.
- Source: [`plugin_loader.rs`](../crates/slopvac/src/plugin_loader.rs), [`synced.rs`](../crates/slopvac-plugin-loader/src/synced.rs), [`source_cause.rs`](../crates/slopvac-plugin-loader/src/source_cause.rs), [policies, logging](contract/policies.md#17-logging-and-redaction)

### BadSignature stays a unit variant

- Departure: `slopvac-plugins` `BadSignature` stays a public unit variant with no payload
- Standard: "`map_err` keeps the source error"
- Reason: Callers must not learn why verification failed. The code logs the source at debug level through `tracing`, without key material. Scope: the three sites in `sign.rs` and the one in `revoke.rs`. Revisit if the plugin protocol needs a failure reason or the error enums change under `slopvac-8l4.2.32`.
- Source: [`sign.rs`](../crates/slopvac-plugins/src/sign.rs), [`revoke.rs`](../crates/slopvac-plugins/src/revoke.rs)

### Catalog derive instead of thiserror

- Departure: `#[derive(Catalog)]` supplies `Display`, `Error` and `From` instead of `thiserror`
- Standard: Libraries define errors with `thiserror`
- Reason: A delegating variant must forward `source()` to the wrapped error's own source while all rendering goes through one function in `slopvac-messages`. The `source()` that `thiserror` generates cannot do both. Conditions that still hold: the types are `std::error::Error` with a working `source()` chain, and `#[source]` and `#[from]` compose with `?`. Revisit when the Fluent move happens.
- Source: [Logging and output](#logging-and-output)

### unsafe ACL FFI in slopvac-fs

- Departure: `slopvac-fs` allows `unsafe` in `src/acl/ffi.rs` under its own `[lints]`
- Standard: Workspace `unsafe_code = "forbid"` and `lints.workspace = true`
- Reason:
  - The owner allowed this one FFI exception on 2026-12-25. The crate sets `unsafe_code = "deny"`, so only that module opts in.
  - An ACL read by path can land on another object after a rename. The `/bin/ls -lde` lookup it replaces also read a failed lookup as no ACL, because Apple `ls` exits 0 after its own lookup fails.
  - macOS hides its ACL from the extended attribute calls, and `rustix` has no ACL API.
  - Alternatives considered: the crate `exacl` (MIT) reads an ACL by path only, so it would keep the race.
  - The module declares the eight functions it calls itself, with no new dependency: `__error`, `acl_get_fd_np`, `acl_get_entry`, `acl_get_tag_type`, `acl_get_permset_mask_np`, `acl_get_flagset_np`, `acl_get_flag_np` and `acl_free`.
  - `Acl` owns the `acl_t` and frees it once in `Drop`.
  - Each `unsafe` block holds one operation, and each carries a `SAFETY` comment; `undocumented_unsafe_blocks` and `multiple_unsafe_ops_per_block` are `deny`.
  - `errno` is cleared before the read, and only `ENOENT`, the answer for a file without an extended ACL, reads as no entry. Any other failure refuses. So do the `_FILESEC_REMOVE_ACL` marker, an entry tag other than allow or deny, an unknown permission bit and more than 128 entries.
  - Scope: the macOS build of `slopvac_fs::acl::entries`. The engine's write check (`commit.rs`), the trust key check (`key.rs`) and the run-directory ancestor check (`run_copy.rs`) share it.
  - Residual risk: the lint table can drift from the root. A person reads the declarations against `<sys/acl.h>`, and only the macOS CI leg runs the calls.
  - The decisions around them (the end of the walk, a null entry, the 128-entry cap and the marker) sit in `walk` and `owned_acl` in `acl.rs`, which the tests run on every platform.
  - Revisit if `rustix` or a vetted crate gains a descriptor-bound ACL read.
- Source: [`ffi.rs`](../crates/slopvac-fs/src/acl/ffi.rs), [`acl.rs`](../crates/slopvac-fs/src/acl.rs), [`slopvac-fs/Cargo.toml`](../crates/slopvac-fs/Cargo.toml)

### ACL write-like rights beyond the rule text

- Departure: `slopvac_fs::acl::grants_write` counts `write` and `append` as write-like rights, beyond the ACL rule that names the directory and attribute rights
- Standard: The narrower write set of the ACL rule
- Reason:
  - The trust key path refuses every ACL entry and never calls `grants_write`.
  - The run-directory ancestor check in `run_copy.rs` calls it, and must tell an entry that lets another principal change an ancestor from a harmless one.
  - A principal that may write or append can change what the directory holds, so the stricter set refuses more entries and never fewer.
  - Residual risk: a harmless `write` entry for another principal refuses an ancestor that is safe in practice.
  - Revisit if a user reports a false refusal.
- Source: [`acl.rs`](../crates/slopvac-fs/src/acl.rs), [`run_copy.rs`](../crates/slopvac-plugins/src/run_copy.rs)

### Plain SLOPVAC_LOG subscriber without OpenTelemetry

- Departure: Plain-level `SLOPVAC_LOG` text subscriber on stderr, no OpenTelemetry export
- Standard: Telemetry over OTLP
- Reason: Policy states that slopvac has no telemetry. It permits only the listed update, registry, reporting and provider traffic, so no trace exporter may send data. Logs go to stderr only.
- Source: [Policies, principles](contract/policies.md#11-principles), [policies, inventory](contract/policies.md#12-inventory-of-network-features)

### Lint allow reasons in TOML comments

- Departure: Workspace lint allows state their reason in a TOML comment, not in a `reason` key
- Standard: "A workspace-level allow carries `reason = "..."`"
- Reason:
  - Cargo's `[workspace.lints]` table accepts only `level`, `priority` and `config`, so a `reason` key does not exist there.
  - The comment above each allow gives the reason.
  - Alternatives considered: no workspace allows (the three pedantic allows would then fire everywhere) and crate-level `#![allow(..., reason)]` in every crate (24 copies of one decision).
  - Residual risk: a comment is not machine-checked, so it can drift from the allow.
  - Revisit if Cargo adds a `reason` key to lint tables.
- Source: [`Cargo.toml`](../Cargo.toml)

### Short-lived crates.io token for the first publish

- Departure: A short-lived crates.io API token for the first publish of `slopvac-plugin`, held as the `CARGO_REGISTRY_TOKEN` secret of the `crates-io` environment and used only when `publish-crates.yml` runs with `bootstrap-token` on
- Standard: Standing credentials for CI writes: the token rule in the [Supply chain](#supply-chain-and-documentation) section, and Trusted Publishing (OIDC) as the standing path
- Reason:
  - crates.io Trusted Publishing can be set up only for a crate that already exists, so the first upload needs a token.
  - GitHub App tokens do not apply to crates.io.
  - Alternatives considered: a manual `cargo publish` from a laptop (rejected: it skips the tag, ancestry and approval checks), and a standing token (rejected: it outlives the need).
  - Conditions: the token is scoped to the crate name and `publish-new`, expires within one day, lives only in the protected environment, and the owner revokes it and deletes the secret after the first publish.
  - After that the workflow authenticates with OIDC through the SHA-pinned `rust-lang/crates-io-auth-action`, and only the `publish` job holds `id-token: write`.
  - Residual risk: until revoked, an approved run on a release tag can upload with the token.
  - Scope: the `publish` job of `publish-crates.yml`.
  - Revisit when crates.io accepts a trusted publisher before the crate exists; then drop the input.
- Source: [`publish-crates.yml`](../.github/workflows/publish-crates.yml), [maintainer setup](release/maintainer-setup.md#the-crates-io-environment)

### Manual first publish of a new npm package

- Departure: The owner makes a new TypeScript SDK package's first publish by hand, with a one-time password, outside CI
- Standard: Trusted Publishing (OIDC) from CI as the standing publish path, under the token rule in the [Supply chain](#supply-chain-and-documentation) section
- Reason:
  - npm configures a trusted publisher in the settings of a package that exists, so the first publish of a package cannot use one ([npm/cli#8544](https://github.com/npm/cli/issues/8544)).
  - GitHub App tokens do not apply to npm.
  - Alternatives considered: a token in the `npm` environment for an unattended first publish (rejected: it needs Bypass 2FA, which npm is restricting, and the first CI publish failed with `EOTP`), and a standing token (rejected: it outlives the need).
  - Conditions: the owner publishes the tarballs that the run fetched from the merge queue's build to `https://registry.npmjs.org/`, with the account's two-factor authentication. The artifact must first match the digest that GitHub recorded at upload, and `scripts/publish.mjs check` must pass on the tarballs. No workflow holds an npm token.
  - After a package's first publish, CI publishes it through trusted publishing, and each version that CI uploads carries a provenance statement. `scripts/publish.mjs` stops before any publish when the registry lacks a package. It strips `NPM_TOKEN`, `NODE_AUTH_TOKEN` and every variable whose name holds `_authToken` from the environment of each `tar` and `npm` child.
  - Residual risk: a hand-published version carries no provenance statement and passes no environment approval. The rerun of the `npm` job compares its bytes with the verified tarball.
  - Scope: the first publish of each new package of `publish-ts-sdk.yml`.
  - Revisit when npm accepts a trusted publisher before the package exists.
- Source: [`publish-ts-sdk.yml`](../.github/workflows/publish-ts-sdk.yml), [`publish.mjs`](../packages/slopvac-plugin-ts/scripts/publish.mjs), [maintainer setup](release/maintainer-setup.md#a-new-npm-package)

### GITHUB_TOKEN packages: write for GHCR pushes

- Departure: `GITHUB_TOKEN` with job-scoped `packages: write` for GHCR pushes
- Standard: GitHub App tokens only, never `GITHUB_TOKEN` for writes, in the [Supply chain](#supply-chain-and-documentation) section
- Reason:
  - GHCR does not accept GitHub App installation tokens, per the GitHub Docs page [Working with the Container registry](https://docs.github.com/en/packages/working-with-a-github-packages-registry/working-with-the-container-registry).
  - Scope: the push job in `revocations.yml` after signing, and the `push` and `index-push` jobs in `plugin-release.yml`, with no other secret in those jobs.
  - [`test_workflow_write_permissions.py`](../tests/test_workflow_write_permissions.py) allows these jobs for GHCR pushes.
  - Residual risk: the token is scoped to the repository and the job.
  - Clients verify the list's signature with the compiled-in first-party key, so a bad push can deny service but cannot forge a list (threat model R12).
  - Revisit when GHCR supports GitHub App tokens.
- Source: [`revocations.yml`](../.github/workflows/revocations.yml), [`plugin-release.yml`](../.github/workflows/plugin-release.yml), [threat model](contract/threat-model.md) (R12)

### GITHUB_TOKEN packages: write for the live OCI test

- Departure: `GITHUB_TOKEN` with job-scoped `packages: write` for the live OCI client test and its cleanup
- Standard: GitHub App tokens only, never `GITHUB_TOKEN` for writes, in the [Supply chain](#supply-chain-and-documentation) section
- Reason:
  - GHCR does not accept GitHub App installation tokens, per the GitHub Docs page [Working with the Container registry](https://docs.github.com/en/packages/working-with-a-github-packages-registry/working-with-the-container-registry).
  - The same token deletes old versions.
  - GitHub documents that a workflow's `GITHUB_TOKEN` can delete packages with the REST API when the package grants the workflow's repository the admin role.
  - A package that a workflow published has that role by default ([Deleting and restoring a package](https://docs.github.com/en/packages/learn-github-packages/deleting-and-restoring-a-package)).
  - Alternatives considered: a personal access token (rejected: the token rule bans it and it outlives the job), a minted App token (rejected: GHCR refuses it), and no cleanup (rejected: the package would grow without limit).
  - Scope: the `live` and `cleanup` jobs in `oci-live.yml` only.
  - Three triggers reach them: the weekly schedule, pushes to `main`, and `workflow_dispatch` with its `first_publication` input.
  - Only the schedule starts `cleanup`.
  - The workflow has no `pull_request` trigger, and each job runs only on `main` in `slopvac/slopvac`.
  - The package `ghcr.io/slopvac/oci-client-ci` holds scratch test artifacts, serves no user, and nothing trusts it.
  - Residual risk: the token is not limited to that package.
  - It can push to any package on which this repository has the write or admin role.
  - It can delete versions of any package on which it has the admin role, such as `slopvac-revocations` (threat model R12).
  - It has no other permission.
  - General access: any step or action in a job can read the token through the `github.token` context, even when the workflow does not pass it.
  - The GitHub Docs page [Use GITHUB_TOKEN for authentication in workflows](https://docs.github.com/en/actions/tutorials/authenticate-with-github_token) says so.
  - So no list of actions is complete, and the actions in these jobs are all pinned by commit SHA.
  - Explicit forwarding: only the `Run the live tests` step in `live` receives the token as the `GITHUB_TOKEN` environment variable, and only the cleanup step in `cleanup` receives it as `GH_TOKEN`.
  - The build step gets none.
  - `actions/checkout` has a `token` input that defaults to the same token, and `persist-credentials: false` keeps it out of the checkout.
  - `taiki-e/install-action` at the pinned commit has no `token` input.
  - Its `action.yml` maps `github.token` to `DEFAULT_GITHUB_TOKEN` for the `cargo-binstall` fallback ([`action.yml` at `501bf35`](https://github.com/taiki-e/install-action/blob/501bf3595e5fdb7b77ce4ef5d2296dfecfe6602c/action.yml), lines 57 and 93).
  - GitHub marks package deletion from workflows as a public preview, so the call can change.
  - Revisit when GHCR accepts GitHub App tokens, or when GitHub ends the preview of package deletion from workflows.
- Source: [`oci-live.yml`](../.github/workflows/oci-live.yml), [`oci_live_cleanup.py`](../scripts/ci/oci_live_cleanup.py)

### Interim CliFailure wrapper in slopvac-migrate

- Departure: `slopvac migrate` sanitizes its own error text through an interim `CliFailure` wrapper in `slopvac-migrate`
- Standard: "Escape output through `slopvac-sanitize`" at the binary output boundary, and libraries return plain errors
- Reason:
  - The fix shipped while `crates/slopvac/src` was under a merge hold.
  - Escaping happens once, in the wrapper's `Display`, and the library `Error` types stay raw.
  - Alternatives considered: sanitize inside `Error`'s `Display` (rejected: other crates render these errors and would double-escape), and sanitize in the binary (blocked by the merge hold).
  - Residual risk: a second sanitize in the binary would double-escape, and a caller that prints the raw `source()` shows unescaped text.
  - Revisit when `slopvac-8l4.12.42` lands, which moves escaping to the binary and removes the wrapper.
- Source: Bead `slopvac-8l4.12.42`, [`cli.rs`](../crates/slopvac-migrate/src/cli.rs)

### GITHUB_TOKEN security-events: write for SARIF uploads

- Departure: `GITHUB_TOKEN` with job-scoped `security-events: write` for SARIF uploads
- Standard: GitHub App tokens only, never `GITHUB_TOKEN` for writes, in the [Supply chain](#supply-chain-and-documentation) section
- Reason:
  - CodeQL and `github/codeql-action/upload-sarif` authenticate with the workflow token, and the release app holds no code scanning permission.
  - Alternatives: grant the release app Code scanning alerts: write and pass its token to each upload step, which adds a mint step to three jobs for the same scope.
  - Scope: the `codeql` and `sarif-*` caller jobs in `nightly.yml` and the `codeql` caller job in `test.yml`, which cap what the called shared jobs may take.
  - Residual risk: a compromised step in those jobs can write code scanning alerts for this repository, and nothing else.
  - Revisit when the release app is granted Code scanning alerts: write, or when the upload actions accept a separate token.
- Source: [`nightly.yml`](../.github/workflows/nightly.yml), [`test.yml`](../.github/workflows/test.yml)

### GITHUB_TOKEN attestations: write for provenance

- Departure: `GITHUB_TOKEN` with job-scoped `attestations: write` for build provenance
- Standard: GitHub App tokens only, never `GITHUB_TOKEN` for writes, in the [Supply chain](#supply-chain-and-documentation) section
- Reason:
  - The attestation actions store the signed statement with the workflow token's `attestations` scope, next to the job's OIDC identity, which is what binds the statement to the workflow run.
  - Alternatives: none, because an App token carries no run identity and the scope exists only on the workflow token.
  - Scope: the `prerelease` job in `publish-pypi.yml` and the `archives` job in `release-verified.yml`.
  - Residual risk: a compromised step in those jobs can attest an artifact as this workflow, which is why the jobs hold no other write besides the `contents: write` of the next departure.
  - Revisit when GitHub lets an App installation token create attestations.
- Source: [`publish-pypi.yml`](../.github/workflows/publish-pypi.yml), [`release.yml`](../.github/workflows/release.yml)

### GITHUB_TOKEN contents: write in cargo-dist's release workflow

- Departure: `GITHUB_TOKEN` with workflow-level `contents: write` in `release.yml`
- Standard: GitHub App tokens only, never `GITHUB_TOKEN` for writes, in the [Supply chain](#supply-chain-and-documentation) section
- Reason:
  - `release.yml` is `dist generate` output, committed unedited. dist grants the workflow `contents: write`, and its `announce` job creates the GitHub Release with `GITHUB_TOKEN`. dist has no setting that gives `announce` another token. The tag does not come from this token: the `tag` job of `release-sign.yml` creates it with the release App's token, the one actor the `v*` creation ruleset admits.
  - Alternatives: patching the generated file, which the owner rejected on 2026-12-30 (slopvac-8l4.23.177.117).
  - Scope: the jobs of `release.yml` without their own `permissions:` block: `plan`, `build-global-artifacts`, `host` and `announce`. Only a user with write access can start the workflow, through `workflow_dispatch`.
  - Residual risk: a compromised step in those jobs can write repository contents. The branch rulesets keep it from changing `main`, and the tag rulesets keep it from creating, moving or deleting a release tag.
  - Revisit when dist lets a job take a minted token.
- Source: [`release.yml`](../.github/workflows/release.yml), [`dist-workspace.toml`](../dist-workspace.toml)

### GITHUB_TOKEN actions: write to start the release workflows

- Departure: `GITHUB_TOKEN` with job-scoped `actions: write` to dispatch `release.yml` and `publish-pypi.yml`
- Standard: GitHub App tokens only, never `GITHUB_TOKEN` for writes, in the [Supply chain](#supply-chain-and-documentation) section
- Reason:
  - A merged stable release PR starts `release.yml` with the tag (`stable-release` in `release-stable.yml`), and the release starts `publish-pypi.yml`, `release-smoke.yml` and, for a stable tag, `docs-deploy.yml` with its tag (`pypi` and `smoke` in `release-after.yml`). GitHub starts a `workflow_dispatch` run from `GITHUB_TOKEN`, and the release app holds no Actions permission.
  - Scope: the `stable-release` job in `release-stable.yml` and the `pypi` and `smoke` jobs in `release-after.yml`, with the `custom-release-after` caller job of `release.yml` that caps it. Each job runs `gh workflow run`, once or, in `smoke`, twice, and no repository code. Before its dispatch, `stable-release` reads the root version at the pushed commit and its parent and creates the branch `release-verify/vX.Y.Z` with the release App's token, not with `GITHUB_TOKEN`.
  - Residual risk: a compromised step in those jobs can start, rerun or cancel workflow runs of this repository. A started run still needs its own environment approvals to sign or publish.
  - Revisit when the release app is granted Actions: write.
- Source: [`release-stable.yml`](../.github/workflows/release-stable.yml), [`release-after.yml`](../.github/workflows/release-after.yml)

### GITHUB_TOKEN issues: write for the nightly tracking issue

- Departure: `GITHUB_TOKEN` with job-scoped `issues: write` for the nightly tracking issue
- Standard: GitHub App tokens only, never `GITHUB_TOKEN` for writes, in the [Supply chain](#supply-chain-and-documentation) section
- Reason:
  - The job opens, comments on and closes one issue per failed nightly.
  - It checks out one script and runs no third-party action, and the grant is limited to that job.
  - The owner allowed it on 2026-12-25 (slopvac-8l4.23.177.76).
- Source: [`nightly.yml`](../.github/workflows/nightly.yml), [`nightly_issue.py`](../scripts/ci/nightly_issue.py)

### GITHUB_TOKEN pages: write for the docs deploy

- Departure: `GITHUB_TOKEN` with job-scoped `pages: write` for the docs deploy
- Standard: GitHub App tokens only, never `GITHUB_TOKEN` for writes, in the [Supply chain](#supply-chain-and-documentation) section
- Reason:
  - `actions/deploy-pages` publishes through the Pages API with an OIDC token and the workflow token's `pages` scope.
  - Alternatives: deploy from a branch with a minted contents token, which exposes a writable publishing branch and drops the deployment environment's protection.
  - Scope: the `deploy` job in `docs-deploy.yml` only.
  - Residual risk: a compromised step in that job can replace the published site, not the repository.
  - Revisit when `actions/deploy-pages` accepts an App installation token.
- Source: [`docs-deploy.yml`](../.github/workflows/docs-deploy.yml)

### GITHUB_TOKEN actions: write for the nightly re-run

- Departure: `GITHUB_TOKEN` with job-scoped `actions: write` to re-run a Nightly leg that GitHub never started
- Standard: GitHub App tokens only, never `GITHUB_TOKEN` for writes, in the [Supply chain](#supply-chain-and-documentation) section
- Reason:
  - GitHub's job re-run endpoint needs Actions write, and the release app does not grant it.
  - The token is the workflow's own: it expires with the job and covers this repository only.
  - The job sends at most one request, for one job (`scripts/ci/nightly_rerun.py`).
  - That job is the single heavy leg of a failed first attempt that GitHub cancelled with no step and no runner.
  - It reads the jobs of attempt 1 by path and checks that the run is still a completed attempt 1 before the request.
  - No other failed job is re-run.
  - It checks out the default branch and runs no code from the triggering run.
  - Alternatives: `gh run rerun --failed` also re-runs unrelated failures, such as a `supply-chain / audit` failure. Granting the release app Actions write and adding a mint step adds a long-lived credential with that write for one request. A re-run by hand leaves each unacquired leg red until a maintainer notices.
  - Scope: the `rerun` job in `nightly-rerun.yml` only, enforced by `tests/test_workflow_write_permissions.py`.
  - Residual risk: a compromised step or action in that job holds the token for at most five minutes. It could cancel, re-run or delete workflow runs, and delete caches and artifacts. It could also dispatch any `workflow_dispatch` workflow on an existing ref of this repository. It cannot push code or change settings, so a dispatch runs only code that is already in the repository. A manual re-run that starts between the live check and the request can still race it.
  - Revisit when the release app holds Actions write or GitHub adds a narrower re-run permission. Revisit too after 90 days in which every hosted macOS leg started.
- Source: [`nightly-rerun.yml`](../.github/workflows/nightly-rerun.yml), [`nightly_rerun.py`](../scripts/ci/nightly_rerun.py)

### One required reviewer on plugins-signing

- Departure: The `plugins-signing` environment has one required reviewer, the maintainer, with `prevent_self_review` off and admin bypass off. It deploys only for `plugin-*` tags.
- Standard: Plugin distribution design (bead `slopvac-8l4.2.72`): an independent reviewer for the signing step, and two-person approval for code plugins
- Reason:
  - slopvac has one maintainer, so no second reviewer exists.
  - Alternatives considered: none was workable, because no second trusted reviewer exists inside or outside the project.
  - Residual risk: an account takeover can approve its own signing run, the same exposure as the release key.
  - Revisit when a second maintainer joins: then turn on `prevent_self_review` and the two-approver rule for code plugins, through environment settings only.
- Source: Maintainer decision of 2026-11-19, recorded in the design on bead `slopvac-8l4.2.72`. The plugins release workflow, `.github/workflows/plugin-release.yml`, signs in the `plugins-signing` and `plugins-signing-code` environments.

### Escaping in scripts/action_v3.py

- Departure: The Action's Python script `scripts/action_v3.py` escapes git's stderr, the changed-file names and all `::error`, `::warning` and `::notice` messages it prints. It uses `escape_workflow_data` from the shared module `scripts/workflow_escape.py`. The binary escapes its own stderr with `workflow_data` when `GITHUB_ACTIONS` is set (`crates/slopvac/src/workflow_stderr.rs`), and the Action passes that stderr through as it is. It does so only for a binary whose `--version` line is `slopvac X.Y.Z` or `slopvac X.Y.Z-rc.N` at 3.0.0-rc.3 or later. For any other binary, older or unreadable, it still relays the stderr through `escape_workflow_data`. The audit step sends the audit's stderr to a private file that nothing prints, and on a failure prints one fixed line with the exit code. The script's diagnostics are fixed text on stdout, with no linter output and no traceback. Each expected failure is a fixed message, and any other exception ends in one line that names only its type. The interpreter runs isolated (`-I`), so a file in the checkout cannot shadow an import. The guard covers untrusted data (file names, document text and report values) that passes through the audit's code. It does not cover code that a pull request adds, because that pull request could edit the workflow as well. The remaining prints are fixed text, counts, the audit commit hash and the three Markdown suffixes the file filter allows.
- Standard: "Escape output through `slopvac-sanitize` only"
- Reason:
  - The Action runs the binary and cannot call `workflow_data`.
  - The module sits next to `action_v3.py`, which `action.yml` runs from `$ACTION_PATH`, and `action_v3.py` imports it from its own directory, so the Action ships it.
  - The escaper keeps the same rules (`%`, CR, LF, `::`, `##[`, backslash and the unsafe code point table), so PR-controlled text such as a file name cannot start a workflow command in the job log.
  - Alternatives considered: a binary output mode that escapes (rejected: it needs a new CLI surface), and a second, weaker escaper for the changed-file names in the job log (rejected: the runner acts on `::` only when it starts the trimmed line and on `##[` anywhere in the line, and file names and messages can carry either, so they go through the same function that escapes both).
  - Residual risk: the two escapers drift.
  - Shared test vectors bound it: the Rust and Python tests both read one file, so a change to either side fails the other.
  - Revisit when the Action stops accepting a binary older than 3.0.0-rc.3, so the relay for the binary's stderr can go.
- Source: [`workflow_escape.py`](../scripts/workflow_escape.py), [`action_v3.py`](../scripts/action_v3.py), [`workflow-escape-vectors.json`](../tests/fixtures/workflow-escape-vectors.json), [threat model](contract/threat-model.md) (O4)

### EngineError::Internal holds a String

- Departure: `EngineError::Internal` holds a `String`, not a typed source, including in `comments.rs`
- Standard: `map_err` keeps the source error (Panics and lints section)
- Reason:
  - The variant has about 35 call sites in the engine, each with a different error type (`SpanError`, `TryFromIntError`, `Utf8Error`, `NonEmptyString` and name-parse errors).
  - The enum derives `Clone`, `PartialEq` and `Eq`, which many of those types lack, and one typed source would force a boxed `dyn Error` or one variant per type across the public API.
  - `EngineError::Comments` has one source type, so it holds it.
  - Residual risk: callers keep the message but cannot inspect the original typed cause of an internal error.
  - Revisit when `Internal` splits by cause.
- Source: [`lint.rs`](../crates/slopvac-engine/src/lint.rs), [`comments.rs`](../crates/slopvac-engine/src/comments.rs)

### Conditional rename on cap-std handles in slopvac-migrate

- Departure: `slopvac-migrate` changes each target through its own conditional rename on `cap-std` handles, not `write_atomic`
- Standard: Filesystem primitives come from `slopvac-fs`
- Reason:
  - A hostile checkout can put a link or an unrelated file at a target, and `write_atomic` cannot make the write depend on a check of the object it replaces.
  - Each change creates an owner-only holding directory with a random name next to the target and keeps it open.
  - The new bytes are staged there.
  - The target moves in and is checked through the held handle by inode, link count and digest.
  - Then the staged file takes the name, and the name must hold the staged file before the original is removed.
  - Each rename refuses an existing name, so a rename never replaces an object.
  - Alternative one: `write_atomic` with a check before it.
  - It leaves the whole write as a race window.
  - Alternative two: Linux `linkat` from a file handle.
  - It needs extra privileges or `/proc`, and macOS has no such call.
  - Alternative three: add the primitive to `slopvac-fs` now.
  - Alternative three overlaps `slopvac-8l4.12.37`.
  - Residual risk, accepted for 3.0: a process that runs as the same user and writes to the checkout during the run.
  - It can swap an object between a check and the step after it, for example between an inode check and the removal by name in a holding directory.
  - It can also move the directory that holds a target, so the write lands at the new place.
  - Scope: `read_entry`, `Holding` and `mutate` in `backup.rs`, marked `TODO(8l4.12.37)`.
  - The trusted record in the cache still goes through `write_atomic`.
  - Revisit when `slopvac-8l4.12.37` lands.
- Source: [`backup.rs`](../crates/slopvac-migrate/src/backup.rs)

### Private run copies through cap-std in run_copy.rs

- Departure: `run_copy.rs` in `slopvac-plugins` makes, locks and removes the private copies of plugin trees through `cap-std` handles
- Standard: Filesystem primitives come from `slopvac-fs`
- Reason:
  - `slopvac-fs` has no handle-relative delete, no directory creation with a mode and no lock.
  - The copied files go through `slopvac_fs::write_atomic`.
  - Alternatives considered: add the three primitives to `slopvac-fs` now, which widens a leaf crate for one user; remove by path with `extract::evict`, rejected because a renamed ancestor would redirect the removal (threat model P11).
  - Residual risk: the removal walk is a second walker next to `evict`, so a fix to one does not reach the other.
  - Revisit when `slopvac-fs` gains a handle-relative delete.
  - Scope: `run_copy.rs`.
- Source: [`run_copy.rs`](../crates/slopvac-plugins/src/run_copy.rs)

### Tree hash walk through cap-std handles

- Departure: The tree hash walk in `slopvac-plugins` (`extract.rs`) opens each directory and file through `cap-std` handles. `sync::confined` resolves an in-place directory source from a project root handle, one segment at a time without following a link
- Standard: Filesystem primitives come from `slopvac-fs`
- Reason:
  - `slopvac-fs` has no handle-relative directory walk.
  - A walk by path that starts from a checked path follows an ancestor that a same-user process swaps for a link after the check.
  - Sync and the synced load could then hash a tree outside the project (threat model R6).
  - The hash starts from the handle that the check opened, so the tree it covers is the one that was checked.
  - The walk is depth first and holds the handles of one directory per level, so the 32-segment depth bound of the names bounds its open descriptors, however wide the tree.
  - `sync::confined` opens the project root and each ancestor search-only where the platform allows it.
  - `cap-std` uses `O_PATH` on Linux, Android and FreeBSD, and `extract::open_search_dir_at` uses `O_SEARCH` on macOS.
  - On those platforms an ancestor needs only search permission, as a lookup by path does.
  - Alternatives considered: add a handle-relative walk to `slopvac-fs` now, which widens a leaf crate for one user.
  - Or keep the path walk and record the swap as residual risk, rejected because the walk would read files outside the project.
  - `plugins status`, the trust gate's snapshot of a code plugin used in place (`trust.rs`) and the copy of an archive path source resolve the source through `sync::confined` too.
  - Residual risk: on other platforms each ancestor is opened for reading, so it must also be listable.
  - Revisit when `slopvac-fs` gains a handle-relative walk.
  - Scope: `extract.rs`, `sync/mod.rs`, `sync/verified.rs`, `trust.rs`.
- Source: [`extract.rs`](../crates/slopvac-plugins/src/extract.rs), [`sync/mod.rs`](../crates/slopvac-plugins/src/sync/mod.rs)

### Plugin store file operations through cap-std

- Departure: The plugin store in `slopvac-plugins` works on its blobs, refs, staged copies, download files and trees through `cap-std` handles on the locked root
- Standard: Filesystem primitives come from `slopvac-fs`
- Reason:
  - Reason: a copy made by path follows a link put in place of `blobs/.tmp` after the store checked it, out of the store, and a removal by path can then miss the copy.
  - `slopvac-fs` has no handle-relative create, reopen or delete.
  - The store resolves its root once when it takes the store lock.
  - It opens the lock file from that root handle.
  - Once the lock is held, it opens `blobs`, `refs`, `trees` and the staging area from the same handle. It refuses a link at each and checks that each opened directory is private to the user.
  - A root replaced while the sync waits for the lock, or after it took the lock, therefore cannot split the lock from the blobs, refs, trees or staging area.
  - The handles live in the `StoreLock` guard.
  - Every blob read, blob commit, blob removal, ref read and write, and copy of the holder goes through them, so a second sync that prepares the store cannot redirect them.
  - A download is moved into `blobs` by name.
  - Before the rename, the store therefore checks, without following a link, that the staging name still has the device and inode of the hashed file.
  - It refuses the commit when it does not.
  - Tree extraction creates its staging directory, directories and files from the `trees` handle, one directory at a time and without following a link.
  - The extraction sets the listed execute bits through the handle of the staged tree, the seal changes the modes of the snapshot through handles, and the install moves the snapshot into `trees` with a rename relative to both handles.
  - Each new file and directory gets its mode through a descriptor on it, never by name, so the umask does not change the tree.
  - A directory that the umask closed to reading gets its mode through the checked procfs entry of its handle on Linux, and is refused elsewhere.
  - A staging run is removed through its handle, and only while its name still leads to the directory that the run made.
  - The check of a stored tree and an eviction open the tree from the `trees` handle.
  - The second hash reads the published tree through the snapshot handle that the install moved into `trees`, not through a handle opened again from `trees`.
  - Publication fails when the name no longer leads to that tree, and the tree in its place is left untouched.
  - No tree operation under the lock resolves a store path again, so a `trees` directory swapped after the lock receives no tree.
  - The one exception is the Python environment build, which reads an installed tree by its store path after the check below.
  - After each install and before it reports, sync checks that the store path still names the locked `blobs`, `refs` and `trees`, by the device and inode of each directory.
  - It fails with `StoreMoved` when one differs.
  - The check covers the directories when it runs and does not look for each reported tree, so a success report says only that the store path named the locked directories at each check.
  - A staged git tree, and the archive tree that the check of `plugins add` stages, close their handles once hashed, and the staged trees of one lock share one handle on `trees/.staging`.
  - A sync that stages hundreds of git trees therefore stays within the descriptor limit.
  - A parked tree's directories are opened again by name only while they keep their device and inode.
  - Each copy is created under a random name that must not exist, closed once written, and reopened at install without following a link and without blocking, so a FIFO in its place is refused.
  - It is then hashed again.
  - Alternatives considered: add the primitives to `slopvac-fs` now, which widens a leaf crate for one user.
  - Or keep each copy open until install, rejected because a lock that names hundreds of plugins passes the default descriptor limit of 256 on macOS.
  - Residual risk: the git scratch directory is still created in `blobs/.tmp` by path.
  - Unlocked reads (status, trust and loads) still walk from the root path, and the Python environment build after an install reads the installed tree by its path, which it hashes again.
  - A swap of the staging name between its check and the rename is not caught.
  - A same-user writer can still change a copy between its check at install and the end of extraction (threat model R6).
  - Scope: `StoreLock`, `Store::lock`, `StagedArchive`, `Download`, `open_private`, `open_tree`, `inspect_locked`, `evict_tree`, `new_copy`, `stage_from`, `open_blob`, `commit_blob`, `evict_blob`, `recorded` and `record` in `sync/cache.rs`; `extract_targz_accepting`, `stage_targz`, `StagedExtraction`, `StagedTree`, `publish_snapshot`, `snapshot_copy`, `evict`, `evict_in` and `clean_staging` in `extract.rs`; and `extract/handle.rs`.
  - Revisit when `slopvac-fs` gains handle-relative create and delete.
- Source: [`sync/cache.rs`](../crates/slopvac-plugins/src/sync/cache.rs), [`extract/handle.rs`](../crates/slopvac-plugins/src/extract/handle.rs)

### Backup hashes with sha2 in slopvac-migrate

- Departure: `slopvac-migrate` hashes backups with `sha2` and raw 32-byte digests
- Standard: One digest type in `slopvac-plugins`
- Reason:
  - The plugins digest is an OCI string newtype.
  - Depending on `slopvac-plugins` would pull its registry and network stack into the migration.
  - `sha2` is already a workspace dependency.
  - Alternative one: depend on `slopvac-plugins` and parse its `sha256:` strings.
  - Alternative two: move the digest type to a leaf crate now, which is the work of `slopvac-8l4.2.32`.
  - Alternative three: use a different hash such as BLAKE3, which adds a dependency.
  - Residual risk: two digest forms exist until `slopvac-8l4.2.32`, and a fix to one does not reach the other.
  - The record format is versioned, so a later move needs no compatibility code.
  - Scope: `backup.rs`.
  - Revisit when `slopvac-8l4.2.32` picks the single digest home.
- Source: [`backup.rs`](../crates/slopvac-migrate/src/backup.rs)

### Release-key fallback for the slopvac namespace

- Departure: Release-key fallback for the `slopvac` namespace: `KeyPolicy::compiled()` verifies first-party plugins with the release key until the plugins key is compiled in
- Standard: The `slopvac` namespace verifies only against the compiled plugins key and fails closed without one ([plugins contract, section 10](contract/plugins.md), [threat model, section 5.2](contract/threat-model.md))
- Reason:
  - The plugins key needs the maintainer's key ceremony, and the change that compiles it in (`slopvac-8l4.9.64`) lands right after this one.
  - Failing closed here would duplicate that change.
  - No first-party plugin or index is signed yet, so the fallback verifies nothing in practice.
  - Residual risk: low.
  - A first-party artifact signed with the release key would verify, and revoking the plugins key would not stop it.
  - Revisit: when `slopvac-8l4.9.64` lands, which removes this row and the known-gap note.
  - Tracked by `slopvac-8l4.2.81`.
- Source: [`sign.rs`](../crates/slopvac-plugins/src/sign.rs), [maintainer setup](release/maintainer-setup.md)

### cargo-delta scoping of pull-request jobs

- Departure: Pull requests scope the Rust static checks, doctests, musl and macOS jobs with `cargo-delta` 0.5.0 and `-p` package lists. The Rust test shards take their own selection: a nextest `-E` filterset and the `-p` packages it can match
- Standard: Full-workspace Rust checks on every run
- Reason:
  - Pull requests check only the changed crates and their dependents: fmt and clippy on the modified crates, and check and doctests on the affected ones.
  - The test shards do not take the `cargo-delta` scope.
  - `rust_test_filter.py` narrows what they run with `rdeps()` terms.
  - Because `-E` filters execution and not the build, it also names the packages to build: the selected crates and every workspace crate that reaches them through any dependency kind in `cargo metadata`.
  - A shard of a narrowed pull request builds only those, from the cache that `main` saved.
  - Alternatives considered: a hand-written path-to-crate table (rejected: it drifts) and a `cargo metadata` script (the fallback if `cargo-delta` misbehaves).
  - Residual risk: `cargo-delta` is a young tool with one maintainer, and a `-p` run can differ from a workspace run through feature unification.
  - The macOS arm64 tests first run in the push run on main, after the change has merged, because the merge queue leaves that leg out.
  - Bounds: the release is pinned by sha256, and every path it cannot map is a trip wire in `.github/cargo-delta.toml`.
  - Any error or empty answer runs the whole workspace.
  - The merge queue builds and tests the whole workspace on every platform leg except macOS arm64.
  - A push to main builds the tests of the whole workspace on every leg and runs them only on macOS arm64.
  - Revisit when the tool changes maintainers, or when the queue catches a failure that a pull request run missed.
- Source: [`rust_scope.py`](../scripts/ci/rust_scope.py), [`cargo-delta.toml`](../.github/cargo-delta.toml), [`install_cargo_delta.sh`](../scripts/install_cargo_delta.sh)

### Narrowed Rust test shards on pull requests

- Departure: The Rust test shards of a pull request narrow only when every changed path is a crate's sources, and the skip set is the `rust` path class, unchanged
- Standard: The owner's rule that an unknown path runs everything
- Reason:
  - No inspection can bound which tests read another crate's files.
  - A test can build the path with `join`, `concat!` or a generated name, so a list of readers, or a scan that checks one, misses some.
  - The selection therefore narrows only for `crates/<crate>/src/**`, to `rdeps()` of those crates.
  - A crate's `Cargo.toml` runs every test: cargo unifies a dependency's features across the workspace build, so adding `preserve_order` to `serde_json` in `slopvac-schemas` reorders the JSON keys of `slopvac-plugins`, which `rdeps(=slopvac-schemas)` leaves out.
  - Any other path runs every test too, including docs, schemas, a crate's tests and fixtures, root files and unknown paths.
  - The decision to run the Rust tests at all stays with the `rust` class in `.github/ci-paths.yml`: a pull request it does not match runs none, as before.
  - The class gained `mise.toml`, `mise.lock` and any file added at the repository root, so the owner's rule applies once the Rust gate is open.
  - The plan and the shards both read the selection's one mode, and the plan fails when the mode disagrees with the class.
  - Alternatives considered: a reviewed list of cross-crate readers with a regex guard (rejected: a split path passes the guard), and skipping documentation the class does not match (rejected: `slopvac-agents` tests read `docs/contract/lint-report.md`).
  - Residual risk: a test that reads another crate's `src/` files by path is not selected when only that crate's sources change.
  - None did at the time of the change.
  - Revisit when such a reader appears, or when runner-minutes show that the narrowing saves too little to keep.
- Source: [`rust_test_filter.py`](../scripts/ci/rust_test_filter.py), [`ci-paths.yml`](../.github/ci-paths.yml), [`ci_plan.py`](../scripts/ci/ci_plan.py)

### Hand-rolled URL component split for redaction

- Departure: Hand-rolled RFC 3986 component split for URL redaction in the explain output, `redact_url_value` in `slopvac`
- Standard: Prefer a listed library: the `url` crate
- Reason:
  - The `url` crate is not in the lock, and it would pull in the IDNA tables.
  - The function reads only the scheme, the authority, the query and the fragment of a whole config value, and drops the user-info, the query and the fragment.
  - When the text between `//` and the first `/` holds an `@`, and the part before its last `@` holds a `?` or `#`, the value is ambiguous and prints as the bare `<scheme>://`.
  - Alternative: reuse `strip_url_userinfo`, which scans prose and does not know a query from a fragment.
  - Residual risk: no WHATWG normalisation, so a value that a browser reads differently from RFC 3986 may keep a part that should go.
  - Revisit when `url` enters the workspace, or when a URL embedded in a longer string must be redacted.
  - Scope: `redact_url_value` only.
- Source: [`redact.rs`](../crates/slopvac/src/redact.rs)

### Own date function for backup names in slopvac-migrate

- Departure: `slopvac-migrate` formats the UTC name of each backup directory with its own date function
- Standard: Use a vetted library, such as a date and time crate like `jiff`, over own code (skill `quality-code-policy`)
- Reason:
  - The name needs one fixed format, `YYYYMMDDTHHMMSSZ`, from the system clock in UTC.
  - No date and time crate is a workspace dependency, and a new one needs approval.
  - The function is about 25 lines on a published days-to-date algorithm.
  - Tests check it against values from `date -u`, with leap days and the year 2100 included.
  - A property test compares it with a separate calendar that counts year by year and month by month on random seconds up to the year 9999.
  - A clock before 1970 stops the run with an error.
  - Alternative one: add a crate such as `jiff` for one format call.
  - Alternative two: name the directory by the Unix time in seconds, which people cannot read.
  - Residual risk: a date defect gives a wrong name.
  - The name only has to sort and stay unique, and a taken name gets a numbered suffix, so a wrong name loses no backup.
  - Scope: `timestamp` in `backup.rs`.
  - Revisit when the workspace adopts a date and time crate.
- Source: [`backup.rs`](../crates/slopvac-migrate/src/backup.rs)

### HANG_GUARD timer in the OCI credential-helper tests

- Departure: `HANG_GUARD` (3600 s) as the helper timer in the OCI credential-helper tests whose outcome is an event
- Standard: Do not raise a timeout to win a race (skill `quality-testing`)
- Reason:
  - The guard cannot decide a result.
  - Each such test asserts its own event: a reply, an exit, or output reaching the cap.
  - A short timer made a loaded machine fail those tests without a fault in the code.
  - Alternative considered: a readiness seam in production `oci/auth.rs`, so the deadline starts after the helper signals readiness.
  - It adds a production path for the sake of tests, so it was not taken.
  - Residual risk: a real hang fails slowly, bounded by the nextest termination (60 s period, five periods) in the default and CI profiles.
  - Revisit when `oci/auth.rs` changes how it runs helpers.
  - Scope: the event tests in `tests/oci.rs`.
  - The deadline tests keep a short timer.
- Source: [`oci.rs`](../crates/slopvac-plugins/tests/it/oci.rs), [`nextest.toml`](../.config/nextest.toml)

### Own code at the start of plugin-name-ambiguous

- Departure: The text of `plugin-name-ambiguous` begins with its own code, `plugin-name-ambiguous at <file>:<line>:<column>: ...`
- Standard: Text output renders `error[<code>]: <message>`, so a message does not repeat its code
- Reason:
  - The step 2 tests pin this text, and the change that loads synced plugins may not edit an expected value to pass.
  - The code is also in `RegistryError::code()`, so a caller can read it without parsing the text.
  - Alternative: drop the prefix now and update the test that asserts it, which belongs with the CLI change that prints `error[<code>]`.
  - Residual risk: once the CLI prints the code, the user sees it twice.
  - Revisit when the CLI wires the plugin loader (step 4 of the plugin loader), which removes the prefix and updates the tests in the same change.
  - Scope: `RegistryError::Ambiguous`.
- Source: [`messages.rs`](../crates/slopvac-plugin-loader/src/messages.rs), [`registry.rs`](../crates/slopvac-plugin-loader/tests/it/registry.rs)

### Redacted failures in RunError::Failed and RunError::Store

- Departure: `slopvac-plugins` `RunError::Failed` and `RunError::Store` keep a failure of a library operation as redacted text (`Reported`, `Redacted`), not as the `SyncError`, `UpdateError`, `RevocationError` or `TrustError`
- Standard: "`map_err` keeps the source error"
- Reason:
  - These errors name absolute paths (the cache tree, the revocation cache file, the trust store file), and policies section 1.7 forbids paths outside the root in error chains.
  - The text keeps the sentence of each variant whose fields are typed and path free, and shows a typed path under the project root, or as `<external>/<file name>` outside it (the tampered cache tree and the update guard file).
  - A damaged revocation cache renders as its code alone.
  - A damaged trust store renders as a fixed phrase for the kind of damage, and as the withheld sentence when its text fails to parse, because the parser text can quote the file.
  - Any other variant, whose free text can name a path, renders as the same withheld sentence.
  - The `plugins update` refusal line prints the code of the retained cause.
  - The withheld sentence always carries the code of its failure: `cause::withheld` is the only renderer.
  - A refused program or environment reports the spawn path's `plugin-usage`, and an unusable trust key reports `trust-key-missing`, `trust-key-mismatch` or `trust-key-unusable`.
  - When `plugins trust` finds that the tree or the managed Python environment no longer matches, it reports `plugin-hash-mismatch`, as the spawn gate does.
  - Only a failure of the trust store itself reports `plugins-store-failed`.
  - Manifest, index and tag-list parse failures in the OCI client carry only a safe reason (not JSON, ends early, wrong shape), never the parser's text.
  - Malformed token JSON gets one fixed reason.
  - The `Reported` value carries the code of the failure, and it is a catalog of its own, so a lookup through `Catalog` (direct, generic or trait object) reports that code.
  - Alternative: keep the typed error as the source, rejected because the chain would print the path.
  - Alternative: scan the text for absolute paths, rejected because a scan misses what it does not match.
  - Residual risk: a caller loses the typed cause and the detail of a withheld variant, and a new path-bearing variant must be added to `cause.rs` or it renders as withheld, which is safe.
  - Scope: `cause.rs` and the `Failed` and `Store` variants.
  - Revisit when the library errors redact their own paths.
- Source: [`cause.rs`](../crates/slopvac-plugins/src/cause.rs), [policies, logging](contract/policies.md#17-logging-and-redaction)

### Config, front-matter and style schemas from wire types

- Departure: The config, front-matter and style schemas come from schema-only `slopvac-config::wire` types, and the readers validate with the `Shape` tree and, for a style preset, `Style::parse`
- Standard: The epic rule that every JSON slopvac reads comes from a typed model with a generated schema
- Reason:
  - Deserializing into the model would drop the file, line and column of each value (architecture record, decision 6) and the coded diagnostics.
  - Alternatives considered: serde-deserialize the model and drop `Shape`, which loses provenance and messages.
  - Put the types in `slopvac-schemas`, where the genre schema could not share `RuleLevel` and `CategorySettings`.
  - Build `Shape` from the schema, which cannot hold messages and scopes.
  - Residual risk: drift on a check that JSON Schema cannot state, or on a predicate that no property test reaches.
  - Bounds: shared constants, the name proptests, the corpus agreement test and its `SHAPE_ONLY` list.
  - Revisit when the layer stack can deserialize with spans, or when `Shape` is retired.
  - Scope: `slopvac.toml`, front matter and style presets only.
- Source: [`wire.rs`](../crates/slopvac-config/src/wire.rs), [`schema_agreement.rs`](../crates/slopvac-config/tests/it/schema_agreement.rs)

### Hand-written binary-extractor request types

- Departure: The binary-extractor request types in `slopvac-plugins` are written by hand: `BinaryDocument` and `BinaryExtractParams` (requests, serialize only). The reply types (`WireSegment`, `WireSpan`, `WireUnsupported`, `WireOutcome` and `WireRead`, deserialize only) now live in the core's `binary/wire.rs`
- Standard: The epic rule that every JSON slopvac reads or writes comes from a typed model with a generated schema
- Reason:
  - The schema comes from Rust: `slopvac-schemas` reads the schema-only twins `BinaryDocument` and `BinaryExtractParams` in `protocol/schema.rs`, so no generated Rust type exists to use.
  - The request types borrow the base64 text and the hook id, so building the parameters adds no second copy of that text.
  - The base64 `String` itself is already owned by the calling path, so the gain is one avoided copy, not a copy of the raw file.
  - The reply types only decode the shape.
  - Span bounds and caps belong to the shared validator of `slopvac-extract`, not to these types.
  - Alternatives considered: derive the request types from the schema twins, which would need owned fields (one extra copy of the base64 text and the hook id for each request) or borrowed fields with lifetimes that the schema derive must also carry.
  - What sharing would cost: that copy or those lifetimes, and schema attributes on types the request path serializes.
  - What it would buy: one definition for each request, so the request and the published def cannot drift, and no hand-written twin or conformance test to keep.
  - The row keeps the hand-written types until that buy outweighs the cost; generate Rust types from the published schema, which adds a code generator and a build step for two shapes.
  - Residual risk: a field changed on one side only, such as a request that does not match the published `BinaryExtractParams` def.
  - Bounds: `a_binary_request_satisfies_the_published_def_and_root` checks the request output against that def, and `a_first_party_reply_survives_the_wire_adapter` in `binary_extract.rs` runs the first-party extractors through the adapter.
  - Revisit when the schema twins can serve as the request types.
  - Scope: the types named here.
- Source: [`requests.rs`](../crates/slopvac-plugins/src/protocol/requests.rs), [`binary.rs`](../crates/slopvac-plugins/src/binary.rs), [`schema.rs`](../crates/slopvac-plugins/src/protocol/schema.rs)

### Terms and blocklist schemas from wire types

- Departure: The terms and blocklist schemas come from schema-only `slopvac-terms::wire` types, and the readers keep their own checks
- Standard: The epic rule that every JSON slopvac reads comes from a typed model with a generated schema
- Reason:
  - Deserializing into the wire types would drop the entry number and the coded reason of each error.
  - Alternatives considered: serde-deserialize the wire types and drop the reader checks, which loses the messages and the entry numbers; build the readers from the schema, which cannot hold messages.
  - Residual risk: drift on a check that JSON Schema cannot state, and two known gaps that the published schemas keep.
  - The reader refuses a `term` that is only white space, where the schema asks for one character.
  - A word or reason of only U+FEFF loads but fails the published `\S`, and one of only U+0085 fails the reader but passes the schema, because ECMA-262 and `char::is_whitespace` differ there.
  - Bounds: shared constants, the property tests, the corpus agreement test, and the explicit U+FEFF and U+0085 cases that record each side.
  - Revisit when the readers deserialize into the wire types, or when the patterns become portable.
  - Scope: the terms file and the blocklist only.
- Source: [`wire.rs`](../crates/slopvac-terms/src/wire.rs), [`schema_patterns.rs`](../crates/slopvac-terms/tests/schema_patterns.rs)

### serde_json raw_value as a dev-dependency only

- Departure: `serde_json` with the `raw_value` feature on the `slopvac` crate's dev-dependency only
- Standard: Declare every feature set once under `[workspace.dependencies]`, in [Workspace and manifests](#workspace-and-manifests)
- Reason:
  - One test, the TM-19 check in `review_provider.rs`, compares the JSON text of each request value as written.
  - The comparison needs `RawValue`.
  - On the workspace entry, the feature would reach every crate that uses `serde_json`.
  - Alternatives considered: the feature on the workspace entry, rejected because no other crate uses it.
  - A whole-object check only, rejected because it cannot see how a value is written.
  - Residual risk: Cargo unifies features, so a build of the `slopvac` tests turns the feature on for that build.
  - It adds no crate to the lock.
  - Revisit when a crate outside the tests needs `RawValue`.
- Source: [`crates/slopvac/Cargo.toml`](../crates/slopvac/Cargo.toml), [`review_provider.rs`](../crates/slopvac/tests/it/review_provider.rs)

### Genre schema from wire types

- Departure: The genre schema comes from schema-only `slopvac-context::wire` types, and `GenreSpec` keeps its hand checks
- Standard: The epic rule that every JSON slopvac reads comes from a typed model with a generated schema
- Reason:
  - `GenreSpec::validate` reports the genre and the failed check, and deserializing into the wire types would drop both.
  - Alternatives considered: derive `JsonSchema` on `GenreSpec` and its parts, which puts the keyed maps, the per-kind signal conditions and the config definitions on the public domain types.
  - Build the reader from the schema, which cannot hold messages.
  - Copy the four config definitions into the wire types, which would hold one rule in two crates.
  - Residual risk: drift on a check that JSON Schema cannot state.
  - Bounds: shared constants and checks, the signal-rule table, the property tests, the corpus agreement test and the extra documents in it.
  - Revisit when the readers deserialize into the wire types.
  - Scope: the genre file only.
- Source: [`wire.rs`](../crates/slopvac-context/src/wire.rs), [`patterns.rs`](../crates/slopvac-context/src/schema/patterns.rs)

### Plugin index and lockfile schemas from plugin_files types

- Departure: The plugin index and lockfile schemas come from schema-only types in `slopvac-schemas::plugin_files`, and the readers in `slopvac-plugins` keep their own parsers
- Standard: The epic rule that every JSON slopvac reads comes from a typed model with a generated schema
- Reason:
  - The index reader streams serde visitors into `IndexEntry` values, so it builds no tree, caps entries as it reads and reports each error at a JSON Pointer.
  - The lock reader walks a TOML table and reports each error at a pointer too.
  - Deserializing into schema-derived types would drop those pointers, the streaming caps and the checks that the validated `Index` and `Lockfile` types make.
  - Alternatives considered: derive `JsonSchema` on `Index` and `Lockfile`, which would describe validated domain types and not the documents.
  - Deserialize into the schema-only types and drop the parsers, which loses the pointers and the caps.
  - Build the parsers from the schema, which cannot hold messages.
  - The types live in `slopvac-schemas` and not in `slopvac-plugins`, so the generator keeps the character classes it takes from `slopvac-sanitize` and the plugin host gains no schema code.
  - Residual risk: drift on a check that JSON Schema cannot state.
  - The corpus records such checks for the index in `reader-only/` (sort order and the namespace and id pair) and `schema-only/` (U+FEFF and U+001C in `source`, which the reader accepts and the schema refuses).
  - A second risk is drift on a bound that the schema states in characters and the reader in bytes (the lock `source` cap of 4096).
  - Bounds: the `valid/` and `invalid/` corpus under `schemas/v3/conformance/plugin-index` and `plugins-lock`, run through the readers and through the committed schemas.
  - The `unsafe_source.rs` test holds the lock reader and the `source` pattern to the same unsafe set.
  - The pattern vector tests are the third bound.
  - Revisit when the readers can deserialize with pointers and caps, or when the corpus finds a drift it cannot bound.
  - Scope: the plugin index and the lockfile only.
- Source: [`plugin_files.rs`](../crates/slopvac-schemas/src/plugin_files.rs), [`index.rs`](../crates/slopvac-plugins/tests/it/index.rs), [`lock_conformance.rs`](../crates/slopvac-plugins/tests/it/lock_conformance.rs), [`unsafe_source.rs`](../crates/slopvac-schemas/tests/unsafe_source.rs)

### Wilson interval alone as the accuracy-ratchet noise bound

- Departure: Wilson interval alone as the noise bound in the Rust accuracy ratchet (`crates/slopvac-engine/tests/accuracy`)
- Standard: Port `evals/gate.py`, whose noise bound is the wider of the Wilson and document-cluster bootstrap intervals
- Reason:
  - The bootstrap needs a seeded random-number generator and the workspace has no RNG crate.
  - Alternatives considered: add `rand` or `fastrand` (a new dependency for one test), and run `gate.py` from the test (needs Python, uv and Vale, which the `evals` job lacks).
  - Residual risk: on rules measured on few documents the Wilson interval is narrower than the wider of the two, so noise can fail a rule.
  - Cases under 10 are never gated, which limits it.
  - Revisit when an RNG crate enters the workspace.
  - Scope: the `accuracy::` tests only.
- Source: [`stats.rs`](../crates/slopvac-engine/tests/it/accuracy/stats.rs), [`evals/gate.py`](../evals/gate.py)

### Release-candidate report tests call the library

- Departure: The tests of the release-candidate path of `report --gh --unattended` call the library with `Channel::Candidate`, not the built binary
- Standard: Test the CLI with snapbox against the built binary (Testing section)
- Reason:
  - The channel comes from `env!("CARGO_PKG_VERSION")`, fixed when the binary is compiled (`run.rs`), and every test build has the workspace version `0.0.0`, which is stable.
  - A binary test can reach only the stable refusal.
  - Alternative considered: a test build with a prerelease version, which needs a seam in production code such as a build-time or environment override.
  - The channel rule allows no override, because one would let any environment file unattended on a stable build, so the seam was not taken.
  - The stable refusal, an attended filing and the `--include-text` conflict still run through the binary.
  - Residual risk: the wiring from the binary's version to `Channel::of` is tested only on the stable side.
  - Revisit when a test build can set a prerelease version without a production seam, or when the version source changes.
  - Scope: the rc-path tests in `report_unattended.rs`.
- Source: [`unattended.rs`](../crates/slopvac/src/report/unattended.rs), [`run.rs`](../crates/slopvac/src/run.rs)

### Test-time cc for the TM-94 stand-in

- Departure: Test-time `cc` for the TM-94 program-name stand-in
- Standard: The Rust tests need only the pinned tools ([CONTRIBUTING, Development setup](../CONTRIBUTING.md#development-setup))
- Reason:
  - The stand-in must be a native program.
  - The kernel starts a script under the script's own path.
  - A native stand-in from cargo needs a bin in a shipped crate.
  - `CARGO_BIN_EXE_<name>` reaches only the bins of the package under test.
  - Artifact dependencies are unstable.
  - Alternatives considered: (1) a `[[bin]] slopvac-gh-stand-in` in `crates/slopvac` behind `required-features` with a dist `binaries` guard.
  - It was rejected because it puts a test program in the shipped package.
  - Two release settings would have to keep it out.
  - (2) A `harness = false` test target found by a glob over `target/*/deps`.
  - It was rejected because its hashed name is fragile.
  - Nextest would also run it as a test.
  - (3) Running the test binary again as the stand-in.
  - It was rejected because libtest reads the `gh` arguments as its own.
  - Residual risk: every runner of these tests on Linux and macOS needs `cc` on `PATH`.
  - Without `cc` each test fails with a message that names `cc`, as the loader-hook test in `limits.rs` does.
  - Scope: `Layout::trusted_link` in `gh_layout/mod.rs`.
  - Revisit when Cargo artifact dependencies become stable.
- Source: [`gh_layout/mod.rs`](../crates/slopvac/tests/it/gh_layout/mod.rs), [`report_issue.rs`](../crates/slopvac/tests/it/report_issue.rs), [`report_unattended.rs`](../crates/slopvac/tests/it/report_unattended.rs), [`limits.rs`](../crates/slopvac-plugins/tests/it/limits.rs)

### EngineLinter in the LSP fuzz targets

- Departure: The `lsp_wire` and `lsp_session` targets lint with `EngineLinter` over the embedded core rules, not the project linter that `slopvac lsp` builds
- Standard: Fuzz the path that ships: the binary builds its linter from the project config and plugins (`crates/slopvac/src/lsp_project.rs`)
- Reason:
  - The project linter discovers config, plugins and a cache from the host, so a fuzz input could make a worker read host files and each input would depend on the machine.
  - `Server::new` takes any `Linter`, and `EngineLinter` is the shipped one, so the protocol layer and the real rules are the code under test.
  - Alternatives considered: (1) build the project linter from a scratch directory, rejected because it still reads `HOME` and XDG paths and needs a seam.
  - (2) A stub linter, rejected because the lint worker thread would then run no real rules.
  - Residual risk: config reload and plugin loading in the server are not fuzzed here, and the pipe check of the shipped binary covers its start-up only.
  - Revisit when a project-linter constructor takes explicit paths and no environment.
  - Scope: `core_linter` in `fuzz/src/lsp.rs`.
- Source: [`lsp.rs`](../fuzz/src/lsp.rs), [`lsp_project.rs`](../crates/slopvac/src/lsp_project.rs)

### [lib] test = true in fuzz/Cargo.toml

- Departure: `[lib] test = true` in `fuzz/Cargo.toml`
- Standard: The fuzz README, "Add a target": every entry sets `test = false`, `doc = false` and `bench = false`
- Reason:
  - The harness crate holds the oracle (`src/lsp.rs`, `src/lsp_wire.rs`, `src/lsp_script.rs`), and the oracle needs unit tests that feed it transcripts it must refuse.
  - Targets stay `test = false`.
  - Alternatives considered: a second crate for the oracle, rejected as one more manifest, lock file and deny run for code that only fuzz targets use.
  - Residual risk: a test failure shows in `cargo test --manifest-path fuzz/Cargo.toml --lib` only, because the crate is outside the workspace.
  - Revisit when the fuzz crate joins a workspace.
  - Scope: the `[lib]` table.
- Source: [`fuzz/Cargo.toml`](../fuzz/Cargo.toml), [fuzz README](../fuzz/README.md)

### New fuzz lockfile entries for lsp-server and lsp-types

- Departure: `fuzz/Cargo.lock` gains `lsp-server`, `lsp-types` and their dependencies `fluent-uri`, `bitflags` and `serde_repr`, and the path dependency `slopvac-lsp`
- Standard: [Dependencies and crate layout](#dependencies-and-crate-layout): a new dependency needs a reason, and `cargo deny` checks the lock
- Reason:
  - The oracle names `Connection::memory`, `Message` and the LSP parameter types, and the harness must read the client messages without the code under test.
  - The versions match the ones that `slopvac-lsp` takes.
  - Alternatives considered: hand-written JSON for each message, rejected because a typo in the oracle then looks like a server bug.
  - Residual risk: the fuzz lock can drift from the workspace lock, which `cargo deny --manifest-path fuzz/Cargo.toml --locked` checks for licences, bans and sources.
  - Revisit when the fuzz crate shares the workspace lock.
  - Scope: dev tooling only; nothing ships.
- Source: [`fuzz/Cargo.toml`](../fuzz/Cargo.toml), [`fuzz/Cargo.lock`](../fuzz/Cargo.lock)

### Line-ending attributes for fuzz/seeds/lsp_wire

- Departure: `.gitattributes` marks `fuzz/seeds/lsp_wire/*` as `-text whitespace=cr-at-eol`
- Standard: The repository normalises text files, and `git diff --check` rejects trailing carriage returns
- Reason:
  - The seeds are raw wire bytes, and the header lines end in CRLF, which is the framing under test.
  - Normalisation would turn them into LF and the seeds would no longer reach the frame reader as written.
  - Alternatives considered: build the bytes in code, rejected because the seed files are the corpus that `cmin` and the pipe check start from.
  - Residual risk: a tool that rewrites line ends corrupts a seed, and the seed test `every_seed_decodes_and_is_served` fails.
  - Revisit when the corpus moves out of the repository.
  - Scope: that one directory, as for the wire goldens above.
- Source: [`.gitattributes`](../.gitattributes), [`fuzz/seeds/lsp_wire`](../fuzz/seeds/lsp_wire)

### bwrap run in lsp_pipe_check.py

- Departure: `scripts/ci/lsp_pipe_check.py` runs the shipped binary under `bwrap` with the host mounted read-only, and `--sandbox none` runs it with no sandbox
- Standard: [Policies, data written to disk](contract/policies.md#18-data-written-to-disk) and the campaign sandbox in [0003, `cli_args`](design/0003-release-validation.md): a fuzz input reaches no host file
- Reason:
  - The corpus bytes must reach the binary unchanged, so the script cannot rewrite document URIs, and the binary canonicalises document paths and reads host config.
  - `--ro-bind / /` keeps the dynamic loader and system libraries; `/tmp` and the real home directory are empty tmpfs, the case directory is the one writable path, and the network and pid space are private.
  - Alternatives considered: rewrite URIs in the frames (rejected, it changes the input under test); no sandbox (rejected, a finding could read a secret).
  - Residual risk: the host stays readable outside the home directory and `/tmp`, so a world-readable file such as `/etc/passwd` can be read, and `none` has no containment.
  - If `bwrap` cannot build a sandbox the script exits 2 and never falls back.
  - Revisit when the campaign sandbox changes.
  - Scope: the script and its tests.
- Source: [`lsp_pipe_check.py`](../scripts/ci/lsp_pipe_check.py), [`test_lsp_pipe_check.py`](../tests/test_lsp_pipe_check.py)

### --ok-exit-codes in lsp_pipe_check.py

- Departure: `--ok-exit-codes` in `scripts/ci/lsp_pipe_check.py`
- Standard: [0003, Boundaries](design/0003-release-validation.md): the binary exits 0, 1 or 2
- Reason:
  - The default is the contract (0, 1 and 2, with a signal always a failure), so the option exists only to narrow it when a round wants to see which inputs exit 2, or to widen it for a stub.
  - Alternatives considered: no option, rejected because the earlier contract text said 0 or 1 and the script had to follow a ruling without a code change.
  - Residual risk: a caller can widen the list and hide a real exit-code bug.
  - A signal and a panic marker still fail, and the option refuses 126 and up, so no override accepts a signal status or a failed launch.
  - Revisit when 0003 stops changing.
  - Scope: the script.
- Source: [`lsp_pipe_check.py`](../scripts/ci/lsp_pipe_check.py), [policies, error codes](contract/policies.md#35-error-codes)

### unsafe GlobalAlloc for LargestAlloc in the fuzz crate

- Departure: `unsafe impl GlobalAlloc` for `LargestAlloc` in the fuzz crate
- Standard: `unsafe` is forbidden ([Panics and lints](#panics-and-lints))
- Reason:
  - The `lsp_wire` target must measure the largest single allocation of a read, independent of how the reader is written, and only a global allocator sees that.
  - The impl forwards each call to `std::alloc::System` and adds a write to two const thread-locals, with a `SAFETY` comment on each block.
  - Alternatives considered: a counting reader proxy (rejected, it catches only a full-buffer read) and `-malloc_limit_mb=2048`, which fires 32 times above the cap.
  - Residual risk: a mistake in the forwarding would corrupt the heap of the fuzz process only.
  - The fuzz crate is outside the workspace, so `unsafe_code = "forbid"` does not reach it, and nothing ships from it.
  - Revisit when a safe allocation hook exists in the standard library.
  - Scope: `LargestAlloc` in `fuzz/src/lsp_wire.rs`.
- Source: [`lsp_wire.rs`](../fuzz/src/lsp_wire.rs), [`lsp_wire` target](../fuzz/fuzz_targets/lsp_wire.rs)

### Hand-rolled LSP framing in slopvac-lsp

- Departure: Hand-rolled LSP framing in `slopvac-lsp` (`frame.rs`, `transport.rs`) instead of the reader of `lsp-server` 0.10
- Standard: Use a vetted library over own code (skill `quality-code-policy`)
- Reason:
  - `lsp-server` reads each header with an unbounded `read_line`.
  - It sizes the body buffer with `resize` to the claimed `Content-Length` before it reads a body byte, so a 28-byte frame can allocate gigabytes or panic.
  - Alternatives: patch or vendor `lsp-server`, or wait for upstream; a vendored copy keeps the reader's other code to maintain, and no upstream fix is scheduled.
  - Residual risk: the framer must keep the wire behaviour of real clients, so tests send `Content-Length` and `Content-Type` headers.
  - The 64 MiB cap bounds the wire buffer.
  - A separate structural limit of 1,048,576 counted separators and container openings outside strings bounds the values the decode builds, so the decode is not bounded in bytes.
  - The binary tests in `lsp_framing.rs` drive `std::process` directly.
  - `assert_cmd` and snapbox both join the stdin writer before they wait (`snapbox` 1.2.2 `cmd.rs:409`), so a child that stops reading holds the test past its deadline.
  - Revisit when `lsp-server` ships a bounded reader.
  - Scope: `frame.rs` and `transport.rs`; message types and the server loop still come from `lsp-server`.
- Source: [`frame.rs`](../crates/slopvac-lsp/src/frame.rs), [`transport.rs`](../crates/slopvac-lsp/src/transport.rs)

### panic = unwind with catch_unwind around third-party calls

- Departure: `panic = "unwind"` in `[profile.release]`, and `std::panic::catch_unwind` around each call into a third-party parser, mapped to a `ParseError`. The guarded calls are:
  - in `slopvac-parse`: `markdown::to_mdast`, the `pulldown-cmark` event loop, and the `html5gum` and `html5ever` tree build;
  - in `frontmatter-spans`: the front-matter parse (`toml_edit`, `saphyr`);
  - in `slopvac-config`: the TOML parse (`toml_edit`, in `tree::parse_toml`), which `slopvac.toml` and the files it extends go through.
- Standard: "Keep panics out of library code" ([Errors](#errors))
- Reason:
  - `markdown` 1.0.0 `to_mdast` panics on small MDX inputs. The vendored copy fixes `to_mdast.rs:193` and `to_mdast.rs:1277`, and other `unreachable!` sites stay reachable, such as `to_mdast.rs:1252`.
  - `toml_edit` 0.25.19 to 0.25.21 panic on small front-matter and `slopvac.toml` inputs when they are built with `toml_parser` 1.1.7. The shipped lock holds `toml_edit` 0.25.22, which returns an error.
  - Other parsers can panic too, such as `pulldown-cmark` 0.13.6 (issue 1200).
  - Under `abort`, one such file stops the whole run with signal 6 (exit 134) and no report, and in the language server it stops the process.
  - A contained panic turns the file into a `lint-failed` notice, and the run exits 2.
  - `slopvac-parse` maps it to `ParseError::Parser` (`parse-parser-failed`, "the parser failed on this input") for MDX, Markdown and HTML, and `frontmatter-spans` and `slopvac-config` map it to their `ParseError` with the same fixed message and no span, which `slopvac-config` reports as `config-parse` with exit 2.
  - The panic text is dropped, because it can hold input text or a path.
  - Alternatives considered: keep `abort` and patch `markdown` for each panic that fuzzing finds, or parse each file in a child process, which costs a spawn for each file.
  - Limits: the catch covers only the entry points of `slopvac-parse`, `FrontMatter::parse_block_with` and `slopvac_config::tree::parse_toml`; the YAML parse (`saphyr`) in `slopvac-config` stays outside it.
  - A contained TOML parse failure has no span and is told from malformed TOML by type (`ParseError::parser_failure`).
  - It is reported as `config-parse` with exit 2 and names the file with no line or column.
  - The diagnostic is `located: false`, and the CLI and the agents and doctor reports print no position.
  - The language server shows it on the file with a zero-width range at line 0, character 0, the file start, because the protocol requires a range.
  - A contained failure while discovery probes `pyproject.toml` for a legacy `[tool.slopvac]` table is reported as `config-parse`; malformed `pyproject.toml` is still ignored (`reject_legacy` in `crates/slopvac-config/src/discover.rs`).
  - The TOML parse of a user file in migration (`nesting::check` and `provenance::key_lines` in `crates/slopvac-migrate`, through `slopvac_config::contained`) and in `plugins add` (`add.rs`) is contained the same way.
  - A contained failure there quotes nothing.
  - In migration it carries the registry's `migrate-parser-failed` text.
  - A config gets `Error::Parse` with no line.
  - A TOML blocklist drops its `entries` at line 1, the file start, because a dropped setting always has a line.
  - In `plugins add` it is `AppendError::NotToml`, which the command reports as it reports malformed TOML, a config write failure with invalid data.
  - Other TOML parses of user files outside these entry points stay outside the containment, and an uncontained panic in one of them that reaches the CLI main thread exits 101.
  - Among them are the lockfile in `crates/slopvac-plugins/src/lock/parse.rs` and manifests in `manifest_head.rs`.
  - The rules, the engine and the plugin host stay outside it, and an uncontained panic there exits 101 on the main thread.
  - In the language server, a panic on the lint worker is joined and reported as `lsp-worker-panicked` with exit 2 (`crates/slopvac-lsp/src/server.rs`, [policies](contract/policies.md#35-error-codes)).
  - A contained front-matter panic is not malformed front matter.
  - `ParseError::is_parser_failure` is true for it, and the engine reports it as `ParseError::Parser` (the file is incomplete, `lint-failed`, exit 2, and `--fix` leaves every file as it was).
  - The config read of the `slopvac:` block reports a `config-parse` diagnostic for a candidate block (one that holds the word `slopvac` or a backslash) even when it has no `slopvac` key, because the block cannot be read.
  - The engine also parses a block that the config reader recognises and `detect` does not (a fence with trailing Unicode whitespace).
  - It does so for every kind the config reader reads front matter from: Markdown, MDX, reStructuredText, diagram and code-comment files, but not HTML.
  - The run is incomplete for each of those kinds, and `--fix` leaves every file as it was.
  - Malformed front matter keeps its handling: the body is linted without the front matter.
  - No library crate installs a panic hook, so the aborting hook of the fuzz harness still reports each parser panic that is not on the allow-list of the fuzz-crates row below.
  - Each of the four crates (`slopvac-parse`, `frontmatter-spans`, `slopvac-config` and `slopvac-plugins`) keeps a thread-local depth and exposes `panic_is_contained()`.
  - The binary always installs a hook that prints nothing while it is true and otherwise calls the hook that was installed before (the GitHub Actions escaping hook).
  - Residual risk: the release binary grows by 12.5 % (3.1 MB on Linux x86_64, 24.9 MB to 28.0 MB), which leaves less room under the size budget, and peak RSS grows by 1.0 to 1.5 MiB in each scenario that reads a document.
  - A panic in a callback that `slopvac-parse` passes to the parser unwinds through the parser and is caught too.
  - Revisit when `markdown` ships a release without these panics.
  - Scope: the release profile, the parser calls in `slopvac-parse`, the front-matter parse and the TOML parse in `slopvac-config`.
- Source: [`mdx.rs`](../crates/slopvac-parse/src/mdx.rs), [`contain.rs`](../crates/slopvac-parse/src/contain.rs), [`contain.rs` of `slopvac-config`](../crates/slopvac-config/src/contain.rs), [`main.rs`](../crates/slopvac/src/main.rs), [policies, error codes](contract/policies.md#35-error-codes)

### Silent panic hook in the fuzz crate

- Departure: A panic hook in the fuzz crate that stays silent for known third-party panic locations while the panic is contained. The location is any line of `vendor/markdown/src/to_mdast.rs`
- Standard: "Keep panics out of library code" ([Errors](#errors)), and the no-hook rule of the parser-containment row above: the fuzz harness is meant to see every panic
- Reason:
  - The parser-containment row catches these panics, but libFuzzer's hook aborts before any unwinding, so each target stopped at the first known panic and could not fuzz past it.
  - Dispatch 49296411428 failed at once on `to_mdast.rs:1277` and `document.rs:198`, and dispatch 49997175041 on `character_reference.rs:196`.
  - The vendored copy fixes `character_reference.rs:196` with markdown-rs#265, and `toml_edit` 0.25.22 fixes `document.rs:198` and `201`, so their entries are gone, with the copy of the filter in `crates/frontmatter-spans/fuzz`.
  - `known_panics::install` chains over the hook that libFuzzer installed.
  - It returns silently only when both conditions hold.
  - First, the panic `Location` ends, by whole path components, in `vendor/markdown` plus the source path of the list.
  - Second, `slopvac_parse::panic_is_contained()`, `frontmatter_spans::panic_is_contained()` or `slopvac_config::panic_is_contained()` is true.
  - Every other panic calls the previous hook, which aborts.
  - Alternatives considered: remove the seeds and accept the early stop (rejected, it blinds the target to every other bug), and `catch_unwind` in the harness (rejected, libFuzzer's hook has already aborted).
  - The `markdown` entry is file-level because fuzzing found five sites in three round dispatches (lines 193, 1277, 160, 1819 and 1817). The vendored copy fixes those five, and others stay reachable (line 1252, an MDX JSX tag left open in ATX heading text, and line 160 after a link in setext heading text).
  - The file holds about 40 `unreachable!` and `debug_assert!` sites, and each one is contained and reported as `lint-failed` with exit 2.
  - Residual risk: new contained `to_mdast.rs` sites are no longer visible to fuzzing.
  - The risk holds only while the panic is contained, where the library reports a parse error instead.
  - Panics outside `contain`, in other `markdown` files (such as `tokenizer.rs`, `construct/*.rs` and `util/character_reference.rs`) and in other versions still abort.
  - Line 160 is a `debug_assert_eq!`, active only with debug assertions, as in fuzz builds and tests.
  - A build of `markdown` from crates.io instead of `vendor/markdown` changes the directory name, so the entry stops matching and the panic aborts again.
  - Revisit the entry when `markdown` leaves the vendored copy, and when `slopvac-8l4.23.75` (upstream fixes) lands.
  - Scope: the fuzz crate only, `fuzz/src/known_panics.rs`; no library crate installs a hook.
- Source: [`known_panics.rs`](../fuzz/src/known_panics.rs)

### File-wide clippy allow in test code

- Departure: A file-wide `#![allow(clippy::unwrap_used, clippy::expect_used, clippy::panic, reason = "test code: a panic is a failed test")]` that already exists in an integration-test binary under `crates/*/tests/`, for example `crates/slopvac-context/tests/it/qualified_genres.rs` and `crates/slopvac-plugin-loader/tests/it/synced.rs`
- Standard: "Use a module-level `#![allow(...)]` only in test-support modules" ([Panics and lints](#panics-and-lints)), and test exemptions through `clippy.toml` with a scoped `#[expect]` on helpers
- Reason:
  - `clippy.toml` sets `allow-unwrap-in-tests`, `allow-expect-in-tests` and `allow-panic-in-tests`, but clippy applies them only under `#[test]` or under a `#[cfg(test)]` ancestor, a helper function included.
  - An integration-test file has no `#[cfg(test)]` item unless it adds one, and its helpers (builders, fixtures, registries) call `unwrap()` outside any `#[test]`.
  - Removing the allow from `qualified_genres.rs` raises three `unwrap_used` errors, in the helpers `spec`, `registry` and `bare_core` (lines 7, 20 and 42).
  - Alternatives considered: a scoped `#[expect]` on each helper in the existing files, rejected as a bulk migration across the existing test binaries with no safety gain.
  - Moving every helper into a `#[cfg(test)]` module, rejected as the same churn.
  - New files get no such allowance: a scoped `#[expect]` flags a suppression that is no longer needed, so they use it.
  - Rule: only file-wide allows that exist at this head are covered.
  - The allow names only the lints the binary needs and carries a `reason`.
  - It appears in a test binary only, never in a library or binary source file, and is never marked temporary.
  - Residual risk: a new helper can call `unwrap()` without a finding, and the allow hides an `unwrap` that belongs in production code if the file is later moved to `src/`.
  - Revisit if clippy gains an exemption for a whole integration-test crate, or when a scheduled migration to scoped `#[expect]` is taken up.
- Source: [`clippy.toml`](../clippy.toml), [`qualified_genres.rs`](../crates/slopvac-context/tests/it/qualified_genres.rs), [`synced.rs`](../crates/slopvac-plugin-loader/tests/it/synced.rs), bead `slopvac-8l4.9.83`

### Refused plugins update line tested through the library

- Departure: The refused `plugins update` line in `crates/slopvac-plugins/tests/it/update.rs` is tested through the library runner (`slopvac_plugins::run`), not the built binary
- Standard: Test the CLI with snapbox against the built binary ([Testing](#testing))
- Reason:
  - No test target of the built binary serves a registry to `plugins update`: the tests that pin the refusal line need the OCI test server and a signed release from the test support of `slopvac-plugins`.
  - The runner renders the line through the message registry and returns the exit status, so the tests pin the code, the text and the status.
  - Alternatives considered: a new binary test target that serves a registry, rejected because it is a larger change than this fix needs.
  - Residual risk: the stream and exit wiring of the binary for this line is untested here.
  - Revisit when a test target of the built binary serves a registry to `plugins update`.
- Source: [`update.rs`](../crates/slopvac-plugins/tests/it/update.rs), PR #1432

### Windows child environment in plugin_command

- Departure: A `cfg(not(unix))` branch in `plugin_command` (`crates/slopvac-plugins/src/host.rs`) builds the Windows child environment, and a `cfg(windows)` unit test checks it
- Standard: Write no native Windows code in 3.0 ([Configuration and paths](#configuration-and-paths))
- Reason:
  - The plugin launch already had a non-Unix branch that cleared the environment.
  - The owner approved, on 2026-12-23, its narrowest form that keeps a child startable after the clear: `SystemRoot`, copied from the host, and `PATH` set to its `System32` directory. Without `SystemRoot` a Windows child cannot load its system libraries.
  - On Windows only, `is_host_set_env_name` also makes `plugins trust` refuse a grant of `SystemRoot`.
  - No CI lane builds or tests Windows, so nothing runs the branch or its test.
  - Target: removal with the other Windows code after `slopvac-8l4.21.5`.
- Source: [`host.rs`](../crates/slopvac-plugins/src/host.rs), [`trust.rs`](../crates/slopvac-plugins/src/trust.rs)

### Inline plugin-index package description

- Departure: The `org.opencontainers.image.description` text of the plugin index is inline in the "Push the index under its version" step of `.github/workflows/plugin-release.yml`
- Standard: Every user-facing message comes from one message registry ([Logging and output](#logging-and-output))
- Reason:
  - The job that pushes the index runs no slopvac binary, so it cannot render a registry message.
  - The text appears only on the GHCR package page of the first-party index, and no slopvac command prints it.
  - Alternatives considered: build the slopvac binary in that job to render the text, rejected because it adds a toolchain build to the publishing job for one fixed sentence.
  - Passing the rendered text from an earlier job, rejected because it needs a new job output and a new command path that prints the message for this workflow alone.
  - Residual risk: the text can drift from the `plugins add` command without a registry test noticing. `tests/test_plugin_index.py` pins the exact value, but not that the command still exists.
  - Revisit when the index push job runs a slopvac binary, or when a slopvac command prints this description.
- Source: [`plugin-release.yml`](../.github/workflows/plugin-release.yml), [`test_plugin_index.py`](../tests/test_plugin_index.py)

## How to request a departure

1. Open the pull request that needs the departure. State the rule and the files it affects.
2. In the pull request description, record the reason, the alternatives you considered, the residual risk and a revisit trigger (an event or date at which to reassess).
3. Add a row to [Approved departures](#approved-departures) in the same pull request, with the same four items and a source.
4. A reviewer rejects a departure that is not recorded in both places.

## Review checklist

- [ ] Library errors use a `thiserror` enum per module and a `Result` alias (target).
- [ ] The binary reports errors through `CliError`, with a code from the registry (target).
- [ ] No code is reused or changes meaning, and a retired code stays in the docs marked retired.
- [ ] Exit codes are only 0, 1 and 2.
- [ ] Every user-facing message comes from the message registry, except the exemptions listed under Logging and output, and the registry follows the Fluent-compatible rules (target).
- [ ] No library code prints. Events go through `tracing`.
- [ ] Logging is off unless `SLOPVAC_LOG` is set, and no log file exists.
- [ ] The language server writes only protocol frames to stdout.
- [ ] No log, panic or error text carries document text, secrets or absolute paths outside the root.
- [ ] Output escaping goes through `slopvac-sanitize` (target).
- [ ] JSON output comes from a typed model, with a generated schema for slopvac's own formats. No `json!` appears outside tests, benches and examples, and no output code fills a `Map` key by key.
- [ ] No `unwrap()` in library code. Each `expect` guards a local invariant and has `#[expect(..., reason)]` (target).
- [ ] Every `#[allow]` and `#[expect]` has a `reason`, and the workspace clippy lint set is in place (target).
- [ ] No `unsafe` outside `src/ffi.rs` in `slopvac-pcre2` and `slopvac-plugin-node`, and `src/acl/ffi.rs` in `slopvac-fs`.
- [ ] A module-level `#![allow(...)]` appears only in shared test-support modules and has a `reason` (target).
- [ ] No `#[must_use]` result is discarded with `.ok()`, `map_err` keeps the source error, and narrowing conversions use `try_from` (target).
- [ ] Dependencies are declared in `[workspace.dependencies]` (target).
- [ ] The crate sets `lints.workspace = true` (except `slopvac-pcre2` and `slopvac-plugin-node`) and inherits package fields from `[workspace.package]`.
- [ ] The change keeps the toolchain pin and the `rust-version` floor.
- [ ] Each dependency pin has a comment that gives the reason.
- [ ] `lib.rs` is a thin facade with private modules, `pub(crate)` by default and no glob re-exports (target).
- [ ] New public contract types are `#[non_exhaustive]` with constructors (target).
- [ ] Every public item has docs, and `lib.rs` opens with a one-sentence purpose.
- [ ] Dependencies point downward. The CLI wires libraries. No async runtime.
- [ ] The CLI uses the clap builder API only (target).
- [ ] A new crate has one theme, a theme name and a one-sentence purpose. A shared crate has at least two dependants and no domain types.
- [ ] A new crate has a `release-please-config.json` entry (`task sync-release-please`).
- [ ] Filesystem, path, redaction and directory helpers come from `slopvac-fs` (target).
- [ ] Regex escaping, line and column, and digests use their single home (target).
- [ ] Config values keep their file, line and column.
- [ ] No prompt, no new native Windows code, no write outside the allowed directories.
- [ ] User-facing text has no bead IDs, PR numbers or development history.
- [ ] Each test checks one behavior through the public interface and does not mirror the code.
- [ ] Cases that differ only in data are parametrized.
- [ ] Doubles stand in only at boundaries the project owns.
- [ ] Property tests have committed regressions, and snapshots were reviewed by hand.
- [ ] No assertion or expected value was weakened to pass.
- [ ] No `#[ignore]` without a CI job that runs it (target).
- [ ] The Rust checks listed under Supply chain and documentation all pass.
- [ ] `cargo deny`, `cargo shear`, `cargo sort` and `typos` pass.
- [ ] Documentation passes the prose gate and its claims match the code.
- [ ] Every departure is recorded in the pull request and in this file.
