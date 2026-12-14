# 0351. `max_sync_wait` bounds every synchronous answer, a Broadcast answered in JSON included

- Status: Accepted
- Date: 2026-12-14

## Context

[§24.3](../spec/24-edge-http.md) says that a synchronous call waits up to `min(attachment deadline, http.max_sync_wait)` and is then answered `202 Accepted` with `Location`, and its Broadcast bullet says that with `Accept: application/json` "the node waits for the call to finish". The code sends a Broadcast through the same wait as a unicast call, so a Broadcast longer than `max_sync_wait` is answered `202`. Neither ADR 0294 nor ADR 0318 says which sentence governs.

## Decision

`max_sync_wait` bounds every synchronous answer. The Broadcast bullet describes the body of the answer when the call finishes within the wait; a Broadcast that outlasts it is answered `202 Accepted` with `Location`, and its outcome and branches are read at that location like any call's. [§24.3](../spec/24-edge-http.md) says so in an `[SD]` clause.

## Consequences

- No synchronous request waits without a bound, so a proxy in front of the node is never held longer than `max_sync_wait` by a Broadcast.
- A caller of a Broadcast that must have the answer in one request raises `http.max_sync_wait` or reads the call it was given.
- The status document of a finished Broadcast carries its `branches`, so nothing is lost by the `202`.

## Alternatives considered

An unbounded wait for a Broadcast: the reading that weakens a safety bound and holds a connection for the life of the slowest branch; `202` loses nothing.
