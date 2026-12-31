# 0059. Completion, resolution, progress and cancel in the Backend

- Status: Accepted; amended by [0066](0066-expiry-sweeping-results-and-notifications-in-the-backend.md)
- Date: 2026-12-03

## Context

[§19.3](../spec/19-backend-abstraction.md) gives `complete`, `resolve`, `progress` and `cancel` as signatures with comments; [§13.5](../spec/13-retries-redelivery.md) the first-wins table, [§11.10](../spec/11-call-lifecycle.md) the stopping model with its pending outcome and `stop_grace`, and [§17.3](../spec/17-cancellation-detach-attach.md) the cancel semantics. The [conformance catalogue](../spec/f-conformance-catalogue.md) names F34, F36, F39, F40, F43–F47, F78, F81, F89, F102 and F105 by title only. M1 calls are AT_MOST_ONCE unicast request-response without retries, redelivery or dedup ([M1 scope interpretation](https://github.com/naharoo/ostrel/blob/07f281b12/docs/milestones/M1.md)), so a call has at most one live attempt. Several behaviours both adapters must share are left open: which `Resolve` reason takes which target and continuation, which parts of an outcome the core passes and which the Backend fills in, what an attempt's outcome is when it ends by being stopped, how a later stop treats an attempt already stopping, what a heartbeat after the lease end does, and the limits of a cancel.

## Decision

**Outcomes the Backend stores.**

- The Backend fills in an outcome's `call_id`, `attempts` and `executed` for every outcome it stores, final or pending; the core's outcome (`Resolve::Fail`, `Next::Stop`) contributes only its code and details (`detail`, `detail_code`, `reject_reason`, `retry_after`). `attempts` counts the dispatched attempts; `executed` follows the call-level rule of [§12.5](../spec/12-outcomes.md), a live attempt counting as `UNKNOWN`.
- An outcome the core decides is never `OK` or `APP_ERROR`, which only a responder's result produces, never `OUTCOME_CODE_UNSPECIFIED` and never an unknown code: such a resolution is `Invalid`.
- An attempt's outcome holds its code, details and the attempt's own `executed`, without `call_id` or `attempts`. An attempt ended by its stop grace takes the pending outcome's code and details with `executed` `UNKNOWN`; one whose lease was lost is `RESPONDER_LOST`; a cancel acknowledged by a stopping attempt is `CANCELLED`; a `Cancelled` result of an attempt nobody stopped is `RESPONDER_FAILED/UNREQUESTED_CANCEL`.
- **Declared errors (maintainer decision).** An `AppErrorBlob` is an encoded `AppError` whose `payload` alone is enveloped (purpose `app_error`); its `type`, `retryable` and `message` stay readable. The Backend reads it (`AppErrorBlob::app_error`, one implementation for every adapter) and puts the `AppError`, payload as stored, in the `APP_ERROR` outcome of the attempt and of the call. It fails closed: a blob that does not decode, names no error type, or whose `retryable` differs from the result's makes `complete` `Invalid` before anything changes, rather than storing an error callers could not interpret.

**`complete`.** A result for an attempt the call never had claimed (another attempt number, a non-unicast branch, an unknown call) is `Gone`. An exact replay (same attempt ref, equal `AttemptResult`) returns the original `Completion`, whenever it comes. Any other result once the call has a final outcome is `AlreadyCompleted`. An `OK` or non-retryable declared error wins: it is final whatever is pending. Any other result ends its attempt, and the call with the pending outcome if one is set, else with the result's outcome. `Next::Stop` is `Invalid`, as a result ends its attempt.

**`resolve`.** Each reason takes one target and one continuation:

| Reason | Target | Continuation | Stale unless, by Backend time |
|---|---|---|---|
| `Deadline` | call | `Final` | the deadline has come and was not applied before |
| `Fail{outcome}` | call or attempt | `Final` | the call is not completed / the attempt is live |
| `AttemptLost` | attempt | `Final` | the attempt is live and its lease has ended |
| `StopGraceExpired` | attempt | `Final` | the attempt is stopping and `since + stop_grace` has come; never without a stop grace |
| `AttemptTimedOut` | attempt | `Stop{pending_outcome}` | the attempt is live, not stopping, and `claimed_at + attempt_timeout` has come |
| `ProgressMissed` | attempt | `Stop{pending_outcome}` | the attempt is live, not stopping, and a progress interval has passed since its claim or latest report |

Any other target or continuation is `Invalid`. `Fail` of a call none of whose attempts was claimed completes it with the core's outcome and deletes its queued invocation; of a running call it becomes the pending outcome and stops the live attempts with the outcome code's name as reason. The deadline of a running call stops its attempts with reason `DEADLINE` and `DEADLINE_EXCEEDED` pending, and removes the `CallDeadline` entry; applying it again is `Stale`.

**Stopping.** A stop marks every live attempt that is not stopping `stopping{reason, since: now}`, removes its `AttemptTimeout` and `Progress` entries, schedules `StopGrace` at `since + stop_grace` when the call has one, and publishes `CancelAttempt` on the attempt's node and `CallChanged{RUNNING}`. An attempt already stopping keeps its `since` and its `StopGrace` entry, takes the later stop's reason, and is sent `CancelAttempt` with it, so heartbeats and the fast path report the same reason. The first pending outcome wins, except that an explicit cancel replaces one set by an attempt or progress timeout.

**`cancel`.** A reason longer than 256 characters (Unicode scalar values) is `Invalid`. An unknown call is `NotFound`. A completed call returns `Finished` with its outcome and changes nothing. A call none of whose attempts was claimed records the cancel, completes `CANCELLED` (executed `NO`) with its queued invocation and entries deleted, and returns `Finished`. A running call records the cancel and returns `Stopping`; cancelling it again changes nothing and returns `Stopping`, keeping the first cancel.

**`progress`.** Every entry's lease ttl is checked before anything changes: an unusable one makes the heartbeat `Invalid` and renews nothing. An entry is `Gone` for an unknown or ended attempt and for one whose lease has ended by Backend time, even before its `AttemptLease` entry is resolved: a lease that ended is not renewed, as a registration's is not. Otherwise the lease is renewed to `now + lease_ttl`, the attempt moves to the reporting Session and node, and the state is `Running` or `CancelRequested{reason}`. A progress report is recorded on the call, published as `CallChanged{RUNNING}`, and re-arms `Progress` a progress interval later unless the attempt is stopping; a heartbeat without a report re-arms nothing. A result is still accepted from an attempt whose lease ended but which nothing has ended yet.

**In-memory Backend.**

- `Next::RetryAt`, `Redeliver` and `StopAndRetryAt`, `Resolve::WaitExpired`, `CollectSatisfied`, `StreamInterrupted`, `StreamIdle`, a `Branch` target and cancel by idempotency key fail with `BackendError::Internal` whose source is `MemoryBackendError::Unsupported { feature }` (`Retries`, `Waiting`, `Broadcast`, `Streams`, `Dedup`). `Resolve::QueueExpired` stays `NotImplemented` until the queue reaper's resolution is built with expiry handling.
- A call has at most one live attempt without retries and redelivery, so the end of an attempt always completes its call; the multi-attempt rules (non-current attempts, [§11.10](../spec/11-call-lifecycle.md) step 4a) come with retries.
- `result` stays `NotImplemented`: the accepted result is kept with its attempt for exact replays, but storing and serving `StoredResult` waits for result retention.

**Catalogue.** F119–F125 specify the behaviours above that the earlier catalogue entries do not cover: non-winning results, attempt and progress timeouts without retry, the deadline of a running call, failures the core decides, `progress` arguments and stopping attempts, `cancel` arguments and repeats, and declared errors in outcomes.

## Consequences

- Both adapters share one reading of completion, resolution, progress and cancel; the Redis scripts must fill in `call_id`, `attempts` and `executed`, compare a replayed result with the accepted one, keep a stopping attempt's `since` when a later stop forwards its reason, and track whether a pending outcome came from a timeout.
- The core passes outcome codes and details only, and must choose the continuation the table above requires for each reason.
- A responder whose heartbeat comes after its lease ended learns `GONE` and aborts, though a result it already produced is still accepted if nothing ended the attempt.
- Nodes must envelope only the `payload` of an `AppError` and send the rest readable; a node that envelopes the whole blob has its results refused. `result` and `StoredResult` remain to be built with result retention.

## Alternatives considered

- **Accepting `Next::Final` for attempt and progress timeouts as "pending, since the attempt is live"**: rejected; it overloads `Final`, and [§13.4](../spec/13-retries-redelivery.md) names `Stop` for the AT_MOST_ONCE case.
- **Renewing a lease that ended before its `AttemptLease` entry was resolved**: rejected; it races with the reaper, and a registration whose lease ended is not renewable either.
- **Keeping the first stop reason on an already stopping attempt**: rejected; [§11.10](../spec/11-call-lifecycle.md) forwards the later reason with `CancelAttempt`, and heartbeat acks would then disagree with it.
- **Taking `executed` and `attempts` from the core's outcome**: rejected; only the Backend knows the attempts atomically with the transition.
