# 0411. A revision sweep never deletes the latest revision and does not move the contracts sequence

- Status: Accepted
- Date: 2026-12-15

## Context

Nodes follow the contracts change sequence and hold only the latest revision of each contract. [§9.3](../spec/09-registry.md) says the latest revision is never deleted except by contract deletion.

## Decision

- A sweep keeps the latest `retained_revisions` revisions of a contract, and the count is at least one, so the latest is always kept; no input reaches a sweep of the latest.
- A sweep does not advance the contracts sequence and does not publish `ContractsChanged`: no reader holds anything but the latest revision, which a sweep never changes. The revision read, `revisions` and the diff read the stored revisions, and a deleted revision is absent there, as one removed by retention already is (404).
- A contract deleted by `delete_contract` is not touched by the sweep: it has no stored revision.

## Consequences

- A revision number is never handed out again after a sweep, because the last number is kept (conformance F381).
- A reader that is added later and holds an older revision must watch for a deleted one itself.
