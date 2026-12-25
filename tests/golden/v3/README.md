# Golden suite v3

This suite fixes what a slopvac 3.0 binary must reproduce. The 2.x package is no longer in the tree: every 2.x expectation here is recorded data, from the 2.x oracle commit `af28bb8735a57e119015caf877326eb151eeecf6`. Three modes share one set of inputs and one projection of the lint report.

| Mode | Candidate configuration | Expectation |
| --- | --- | --- |
| `parity` | The reference-equivalent legacy configuration: the profile and the generated `core:legacy-<profile>` style, which carries the 2.x category dials, rule defaults and STE tiers. | The Python 2.x reference output, recorded in `parity/<profile>/<input>.json` and `runs/<profile>.json`. |
| `preserve` | The config that `migrate --preserve-behavior` writes for `profile = "<profile>"`. | The `parity` files. The profile mapping makes the two equal (`docs/contract/profiles.md`, added by the profile mapping PR). |
| `policy` | The 3.0 default styles for the profile. | The `parity` files plus reviewed deltas from `policy/deltas.toml`. |

A 3.0 binary takes its profile from the config, because `--profile` is removed in 3.0. A command that stands in for the 2.x reference runs with `--flavor 2x`: an empty config and `--profile`.

## Engine snapshots

`crates/slopvac-engine/tests/it/golden.rs` lints every input at each profile with the 3.0 engine and the `core:legacy-<profile>` style. It compares a small projection of each document with an `insta` snapshot in `crates/slopvac-engine/tests/it/snapshots/`, one per input and profile. For each finding, the projection keeps the rule id, severity, start and end line and column, byte span, matched text and fix, and for the document the word, sentence, paragraph and severity tallies, the gate verdict with its reason count, and the score. No tier carries `#[ignore]`. The `ci-pr` nextest profile (`.config/nextest.toml`) puts the rule examples, issue samples and format samples on pull requests. The stacklok and corpus tiers run in the nightly `ci` profile.

Review a changed snapshot with `cargo insta review`, and say in the pull request why the output moved. Check every tier with:

```sh
cargo insta test --check --test-runner nextest -p slopvac-engine --test it -- golden::
```

The arguments after `--` reach nextest as test-name filters, so a nextest filterset (`-E`) there fails.

The RST sample needs a docutils on `PATH` that the adapter accepts (the 0.21 series or later). Without a usable interpreter the test skips the sample, unless `SLOPVAC_RST_LIVE` is set.

## Inputs

`inputs.toml` lists every input with its SHA-256. A test fails when a file changes.

- `rule-examples`: one document for each category, holding the `bad` and `good` examples of its rules, one paragraph each. They are recorded files; `golden.py inputs` rewrites `inputs.toml` from them and no longer regenerates the documents, because that needed the 2.x rule set.
- `stacklok`: the permissions page before and after the rewrite (`slopvac-8l4.2.8`).
- `issues`: the regression samples for issues 252 to 257 (`slopvac-8l4.2.8`). The stacklok and issue files live under `inputs/regression/`; they came from the 2.x package's regression fixtures.
- `formats`: one sample each for MDX, HTML and reStructuredText, and code comments in Python and JavaScript. The runner stages each with its real extension, because the format comes from the extension, and runs the code files with `--mode code-comments`. The RST sample needs `rst2html` on `PATH`; the dev dependencies install docutils.

- `corpus`: a subset of the committed human Markdown documents in `evals/manifest.json` (`slopvac-8l4.15.1`). The rule takes the documents with `origin` `human`, `format` `markdown` and `committed` true, at most 4096 bytes each, and leaves out the `vendor-docs` genre. It sorts them by manifest id and keeps every third one, starting with the first. The subset holds 13 documents. The suite lints them in place under `evals/corpus/`, where each file ends in `.corpus` and keeps the SHA-256 that the manifest pins. The runner stages each one as `.md`. A change to `evals/manifest.json` that alters the subset changes `inputs.toml`, so the inputs test fails until `golden.py inputs` runs again.

## Projection

The 2.x reference and a 3.0 binary both reduce their lint JSON to one projection (`project_report` in `scripts/contract/golden.py`). It holds the exit code and, for each document, the counts, score, gate, category scores, unchecked notes and findings. A finding holds the rule id (`core:<category>.<id>`), category, severity, line, column, end position, byte span, matched text, message, AI signal and the replacement.

A document exits 2 when a check did not run, and otherwise 0 or 1 by its gate. The unchecked notes decide whether a check did not run:

- A 2.x note is a plain string. Any 2.x note makes the document exit 2.
- A 3.x note is a notice with a level. An `info` notice leaves the exit status to the gate (`docs/contract/policies.md`, section 3.5). Examples are `comment-rules-not-run` and `vocabulary-no-blocklist`. Any other notice gives exit 2: a `warning`, a missing or null level, an unknown level, or a level that is not a string.

The projection keeps only the message of each note, so a 3.x notice and a recorded 2.x note compare equal. The runner reads the level from the report before it projects the document.

Keys that only 3.0 produces are outside the projection, because the reference cannot ground them: genre, contexts, config sources, provenance and pack. Their tests belong to the beads that add them.

The categories that only 3.0 reports are outside the projection too: `terms` and `diagram`. The projection drops them from the category scores of each document and of the run summary. `V3_ONLY_CATEGORIES` in `scripts/contract/golden.py` lists them. They need goldens of their own, which this suite does not hold yet.

2.x recorded the replacement of a substitution as the rule gives it, and cased it only when it applied the fix. A 3.0 binary reports the replacement in its final case. When the runner checks a 3.0 binary, it cases each recorded replacement like its matched text before it compares. Only ASCII letters count:

- If the match has upper-case ASCII letters and no lower-case ones, the ASCII letters of the replacement become upper case. The match `START` changes `begin` to `BEGIN`.
- Otherwise, if the match starts with an ASCII upper-case letter, the first character of the replacement becomes upper case when it is ASCII. The match `Start` changes `begin` to `Begin`.
- Otherwise the replacement stays as recorded. The match `start` keeps `begin`.

The rule is ASCII-only because Python and Rust ship different Unicode versions, so Unicode-aware casing would make a check disagree with the engine. The recorded goldens hold no non-ASCII match or replacement. A future golden with one can make the harness differ from the engine's own casing, and the check can then fail. A match like `café` changing to `bistro` is the same under both rules. The golden files stay as recorded, and a check of the 2.x reference compares them uncased.

2.x masks code spans and folds whitespace in `matched_text`. For those findings the end position cannot be proved from the source, so the golden keeps line and column and sets `end_line`, `end_column` and `span` to `null`. The check ignores the end position of such a finding in the candidate.

## Run records

Each run of a binary has a process exit status and a summary that the document gates do not determine. The runner groups the inputs by surface and format, runs each group once, and records both for each group in `runs/<profile>.json`. A check compares them apart from the documents, so a binary that changes only the summary score or only its exit status fails.

## Regenerating from the 2.x oracle

The expectations in `parity/`, `runs/` and `tests/contract/fixtures/profile_mapping_2x.json` came from the 2.x reference, a hybrid of the 2.x CLI that ran the metric and text-type rules in the native engine. They were recorded with `scripts/contract/golden.py record` and the hybrid launcher `scripts/contract/golden_reference.py` of the last tree that held the 2.x package. That tree is the oracle pin:

- commit: `af28bb8735a57e119015caf877326eb151eeecf6`
- tag: `slopvac-2x-oracle-final`, a convenience alias for the commit, created when the 2.x package was retired

The `v2.18.1` release tag holds neither `golden.py` nor the launcher, and its rule data differs, so it cannot record these files. Nothing in this tree runs the reference. To record a result again, check out the oracle commit in a worktree, with Vale 3.24.0 on `PATH`:

```sh
git worktree add --detach ../slopvac-2x-oracle af28bb8735a57e119015caf877326eb151eeecf6
cd ../slopvac-2x-oracle
uv sync --locked --extra dev
uv run --no-sync python scripts/contract/golden.py record
```

`golden.py record` writes `parity/` and `runs/` only. The preserve fixture `tests/contract/fixtures/profile_mapping_2x.json` has its own recorder at the same commit, which also needs the full sync:

```sh
uv sync --locked --all-extras --all-packages
uv run --no-sync python tests/contract/profile_mapping_2x.py
```

It rewrites the fixture in the oracle worktree. Checked at the pin: this recorder reproduces the committed `profiles` and `scenarios` and the `python_src_sha256` of the header exactly. Only the `recorded` date differs, and the `reference` and `regenerate` texts of the committed header are hand-written for this tree, so copy the data keys and keep that header.

Copy only the recorded data back, and say in the pull request why the data moved. Use the commit: it resolves in any clone with full history, with or without the tag. `tests/test_oracle_pin.py` fails when the commit is not an ancestor of the checkout, lacks either recording tool, or when the tag exists and names another commit. The `changes` job of `test.yml` has full history and runs the same check with `scripts/ci/oracle_pin.py`. A 2.x security fix, if one is ever needed, branches from the `v2.18.1` tag.

## Approved changes

A golden file changes only with an approved reason. Record the reason in the pull request that changes the file, name the rules and inputs it touches, and get a maintainer's approval before merge. A mechanical re-record lists the changed findings in the pull request.

Policy deltas are different: each entry in `policy/deltas.toml` needs `reason` and `approved_by`, and a test rejects an entry without them. A delta names its finding by rule id, line and column. A delta that changes a gate also changes the expected exit status, and one that moves a run summary records it in a `run` table.

An entry that a pull request adds or changes against `origin/main` cites the lead ruling that it rests on in its `reason`. `uncited_deltas` in `scripts/contract/golden.py` finds the entries without it, and a test runs it against `origin/main` when that ref exists.

- A `document` delta names a document and no finding. It records a change that no single finding causes, such as a count, an unchecked note or the exit status. It sets the document values in `document` and, when given, the exit status in `exit_code`.
- TOML has no null. A `changed` or `added` delta lists the finding keys that hold null in `clear`. A key in both `clear` and `set` (or `finding`) is an error, and so is a key that the projection does not have.
- In a `document` or run `summary` table, `categories` is either a list, which replaces the recorded one, or a table keyed by category name. A table entry merges into the recorded entry of that name and keeps the keys it leaves out. Its `clear` list sets keys to null, and only `budget` can be cleared. An unknown name or key is an error.
- A table entry whose name the recorded output lacks adds a whole row, with every key of a row (`budget` can be cleared). The `spelling` category is the case: 2.x scored that rule inside `ste-words`, so a 2.x report holds no `spelling` row when it has a spelling finding. Each `parity` and `preserve` document with such a finding needs a reviewed `document` delta that adds the row (lead ruling 2026-12-12). After the deltas, the Python check compares the whole projection, and the Rust test asserts that the set of category names equals the expectation's and names the missing and extra names when it does not. A document with no such delta, or one whose delta misspells the name, fails the check, and the divergence record of the Rust test cannot absorb it.
- The spelling deltas hold only what the move causes: the `spelling` and `ste-words` rows, and, when a gate reason names the budget of either category, the `gate` with just those reasons taken from the candidate. `golden.py derive` leaves every other gate reason and the score as they are, so a difference in them stays residue or a failing line. The `parity` output of a binary from before the move and one from after it shows no score difference.
- A `rule` delta names a profile and no input. It holds exactly one of `rule_id` and `rule_prefix`, and exactly one of `removed = true` and `set = { severity = "..." }`. It applies after the other deltas to every finding of that rule or prefix in the profile. It moves no count, so `golden.py derive --candidate <binary>` rewrites the `document` deltas below the derived marker in `deltas.toml` from the candidate output, and a reviewer checks them.
- Both harnesses check every delta before they filter by mode. The kind, input and profile must be known. Each kind takes only its own keys: `removed` takes `rule_id`, `line` and `column`, `changed` adds `set` and `clear`, `added` takes `finding` and `clear`, and `document` takes `exit_code`. Every kind takes the identity and review keys, `document` and `run`. A `changed` delta needs a nonempty `set` or `clear`. `clear` must be a list of strings and must not name `span`, `end_line` or `end_column`, because a null range marks an unverifiable 2.x range. The `document` table must not hold `findings`. A refusal names the key and the delta.

### Delta modes

A delta applies to the `policy` mode unless it lists other modes in `modes`. The list holds any of `parity`, `preserve` and `policy`. Use a wider list for a change that a 3.0 binary makes under every configuration, such as a rule that a context tag gates. The 2.x reference has no context taggers, so it still reports those findings, and the parity golden keeps them.

The runner applies deltas only when it checks a 3.0 binary. A 2.x reference run (`--flavor 2x`) gets none, in every mode, so the Python reference is checked against the parity golden alone.

### Residue

Some `parity` and `preserve` check lines have a diagnosed cause but are not deltas. Examples are Vale cross-line matches and Block.position sentence-start moves. `policy/residue.toml` lists them, one `[[residue]]` entry per check line:

- `line` is the check line without its mode prefix, so one entry can cover several modes.
- `fingerprint` is the sha256 of the canonical JSON of the expected and actual values behind the line. The line text leaves out most finding attributes, so a new change in a listed document can keep the same text. Its fingerprint differs, and the line fails. `check` prints the fingerprint of each unclassified line.
- `class` is `vale` or `block-position`, or a list of both for a line that mixes them.
- `reason` names the cause, and `modes` lists the modes the entry applies to.
- Any other key, in an entry or at the top level of the file, is an error.

`check` prints each listed line as residue with its class. It exits 0 only when every differing line has an entry and every entry of the mode still matches a line. An unlisted line prints as `unclassified`, and an entry that matches no line prints as a stale entry. Both fail the check. The 2.x flavor gets no residue. The parity and preserve checks run against the recorded data only (bead slopvac-8l4.23.166).

## Run

```sh
python scripts/contract/golden.py check  --candidate "<3.0 slopvac>" --mode parity
python scripts/contract/golden.py check  --candidate "<3.0 slopvac>" --mode preserve
python scripts/contract/golden.py check  --candidate "<3.0 slopvac>" --mode policy
python scripts/contract/golden.py diff   --a "<binary>" --b "<binary>" --mode parity
```

Record with docutils 0.23.2, the version in `crates/slopvac-engine/tests/fixtures/rst/requirements-docutils.pip`, the root `pyproject.toml` dev extra and `uv.lock`. The RST sample renders the same under 0.21.2 and 0.23, CI installs 0.23.2 for the test suites and checks the driver under the 0.21.2 floor (`requirements-docutils-floor.pip`), and `tests/test_docutils_pin.py` keeps the three recording pins in step.

`diff` compares two binaries with each other, with no golden file. A command is a program prefix. The runner appends `lint <files> --config <config> --profile <profile> --format json`.
