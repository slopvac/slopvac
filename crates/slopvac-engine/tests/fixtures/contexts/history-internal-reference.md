<!-- rule: core:docs-discipline.history-internal-reference -->

<!-- fires: tp, an all-caps numbered ADR id, which internal-refs leaves to this rule -->
<!-- matches: ADR-12 -->
See ADR-12 for it.

<!-- silent: fp, a mixed-case numbered ADR id, which internal-refs reports -->
See AdR-12 for it.

<!-- fires: a former rule example (owner rule review 2026-12-24) -->
Timeouts now apply to every call (PR 482).

<!-- silent: the clean case of a former rule example -->
Timeouts apply to every call.

<!-- fires: a former rule example (owner rule review 2026-12-24) -->
The importer skips bad rows, see issue #596.

<!-- silent: the clean case of a former rule example -->
Clients issue 100 requests per second.
<!-- fires: example 1, bad, one finding for the commit pointer -->
<!-- matches: commit 3f9a2c1 -->
The retry loop landed in commit 3f9a2c1 after the outage.

<!-- silent: example 1, good -->
The retry loop waits between attempts.

<!-- fires: example 2, bad -->
Timeouts apply to every call (PR 482).

<!-- silent: example 2, good -->
Timeouts apply to every call.

<!-- fires: example 3, bad -->
The cache key changed because of PLAT-1042.

<!-- silent: example 3, good -->
The cache key includes the tenant ID.

<!-- fires: example 4, bad -->
We refactored the loader to read from the config table.

<!-- silent: example 4, good -->
The loader reads from the config table.

<!-- fires: example 5, bad -->
Bead slopvac-8l4.13.153 tracks the parser work.

<!-- silent: example 5, good -->
The parser reads one file at a time.

<!-- fires: example 6, bad -->
See issue abc-12.3 for the retry limit.

<!-- silent: example 6, good -->
The retry limit is five attempts.

<!-- fires: a lowercase tracker id with dotted children, owner probe -->
<!-- matches: Bead slopvac-8l4.13.153 -->
Bead slopvac-8l4.13.153 tracks this.

<!-- fires: a bare lowercase tracker id -->
<!-- matches: slopvac-sc49.3 -->
The parser work is slopvac-sc49.3.

<!-- silent: how to use git blame (review finding) -->
Use git blame to see who last edited a line.

<!-- silent: what git blame prints -->
Git blame shows who last edited a line.

<!-- silent: what git log prints -->
Git log shows the newest commit first.

<!-- silent: git log shows as a history citation, a known miss -->
Git log shows the flag came first.

<!-- silent: git blame as a history citation, owner probe, a known miss -->
Git blame shows the check came from the first port.

<!-- silent: current Git output about the reader's own edit (review finding) -->
Git blame shows the line was added by your working-tree edit, marked ‘Not Committed Yet’.

<!-- fires: landed in before a pull request number, one finding for the pointer -->
<!-- matches: PR 482 -->
The fix landed in PR 482.

<!-- fires: landed in, owner probe -->
<!-- matches: landed in -->
This landed in the third release.

<!-- silent: a package version -->
Install lxml-4.4.1 from the index.

<!-- silent: a package version with a v -->
Pin node-v20.1 in the image.

<!-- silent: a candidate version -->
Install foo-rc1.2 for the test.

<!-- silent: a dotted reStructuredText label -->
See the whats-new-3.1 section.

<!-- silent: a platform build -->
The image runs on macos-10.15 and later.

<!-- silent: a lowercase id without a dotted child -->
The record id is slopvac-8l4.

<!-- silent: the commit that names a git object, not the history -->
The commit that HEAD points to becomes the parent.

<!-- fires: a commit SHA -->
<!-- matches: commit 3f9a2c1 -->
The conflict came from commit 3f9a2c1.

<!-- silent: the commit that a reader sees on screen (review finding) -->
The commit that caused the conflict appears at the top of the rebase editor.

<!-- silent: landed in a queue is not a release -->
The first packet landed in the dead-letter queue.

<!-- fires: landed in main at the end of the clause -->
<!-- matches: landed in -->
The flag landed in main.

<!-- silent: landed in main before more words is not a branch -->
The packet landed in main memory.

<!-- fires: landed in a release number -->
<!-- matches: landed in -->
The fix landed in release 4.

<!-- silent: landed in a release queue is not a release (review finding) -->
Once a packet has landed in the release queue, the worker forwards it.

<!-- silent: landed in a duration is not a version -->
The response landed in 3.2 seconds.

<!-- silent: landed in a list of durations is not a version (review finding) -->
The response landed in 3.2, 3.4, or 3.6 seconds.

<!-- silent: landed in a subnet is not a version (review finding) -->
If a packet has landed in 192.0.2.0/24, forward it to the test sink.

<!-- fires: landed in a v-prefixed version at the end of the clause -->
<!-- matches: landed in -->
The fix landed in v3.2.

<!-- fires: landed in a named version -->
<!-- matches: landed in -->
The fix landed in version 3.2.

<!-- silent: an architecture tag is not a tracker id -->
Use the linux-x86.64 image.

<!-- silent: an arm architecture tag is not a tracker id -->
Use the linux-arm64.2 image.

<!-- silent: public standard and advisory citations are not tracker ids -->
See RFC 9110 and CVE-2024-1234.

<!-- silent: hyphenated standard and weakness ids are not tracker ids -->
The page covers ISO-27001, RFC-9110 and CWE-79.

<!-- silent: dropped shape (#1726, lead-approved precision drop), git blame as a source for the origin of a check -->
Git blame shows the check came from the first port.

<!-- silent: dropped shape, git log as a source for the origin of a flag -->
Git log shows the flag was added for the importer.

<!-- silent: near-miss, git blame output that marks an uncommitted line -->
Git blame shows the line was added by your working-tree edit, marked Not Committed Yet.

<!-- silent: a numbered PEP citation, hyphenated or spaced (slopvac-8l4.24.164) -->
See PEP-123 and PEP 440 and CWE-79 and ISO 27001.

<!-- fires: a ticket id next to a PEP citation still reports -->
<!-- matches: PLAT-1042 -->
The cache key changed because of PLAT-1042, see PEP-123.

<!-- silent: a GitHub advisory citation (slopvac-8l4.24.162) -->
See advisory GHSA-2345-c2jp-5v3q for the details.

<!-- fires: a ticket id next to an advisory citation still reports -->
<!-- matches: PLAT-1042 -->
The cache key changed because of PLAT-1042, see GHSA-2345-c2jp-5v3q.

<!-- silent: near miss, a branch named like an advisory reads as the same citation (precision over recall) -->
The fix sits on branch GHSA-2345-c2jp-5v3q now.
