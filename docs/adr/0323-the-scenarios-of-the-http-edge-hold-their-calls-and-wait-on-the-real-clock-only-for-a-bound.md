# 0323. The scenarios of the HTTP edge hold their calls and wait on the real clock only for a bound

- Status: Accepted
- Date: 2026-12-14

## Context

The acceptance scenarios of the HTTP edge need a call that outlasts `http.max_sync_wait` (a `202`), and calls
that a request waits for (a `200`, a `409`). The waits of the HTTP edge's answers (`hold` and `poll` of
`HttpWaits`) announce nothing to the node's armed-loop set, so a scenario that moved a manual clock could not
know when they sleep, and a move that lands before the sleep is made is lost.

## Decision

The scenarios run on the real clock and never assert on elapsed time. A call that must outlast `max_sync_wait`
is held by a Session the scenario writes by hand, which answers nothing until the scenario says so; the
listener's `max_sync_wait` is `50ms`, so the `202` follows from the call being unable to end, not from a race.
A call a request must wait for is given a listener whose `max_sync_wait` is an hour, a wait no scenario
reaches, and the scenario ends the call itself.

## Consequences

The scenarios are deterministic without a margin. They do not exercise `max_sync_wait` and `Prefer: wait=N`
against an injected clock: that needs the waits of the HTTP edge to announce themselves, which is work for the
milestone that drives SSE keepalives the same way (`DEFERRED.md`).

## Alternatives considered

Announcing the waits of the HTTP edge in this change: rejected, it changes production wiring in the stage that
only writes scenarios.
