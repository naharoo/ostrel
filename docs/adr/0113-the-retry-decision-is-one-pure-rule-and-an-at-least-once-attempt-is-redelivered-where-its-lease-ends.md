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

- A result a responder reports (a retryable declared error, or a failure), a lost lease whose redeliveries are used up, an unclaimed invocation and a pre-claim failure of the dispatch each ask `attempt_end::next_after` for their continuation, which reads the call's record: only the running current attempt of a call with no pending outcome and no cancel is retried, and any other attempt ends only itself. A response, a final declared error and an acknowledged cancel are never retried.
- The jitter of those retries is drawn from `BackoffDraw::UNIFORM` inside `next_after`; the draw is a parameter only of the pure rule. `next_after` is called from four free functions (the completion of an attempt, a lost lease, an unclaimed invocation, and the dispatcher's pre-claim failure) that no common value carries, so a draw would have to be threaded through each of them and their callers; that is more than a small change and is left. A core test above the rule therefore uses a policy without jitter, the jitter bounds are pinned on the rule, and an end-to-end scenario pins them through the whole stack (the first retry of an equal-jittered backoff is not dispatched before half of the backoff and is by all of it).
- Reading the call and Backend time costs a Backend call at the end of an attempt, which is made only when the call's policy snapshot allows a second attempt; every other call ends as before.
- A node reaps `RetryDue`: it dispatches the attempt the call is on through the one dispatch rule, with `avoid_session` set to the Session of the previous attempt when the policy prefers another responder, and a retry that finds no usable group goes through the rule again, which ends the call with its last outcome when the attempts are used up. A reaper that finds the call moved on acknowledges the entry.
- Retries are no longer refused: `supported_semantics` allows `max_attempts` above one, and the port's `UnsupportedFeature::Retries`, which no adapter raised any more, is removed.
- `prefer_different_responder` is the spec's own rule and nothing more: the retry carries `avoid_session`, the Session of the latest earlier attempt that had one, and the one dispatch rule selects the group again exactly as it did for the first attempt, so a retry may go to another group only where group selection would send a new call there. The spec names no preference for another *group*. The Backend skips a claim by the avoided Session for a second of Backend time, so a retry never starves on a single responder.
- Not wired yet: `Next::StopAndRetryAt` (attempt timeouts), the admission retry and the first-wins table are left, as the milestone's rows say.
- A call that ends `NO_RESPONDERS` at its first dispatch reports `attempts = 0`: the Backend counts the number of the last attempt dispatched ([ADR 0104](0104-how-the-backend-applies-retries-redelivery-and-stopping-attempts.md)), and none was.
- The end-to-end scenarios of retries use a cluster-wide retry policy (`ConfigOptions::retry`), which names no `retry_on` because the registry refuses `RESPONDER_LOST` and `RESPONDER_FAILED` for an at-most-once op; `Orders/Create`, which is delivered at least once, names `NO_RESPONDERS`, `RESPONDER_LOST` and `RESPONDER_FAILED` in the example contract. A caller tightens `max_attempts` through the field of `CallHeader` that a raw `Invoke` writes. A node reads the manual clock as an offset on its own time, which keeps flowing, so the scenarios use backoffs of minutes.
- A lost lease costs one read of the call that the Backend's own transition could have saved; it is the price of keeping the Backend free of policy.

## Alternatives considered

- A `Next` decided inside the Backend transition: rejected by [ADR 0104](0104-how-the-backend-applies-retries-redelivery-and-stopping-attempts.md).
- A random source behind a trait for the jitter: the only ports are the `Backend`, `Clock` and `KeyProvider`.
