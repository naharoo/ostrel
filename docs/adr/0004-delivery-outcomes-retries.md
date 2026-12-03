# 0004. Delivery, outcomes and retries

- Status: Accepted. Amended by [0033](0033-unavailable-retry-safe-for-at-most-once.md) (L36) and [0036](0036-attempt-timeout-retry.md) (L35/L36); L32/L33 dedup-hold refined by [0037](0037-stop-grace-default-unset.md)
- Date: 2026-12-03

## Context

Ostrel must say what happens to a Call when Responders crash, time out, fail or are absent, and when a Caller may safely retry. This decision covers delivery modes per operation, the closed set of Outcomes, deadline and cancel handling, and the retry policy with its safety rule. These items come from the former ledger section "Delivery, outcomes, retries".

## Decision

- **L27.** Delivery guarantee is **per-operation** in the IDL: `AT_MOST_ONCE` (default, all exchange patterns) and `AT_LEAST_ONCE` (unary/request-response only). No exactly-once.
- **L28.** AT_LEAST_ONCE: invocation pending until a responder acks a result; on responder lease expiry another member of the **same group** gets it; caller deadline caps everything; first reply wins (dedupe replies by call_id); handlers receive idempotency key and attempt number.
- **L29.** AT_LEAST_ONCE must have an idempotency key; IDL option points at a request field (e.g. `idempotency_key: "order_id"`); generated stub refuses to send without it; caller-supplied header is a fallback only for ops that don't declare a field.
- **L30.** `wait_for_responder` timeout option on every op, both modes, default 0 (fail fast). At-most-once waits in gateway memory; at-least-once waits in backend. Any wait has a configurable timeout.
- **L31.** Outcomes (Responder naming): `OK`; `APP_ERROR` (retryable flag set by responder; retryable = handler vouches no side effects → key released, retry allowed even for at-most-once; non-retryable cached); `REJECTED` (before dispatch; no dedup record; never retried); `THROTTLED` (no dedup record; retry w/ backoff); `NO_RESPONDERS` (release key; always retry-safe); `RESPONDER_LOST` (lease expired; unknown; release; redelivery for ALO only); `RESPONDER_FAILED` (handler threw/crashed while process alive, or reply failed schema validation; unknown effects; same rules as LOST); `DEADLINE_EXCEEDED`; `CANCELLED`; `STREAM_INTERRUPTED` (node died under either side of a stream); `OVERLOADED` (all responders in target group at capacity after waiting; retry-safe); `INCOMPLETE` (broadcast call-level when collect policy not satisfied); `IDEMPOTENCY_CONFLICT` (same key different payload); `RESULT_EXPIRED` (late duplicate whose result was too large to cache).
- **L32.** DEADLINE_EXCEEDED: Ostrel sends cancel; dedup record stays in-flight until responder finishes, acks cancel, or loses lease; duplicate arriving meanwhile attaches to running invocation with its own new deadline; late OK result cached.
- **L33.** CANCELLED: handled like DEADLINE_EXCEEDED (hold until responder ack then release); never retried. CANCELLED carries `executed: NO | UNKNOWN`.
- **L34.** Uncaught exception in live process → SDK reports `RESPONDER_FAILED`; process death → heartbeats stop → after lease → `RESPONDER_LOST`. Dropped connection alone is not death.
- **L35.** Retry policy (Op Policy; global defaults overridable per op): `max_attempts`, `backoff {initial_ms, multiplier, max_ms, jitter}`, `retry_on [...]`, `prefer_different_provider/responder`, optional `attempt_timeout_ms`; `timeout` is overall call deadline; all attempts fit inside call deadline; never start an attempt that can't finish in time.
- **L36.** Safety rule (registry-enforced): AT_MOST_ONCE ops may only `retry_on` {NO_RESPONDERS, THROTTLED, APP_ERROR_RETRYABLE} (+ OVERLOADED added later as retry-safe); PROVIDER/RESPONDER_LOST and RESPONDER_FAILED only for AT_LEAST_ONCE.
- **L37.** Retries only for request-response; retry keeps same call_id and idempotency key; handlers see `attempt: n`.

The "provider" wording in L35 and L36 is the interview's pre-glossary name for Responder ([0002](0002-ubiquitous-language.md), L8); the implemented names use Responder only.

## Consequences

- No exactly-once: handlers of AT_LEAST_ONCE operations must still be idempotent (see L46 in [0005](0005-deduplication.md)).
- The outcome set is closed and each outcome has a fixed effect on the dedup record and on retry safety; that mapping must live in exactly one place in core.
- The Registry rejects unsafe `retry_on` combinations at push time, so unsafe retry configurations never reach runtime.
- Holding the dedup record until the Responder actually stops (L32/L33) prevents duplicate execution but can keep keys, quota and group slots occupied for long-running non-pre-emptible handlers; [0037](0037-stop-grace-default-unset.md) makes the escape hatch opt-in.
- Retry scheduling must reason about the remaining call deadline before every attempt.
