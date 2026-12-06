# 0114. The node retries an admission until the call's deadline where the policy retries THROTTLED or UNAVAILABLE

- Status: Accepted. Amends [0103](0103-what-the-cluster-and-operations-scenarios-pin-where-the-spec-is-silent-and-the-places-a-node-does-not-follow-it.md) on what a long outage does to an attempt whose responder lives
- Date: 2026-12-06

## Context

[§13.3](../spec/13-retries-redelivery.md) says `THROTTLED` and a proven-`UNAVAILABLE` admission happen before a call record exists, and that "if eligible, the node retries admission in memory with the same backoff, reusing the same `call_id`, bounded by the caller's deadline". [§19.5](../spec/19-backend-abstraction.md) caps every retry of a Backend method at three tries. Before this decision a node retried an `admit` three times whatever the policy said, with a full-jitter backoff that could be zero, and treated a `THROTTLED` answer as a contradiction of the Backend.

[ADR 0103](0103-what-the-cluster-and-operations-scenarios-pin-where-the-spec-is-silent-and-the-places-a-node-does-not-follow-it.md) recorded a call whose responder lived through an outage longer than a lease ending `DEADLINE_EXCEEDED` with no result recorded, and left it as a row for the redelivery rules.

## Decision

**Eligibility is the policy's `retry_on`.** A call whose policy lists `UNAVAILABLE` has its `admit` replayed, with the same call id, until the call's deadline, whether the failed try was proven unexecuted or ambiguous; a replay of an `admit` whose answer was lost is one call, because `admit` is idempotent by call id (pinned for the Backend by F98 and F22, and for the node by `an_ambiguous_admission_is_replayed_until_the_backend_answers_and_makes_one_call`). A call whose policy does not list it keeps the three tries of §19.5. A call whose policy lists `THROTTLED` waits out a throttle; one that does not is answered the throttle at once. `max_attempts` bounds neither: no attempt exists yet.

**The wait is bounded exponential backoff with a floor, and `retry_after` is a floor on it.** The window doubles from 100 ms to a cap of 2 s with each try; half of it is fixed and half is jittered, so a wait is never below 50 ms (`BACKOFF_FLOOR`) and never above 2 s (`BACKOFF_CAP`), and a node never spins against a Backend that answers at once. The jitter is a hash of the call id and the try, so the same call waits the same. A throttle waits `max(backoff, retry_after)`. The constants live once, in `admit_retry`. The spec is silent on both, so they are choices that weaken no guarantee.

**The deadline ends it, never later.** A wait that would leave less than 100 ms (`ADMIT_TRY_FLOOR`) before the call's deadline is not taken, since the try after it could not be answered in time and a call that was only throttled would end ambiguous. A throttle then ends the call `THROTTLED` with its last `retry_after`, executed `NO`, no call record and no call id; a Backend that never answered unexecuted ends it `UNAVAILABLE`; one that was never proven unexecuted ends it `INTERNAL/BACKEND_AMBIGUOUS` with the call id, as [§11.1](../spec/11-call-lifecycle.md) says. A try that was sent and does not answer within the time left ends it ambiguous whatever the tries before it answered, since it may have run; the first try is always sent, and no later try is sent without the floor of time. What the node retries and what the caller retries are the spec's split: the node retries the admission, and the caller retries a call that ended `THROTTLED` or `UNAVAILABLE`.

**What a long outage does to an attempt whose responder lives is what §22.6 says.** The call ended `DEADLINE_EXCEEDED` in [0103](0103-what-the-cluster-and-operations-scenarios-pin-where-the-spec-is-silent-and-the-places-a-node-does-not-follow-it.md)'s scenario for two reasons that were not the product's rules: the cluster's default op timeout, 30 s, is the longest deadline a caller can give, and a claim of a reaper that a node sent into the outage and gave up on is applied by Redis once it answers again, and hides the lease entry that was due by then for the reaper's claim hold, also 30 s. The deadline came first. With a longer deadline the attempt of an at-most-once call ends `RESPONDER_LOST`, and an at-least-once call is redelivered and ends `OK` with `attempts` 2, in both cases up to the claim hold after the outage; the caller's stream, which belongs to a node that lost the Backend while it waited, still ends `INTERNAL` as 0103 pinned, and the call is read with `GetCall`.

## Consequences

- `AdmissionError::Throttled` is a new end of an admission, with the outcome `THROTTLED`, `retry_after` and no call id. A Backend answers it where an exact quota has nothing left, and a node answers it for a local quota ([ADR 0117](0117-quotas-are-the-clusters-and-the-ops-own-held-exactly-by-the-backend-or-for-their-share-by-each-node.md)).
- The scenarios of an admission through an outage use the billing contract's `Issue`, whose policy retries `UNAVAILABLE` and `THROTTLED`; a Redis that answers before the deadline ends the call `OK` with one execution, and one that does not answer by the deadline ends it `INTERNAL/BACKEND_AMBIGUOUS`, executed `UNKNOWN`, at the deadline at the latest.
- The claim hold after an outage is a delay in the end of a call, bounded by the hold, that no rule of the spec names. It is left as a row in [DEFERRED.md](../DEFERRED.md).

## Alternatives considered

- **Retrying every admission failure until the deadline whatever the policy.** The spec says "if eligible", and it would turn an `UNAVAILABLE` a caller may want at once into a wait.
- **A zero-floor backoff, as before.** A node would retry a Backend that answers `NotExecuted` immediately in a hot loop for the whole deadline.
- **Shortening the claim hold to end the call sooner after an outage.** The hold bounds how long an entry waits when the node handling it dies, and is a trade-off the maintainer owns.
