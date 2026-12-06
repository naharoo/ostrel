# 0116. A failure of an unclaimed attempt names the attempt it is for, and the Backend applies it once, before the deadline

- Status: Accepted. Amends [0104](0104-how-the-backend-applies-retries-redelivery-and-stopping-attempts.md)
- Date: 2026-12-06

## Context

The core ends an attempt nobody claimed with `resolve` of `Fail` (no usable group, `OVERLOADED`), and the retry rule of the call's policy may turn it into a `RetryAt`. The core reads the call and then sends, so two parties (the admitting node and the `Dispatch` watchdog, two reapers of one `RetryDue`, a replayed `admit`) can both read before either sends. [ADR 0104](0104-how-the-backend-applies-retries-redelivery-and-stopping-attempts.md) made the call's state the only precondition of a `Fail` of a call, so the second one still got through: two `RetryAt` counted one retry twice, a `Final` ended a call another party had just backed off, and a wait could end `NO_RESPONDERS` at or past the deadline, where [§11.5](../spec/11-call-lifecycle.md) lets only the deadline handling decide. The first fix was a re-read in the core, which narrows the window and does not close it.

## Decision

- **The port names the attempt.** `ResolveTarget::Unclaimed { call_id, attempt }` is the target of the `Fail` of an attempt no responder has claimed; `attempt` is the call's `current_attempt` as the failing party read it. `Fail` of a call as a whole (`ResolveTarget::Call`) remains only for a call with a live attempt, where it becomes the pending outcome and stops the attempt.
- **Each adapter applies it inside the transition, or answers `Stale`**, when the call is not `ADMITTED`, `WAITING` or `BACKOFF` (a `QUEUED` call leaves its queue by its queue expiry), when the attempt is not the call's current one, or when Backend time is at or past the deadline. Of two failers of one attempt the second is `Stale`: one retry is counted and the `RetryDue` entry is not moved. A `Fail` of a call as a whole, or of the unicast branch, with no live attempt is `Stale` too, so nothing ends an unclaimed call unguarded. Conformance F191 to F194 pin each, memory then Redis (`fail_unclaimed` in the `resolve` script).
- **The core sends it only before the deadline** and no longer re-reads the record to guard: the record is read where the retry decision needs it, and a call whose policy never retries costs no read. The fake Backend enforces the same rules.
- **A `WAITING` call is failed only once its wait has ended.** The Backend answers `Stale` to a `Fail` that names the attempt of a call that waits until Backend time has reached its `wait_until`, so a node whose clock is ahead cannot end a wait early; the end of a wait is `WaitExpired`.
- **A node of the version before this one** sends `fail_call` for a pre-claim failure. The script answers it `Stale`, the dispatch is reported as nothing changed, and the entry that brought the call there (the `Dispatch` watchdog or the `RetryDue` entry) is claimed again after the claim hold by a node of the new version or, at the latest, ends through the call's deadline: no delivery is lost and no call is ended twice. A rolling deploy therefore finishes the calls it has in flight late, never wrongly. The stored layout does not change, so `LAYOUT_VERSION` stays 1.

This amends [ADR 0104](0104-how-the-backend-applies-retries-redelivery-and-stopping-attempts.md): the "state is the only precondition" sentence and the `Fail` of a call row of its table hold for `QueueExpired` and `WaitExpired`, and for a `Fail` that names its attempt as above; `QUEUED` through `Fail` is no longer an exception to a retry being `Stale`, it is `Stale` for a `Final` too.

A branch of a Broadcast is failed before its claim as a call is: `ResolveTarget::Branch` names the attempt, and the Backend applies the failure only to a branch in `BACKOFF` whose current attempt it is, before the deadline, once. A branch with a queued or claimed attempt answers `Stale`, so a reaper that read "no live registration" for a retry and stalled cannot end the branch a later dispatch queued or served. A branch that ends without a responder while queued does so by its queue expiry.

Dispatch follows the same rule for every caller: the Backend answers `Stale` to a dispatch at or after the call's deadline by Backend time, and to a dispatch from `BACKOFF` before the time the retry was scheduled for, so the retry's backoff and a `retry_after` cannot be skipped by a party that read the call before the retry came due. The Redis adapter keeps the retry's time on the call, because a claim moves the entry's own time.

## Consequences

The window between the read and the `resolve` is closed for a pre-claim failure, and the row that recorded it is gone. A `Fail` that is `Stale` is silent: the party that sent it reports `Dispatched::Stale` and the call's real owner proceeds. `ResolveTarget` has a variant more, which every adapter, the metered wrapper and the fake match.

## Alternatives considered

Keeping the guard in the core only, and recording the window: rejected, since two parties can still both pass it. Giving `ResolveTarget::Call` an optional attempt: rejected, as `Deadline` and `WaitExpired` also use it and take none.
