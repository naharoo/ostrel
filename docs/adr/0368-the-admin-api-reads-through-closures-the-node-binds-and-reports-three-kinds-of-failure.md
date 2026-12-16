# 0368. The Admin API reads through closures the node binds and reports three kinds of failure

- Status: Accepted
- Date: 2026-12-14

## Context

`ostrel-control` may not depend on `ostrel-backend`, as [ADR 0071](0071-the-control-port-reaches-the-registry-without-seeing-the-backend.md) sets for the contract pipeline.

## Decision

Each read is a `Read<Query, Answer>`, a closure over a boxed future, and `AdminReads` holds them. The `ostrel` binary binds each over the Backend or the audit log, and the types a read exchanges are re-exported by `ostrel-core`. A read fails with `ReadError::Invalid` (a 400 whose detail is the reason), `Unavailable` (503) or `Internal` (500, with no cause a caller is told). The binding maps a Backend that refuses a cursor to `Invalid`, one that did not answer to `Unavailable`, and any other failure to `Internal`. A node that keeps no audit records in the Backend answers `/audit` as unavailable and names the key to set.

## Consequences

A route is tested in `ostrel-control` against a scripted read that records what it was asked, and the binding is tested in `ostrel` against the memory Backend. The closures are the third seam of its kind the control port has, beside the contract check and push; a trait would be one more abstraction where the rules allow three.
