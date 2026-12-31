---
journey: J00
journey_version: 1
candidate: 3.0.0rcN
commit: <git rev-parse "rc/v3.0.0-rc.N^{commit}">
date: YYYY-MM-DDTHH:MMZ
mode: full
interface: cli-rc-wheel (<shell>, <OS> <architecture>)
result: blocked
steps: {S1: pass, S2: blocked}
findings: []
---

<!--
Template for one run record: copy it to J<id>-<slug>/runs/<UTC timestamp>.md and fill it.
`python3 docs/journeys/lib/jreport.py run <record> <journey.md>` checks the record and exits 1
when it is incomplete. The journey states 3.0 behaviour; only the record says what one
candidate did. `candidate` is the SLOPVAC_VERSION of the run, in PyPI spelling. `commit` is the commit
of SLOPVAC_TAG, which is `v<version>` for a stable release.

A step result is pass, fail, blocked or skipped (FORMAT.md, Run files). `result` is fail when a
step failed, else blocked when a step is blocked, else pass. Each blocked step gets a section
below with one `Reason:` line of one of these kinds:

- `Reason: candidate: <what is missing>, <bead or PR>` when this candidate lacks the 3.0
  feature. Cite the bead or pull request that brings it, such as `slopvac-8l4.9.215.6` or `#1646`.
- `Reason: environment: <what the host lacks>` for the host or the harness, such as no
  `minisign`, a sandbox that exits 125 or no registry access.
- `Reason: prior-failure: <step>` when an earlier failed step owns the defect.

`BLOCKED` appears only in a section heading of a step that `steps` marks blocked, and in no
other step's section: a pass whose section says BLOCKED is a contradiction that the check
refuses. Records from before 3.0 (no `candidate`, and a Unicode dash in headings) stay as history; see
FORMAT.md, Run files.

Delete this comment in the record.
-->

## Candidate

Recipe output of `docs/journeys/README.md` (`cli-rc-wheel`), `SLOPVAC_VERSION=<version>`.

```text
slopvac <SLOPVAC_SEMVER>
```

## Environment

- The host, its shell and the tools that the journey's preconditions name, with their versions.

## S1 -- PASS

The transcript of S1.

```text
<output>
```

## S2 -- BLOCKED

Reason: candidate: the command does not exist in this candidate, #0000

```text
<output that shows the missing feature>
```
