# 1318. A call ends in one function on the call row, and each answer is a stream of moved rows

- Status: Accepted
- Date: 2026-12-24

## Context

The stage of completion, resolution, progress and cancellation writes the end of a call and of its attempts. Each of
these decisions reads the call, its attempts, its queue entries and its Dedup Record and writes several of them, so
each is one function in the database on the lock order of 1316: the call row first, then the queues, attempts and
expiry rows.

## Decision

- **One function for each mutating method**, in `completion.sql`: `complete_attempt`, `resolve_call`,
  `progress_attempts`, and `cancel_call`. Each takes the call rows it works on `FOR UPDATE` before it changes anything,
  reads the time from the database clock once, and sets nothing on the session; a cancel by key first reads which call
  the Dedup Record names and then locks that call, and a heartbeat batch that names a lease beyond the time range
  answers so before it locks. The test-only `lose_call` is not among them: it is installed only for a Backend on an
  injected clock (`test_support.sql`), and a migration on the database clock leaves it out.
- **An answer is a stream of `moved_t` rows**: a head row naming the kind of answer, then one row for each attempt the
  call moved. The Rust side reads the columns by position. The detail, the final mark and the outcome of an attempt
  are columns of the row; a cancel that finds the call finished reuses the outcome columns for the call's outcome.
- **Outcomes** are stored as `outcome_t` (code, executed, attempts, details). The outcomes in moved rows, in the
  attempts of the call record and the end of an attempt nobody claimed carry an empty call id, as the Redis and memory
  Backends leave it; the outcomes the call record and the listing show for the call carry it.
- **What a step led to is told once.** Each step that applies clears the continuations stored on the branches of its
  call and sets the one it makes, and a step that finds itself stale or invalid clears nothing. A cancel of a
  Broadcast clears them as every other step does, so a retry stored before the dispatch is not answered after it.
- **A completion is accepted by the identity of its result.** A replay answers with the standing of the first
  acceptance. The identity compared is the md5 of the result's length-prefixed parts, stored with the attempt; two
  different results of one attempt that collide in md5 would be taken for a replay, which only the responder of that
  attempt can craft and which costs it nothing but its own attempt's answer, so the full result is not kept to
  compare. A result that wins a branch supersedes the live attempts of that branch and dequeues its invocations; one
  that comes after its branch has ended answers `AlreadyCompleted`, and one for an attempt that is gone or has
  ended answers `Gone`.
- **A resolution is stale when the state it was decided on has moved** (attempt number, state, stopping mark), and a
  retry it carries is written as a retry entry with its due time and, for a branch, queues the next attempt of that
  branch at dispatch in BACKOFF.
- **A Broadcast decides once.** Each branch result is counted against the Collect Policy under the call row; the
  decision is stored on the call, the branches the policy no longer needs are stopped, and the call completes with its
  last branch. A Broadcast dispatched after a back-off hands its retry log to its first branch.
- **A call that ends writes its `expires_at`** from its result retention, no sooner than the Dedup Record it completes
  and its window (only when the call still owns an in-flight record its end completes, as the Redis Backend does; the
  memory Backend floors by the window whether or not it found one, and the catalogue is silent on the difference), and
  an end of an attempt nobody claimed is recorded on the call.
- **`purge_call` deletes the invocations before the expiry entries and includes the stop-grace entries**, as the
  lock order puts an invocation before its `Queue` entry; 1316 states that order and why no other is written among
  the rows a transition writes under the call row.
- **Events** are published in the same transaction, on the channel names the core subscribes to: the changes of a
  call's state by `publish_call_changed`, and the request to a node to cancel an attempt by `publish_event` on the
  node's channel.

## Consequences

- The completion paths add no lock class to 1316.
- A claim never waits for a call row (1316): it passes over a call a completion holds and finds it complete after.
- The parties of a streaming call are not reconciled, nor is a call-status fact forgotten, until those stages exist.
- Claim rows are not pruned when a call ends; the later stage of expiry does it (see the register of deferred work).
