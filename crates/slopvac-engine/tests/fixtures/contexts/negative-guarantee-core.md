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

<!-- silent: fp, the sentence before names the hook that enforces it -->
A hook rejects every edit to the lockfile. The agent never edits the lockfile.

<!-- silent: fp, the sentence before names the mechanism for the same object -->
The server rejects every grant. The index never grants access.

<!-- fires: tp, the sentence before enforces something else -->
The UI validates theme names. The agent never edits the lockfile.

<!-- fires: tp, the enforcement is two sentences before -->
A hook rejects every edit to the lockfile. The agent runs in CI. It never edits the lockfile.

<!-- fires: tp, the sentence before enforces the same action on another object (review r1) -->
A hook rejects edits to the cache. The agent never edits the lockfile.

<!-- silent: fp, the sentence before prevents the same action on the same object (review r1) -->
A policy prevents logging any IP. The agent never logs an IP.

<!-- silent: fp, prior enforcement, the no form of the guarantee and a plural object -->
A policy prevents logging any address. The agent logs no addresses.

<!-- silent: fp, prior enforcement names the object in the plural -->
A hook rejects edits to lockfiles. The agent never edits the lockfile.

<!-- silent: fp, the guarantee refers to the enforced object with a pronoun -->
A hook rejects every edit to the lockfile. The agent never edits it.

<!-- silent: fp, the enforcer is the object and the scope is the guarantee's subject -->
The registry rejects uploads from the agent. The agent never uploads to the registry.

<!-- silent: fp, a noun in -ion names the enforced action -->
The store rejects deletion of snapshots. The agent never deletes a snapshot.

<!-- silent: fp, the enforced action has no object, so it covers every object -->
The cache rejects writes. The worker never writes to the cache.

<!-- silent: fp, block after a modal enforces the same push -->
A hook will block every push to main. The agent never pushes to main.

<!-- silent: fp, the enforced action is the subject of the sentence before -->
Every edit to the lockfile fails the build. The agent never edits the lockfile.

<!-- silent: fp, the plural of an -ion noun names the enforced action -->
The proxy refuses connections to the registry. The client never connects to the registry.

<!-- silent: fp, the enforcement names two objects and the guarantee one of them -->
A hook rejects edits to the lockfile and the cache. The agent never edits the cache.

<!-- fires: tp, a conflicting qualifier on a shared noun names another object (review r2) -->
A hook rejects edits to the staging manifest. The agent never edits the release manifest.

<!-- silent: fp, the sentence before names the same qualified object (review r2) -->
A hook rejects edits to the release manifest. The agent never edits the release manifest.

<!-- fires: tp, a pronoun in the sentence before cannot point ahead -->
A hook rejects edits to it. The agent never edits the lockfile.

<!-- fires: tp, the sentence before refers back with a pronoun -->
A hook rejects it. The agent never edits the lockfile.

<!-- fires: tp, the sentence before rejects another action on another object -->
The uploader rejects JPEG files. The client never contacts the registry.

<!-- fires: tp, a validation of something else -->
The form validates tax IDs. The job never deletes logs.

<!-- fires: tp, a failing build enforces nothing about email -->
The build fails when tests fail. The agent never sends email.

<!-- fires: tp, the enforcement verb in the sentence before is negated -->
A hook does not reject edits to the lockfile. The agent never edits the lockfile.

<!-- fires: tp, blocks without a modal reads as a noun form, unlike rejects -->
The firewall blocks pushes to main. The agent never pushes to main.

<!-- fires: tp, a modal block of the same action on another object -->
A hook will block edits to the cache. The agent never edits the lockfile.

<!-- fires: tp, the same object under another action -->
A hook rejects pushes to main. The agent never deletes main.

<!-- fires: tp, the same action on another object -->
A policy prevents logging any IP. The agent never logs a token.

<!-- fires: tp, the enforcement shares the guarantee's subject, not its object -->
A hook rejects edits to the agent config. The agent never edits the lockfile.

<!-- fires: tp, the enforced action is the subject and names another object -->
Edits to the cache fail. The agent never edits the lockfile.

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
