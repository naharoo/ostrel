# 1316. Locks are taken in one written order, and a claim never waits for a call row

- Status: Accepted
- Date: 2026-12-24

## Context

The Postgres Backend runs every transition as one function in one `READ COMMITTED` transaction, and many nodes run
them at once. A deadlock the server breaks rolls the loser back with `40P01`, which the adapter maps to
`NotExecuted`, so a deadlock is never wrong, only a retry; but the milestone's decision is that none can arise from
the adapter's own functions, because two functions that wait for each other's locks in opposite orders are a design
defect that a retry only hides. The fear is concrete: a deletion of a contract (exclusive on its ops) against an
admission (shared on the op, then rows of the call), a claim (rows of calls it finds in a queue) against a dispatch
(the row of the call it queues), and a claim against a claim that find the same invocations in opposite orders.

Every transaction also runs at an explicit `READ COMMITTED`, whatever the database defaults to: a database that
defaulted to `REPEATABLE READ` made a function that waited for a row lock fail with `40001` instead of re-reading the
row it waited for, and every argument below about a waiter that decides on what it finds after the wait holds only
at `READ COMMITTED`. The adapter's `BEGIN` carries the level, which is pooler safe, and a test runs it on a database
that defaults to `REPEATABLE READ`.

## Decision

A function takes the locks it needs in this order, and only ever later ones after earlier ones:

1. The advisory lock of the claim id (`claim:<id>`), by `claim_invocations` and `dispatch_and_claim` alone, so a step
   sent twice at once is one step and a lost reply is answered by the repeat. Nothing else takes it, so nothing can
   wait for it while holding a later lock.
2. The contract sequence row, by the pushes and deletions of contracts.
3. The advisory locks of the ops, in the order of their hashes: shared by `admit`, `register` and `renew`, exclusive
   by `delete_contract`. This is what makes a deletion's check for a registration or a call that uses the op atomic
   with the creation of one.
4. The registration rows, in the order of their ids (`renew` several, a claim one, `delete_contract` those of its
   ops, which it locks before it judges whether any is live): a claim and a step of
   `dispatch_and_claim` lock their registration at their start, because they raise its `claimed` count at their end.
5. The group locks (`group:<op>:<group>`), in the order of their hashes, taken by a claim for every op of its
   registration and by a step for its op: claimers of one group count the attempts running in it one at a time, so
   the group limit of a call holds exactly.
6. The advisory lock of the call (`call:<id>`), then of the dedup record (`dedup:<name>`), then the keys of the quotas
   of the call in the order of their hashes: `admit` only.
7. The rows of calls, `FOR UPDATE`: `wait`, `dispatch` and the step wait for them; a claim takes them with
   `SKIP LOCKED` and passes a call another transaction holds.
8. The rows of the queues, attempts, expiry entries and counters a transition writes after the call row.

Why none of the feared deadlocks can arise: a lock is waited for only when it is of a later class than every lock
the waiter holds, or of the same class taken in the one sorted order, so a wait never points to a holder that waits
for something the waiter holds. The only reads of a later class before an earlier one are not waits: the call rows a
claim reads while it holds the group locks are `SKIP LOCKED`, and the registration row a claim updates at its end is
one it locked at its start. A claim therefore never waits for a dispatch, and a dispatch never waits for a claim's
queue rows, because the dispatch holds the call row and only inserts. Two claimers that find the same invocation
cannot share it, because the call row of an invocation is held by the first and the second passes it.

## Consequences

Claimers of one group and op serialise on the group lock for the length of their transaction; that is the price of an
exact limit without a counter row, and a claim reads a queue at most `CLAIM_PASS_BOUND` entries deep. A claim does
not give oldest-first order across concurrent claimers: a call another claim holds is passed, not waited for. A
later function takes the next class it needs from this list; a function that needs a lock of an earlier class than
one it holds is the defect the order exists to find. The deterministic tests of the queues hold each contested point
open on a second connection.
