# Appendix E — State machines

## E.1 Call (unicast) / branch

| From | Event | To |
|---|---|---|
| — | `admit` | ADMITTED (+ `Dispatch` watchdog) |
| ADMITTED | no members & W>0 (AMO unicast, any broadcast) → `wait` | WAITING |
| ADMITTED / WAITING | `dispatch` (node, or `Dispatch`/`Wait` reaper) | QUEUED |
| ADMITTED / WAITING | pre-claim `NO_RESPONDERS`/`OVERLOADED` → [§13.3](13-retries-redelivery.md) | BACKOFF (retry) or COMPLETED |
| WAITING | `Wait` expiry: members → dispatch; none & before wait_until → reschedule (`wait`); else `resolve(WaitExpired)` at or after `wait_until` and before the deadline → pre-claim outcome | QUEUED / WAITING / BACKOFF / COMPLETED |
| QUEUED | `claim` (current attempt, non-terminal only) | RUNNING |
| QUEUED | `Queue` expiry → [§13.3](13-retries-redelivery.md) | BACKOFF or COMPLETED(OVERLOADED/NO_RESPONDERS) |
| RUNNING | `complete` winning `OK`/declared error | COMPLETED |
| RUNNING | current-attempt retryable error / failure → [§13.3](13-retries-redelivery.md) | BACKOFF, or COMPLETED — but RUNNING with a pending outcome if another (stopping) attempt is still live ([§11.10](11-call-lifecycle.md) step 4a) |
| RUNNING | `AttemptLease` expiry of the **current** attempt, ALO, redeliveries left | QUEUED (attempt+1, queue expiry = deadline) |
| RUNNING, BACKOFF or QUEUED with another attempt live | a winning result of any live attempt, current or not | COMPLETED; the queued invocation and `RetryDue` entry are deleted and every other live attempt ends `CANCELLED` (superseded) |
| any non-terminal | any end of a **non-current** attempt (other than a winning result) | unchanged, unless the branch has a pending outcome and no live attempt remains → COMPLETED ([§11.10](11-call-lifecycle.md) step 5) |
| RUNNING | `AttemptLease` expiry, not redelivered/retried | COMPLETED(RESPONDER_LOST) |
| RUNNING | `AttemptTimeout`/`Progress` expiry with retry (`Next::StopAndRetryAt`) | BACKOFF (current_attempt = n+1; attempt n stopping, non-current) |
| RUNNING | `AttemptTimeout`/`Progress` expiry without retry, `cancel`, `CallDeadline`, collect satisfied (branch) | RUNNING (stopping, pending outcome) |
| RUNNING (pending outcome) | last live attempt ends, current or not (winning result / cancel ack / failure / lease expiry / `StopGrace`) | COMPLETED ([§11.10](11-call-lifecycle.md) step 5) |
| BACKOFF | `RetryDue` → `dispatch` (or no usable group → [§13.3](13-retries-redelivery.md)) | QUEUED / BACKOFF / COMPLETED |
| ADMITTED/WAITING/QUEUED/BACKOFF, no live stopping attempt | `cancel` / `CallDeadline` | COMPLETED(CANCELLED / DEADLINE_EXCEEDED); queued invocations deleted |
| QUEUED/BACKOFF with a live (older) stopping attempt | `cancel` / `CallDeadline` | RUNNING (pending outcome); queued invocations deleted |
| broadcast call | collect decided or call deadline | `decided_outcome` set (finished for callers); COMPLETED when all branches terminal |

Table-wide rule: every "→ COMPLETED" above (other than a winning `OK`/non-retryable declared `APP_ERROR`) means "→ COMPLETED, **or RUNNING with that outcome as pending outcome if another attempt of the call/branch is still live** ([§11.10](11-call-lifecycle.md) step 4a)". Any actual transition to COMPLETED deletes queued invocations, expiry entries, group in-flight members and quota slots of the call/branch.

## E.2 Dedup record

`(none) → IN_FLIGHT` on admit (no time expiry, [§14.4](14-idempotency-dedup.md)); `IN_FLIGHT → COMPLETED` on cacheable final outcome; `IN_FLIGHT → (none)` on releasing outcome, or treated as absent when its call record is missing; `COMPLETED → (none)` at `expires_at` (lazy + sweep).

## E.3 Registration

`(none) → LIVE` on register; `LIVE → LIVE` on renew; `LIVE → (none)` on deregister or lease expiry (lazy + sweep); `LIVE → LIVE(rebound)` on resume.

## E.4 Stream channel

`OPEN → HALF_CLOSED(dir)` on `END` marker; `→ CLOSED` at call terminal; items trimmed as read; deleted at terminal + 1 min.
