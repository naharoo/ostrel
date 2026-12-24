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
3. The advisory lock of the registration (`reg:<id>`), by `register` and `deregister` alone, before any op lock, so
   two registrations of one id never interleave. Nothing takes it after an op lock or a row, so nothing waits for it
   while holding a later one.
4. The advisory locks of the ops, in the order of their hashes: shared by `admit`, `register` and `renew`, exclusive
   by `delete_contract`. This is what makes a deletion's check for a registration or a call that uses the op atomic
   with the creation of one.
5. The registration rows, in the order of their ids (`renew` several, a claim one, `delete_contract` those of its
   ops, which it locks before it judges whether any is live): a claim and a step of
   `dispatch_and_claim` lock their registration at their start, because they raise its `claimed` count at their end.
6. The advisory lock of the call (`call:<id>`), then of the dedup record (`dedup:<name>`), then the keys of the quotas
   of the call in the order of their hashes: `admit` only.
7. The rows of calls, `FOR UPDATE`: `wait`, `dispatch` and the step wait for them, and `admit` deletes the row of an
   expired call it admits again; a claim takes the row of an invocation it is about to take with `SKIP LOCKED`
   and passes the call if another transaction holds it.
8. The group locks (`group:<op>:<group>`), in the order of their hashes, taken by a claim for every op of its
   registration and by a step for its op, after the step holds its call row: claimers of one group count the
   attempts running in it one at a time, so the group limit of a call holds exactly.
9. The rows of the queues, attempts, expiry entries and counters a transition writes after the call row, and the
   rows of an expired call that `admit` deletes after its call row.

Why none of the feared deadlocks can arise: a lock is waited for only when it is of a later class than every lock
the waiter holds, or of the same class taken in the one sorted order, so a wait never points to a holder that waits
for something the waiter holds. The only locks taken against the order are not waits: a claim takes the call row of
the invocation it takes, which is of an earlier class than the group locks it holds, with `SKIP LOCKED`, and an
invocation it finds stale it deletes behind a row lock taken without waiting; the registration row a claim updates at
its end is one it locked at its start. A claim therefore never waits for a call row, and a step, which holds its call
row before it waits for the group lock, never keeps a claim waiting behind a wait of its own: the claim waits for the
group lock only while a step or a claim is at work in the group, and neither of them waits while it holds it. A claim
never waits for a dispatch, and a dispatch never waits for a claim's queue rows, because the dispatch holds the call
row and only inserts. Two claimers that find the same invocation cannot both take it: the call row is locked by the
first for the rest of its transaction, and the second either does not get it or finds the branch no longer queued
at that attempt and passes the invocation.

A claim reads the calls of the invocations it passes over without a lock, so a call it passes over (one it is kept
from, one its group may not claim, one its group has no room for) is not kept from a claimer for whom the invocation
is claimable while the first claim is still open.

## Consequences

Claimers of one group and op serialise on the group lock for the length of their transaction; that is the price of an
exact limit without a counter row, and a claim reads each queue of an op, the group's own and the unassigned one, at
most `CLAIM_PASS_BOUND` entries deep. A round of a claim offers one invocation of each op, the older of the heads of
its two queues, and a head that cannot be taken when its turn comes (its call is held, gone or has no room) is a pass
that the bound counts; the continuation leaves each queue at the last entry the claim passed over or took, never at a
head it found and did not take. A claim does not give oldest-first order across concurrent claimers: a call another claim holds is passed, not waited
for, and so are the other branches of a Broadcast call while a claim that took one of them has not ended. A
later function takes the next class it needs from this list; a function that needs a lock of an earlier class than
one it holds is the defect the order exists to find. The deterministic tests of the queues hold each contested point
open on a second connection.

The enqueue time of an invocation is the start of the transaction that queued it, as every time of a function is. A
dispatch that waited for its call row therefore commits an invocation whose time lies before entries a chain of
continuations has already passed, and that chain, which reads each queue forward from where it left it, does not see
it; a claim that starts from the head does. The Redis and memory Backends stamp an invocation at the moment it is
queued, inside the one step that queues it, so their order is the order of arrival and they have no such window.
Closing it would take an enqueue order that follows commit order, which no plain sequence gives, so it is recorded:
the cost is an invocation that reaches a chain late, which the next chain that starts from the head delivers.
