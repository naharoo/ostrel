# 1318. A call ends in one function on the call row, and each answer is a stream of moved rows

- Status: Accepted
- Date: 2026-12-24

## Context

The stage of completion, resolution, progress and cancellation writes the end of a call and of its attempts. Each of
these decisions reads the call, its attempts, its queue entries and its Dedup Record and writes several of them, so
each is one function in the database on the lock order of 1316: the call row first, then the queues, attempts and
expiry rows.

## Decision

- **One function for each mutating method**, in `completion.sql`: `complete_attempt`, `resolve_call`, `progress_attempts`,
  `cancel_call` and the test-only `lose_call`. Each takes the call row `FOR UPDATE` first, reads the time from the
  database clock once, and sets nothing on the session.
- **An answer is a stream of `moved_t` rows**: a head row naming the kind of answer, then one row for each attempt the
  call moved. The Rust side reads the columns by position. The detail, the final mark and the outcome of an attempt
  are columns of the row; a cancel that finds the call finished reuses the outcome columns for the call's outcome.
- **Outcomes** are stored as `outcome_t` (code, executed, attempts, details). The outcomes in moved rows and in the
  attempts of the call record carry an empty call id; the outcomes the call record and the listing show for the call
  carry it.
- **A completion is accepted by the identity of its result.** A replay answers with the standing of the first
  acceptance. A result that wins a branch supersedes the live attempts of that branch and dequeues its invocations,
  and one that comes after the call is final is stale.
- **A resolution is stale when the state it was decided on has moved** (attempt number, state, stopping mark), and a
  retry it carries is written as a retry entry with its due time and, for a branch, queues the next attempt of that
  branch at dispatch in BACKOFF.
- **A Broadcast decides once.** Each branch result is counted against the Collect Policy under the call row; the
  decision is stored on the call, the branches the policy no longer needs are stopped, and the call completes with its
  last branch. A Broadcast dispatched after a back-off hands its retry log to its first branch.
- **A call that ends writes its `expires_at`** from its result retention, no sooner than the Dedup Record it completes
  and its window, and an end of an attempt nobody claimed is recorded on the call.
- **`purge_call` deletes the invocations before the expiry entries and includes the stop-grace entries**, as the
  lock order puts invocations before expiry entries within the class of timer rows. The earlier statement of that
  order is corrected in 1316 and 1317.
- **Events** the memory adapter publishes on these paths are published by `publish_call_changed` in the same
  transaction, on the channel names the core subscribes to.

## Consequences

- The completion paths add no lock class to 1316.
- A claim never waits for a call row (1316): it passes over a call a completion holds and finds it complete after.
- The parties of a streaming call are not reconciled, nor is a call-status fact forgotten, until those stages exist.
- Claim rows are not pruned when a call ends; the later stage of expiry does it (see the register of deferred work).
