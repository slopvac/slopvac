<!-- rule: core:ai-tells-structure.negative-guarantee-core -->

<!-- fires: tp, a bare guarantee with nothing that enforces it -->
The agent never edits the lockfile.

<!-- silent: fp, the sentence names the hook that enforces it (enforced-invariant skip) -->
The agent never edits the lockfile because the hook rejects it.

<!-- fires: tp, the enforcement verb is negated, so nothing enforces the guarantee -->
The agent never edits the lockfile, and no hook rejects it.

<!-- silent: fp, the sentence states who may act (requirement skip) -->
The importer never deletes rows; only an admin role can.

<!-- fires: tp, a requirement in the sentence before is outside the tag -->
The agent must run in CI. It never edits the lockfile.

<!-- silent: fp, never to reports an instruction (kubernetes corpus shape, pattern) -->
The Pod anti-affinity rule tells the scheduler never to place two replicas on one node.

<!-- silent: fp, never before a modal is a modal guarantee (pydantic corpus shape, pattern) -->
The decorator is no type system; it never will be.

<!-- fires: known gap fp, the explanation is in the sentence before (django corpus shape) -->
SET handlers are always terminal. They never cascade to more deletes.

<!-- silent: fp, the next sentence of the paragraph names the mechanism -->
The index never grants access. The server rejects every grant.

<!-- fires: tp, the next sentence names no mechanism -->
The index never grants access. It is a plain file.

<!-- silent: fp, a line under an Expect label is a requirement -->
**Expect (negative):** the index never grants access.

<!-- fires: tp, the next sentence enforces something else (the lockfile is not its subject or object) -->
The agent never edits the lockfile. The UI validates theme names.

<!-- silent: fp, the next sentence names the lockfile as what it enforces -->
The agent never edits the lockfile. A hook rejects every edit to the lockfile.

<!-- silent: fp, the next sentence refers back with a pronoun -->
The agent never edits the lockfile. A hook rejects it.

<!-- fires: tp, a multi-clause guarantee after an enforcement sentence keeps both findings (slopvac-sc49.54 review) -->
<!-- matches: The agent never edits | the worker never deletes -->
A hook rejects edits to the lockfile. The agent never edits the lockfile; the worker never deletes the cache.

<!-- fires: tp, a frequency adverb makes the enforcement in the sentence before partial (slopvac-sc49.54 review) -->
<!-- matches: The agent never edits -->
The hook sometimes rejects edits to the lockfile. The agent never edits the lockfile.

<!-- fires: tp, the sentence before names a dotfile, another target (slopvac-sc49.54 review) -->
<!-- matches: The agent never edits -->
A hook rejects edits to .env files. The agent never edits env files.

<!-- fires: tp, a spaced slash joins two targets in the sentence before (slopvac-sc49.54 review) -->
<!-- matches: The agent never edits -->
A hook rejects edits to primary / backup manifests. The agent never edits primary backup manifests.

<!-- fires: known gap fp, the sentence before is not read (slopvac-sc49.54 review) -->
<!-- matches: The agent never edits -->
A hook rejects edits to this lockfile. The agent never edits the lockfile.

<!-- fires: tp, a pronoun target in the sentence before names nothing (slopvac-sc49.54 review) -->
<!-- matches: The agent never edits -->
A hook rejects edits to this. The agent never edits this.

<!-- fires: tp, rejecting an edition stops no edit (slopvac-sc49.54 review) -->
<!-- matches: The editor never edits -->
The publisher rejects editions of the manual. The editor never edits the manual.

<!-- fires: tp, a staging hook enforces nothing on the production agent (slopvac-sc49.54 review) -->
<!-- matches: The production agent never edits -->
The staging hook rejects edits to the lockfile. The production agent never edits the lockfile.

<!-- fires: tp, a heading whose section enforces something else -->
## The agent never edits the lockfile

The UI validates theme names.

<!-- silent: fp, a heading whose section names the mechanism for it -->
## The agent never edits the lockfile

A hook rejects every edit to the lockfile.

<!-- fires: a former rule example (owner rule review 2026-12-24) -->
The release agent never merges a pull request. It runs no deploy step before the release gate resolves.

<!-- silent: the rewrite of a former rule example -->
A maintainer merges the release pull request. CI starts the deploy job after the release gate resolves.
