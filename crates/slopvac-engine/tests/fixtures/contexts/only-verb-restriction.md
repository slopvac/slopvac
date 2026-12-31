<!-- rule: core:ai-tells-structure.only-verb-restriction -->

<!-- fires: tell, three denials follow the only (docs/contract/plugins.md) -->
<!-- matches: only reads -->
The load only reads the record: it takes no write guard and accepts no flag, and it leaves the record and the state directory as they were.

<!-- fires: tell, only and then never for one fact (docs/contract/rules.md) -->
<!-- matches: only removes -->
A detector only removes a finding. It never changes the span or the message of the finding it keeps.

<!-- fires: tell, two only and a repeated clause (docs/guides/agent-setup.md) -->
<!-- matches: only reports -->
To see whether the files are current, run it with `--check` first, which only reports whether the managed files are current.

<!-- fires: two only in one sentence (docs/contract/config.md) -->
<!-- matches: only sets -->
A table only sets `options`: the hook runs only when `reporters` or `recipes` lists it.

<!-- fires: two only in a table row (docs/contract/threat-model.md) -->
<!-- matches: only shows -->
| Risk | Mitigation |
| --- | --- |
| R19 | A listing only shows a plugin: `plugins add` installs it, and only `plugins trust` records trust. |

<!-- fires: the actor of the rest goes unnamed (docs/contract/plugin-protocol.md) -->
<!-- matches: only returns -->
- **A recipe only returns a plan.** The host checks each path.

<!-- fires: a phrase repeated across pages (docs/guides/agent-setup.md) -->
<!-- matches: only prints -->
With no other flag it only prints the plan, so you can read it before step 3 applies it with `--apply`.

<!-- fires: after a comma (docs/journeys/J10-agent-flows/journey.md) -->
<!-- matches: only prints -->
The command then plans through the recipe and, by default, only prints the plan.

<!-- fires: only means merely (docs/contract/rules.md) -->
<!-- matches: only overlaps -->
A match that only overlaps a recorded span stays.

<!-- fires: a bare verb at the clause end (docs/ci/github-action.md) -->
<!-- matches: only reads -->
This workflow only reads. Some delivery modes need a write permission.

<!-- silent: only scopes a noun after a verb in -s (docs/contract/lint-report.md) -->
Slopvac writes only reports that follow the producer contract.

<!-- silent: only scopes a noun after a verb in -es -->
The branch carries only fixes.

<!-- silent: the only before a noun -->
These are the only switches.

<!-- silent: a plural noun after only -->
That job covers only updates to the lock file.

<!-- silent: a noun after only in a clause (docs/engineering.md) -->
It points descriptor 1 at standard error so that only frames reach the host.

<!-- silent: a determiner after only -->
Only the root config grants trust.

<!-- silent: a number after only -->
The resolver keeps only one entry.

<!-- silent: not only ... but -->
It not only prints the plan but also applies it.

<!-- silent: if only -->
If only reads were free.

<!-- silent: a capitalised Only before a noun (docs/release/candidates.md) -->
- Only runs created within ten minutes of that time count.
