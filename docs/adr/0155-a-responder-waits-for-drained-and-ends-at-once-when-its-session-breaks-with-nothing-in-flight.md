# 0155. A responder waits for Drained and ends at once when its Session breaks with nothing in flight

- Status: Accepted
- Date: 2026-12-08

## Context

A node answers `Drain` with `Drained` on a Session whose `Hello` lists `drain_ack` ([ADR 0135](0135-a-drain-is-answered-by-a-drained-frame-on-a-session-that-lists-drain_ack.md), [ADR 0140](0140-a-drain-claims-nothing-more-for-the-session-and-is-answered-once.md)). Until the SDK waited for it, an invocation claimed while the node read `Drain` could reach a responder that had already closed, and end `RESPONDER_LOST` through its lease. The spec leaves open what the responder does when the Session breaks, or the node sends `GoAway`, while it waits.

## Decision

- The SDK lists `drain_ack` in its `Hello`. On a Session whose `Welcome` lists it too, a responder that drains sends `Drain`, keeps serving every `Invocation` that arrives, and gives up its registrations and closes only once `Drained` has arrived and no attempt is in flight. The wait is bounded by the `drain_timeout` of the registrations: when it runs out first, the responder closes as it does when handlers outlive it. With several registrations the bound is the longest of their drain timeouts: a registration whose own timeout came stops its handlers, but the responder stays open for the others until `Drained` has arrived and nothing it still waits for is in flight, or until the longest timeout. Without `drain_ack` in the `Welcome`, nothing changes.
- A `Drained` that arrives on a Session where no `Drain` was sent is a protocol violation. A second `Drained` is ignored.
- `Drain` is sent again on every Session a draining responder opens, since `Drained` answers one Session. A draining responder with nothing in flight does not open another Session when the one it waits on breaks, and ends at once without a backoff; a `GoAway` in that state ends it at once without waiting the time it names. With an attempt in flight it reconnects as before.

## Consequences

A rolling restart loses no invocation to the drain gap. A responder that drains against a node that never answers closes at its drain timeout, as before. An invocation claimed for a Session that broke while nothing was in flight is left to its lease, which a reconnect would not have changed.
