# 0622. A result is never told by a revision it was not produced under, and an op that became invalid is told by its method

- Status: Accepted. Amends [0412](0412-the-node-runs-the-revisions-sweep-beside-the-others-and-a-call-whose-revision-is-gone-is-not-validated-by-the-latest.md)
- Date: 2026-12-17

## Context

§9.3 said a node validates and transcodes a call whose revision the sweep deleted with the latest revision of its contract; [ADR 0412](0412-the-node-runs-the-revisions-sweep-beside-the-others-and-a-call-whose-revision-is-gone-is-not-validated-by-the-latest.md) built `Unreadable` instead. Separately a call that ran under a revision whose op a changed cluster policy made INVALID could not be told, because only a valid op has a response schema.

## Decision

- **`Unreadable` is right** (decision 30 of M7, spec text): §9.3 and §33 say that a call whose revision is gone is told `Unreadable` and that a result is never told by another revision.
- **The method's descriptor.** `CallRevisions` reads a revision for an op by the method the revision declares for it, whatever the op's validity, so the result and the declared error of a call whose op became INVALID are told by the revision's own types. A revision with no such method is unreadable as before.

## Consequences

The JSON answer of such a call is no longer `500 INTERNAL`.
