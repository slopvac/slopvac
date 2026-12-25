<!-- rule: core:ste-procedural.multiple-instructions-per-sentence -->

<!-- silent: fp, a comma plus then joins two ordered steps (owner rule review 2026-12-24, rule 54) -->
Delete the stale branch, then push the new tag.

<!-- fires: tp, and plus a second command with no sequence word -->
<!-- matches: Edit the manifest and restart -->
Edit the manifest and restart the worker.

<!-- fires: tp, three instructions in one sentence -->
Edit the manifest, restart the worker, and run the tests.

<!-- fires: tp, three instructions with a then -->
Open the file, set the value, then close it.

<!-- fires: tp, and then without a comma -->
Delete the stale branch and then push the new tag.

<!-- fires: tp, a bare then right after the first command still fires -->
<!-- matches: Run then -->
Run then verify the job.

<!-- silent: fp, a comma plus then with the second command after it -->
Run the job, then verify it.

<!-- fires: tp, three comma-separated commands with no and or then -->
<!-- matches: Edit the manifest, restart the worker, run -->
Edit the manifest, restart the worker, run the tests.
