# 0113. The retry decision is one pure rule, and an at-least-once attempt is redelivered where its lease ends

- Status: Accepted
- Date: 2026-12-05

## Context

[§13.3](../spec/13-retries-redelivery.md) says the core evaluates the retry algorithm for every attempt-level outcome and passes the result to the Backend as a `Next`; [§13.6](../spec/13-retries-redelivery.md) says the lease reaper redelivers the current attempt of an at-least-once call. [ADR 0104](0104-how-the-backend-applies-retries-redelivery-and-stopping-attempts.md) fixes what the Backend does with each continuation, and the Backend never decides one. Before this decision the core passed only `Next::Final` and `Next::Stop`.

## Decision

- **One home for the rule.** `retry_decision` holds the whole of §13.3 as pure functions: `retry_on_of` maps an outcome to a `RetryOn` value, `backoff_delay` computes the delay of retry number *k*, and `retry_at` answers when an attempt is retried or `None` when its outcome is final. No clock, no Backend and no random source is read inside them; the jitter is a `BackoffDraw` passed in, shaped like `GroupDraw` and `IntervalJitter`.
- **The budget is `max_attempts`.** The spec names no retry budget besides it: a retry is eligible while `retries < max_attempts − 1`, where the caller's tightening of `max_attempts` is already in the call's policy snapshot.
- **The delivery guard is the core's too.** An outcome where a handler might have run (`RESPONDER_LOST`, `RESPONDER_FAILED`, `ATTEMPT_TIMEOUT`) is never retried for an at-most-once call, even if a policy snapshot lists it. The registry refuses such a contract, so this only holds against a snapshot that never passed it.
- **A `retry_after` is a floor, not a clamp.** `d = max(d, retry_after)` may pass the backoff's `max`, as the spec says; a negative `retry_after` is no floor.
- **A retry that cannot be placed is final.** A retry time beyond Backend time, or a headroom that does not fit before the deadline, makes the outcome final.
- **Redelivery reads the call.** The lease reaper reads the call before it resolves the lost attempt, and passes `Next::Redeliver { queue_expires_at: deadline }` only for the running current attempt of an at-least-once call that is not stopping, has no pending outcome, no cancel and has used fewer than `max_redeliveries`, while Backend time is before the deadline. Every other lost attempt ends with `Next::Final`. The Backend keeps the counters and decides, in its transition, whether the attempt is still the current one.
- **A required key.** A call of an at-least-once op whose key comes from the header and that carries none is rejected `INVALID_ARGUMENT` at admission (`KeyError::HeaderMissing`).
- **Delivery is the contract's.** The example contract's `Orders/Create` is delivered at least once, because a default delivery in the config makes every op that names no key invalid and the push of the contract is refused.

## Consequences

- An attempt end that is not yet wired to the rule still ends final: no `Next::RetryAt` or `Next::StopAndRetryAt` is produced, no node reaps `RetryDue`, `avoid_session` is never set and `supported_semantics` keeps refusing retries. The rule is tested and ready for those.
- A lost lease costs one read of the call that the Backend's own transition could have saved; it is the price of keeping the Backend free of policy.
- The fall-through from exhausted redeliveries to the retry rule is `Next::Final` until the rule is wired.

## Alternatives considered

- A `Next` decided inside the Backend transition: rejected by [ADR 0104](0104-how-the-backend-applies-retries-redelivery-and-stopping-attempts.md).
- A random source behind a trait for the jitter: the only ports are the `Backend`, `Clock` and `KeyProvider`.
