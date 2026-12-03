# 0039. Outcome of a cancelled Broadcast call

- Status: Accepted. Amends L54 in [0006](0006-broadcast.md)
- Date: 2026-12-03

## Context

L54 names only `OK` and `INCOMPLETE` as call-level outcomes of a Broadcast call. When a Caller or operator cancels a Broadcast explicitly, reporting `INCOMPLETE` hides the fact that the call was cancelled and differs from unary behaviour.

## Decision

An explicitly cancelled Broadcast call gets call-level outcome `CANCELLED`, with the branch snapshot in `decided_outcome`, not `INCOMPLETE`. Its dedup record is released on completion even if a branch later returns `OK`.

## Consequences

- Cancelled Broadcasts report consistently with cancelled unary calls.
- Late `OK` branches after a cancel do not turn the call into a cached success; a retry with the same key runs again.
- Callers can still see which branches had finished at cancel time.
