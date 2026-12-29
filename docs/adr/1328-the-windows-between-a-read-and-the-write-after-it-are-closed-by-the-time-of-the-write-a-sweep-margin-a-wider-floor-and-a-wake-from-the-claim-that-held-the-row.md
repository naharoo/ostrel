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
- The data layout stays 4. Layout 4 has not been released (the newest tag writes layout 3, and no tag writes 4), so it absorbs the new function and the changed bodies, as an unreleased layout changes freely. A migration installs every function of the adapter whenever it runs, so the step from layout 3 brings `backend_instant()` and the new bodies with it; a populated layout 3 schema is pinned to arrive with them and to admit and attach afterwards.

A claim still never waits for a call row.

## Consequences

- A queue read in `(enqueued_at, inv_id)` order is exact for a dispatch that waited for a lock. Two dispatches that both stamp before either commits can still commit in the opposite order; that window is not closed.
- Claim rows live up to twice the command timeout longer. The margin is the sweeping node's own `backend.postgres.command_timeout`, so the nodes of a deployment must share that value, and a rollout that changes it must not run mixed: a node sweeping with a lower value deletes a claim row that a node resending with a higher one can still depend on.
- The floor is exact for overlaps among a scan budget of appends; a larger overlap is beyond what concurrent appends of one transaction length produce.
- Every claim of a Broadcast branch sends one notice for each sibling still queued.
- The wake comes only from `claim_invocations`. The other transactions that lock a call row, a dispatch (which in branch mode redispatches one branch of a Broadcast while its siblings stay queued, and publishes only for its own group), a completion, a resolution, a cancel, a progress report and a wait, can also make a claimer pass a queued sibling, and they send no notice; nor does the claim that held the row if it rolls back, because a rolled-back transaction discards its notice. In both cases the poll of the claimer is the recovery, so the window is bounded by one poll interval. The wake is not extended to those paths: they are the hot paths of every call, no guarantee is weakened without it because the poll bounds the window, and extending it needs a measurement of the in-function cost of the notice and the lookup of the call's branches, which nothing pins today (the wire-cost tests count messages, and a notice inside a function adds none). The residual is [#160](https://github.com/naharoo/ostrel/issues/160).

## Windows that are not the same pattern

- Time stamped from the transaction's start that orders nothing: `dispatched_attempts.queued_at` (reported, never ordered), `claims.claimed_at` (a start that is too early only lets the sweep margin cover more), `attempts.claimed_at` and leases (a lease that begins early ends early), `revisions.pushed_at` (revisions are ordered by their number, the time only ages them), `audit.appended_ms` (the floor of the listing now allows for it).
- Deletes that compare a row's window with the deleter's own clock and are plain expiries, where the row past its time is dead whichever clock reads it, because the readers judge it by the same comparison: `sweep_deks`, `sweep_streams`, `sweep_nodes`, `sweep_registrations`, `sweep_revisions`, `expire_audit` and the rates and slots of `sweep_quotas`.
- The answers of `sweep_dedup` are not that: an admit answer is kept until the deadline of the caller it answered, so that the same call id sent again gets the same answer ([the idempotency spec](../spec/14-idempotency-dedup.md)), and a dedup record lives for the Dedup Window of the glossary. They are the lifetime a caller was promised, deleted at the first clock that reads it past that time, and a resend whose own clock is earlier by the length of a command can find it gone. That window is the length of one transaction and is [#161](https://github.com/naharoo/ostrel/issues/161); it is not the claim-row case, whose resend has no later answer to fall back to.

## Alternatives considered

- Waiting for the held call row in the claim: it can deadlock against the group locks the claim holds while it takes call rows.
- Serialising audit appends with a lock: it makes the order exact at the cost of every append waiting for the one before it.
