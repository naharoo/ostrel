# 1328. The windows between a read and the write after it are closed by the time of the write, a sweep margin, a wider floor and a wake from the claim that held the row

- Status: Accepted. Amends [1316](1316-locks-are-taken-in-one-written-order-and-a-claim-never-waits-for-a-call-row.md)
- Date: 2026-12-29

## Context

Four windows of the Postgres adapter were recorded as deferred, each the length of one transaction:

- An invocation was stamped with the time its transaction began. A dispatch that waited for its call row was queued under an older stamp than invocations queued while it waited, so a claimer that had read past them never read it.
- The sweep of calls deleted a claim row once its replay window had passed on the sweep's clock, while a claim sent again and still in flight had read its time earlier and could still depend on the row.
- The audit listing started at the seq of the first row by millisecond. Two appends that overlapped can take their seqs in the opposite order of their milliseconds, so that row can hold a higher seq than a row inside the window.
- A claim passes an invocation whose call row another transaction holds, and the sibling branch of a Broadcast shares that row with the branch the other claim took. The claimer answered without it and nothing woke it before the next poll.

## Decision

- Invocations are stamped by `backend_instant()`, the time at the insert: the database clock's `clock_timestamp()`, and the injected time of a test clock. Moves between queues stamp the same way.
- The sweep of calls deletes a claim row only once the replay window plus the longest a command can be in flight (twice the command timeout) has passed.
- The listing's floor is the lowest seq among the first rows by millisecond, as many as the listing's scan budget.
- A claim that takes a branch of a Broadcast publishes `Enqueued` for the queue of every sibling branch still queued. The notice is delivered when the claim commits, which is when the call row is free again, so a claimer that passed the sibling retries at once.

A claim still never waits for a call row.

## Consequences

- A queue read in `(enqueued_at, inv_id)` order is exact for a dispatch that waited for a lock. Two dispatches that both stamp before either commits can still commit in the opposite order; that window is not closed.
- Claim rows live up to twice the command timeout longer.
- The floor is exact for overlaps among a scan budget of appends; a larger overlap is beyond what concurrent appends of one transaction length produce.
- Every claim of a Broadcast branch sends one notice for each sibling still queued.

## Alternatives considered

- Waiting for the held call row in the claim: it can deadlock against the group locks the claim holds while it takes call rows.
- Serialising audit appends with a lock: it makes the order exact at the cost of every append waiting for the one before it.
