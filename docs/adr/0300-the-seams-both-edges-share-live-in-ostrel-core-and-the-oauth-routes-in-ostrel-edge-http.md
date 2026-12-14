# 0300. The seams both edges share live in `ostrel-core`, the OAuth routes in `ostrel-edge-http` and the reserved metadata names in `ostrel-proto`

- Status: Accepted
- Date: 2026-12-13

## Context

The dependency rules forbid one driving adapter from depending on another. The HTTP edge needs the call use cases, the drain, the waits and the conversation an accepted call holds, which live in `ostrel-edge-grpc`. The OAuth routes are plain HTTP and live there too. The reserved metadata names are spelled in `ostrel-core` and in `ostrel-sdk`, which may depend only on `ostrel-proto`.

## Decision

1. `ostrel-core` gains the modules that hold the call use cases (`CallUseCases` and its function types), the drain (`Drain`, `DrainSignal`), the waits (`Wait`, `Waits`, `Sleeping`) and `WallClock`, the building of a `CallStatus`, and the conversation of an accepted call. `Waits` and `WallClock` are narrow seams the composition root fills from the `Clock` port, not a second clock.
2. The conversation of an accepted call moves **as an event source** each edge frames for itself: the watch opened while reading, the read loop, the branches sent before the `Final`, the progress feed, the keepalive, the reaction to the drain and the cancel of a caller that left. What each edge writes to its peer, and how it reads what its peer sends, is a trait the edge implements.
3. `ostrel-edge-http` holds the OAuth routes. The composition root still merges them into the gRPC listeners; serving them on HTTP listeners and on the control port is wired by a later stage.
4. `ostrel-proto` holds the reserved metadata names, once.
5. The move changes no behaviour: the gRPC suite passes with no test edited.

## Consequences

The HTTP edge shares the conversation instead of copying it, so the two cannot drift on the ordering that was hard to get right. [`ARCHITECTURE.md`](../ARCHITECTURE.md) names the new homes.
