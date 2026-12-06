# 13. Retries & redelivery

## 13.1 Policy fields

`retry.max_attempts` (total attempts including the first), `retry.backoff {initial, multiplier, max, jitter}`, `retry.retry_on`, `retry.prefer_different_responder`, `attempt_timeout`, `max_redeliveries`. Retries apply to `REQUEST_RESPONSE` ops only (unicast calls and individual broadcast branches).

## 13.2 Safety rule (registry-enforced, [§9.6](09-registry.md) `RETRY_SAFETY`)

| `retry_on` value | AT_MOST_ONCE | AT_LEAST_ONCE |
|---|---|---|
| `NO_RESPONDERS`, `THROTTLED`, `OVERLOADED`, `UNAVAILABLE`, `APP_ERROR_RETRYABLE` | allowed | allowed |
| `RESPONDER_LOST`, `RESPONDER_FAILED`, `ATTEMPT_TIMEOUT` | **rejected** | allowed |

Ostrel never retries an outcome where a handler might have run unless the op is `AT_LEAST_ONCE`. `REJECTED`, `IDEMPOTENCY_CONFLICT`, `CANCELLED`, non-retryable `APP_ERROR`, call-level `DEADLINE_EXCEEDED`, `INTERNAL` are never retried.

## 13.3 Retry algorithm

This algorithm is applied to **every** attempt-level outcome that is not `OK`/non-retryable `APP_ERROR`, including pre-claim outcomes produced at dispatch time, at queue expiry, at wait expiry, and when a `RetryDue` finds no usable group ([§11.5](11-call-lifecycle.md)). The core evaluates it and passes the result as `Next` to `complete`/`resolve`. When an attempt ends with outcome `o` and the call/branch is not terminal and not cancel-requested:

1. Map `o` to a `RetryOn` value (`APP_ERROR`+retryable → `APP_ERROR_RETRYABLE`; attempt-level `DEADLINE_EXCEEDED` → `ATTEMPT_TIMEOUT`; others by name).
2. For `AT_LEAST_ONCE` and `o = RESPONDER_LOST`: apply **redelivery** first ([§13.6](13-retries-redelivery.md)); only when redeliveries are exhausted continue here.
3. Eligible iff `RetryOn(o) ∈ retry_on` and `retries < max_attempts − 1`, where `retries` counts retries already scheduled for this call/branch (redeliveries are counted separately and never consume `max_attempts`, [§13.6](13-retries-redelivery.md)).
4. Delay `d` for retry number `k = retries + 1` (k = 1 for the first retry): `base = min(max, initial × multiplier^(k−1))`; `FULL` jitter → `uniform(0, base)`; `EQUAL` → `base/2 + uniform(0, base/2)`; `NONE` → `base`. If the outcome carried `retry_after`, `d = max(d, retry_after)`.
5. `retry_at = now + d`. The retry is started only if it can finish in time: with `attempt_timeout` set, require `retry_at + attempt_timeout ≤ deadline`; otherwise require `retry_at ≤ deadline − max(100 ms, 10% × timeout)` [SD]. If not satisfied, the outcome `o` becomes final.
6. Otherwise: the call/branch enters `BACKOFF` with a `RetryDue` expiry entry at `retry_at`, and `current_attempt` advances to n+1 in the same transition (the dispatch at `retry_at` must match it). The node that produced the outcome sets a local timer as a fast path; whichever node's reaper claims the `RetryDue` entry first (atomic claim) dispatches attempt number `current_attempt` (already advanced to the previous `current_attempt + 1` in step 6) (re-running group selection for unicast; same group for broadcast branches).
7. Retries keep the same `call_id`, branch and idempotency key; the attempt number increments. Invocations carry `attempt`.
8. `prefer_different_responder`: the new invocation carries `avoid_session` = the session of the previous attempt (if any). A claim by that session is skipped while the invocation is younger than 1 s [SD] (so it goes elsewhere if another registration has credits, but never starves).

`THROTTLED` and proven-`UNAVAILABLE` happen before a call record exists (admission). If eligible, the **node retries admission in memory** with the same backoff, **reusing the same `call_id`** (admit is idempotent), while `max_attempts` allows (every try of an admission counts as an attempt, and the end of an admission has `attempts` 0) and bounded by the caller's deadline; if the node dies the caller sees a transport error and the SDK applies its own reconnect/resubmit logic ([§30.4](30-sdks-codegen.md)) [SD].

## 13.4 Attempt timeout

If `attempt_timeout` is set, each claimed attempt has an `AttemptTimeout` expiry at `claimed_at + attempt_timeout`. On expiry the attempt becomes **stopping** ([§11.10](11-call-lifecycle.md)) with outcome `DEADLINE_EXCEEDED/ATTEMPT_TIMEOUT` (executed UNKNOWN) and [§13.3](13-retries-redelivery.md) is evaluated:
- retry eligible (`ATTEMPT_TIMEOUT ∈ retry_on`, ALO only) → `Next::StopAndRetryAt(retry_at)` ([§11.10](11-call-lifecycle.md) step 3): the timed-out attempt becomes stopping and non-current in the same transition that schedules attempt n+1, and may still win with a late `OK`/declared error ([§13.5](13-retries-redelivery.md));
- not eligible (always the case for AMO) → the call/branch stays `RUNNING` with pending outcome `DEADLINE_EXCEEDED/ATTEMPT_TIMEOUT` until the stop completes ([§11.10](11-call-lifecycle.md)). A late `OK` before then is the final result. The dedup record stays `IN_FLIGHT` until then, so no duplicate can start while the handler may still be running.

## 13.5 First-wins and attempt currency

The **current attempt** of a call/branch is the one whose number equals `current_attempt` (most recently assigned by first dispatch, a retry schedule, or a redelivery, [§11.7](11-call-lifecycle.md)). `complete(attempt_ref, result, next)` applies these rules atomically:

| Result | From current attempt | From a non-current attempt |
|---|---|---|
| `OK`, non-retryable `APP_ERROR` | wins if the call/branch has no final result (→ final) | wins if no final result yet (→ final; the current attempt, if running, is sent a cancel and reported `GONE` on its next heartbeat; its group slot is released at completion, so `group_max_in_flight` may be briefly exceeded by at most one attempt for up to one heartbeat interval [SD, accepted]) |
| retryable `APP_ERROR`, `Failed` | attempt outcome → [§13.3](13-retries-redelivery.md) via `next` (or pending outcome becomes final if the attempt is stopping) | recorded on that attempt only; no effect on the call/branch |
| `Cancelled` (cancel ack) | if the attempt is stopping → pending outcome becomes final; otherwise treated as `RESPONDER_FAILED/UNREQUESTED_CANCEL` → [§13.3](13-retries-redelivery.md) | recorded on that attempt only |

When a result wins while another attempt of the call/branch is still live, the Backend ends that attempt too, with outcome `CANCELLED` (executed `UNKNOWN`), sends its node a cancel with the reason `SUPERSEDED` and answers its next heartbeat `GONE`, in the same transition ([ADR 0104](../adr/0104-how-the-backend-applies-retries-redelivery-and-stopping-attempts.md)). A non-current attempt that ends at its `StopGrace` with no pending outcome ends with the outcome of what stopped it (`DEADLINE_EXCEEDED` for an attempt timeout, `RESPONDER_FAILED` for a progress timeout), executed `UNKNOWN`.

"Pending outcome becomes final" is always governed by the completion rule of [§11.10](11-call-lifecycle.md) step 5: after **any** attempt ends (current or non-current), if the call/branch has a pending outcome and no live attempt remains, the pending outcome becomes final. Apart from that rule, lease expiry, cancel ack, failure or `StopGrace` expiry of a **non-current** attempt end only that attempt (no retry decision, no redelivery).

Once a call/branch has a final result, later completions return `Completion::AlreadyCompleted` (SDK gets `ResultAck{accepted:false}` and discards) — **except an exact replay** of the completion that was accepted (same attempt ref and same result hash), which returns `Accepted` again (idempotency, [§19.1](19-backend-abstraction.md) rule 3).

## 13.6 Redelivery (AT_LEAST_ONCE)

- Trigger: the `ATTEMPT_LEASE` reaper claims an expired attempt lease of an `AT_LEAST_ONCE` call/branch.
- The core tells the Backend with `resolve(AttemptLost, Next::Redeliver{…})`; the Backend keeps the counters of redeliveries and retries apart and counts the redelivered attempt in `attempts` ([ADR 0104](../adr/0104-how-the-backend-applies-retries-redelivery-and-stopping-attempts.md)).
- Applies only to the **current** attempt (a non-current attempt's lease expiry ends only that attempt, [§13.5](13-retries-redelivery.md)).
- If `redeliveries < max_redeliveries` and `now < deadline`: the attempt ends `RESPONDER_LOST`, a new attempt is enqueued **immediately** (no backoff) **in the same group** with queue expiry = **the call deadline** (`Next::Redeliver{queue_expires_at: deadline}`), so it waits in the backend for a replacement responder of that group for as long as the deadline allows (L28, L30); `redeliveries += 1`. The invocation carries the same idempotency key and the new attempt number.
- Otherwise: fall through to retry evaluation ([§13.3](13-retries-redelivery.md) step 3) with `o = RESPONDER_LOST`.
- Redeliveries count toward neither `max_attempts` nor quotas; they do count in `attempts` reported in the outcome.
- Accepted caveat: redelivery can execute the handler more than once; handlers of `AT_LEAST_ONCE` ops MUST be idempotent using the idempotency key and attempt number passed to them.
