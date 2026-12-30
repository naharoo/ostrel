# 1330. A heartbeat batch locks the call rows only of the calls it reports for, and the attempt rows of all in one sorted order

- Status: Accepted. Amends [1316](1316-locks-are-taken-in-one-written-order-and-a-claim-never-waits-for-a-call-row.md)
- Date: 2026-12-30

## Context

`progress_attempts` locked the call rows of every entry for the whole batch, so a claim that met one of those calls passed it over although an entry that only renews a lease writes the attempt row and its expiry entry and nothing on the call row.

## Decision

- The call rows are locked only of the calls an entry reports progress for and of calls the batch names for more than one attempt, in the order of their ids. A renewal of a lease of a call named once and not reported takes no call row.
- The rows of the attempts the batch names are then locked in the order of their call, branch and attempt, before any is read, so two batches wait in one order.
- No cycle forms. The attempt rows are written by the functions that hold the call row of the attempt and write the attempts of that call alone (`start_attempt`, `supersede_live_attempts`, `stop_one`, `end_attempt_and_call` and the functions that call them: `complete_attempt`, `resolve_call`, `cancel_call`, `dispatch`, `back_off`), and by this batch. `purge_call` deletes the expiry entries of an attempt before its row, the reverse of the batch, and does not meet it: the call it purges has expired, an expired call has no live attempt, and the batch locks live attempt rows only. The batch takes its call rows before it waits for any attempt row, holds no more than one attempt of a call whose row it does not hold, and takes the attempt row before the expiry entries of the attempt, the order every other writer takes them in. A holder of a call row that waits for an attempt row of that call waits for a batch that waits only for attempt rows of other calls and of later order, whose other holders hold only the rows of their own call.
- No decision rests on a stale read. A batch that renews a lease without the call row can commit between the moment a writer reads an attempt and the moment it writes it, and an `UPDATE` that waited for the batch re-checks the row's key and nothing else. So `resolve_call` (the loss of an attempt compares `lease_expires_at` with the time), `stop_one` and `supersede_live_attempts` (both send a cancel to `node_id`, which a renewal from another node changes) read the attempt `FOR UPDATE`: the read waits for the batch, sees the lease and the node it left, and finds an ended attempt gone. A lost attempt is therefore never ended after a renewal answered `running`, and a cancel goes to the node that renewed last.

- `complete_attempt` reads its attempt without the lock and stays so: it decides only on `accepted`, `ended_at` and `stop_since`, fields a renewal never writes (a renewal writes `session_id`, `node_id` and `lease_expires_at`), and it holds the call row, which orders it against every other writer of those fields.
- `purge_call`'s exception rests on an invariant the code does not state in one place: every path to `finish_call` ends or supersedes the live attempts of the call first, so an expired call has none. If a path broke it, a purge could wait for an attempt row a batch holds while that batch waits for nothing the purge holds, or the two could take rows in opposite orders; Postgres then aborts one transaction with 40P01 (deadlock detected), which the adapter classifies as not executed, and nothing hangs. No test pins the invariant across the finish paths. Open question for the maintainer: [1420](1420-the-postgres-members-read-counts-leased-attempts-and-a-call-that-is-gone-counts-until-its-lease-lapses.md) describes an attempt whose call completed but whose row is not yet ended as reachable, which is in tension with the invariant; either that sentence describes only a state after a failover or the invariant needs a pinning test.

## Consequences

A claim takes a call whose attempt only a renewal holds. A batch that reports progress, or names a call twice, still makes a claim that meets the call pass it over for the length of the batch, as 1316 describes.
