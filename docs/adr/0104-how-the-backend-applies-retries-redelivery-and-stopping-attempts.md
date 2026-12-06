# 0104. How the Backend applies retries, redelivery and stopping attempts

- Status: Accepted. Amended by [0116](0116-a-failure-of-an-unclaimed-attempt-names-the-attempt-it-is-for-and-the-backend-applies-it-once-before-the-deadline.md)
- Date: 2026-12-05

## Context

[§13.5](../spec/13-retries-redelivery.md) and [§11.10](../spec/11-call-lifecycle.md) say what a call does when an attempt ends or stops and another attempt of the call is, or is about to be, live; [§19.3](../spec/19-backend-abstraction.md) gives the continuations the core hands the Backend (`Next`). The first milestone's adapters refused every continuation but `Final` and `Stop`, and [ADR 0097](0097-a-transition-says-what-it-made-and-a-registration-names-its-owner.md) makes every transition say what it made. The spec leaves some cells to the Backend: what a dispatch from `BACKOFF` that names another attempt is, how many attempts a call made when one was retried before its first claim, what the outcome of a non-current attempt that ends at its stop grace is, and what a result over the cache limit leaves behind.

## Decision

**Continuations.** A transition applies the continuation it is told in the step that ends or stops the attempt, by Backend time, and never decides one. Which a transition takes:

| Transition | `Final` | `RetryAt` | `Redeliver` | `Stop` | `StopAndRetryAt` |
|---|---|---|---|---|---|
| `complete` | yes | yes | yes | invalid | invalid |
| `resolve` `AttemptLost`, `Fail` of an attempt | yes | yes | yes | invalid | invalid |
| `resolve` `QueueExpired`, `WaitExpired`, `Fail` of a call | yes | yes (a call whose current attempt is not claimed) | invalid | invalid | invalid |
| `resolve` `AttemptTimedOut`, `ProgressMissed` | invalid | invalid | invalid | yes | yes |
| `resolve` `StopGraceExpired`, `Deadline` | yes | invalid | invalid | invalid | invalid |

A continuation names a time beyond 2^53 µs, the latest time every adapter holds exactly (`MAX_BACKEND_TIME_MICROS` in the port, checked by `Next::check_range`): invalid, before anything changes, in every adapter. A continuation applies only to the current attempt and only when it does not win: a winning result is final whatever came with it, a stopping attempt's end completes the call with the pending outcome, and a non-current attempt ends only itself.

**A pre-claim failure and a retry.** `RetryAt` with `Fail` of a call, `QueueExpired` or `WaitExpired` sends the call to `BACKOFF` from `ADMITTED`, `WAITING`, `QUEUED` (by its queue expiry) or `BACKOFF` itself, advancing the current attempt and moving the `RetryDue` entry. The state is the only precondition: a call in `BACKOFF` takes it whether its earlier attempt ended or is still live and stopping (a `RetryDue` that finds no usable group), and a live stopping attempt is left as it is, to win late or end alone. `Fail` with `Final` of a call in `BACKOFF` with a live attempt is the pending outcome, the call runs on and completes when the last live attempt ends. Applied to a call that is `QUEUED` through `Fail`, or `RUNNING` with its current attempt claimed, a retry is `Stale`.

**A dispatch from `BACKOFF`.** It names the current attempt; another number is `Stale`, as the call has moved on, not invalid. It removes the `RetryDue` entry. Racing reapers are separated by the entry's visibility and by the precondition: of two dispatches exactly one applies.

**Attempts made.** The Backend counts the number of the last attempt dispatched, so a retry that never reached a claim, a redelivery that was queued and cancelled and a retry waiting in `BACKOFF` are counted as the spec's pre-claim outcomes say: `attempts` of an outcome is that number.

**First win.** The first winning result completes the call and supersedes every attempt still live: each ends with a `CANCELLED` outcome of execution `UNKNOWN`, its node is told to cancel it for the reason `SUPERSEDED`, and its next heartbeat is answered `GONE`; the call's queued invocation and `RetryDue` entry go with it.

**A pending outcome.** An outcome that ends the current attempt for good while another attempt is live becomes the pending outcome, and the live attempts are told the outcome's code as the reason they stop. A cancel or the deadline of a call in `BACKOFF` or `QUEUED` with a live attempt removes the queued invocation and the `RetryDue` entry, leaves the call `RUNNING`, and completes it when the last live attempt ends.

**A non-current attempt at its stop grace.** With no pending outcome to follow it ends with the outcome of what stopped it: `DEADLINE_EXCEEDED` for an attempt timeout, `RESPONDER_FAILED` for a progress timeout, `CANCELLED` otherwise, execution `UNKNOWN`, and only itself.

**An answer sent again.** A `complete` sent again reports `made: Replay` with the `is_final` it first answered; the Redis adapter keeps that answer with the attempt. A `resolve` or `dispatch` sent again finds its precondition gone and is `Stale`, as the port says, so a retry, a redelivery or a `RetryDue` dispatch whose answer was lost made one `BACKOFF`, one redelivery or one attempt.

**`avoid_session`.** An invocation dispatched with a Session to avoid is kept from a claim by that Session while it is younger than one second of Backend time, and from no other.

**The cached result size limit.** A result over `max_cached_result_bytes` completes the Dedup Record with `cached` false, and the call keeps its stored result for its result retention all the same: the call's own parties read it by call id, and only a duplicate, which learns `cached` from the record, is answered `RESULT_EXPIRED` by the core. The Backend never drops a payload sooner.

**The Redis layout.** `layout.rs` stays at version 1: only keys and fields were added, and a record written by the earlier scripts is read as the earlier scripts meant it. The `RetryDue` entry is the member `call_id|` (the empty name of a unicast branch) of `exp:RetryDue`. The call hash gains `br::begun`; where it is absent the call has dispatched the attempt it is on once it is past `ADMITTED` and `WAITING` (and an old call cannot be in `BACKOFF`), and every transition into `BACKOFF` writes it. An attempt's JSON gains `accepted_final`; where it is absent the accepted result made its call final, as every one did. An `inv` hash gains `avoid_session`; where it is absent the invocation avoids no Session. `br::retries` and `br::redeliveries` were written at admission and are read as 0 when absent; `enqueued_at` was already written by the earlier dispatch.

## Consequences

The core can lift its refusals one at a time: every retry decision is an argument to a transition the Backend already applies, with the answer's `Moved` naming each attempt it ended or stopped. The places where an attempt ends, which the group-concurrency stage releases a group slot at, are `end_attempt_and_call` and `complete_call` in the Redis scripts and `after_attempt_end`, `complete` and `stop_one` in the memory adapter's `StoredCall`.

A superseded attempt is told to cancel for a reason of its own, which a responder sees as any other cancel.

## Alternatives considered

A dispatch from `BACKOFF` naming another attempt as `Invalid`: the caller read the call before another retry moved it, which is a race, not a mistake, and a refusal as an error would be retried by a reaper that can never succeed.

Dropping the payload of a result over the limit: it saves space for a day and takes from the call's own caller the result its attach reads by call id.
