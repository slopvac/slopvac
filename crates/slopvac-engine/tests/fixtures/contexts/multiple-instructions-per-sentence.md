<!-- rule: core:ste-procedural.multiple-instructions-per-sentence -->

<!-- Known false positives, kept firing on purpose. The owner rule review of 2026-12-24 (rule 54)
allows exactly two commands joined by a comma plus "then", but the rule matches as on 2.x and
counts every ", then" join as a second instruction. Each case below fires today and is a
recall/FP follow-up: rule 54 counts two commands as more than one on these sentences. When
the rule learns the exemption, each case turns silent and this file must change with it. -->

<!-- fires: known-fp, two commands joined by ", then" (owner rule review 2026-12-24, rule 54) -->
<!-- matches: Open the dialog, then -->
Open the dialog, then select Save.

<!-- fires: known-fp, two commands joined by ", then" (owner rule review 2026-12-24, rule 54) -->
<!-- matches: Delete the stale branch, then -->
Delete the stale branch, then push the new tag.

<!-- fires: known-fp, two commands joined by ", then" (owner rule review 2026-12-24, rule 54) -->
<!-- matches: Run the job, then -->
Run the job, then verify it.

<!-- fires: known-fp, two commands joined by ", then" (owner rule review 2026-12-24, rule 54) -->
<!-- matches: Select Save, then -->
Select Save, then click Close.

<!-- fires: known-fp, two commands joined by ", then" (owner rule review 2026-12-24, rule 54) -->
<!-- matches: Type the name, then -->
Type the name, then confirm.

<!-- fires: known-fp, two commands joined by ", then" around inline code -->
Run `make build`, then deploy it.

<!-- fires: known-fp, two commands joined by ", then", as in the STE goldens -->
<!-- matches: Show the user the target, then -->
Show the user the target, then recommend the upgrade.

<!-- fires: known-fp, two commands joined by ", then" after a leading condition -->
If the build fails, open the log, then rerun the job.

<!-- fires: known-fp, a parenthetical inside a ", then" pair -->
Open the dialog, then select Save (or, on macOS, Done).

<!-- fires: tp, two commands joined by "and then" -->
<!-- matches: Delete the stale branch and then -->
Delete the stale branch and then push the new tag.

<!-- silent: tn, one command per sentence -->
Delete the stale branch. Then push the new tag.
