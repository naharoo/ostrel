# 0396. The two audit adapters trim to the future bound and count a bounded page by append time

- Status: Accepted. Amends [0370](0370-the-redis-audit-stream-is-one-stream-appended-with-xadd-and-trimmed-minid-and-an-append-is-not-idempotent-by-id.md), [0371](0371-an-audit-listing-examines-a-bounded-number-of-entries-and-may-return-a-short-page-with-a-cursor.md)
- Date: 2026-12-15
- Relation: Amends [0370](0370-the-redis-audit-stream-is-one-stream-appended-with-xadd-and-trimmed-minid-and-an-append-is-not-idempotent-by-id.md), [0371](0371-an-audit-listing-examines-a-bounded-number-of-entries-and-may-return-a-short-page-with-a-cursor.md)

## Context

[ADR 0370](0370-the-redis-audit-stream-is-one-stream-appended-with-xadd-and-trimmed-minid-and-an-append-is-not-idempotent-by-id.md) says an entry's id is never before the millisecond of the event it holds. That is false for an event dated up to `AUDIT_FUTURE_BOUND` past Backend time, which is accepted: its id is the append millisecond, before its `t`. The Redis append trimmed to the cutoff's millisecond, so an entry still within retention could be trimmed up to the bound early, which the memory adapter, trimming by `t`, never did. A bounded listing ([ADR 0371](0371-an-audit-listing-examines-a-bounded-number-of-entries-and-may-return-a-short-page-with-a-cursor.md)) also counted differently: Redis never fetched entries below its lower id bound, memory counted every entry before the cursor, so with more than the budget of entries older than `since` the memory adapter handed out a cursor to an empty page and Redis answered with none.

## Decision

An entry's id is at most `AUDIT_FUTURE_BOUND` before the millisecond of its event, and the append trims to the cutoff less that bound. A listing examines only entries appended at or after the millisecond of the later of the cutoff and `since`, less the same bound; older ones are not examined, are not counted against `AUDIT_SCAN_BUDGET`, and a listing that reaches them has no `next`. The memory adapter keeps the Backend's millisecond of each append for this. The Redis append gives an entry the id millisecond of the Backend's time (never before the last entry's), which is the server's millisecond in production and follows the injected time of a test. Conformance F374 and F375 pin both, on both adapters.

## Consequences

The listing's cost and its cursors are the same on both adapters. An event dated far in the past of its append (a node whose clock lags) is still found, since the bound only limits how far an id can be before its event, not after it.
