# 1414. A wait takes a batch of at most 128 entries, each its own atomic step

- Status: Accepted
- Date: 2026-12-27

## Context

The waiter pass renews the `Wait` lease of every waiter its node holds, and called `wait` once per waiter: a node at `WAITER_CAP` (10 000) sent 10 000 Backend requests per pass, each a script or function call of its own. Decision 16 of M13 asks for the renewals in bounded batches. The spec left open how large a batch may be, what a batch that cannot be taken does, and what an entry answers when its call is no longer the one the node waited for. See [§19](../spec/19-backend-abstraction.md) (`wait`) and the glossary terms **Waiter** and **Wait lease**.

## Decision

**`wait` takes a batch.** `wait(entries)` answers one `WaitAnswer` per entry, in order: `Applied(Moved)`, `Stale { state }` or `BeyondDeadline { deadline }`. A single wait is a batch of one.

**Each entry is its own atomic step**, made in the order sent, in one request. An entry sees the calls as the entries before it left them, and its answer is the state after its own step. A call that completed meanwhile, or that another node took over, is answered `Stale` with the state it is in and its `Wait` entry is neither renewed nor written; the other entries still apply. A call that is gone does not make the batch fail: a renewal that finds its call gone must not undo the renewals of the others, and the lease is renewed at every pass anyway.

**A batch that errors answers no entry.** When the Backend fails while making a batch, or the answer is lost, the caller gets an error and no per-entry answer; any prefix of the entries may or may not have been made. Every wait step is replay-safe (the same `until` and due time sent again for a waiting call is a replay, an admitted call starts to wait whenever it is sent), so the caller keeps its waiters and sends the batch again; the sent-again batch answers every entry correctly whichever prefix had applied (F490 for a batch made twice, F492 for a batch not received). The adapters may differ inside: Postgres rolls a failed batch back whole, Redis keeps the writes its script made before the failing command, memory stops at the first failing entry. None of that is visible to a caller who follows the contract above, and an adapter must not rely on it.

**The bound is `WAIT_BATCH_BOUND` = 128.** A request holds the Backend's executor for the sum of its entries: on Redis one script runs to the end before another command does, and each entry is a handful of constant-cost commands (a read of the call, a write of its fields, two expiry operations), so 128 entries is of the order of a thousand commands, a small multiple of what one claim already costs, and short enough that claims and admissions queued behind it are not held for a noticeable time. The pass fills its batches: it chunks the leases of its waiters before it serves any of them (see below), so a node at its cap sends 79 requests per pass instead of 10 000, at most 32 in flight, and the per-request cost no longer dominates; going from 128 to 1 000 would save only about 70 further requests per pass of a full node, for a request eight times as long. The value is a judgement, not a measurement: the M13 benchmark record is where it is revisited, and the constant is the one place to change.

**What a batch cannot take is refused whole, before any entry is made**, as `Invalid` with nothing written, because it does not depend on any call: an empty batch (`a batch of waits holds no entry`), a batch above the bound (`a batch of N waits is above the bound of 128`), an `until` beyond the backend time range and a re-check after its `until`, each naming the call. An `until` after the call's deadline depends on the call, so it is answered for its entry alone: the pass releases that waiter and renews the rest, where one bad entry must not stop the renewals of 127 others. Conformance tests F481 to F492 pin all of it on every adapter.

**The pass** reads the Backend's time and each op's membership once, then does two things side by side: it serves its waiters as before (a bounded number at a time, dispatching the calls whose group is there), and it sends the leases of all its leased waiters in chunks of the bound, at most 32 chunks in flight. The renewal does not wait for the serving: the Backend answers a wait for a call that was dispatched meanwhile `Stale`, which releases a waiter already released, and a lease renewed just before its call is dispatched is removed by the dispatch. Chunking on the serve results instead (`ready_chunks` after the bounded serving) was tried and rejected: it emits only what has already finished, so against a real Backend a batch is about as large as the serving concurrency, and often 1, and the 128 of the bound is a constant the pass never fills. A held read of one waiter therefore blocks nobody's renewal, and the number of requests of a pass is the number of leased waiters over 128, rounded up. A waiter whose answer is `Stale` or `BeyondDeadline` is released; where the request fails, each waiter is kept and the next pass renews it.

## Consequences

- The Redis time per waiter of a pass falls: one script call per 128 waiters.
- The `Backend` trait changes shape: every adapter and wrapper takes a batch. `wait_one` stays as the one-entry form for callers that wait for a single call.
- `LAYOUT_VERSION` is not raised: the stored layout is unchanged, and Redis scripts and Postgres functions are not layout.
- A caller that must be sure its waits were applied reads the answers; a lost answer is sent again and answered as replays.
- Postgres makes the entries one function call that calls the single-entry function per entry, in one transaction, after it has locked the call rows of the whole batch in the order of their ids (ADR 1316), and answers an entry whose call had no row when the locks were taken as an unknown call without looking for it again, since a row that appeared meanwhile would be locked in the order sent, after the rows already held; a later change may fold them into set-based statements.

## Alternatives considered

- **Keep one request per waiter and raise the concurrency.** Rejected: it only moves the cost of a request to the Backend's executor.
- **One transaction for a batch, refusing it whole if any call has moved on.** Rejected: a single completed call would stop every renewal of its batch.
- **An unbounded batch.** Rejected: a node at its cap would hold the Backend's executor for the whole pass.
