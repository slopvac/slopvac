# Walk-through card coverage

`scripts/release/walkthrough_coverage.py` compares what the GA walk-through cards exercise with what the code ships. A card states what it exercises on `covers:` lines in the typed grammar below. The script rejects every entry it does not recognise and reports it. Prose elsewhere on a card is never read.

```sh
python3 scripts/release/walkthrough_coverage.py --binary target/debug/slopvac --cards-dir DIR
python3 scripts/release/walkthrough_coverage.py --binary target/debug/slopvac cards-a.md cards-b.md --json
```

`--cards-dir` reads every `cards-*.md` file in `DIR`, so it runs against the shared walk-through directory. Exit 0: every entry was accepted. Exit 1: at least one entry was rejected. Exit 2: the inventory could not be built.

## Inventory

The script builds the inventory from the code.

- Commands, options and `--format` values: the clap tree, from `cargo run -p slopvac --example cli-inventory`. It includes hidden commands such as `cli-reference`. Clap's generated `help` subcommands are left out. Clap's generated `--help`, and its generated `--version` below the root, earn only `inventory:` credit; a real option named `--version` (such as `plugins add --version`) is an ordinary option. The root `--version` (also `-V`) is an option of `slopvac`, and `--version --json`, which `run` dispatches before clap parses, is the `pre:version-json` entry. A global option such as `--color` is declared once, on the root command `slopvac`.
- Hook kinds: `HookKind::ALL` and `as_str`, through the same example. The wire schema keeps the kind an open string, so the list is not read from it.
- Rules and categories: `slopvac rules --format json`. Harnesses: `slopvac setup --list`.
- Suffixes: the prose, source and binary registries in `slopvac-fs`, `slopvac-engine` and `slopvac-extract`, plus `.toml`, which a code branch in `discover/kind.rs` selects.
- Binary formats: the `BinaryFormat` enum of `schemas/v3/plugin-protocol.schema.json`. SDK languages: the manifests under `packages/slopvac-plugin*`.
- Message codes are counted and reported as one number. They are never gaps.

## Grammar

A `covers:` line starts a line and holds entries separated by `;`. Space inside an entry separates its parts. Paths are full command paths without the program name; the root command is `slopvac`. A card may carry any number of `covers:` lines. The same entry on two cards credits both.

| Entry | Meaning |
| --- | --- |
| `cmd:<full path>` | The card runs that command and it does its work. |
| `opt:<full path> <flag>` | The card runs that command with that flag, long or short (`-V`). The flag must belong to that command; a global flag belongs to `slopvac`. A short spelling credits its long option. |
| `pre:<name>` | The card runs an invocation handled before clap parses (`pre:version-json`). |
| `fmt:<full path> <value>` | The card runs that command with `--format <value>`. |
| `suffix:.<ext>` | The card lints a file with that suffix. Write the leading dot. A bare `md` is rejected. |
| `harness:<name>` | The card runs the setup for that harness. |
| `binfmt:<id>` | The card lints a binary document of that format id. |
| `rule-cat:<category> positive\|control` | The card holds a case a rule of the category must flag (`positive`), or a clean case it must leave alone (`control`). |
| `catalogue:rules` | The card compares the qualified rule IDs of `slopvac rules --format json` with the rules the walk-through names, and the two lists match. |
| `hook:<kind>` | The card runs a plugin hook of that kind. |
| `sdk:<lang>` | The card builds or runs a plugin with the SDK of that language. |
| `inventory:<full path>` | The card only lists or shows help for that command. It earns no `cmd:` credit. |

One example of each type:

```text
covers: cmd:terms add; opt:lint --format; fmt:lint sarif; suffix:.toml
covers: harness:codex; binfmt:docx; rule-cat:ai-residue positive; rule-cat:ai-residue control
covers: catalogue:rules; hook:tagger; sdk:python; inventory:cli-reference; pre:version-json
```

## Rule credit

A rule earns credit only when all three hold: its category has a `positive` entry, its category has a `control` entry, and some card carries `catalogue:rules`. A rule ID written on a card earns nothing. The report lists, for each category, the missing evidence (`positive`, `control`, `catalogue:rules`) in `rule_evidence`.

## Report

The JSON report has these keys.

- `kinds`: covered, total, share and uncovered names per kind. `hook-kind` and `sdk` are wave 2.
- `rule_evidence`: per category, the cards that give each case, the missing items and whether its rules are credited.
- `inventory_only`: commands with `inventory:` credit and no `cmd:` credit.
- `rejected_entries`: each unknown or malformed entry with its card, file and reason.
- `message_codes`: the count only.
