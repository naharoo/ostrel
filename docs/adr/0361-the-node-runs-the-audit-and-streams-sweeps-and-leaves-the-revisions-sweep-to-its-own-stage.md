# 0361. The node runs the Audit and Streams sweeps and leaves the Revisions sweep to its own stage

- Status: Accepted; Amended by [0412](0412-the-node-runs-the-revisions-sweep-beside-the-others-and-a-call-whose-revision-is-gone-is-not-validated-by-the-latest.md)
- Date: 2026-12-14

## Context

`SWEPT` omitted three kinds. The Streams sweep has been implemented by both adapters since the streaming milestone and no node ran it; the Audit sweep exists now. The Revisions sweep needs the age bound of [§9](../spec/09-registry.md), which depends on the caps and on the time a revision stopped being the latest.

## Decision

`SWEPT` gains `Streams` and `Audit`. Both adapters keep refusing `sweep(Revisions)`; `Retention.revisions` is carried to them already, and the sweep is a stage of its own, recorded in `DEFERRED.md`.

## Consequences

No stream channel or audit event outlives its retention on a node that sweeps. A deployment keeps every revision until the sweep exists.
