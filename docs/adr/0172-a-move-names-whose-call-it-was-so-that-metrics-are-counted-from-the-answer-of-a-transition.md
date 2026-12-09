# 0172. A move names whose call it was, so that metrics are counted from the answer of a transition

- Status: Accepted. Amends [0097](0097-a-transition-says-what-it-made-and-a-registration-names-its-owner.md). Amended by [0174](0174-a-move-names-what-the-end-of-an-attempt-led-to-so-that-retries-and-redeliveries-are-counted-from-the-answer-of-a-transition.md)
- Date: 2026-12-08

## Context

[ADR 0097](0097-a-transition-says-what-it-made-and-a-registration-names-its-owner.md) made `admit`, `wait`, `dispatch`, `complete`, `resolve` and `cancel` say what they made, so that a node counts outcomes without reading the call back. The answer names the states and outcomes but not whose call it was, and the metrics of [§28.3](../spec/28-observability.md) are labelled by `op`, `exchange_pattern` and `group` and timed from admission. A node that wants to count from the answer alone would still read the call back for those four facts: `op`, `exchange_pattern`, the admission time and the group of an attempt.

## Decision

The maintainer chose to extend the port rather than keep reading the call back.

- `CallMove` carries the call's `op`, its `exchange_pattern` and the Backend time it was `admitted_at`.
- `AttemptMove` carries the `op` of its call and the `group` the attempt was claimed in.
- A replay names the same identity as the first answer: the fields are read from what the record already holds, never decided by the adapter.
- The memory adapter reads them from the stored call. The Redis adapter keeps the exchange pattern, which scripts cannot read from the encoded record, in a field `pattern` of the call hash, written by `admit` from the validated record; scripts read the op, the admission time and the attempt's group from the hash as before.
- Conformance F245 and F246 pin the identity of the moves of a wait, a dispatch (of a call and of a retried branch), a cancel (of an admitted, a queued, a running and a finished call), a result (new, replayed, acknowledging a cancel, deciding a collect, with a retry, and a late one of an older attempt), and of a resolution by attempt loss, queue expiry (with and without a retry), deadline and stop grace (a resolution sent again is stale and names nothing), on the memory and Redis adapters. A move naming attempts of two groups is pinned for a unicast retry claimed in another group and for a Broadcast. The moves of a progress timeout, a stream interruption or idleness, a wait expiry, a collect satisfied by a resolution and a dispatch of an unassigned queue are not pinned by F245 or F246.

## Consequences

A node counts each call and attempt outcome from the answer of the transition and reads nothing back; a node that dies between a transition and its observation loses no more than the observation of that one answer.

A transition sent again after its answer was lost reads a replay, which names the same identity but counts nothing: a live node whose answer was lost therefore under-counts that one transition and never counts it twice.

A call admitted on Redis by a build before this change has no `pattern` field. Such a call keeps transitioning through a rolling upgrade and is never lost: the field is additive, so the layout version is not bumped and nodes of both builds serve one deployment ([Appendix D](../spec/d-redis-key-schema.md)). When the field is absent, the scripts answer the move with the call's stored record in place of the number, in the same step as the transition, so the answer to the first send and to every replay is complete and no second read is needed; the adapter decodes the record in Rust and takes its exchange pattern, deciding nothing. A record that names no known exchange pattern, or that does not decode, is an unexpected reply naming it.

## Alternatives considered

Reading the call back after each transition (ADR 0085): rejected, it counts replays again and loses the count of a node that dies between the two.

Carrying the whole `CallRecord` in the answer: rejected, it moves a payload through every transition for four small facts.
