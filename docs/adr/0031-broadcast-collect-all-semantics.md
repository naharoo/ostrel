# 0031. Broadcast collect policy ALL semantics

- Status: Accepted. Clarifies L52/L54 in [0006](0006-broadcast.md)
- Date: 2026-12-03

## Context

L54 says a Broadcast call is OK if its Collect Policy is satisfied, else INCOMPLETE. For `ALL`, "satisfied" could mean every branch succeeded or merely every branch finished. The two readings give different call-level outcomes when some branches fail.

## Decision

Collect Policy `ALL` yields call outcome `OK` only if every branch is `OK`; otherwise the call outcome is `INCOMPLETE`. Branch outcomes are always included.

## Consequences

- A call-level `OK` under `ALL` guarantees every Group succeeded.
- Callers that accept partial success inspect the branch array of an `INCOMPLETE` result.

## Alternatives considered

- **"All finished" = OK regardless of branch failures.** Rejected: surprising, and callers wanting lenient collection can already read the branch array of `INCOMPLETE`.
