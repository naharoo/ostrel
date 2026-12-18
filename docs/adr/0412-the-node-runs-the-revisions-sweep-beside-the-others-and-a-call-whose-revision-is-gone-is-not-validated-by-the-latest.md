# 0412. The node runs the Revisions sweep beside the others, and a call whose revision is gone is not validated by the latest

- Status: Accepted. Amends [0361](0361-the-node-runs-the-audit-and-streams-sweeps-and-leaves-the-revisions-sweep-to-its-own-stage.md). Amended by [0622](0622-a-result-is-never-told-by-a-revision-it-was-not-produced-under-and-an-op-that-became-invalid-is-told-by-its-method.md)
- Date: 2026-12-15

## Context

[ADR 0361](0361-the-node-runs-the-audit-and-streams-sweeps-and-leaves-the-revisions-sweep-to-its-own-stage.md) left the `Revisions` sweep to its own stage. [§9.3](../spec/09-registry.md) also says that if a call references a revision that is gone, nodes validate with the latest revision of the contract [SD]. Amends 0361.

## Decision

- `SWEPT` of `ostrel-core` gains `Revisions`, last. The sweepers of every node run it on the housekeeping interval and batch, and the metric `ostrel_sweeper_passes_total` counts it as `revisions`.
- The fake Backend of the core tests sweeps no revision instead of refusing the kind, and `UnsupportedFeature::RevisionRetention` is removed, as no adapter constructs it.
- The fallback to the latest revision is not built. The code reads a call's revision through `CallRevisions` and refuses with `Unreadable` rather than tell a result with another revision, as its own doc says. The bound of [§9.3](../spec/09-registry.md) keeps a revision a call can still name, so the case is only a call that outlived every cap; `docs/DEFERRED.md` records that the spec sentence has no code.

## Consequences

- A revision the sweep deleted answers 404 in the Admin API and the control reads, and a call that names it is told `Unreadable`.
