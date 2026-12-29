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

- `LAYOUT_VERSION` goes from 4 to 5. A migration installs every function of the adapter each time it runs, whatever the layout it finds, so a layout-5 migration replaces the four function bodies and adds `backend_instant()` in one transaction; the bump keeps a node of layout 4 from running against a schema holding the new functions, and a node of layout 5 from running against one that does not. The step from 4 is a rewrite of the version; a Redis or memory Backend changes nothing else. There is no path from layout 3.

A claim still never waits for a call row.

## Consequences

- A queue read in `(enqueued_at, inv_id)` order is exact for a dispatch that waited for a lock. Two dispatches that both stamp before either commits can still commit in the opposite order; that window is not closed.
- Claim rows live up to twice the command timeout longer.
- The floor is exact for overlaps among a scan budget of appends; a larger overlap is beyond what concurrent appends of one transaction length produce.
- Every claim of a Broadcast branch sends one notice for each sibling still queued.

## Windows that are not the same pattern

- Time stamped from the transaction's start that orders nothing: `dispatched_attempts.queued_at` (reported, never ordered), `claims.claimed_at` (a start that is too early only lets the sweep margin cover more), `attempts.claimed_at` and leases (a lease that begins early ends early), `revisions.pushed_at` (revisions are ordered by their number, the time only ages them), `audit.appended_ms` (the floor of the listing now allows for it).
- Deletes that judge a row against the deleter's clock: expiries of a time to live that the reader judges with the same comparison (`sweep_deks`, the dedup records and admit answers of `sweep_dedup`, `sweep_streams`, `sweep_nodes`, `sweep_registrations`, `sweep_revisions`, `expire_audit`, `sweep_quotas`' rates and slots), where the row past its time is dead whichever clock is read and a command in flight at the boundary sees the answer of a command that began just after it. A claim row differs because it makes a resend an answer instead of a second claim, whatever the time.


- Waiting for the held call row in the claim: it can deadlock against the group locks the claim holds while it takes call rows.
- Serialising audit appends with a lock: it makes the order exact at the cost of every append waiting for the one before it.
