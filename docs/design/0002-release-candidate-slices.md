# 0002. Release candidates as planning slices

- Status: accepted, 2026-12-04.
- Deciders: slopvac maintainers
- Tracking: bead `slopvac-tm6g`, epic `slopvac-8l4.13`
- Rules: [release candidates, Planning slices](../release/candidates.md#planning-slices)

## Context

Slopvac 3.0 is a rewrite with more than 1,300 beads labelled `release:3.0.0`. One freeze for that scope would hold every change until all of it passes the release gate.

The candidate workflow (`.github/workflows/publish-pypi.yml`) builds one candidate from an `rc/vX.Y.Z-rc.N` tag. On 2026-12-01 the maintainer sorted the open 3.0 beads into slices `rc.2` to `rc.10`, one theme for each slice. Later sorts extended the slices to `rc.14`. The sort had no written decision, and no check read the labels. The ledger audit of 2026-12-04 found these defects:

- The labels and the cut beads' `blocks` edges disagreed in both directions.
- `bd create --parent` copied the epic's `rc.N` label to the child, so 26 open beads carried two slices.
- Eight deprecated label spellings were still in use.
- No cut bead existed for the stable release.

## Decision

Each release splits into slices. Each slice ships as a real prerelease, and each candidate freezes and tests only the slices that it ships.

- A slice is a planning target. A candidate is the build that ships it. The [Planning slices](../release/candidates.md#planning-slices) section gives the label, cut bead and freeze rules.
- Slices are cumulative. Candidate N ships slices `rc.1` to `rc.N`. Work for a later slice merges behind a feature flag that is off by default.
- The contract, the schemas, the config format and the CLI freeze once, at the first candidate. After that they change by addition only, unless a maintainer decision bead allows a break.
- Each agent orchestration targets one slice.
- The `rc.N` label and the cut bead's edges change together. A check reports a bead whose label and edges disagree.

## Decision drivers

- A smaller scope to freeze and test for each release.
- Shippable candidates before all of 3.0 is done.
- Agent lanes that have a bounded target.
- Scope that a check can verify, with no manual cross-reference.

## Alternatives

- One freeze for 3.0.0. Rejected: the freeze would hold all 1,300 beads at once, and no candidate would ship before the last of them passed.
- Labels as the only scope, with no cut beads. Rejected: nothing would block a cut on open work.
- Cut bead edges as the only scope, with no labels. Rejected: the labels are what people and agents query.

## Consequences

- The ledger opts in through `bd config set release.model rc`. The beads plugin gates in harness-plugins enforce the label rules only in a ledger that opts in.
- The final cut bead for 3.0.0 owns the promotion gate. Bead `slopvac-17dt` adds it.
- Candidates stay on `rc/vX.Y.Z-rc.N` tags. Bead `slopvac-fr07` moves candidate cuts onto release-please prerelease mode.
- Bead `slopvac-hbll` removes the deprecated spellings and the duplicate slice labels.
