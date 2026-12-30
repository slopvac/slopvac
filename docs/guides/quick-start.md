---
section: get-started
order: 20
---

# Quick start

On a new project, `slopvac init` creates a config and `slopvac lint` checks your documents. When a finding is unclear, `slopvac explain` describes its rule. The steps below run these commands on a one-sentence note, then fix the note and lint it again. The last step explains the exit codes that scripts and CI read.

Every command and result on this page comes from a recorded run. When a pull request changes the docs site, CI replays the commands on this page against the built binary. It checks the listed expectations, such as exit codes, rule ids and file names. A change that breaks one of them fails before it merges.

## Before you start

Before you begin, make sure you have the following:

- Slopvac on your `PATH`. The [Install page](../../README.md) lists the channels.
- A project directory with at least one Markdown file.

To follow along exactly, create a file named `note.md` in an empty directory. It holds one sentence with the kind of padded wording that slopvac flags:

<!-- embed: scenario/quick-start/inputs -->

## Step 1: Create a config

Run `slopvac init` in the project directory. It writes a `slopvac.toml` that includes commented settings, each set to its default or to an example value, next to explanatory comments. The only active setting is the schema version. `profile` stays unset, so each file's genre picks its strictness.

With `--skip-agents`, `init` writes the config and nothing else. Without the flag, `init` also installs steering for an agent harness, which the [agent setup guide](agent-setup.md) describes.

<!-- embed: scenario/quick-start/write-the-config -->

After the run, the directory holds your note and the new `slopvac.toml`. Commit the config with your project, so that every contributor and CI job lints with the same settings.

Running `init` a second time is safe. When `slopvac.toml` already exists, `init` keeps it. It still brings the steering files up to date, so add `--skip-agents` to leave them alone. The recorded run writes a short config first. It then runs `init` and checks that the file is byte for byte the same:

<!-- embed: scenario/quick-start/keep-an-existing-config -->

## Step 2: Lint a document

Run `slopvac lint` with the files you want to check. In a terminal, slopvac groups the findings under their document, and long messages may wrap. For a document that fails, it then prints the reasons, and the last line sums up the whole run. The recorded run asks for the JSON report with `--format json`, because the test suite checks fields of that report. Without `--format`, a terminal gets the `pretty` format, unless a shorthand flag, `--out` or `--open` selects another one. [Choose an output format](output-formats.md) describes the other formats.

<!-- embed: scenario/quick-start/lint-the-note -->

The note fails. Two rules report four findings in 13 words: three errors and one warning. The report also scores each document from 0 to 100, and this note scores 30.

Slopvac compares each document with the thresholds of the profile, and a document passes its gate only when it meets every threshold. The `normal` profile also sets limits for finding density and for Unicode dashes. The [threshold table](../contract/profiles.md#2-thresholds) lists them all. Two thresholds fail this note: it has errors, and its score is below 70. The report lists both reasons, so `slopvac lint` exits with code 1.

## Step 3: Read a finding

The second finding of the note shows the parts of a finding:

- The rule id is `core:prose-inflation.slop-lexicon`. The part before the colon names the plugin that owns the rule, and `core` is the built-in set. The rest names the category and the rule.
- The severity is `error`, so this finding alone fails the gate.
- The finding points at line 1, column 4, where the matched text is `leverage`.
- The message says what to do: delete the word or replace it with a measurable claim.

To learn more about a rule, run `slopvac explain` with its id. The explanation includes these parts:

- the purpose of the rule and its severity
- how to fix a match
- a bad and a good example sentence
- the named exceptions that allow a suppression

<!-- embed: scenario/quick-start/explain-a-rule -->

## Step 4: Fix the note

Some rules carry a safe replacement. `slopvac lint --fix` applies those replacements to the file. The rules that fired on this note carry none, because each finding needs a rewrite. The recorded `--fix` run leaves `note.md` unchanged. It reports the same findings at the same positions as the first lint, so it still exits with code 1:

<!-- embed: scenario/quick-start/try-the-safe-fixes -->

Since no safe fix exists, rewrite the sentence by hand, and replace the padded wording with a concrete claim. Then lint the note again to confirm that the rewrite passes:

<!-- embed: scenario/quick-start/fix-the-note-and-lint-again -->

The rewritten note has no findings, so the gate passes and `slopvac lint` exits with code 0. Your project is now ready to lint in CI or from an agent, as the next steps describe.

## Step 5: Understand the exit codes

A script or CI job reads the exit code of `slopvac lint`, not its output, to decide whether the run passed. `slopvac lint` has three exit codes:

- Exit 0 means that every document passed its gate.
- Exit 1 means that a gate failed, for example on the error count or the score.
- Exit 2 means that the run was incomplete or the command was invalid. The report can lack documents, so treat exit 2 as a failure, never as a pass.

A path that does not exist gives exit 2, because slopvac cannot check a file it cannot read. The report records the problem as an `input-unreadable` notice:

<!-- embed: scenario/quick-start/lint-a-path-that-does-not-exist -->

## Next steps

Where you go next depends on what you want slopvac to do for you:

- To run the same lint on every pull request, read [Lint in CI](ci.md).
- To pick a report format for a person, an editor or a code-review tool, read [Choose an output format](output-formats.md).
- To steer a coding agent toward prose that passes the gate, read the [agent setup guide](agent-setup.md).
- To change the profile, the thresholds or the rule levels, read the [configuration guide](configuration.md). The [config contract](../contract/config.md) has the full rules.
- Every command and flag is in the [command-line reference](../reference/cli.md).
