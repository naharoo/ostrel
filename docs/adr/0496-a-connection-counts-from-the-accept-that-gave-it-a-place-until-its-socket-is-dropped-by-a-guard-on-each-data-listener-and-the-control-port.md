# 0496. A connection counts from the accept that gave it a place until its socket is dropped, by a guard, on each data Listener and the control port

- Status: Accepted
- Date: 2026-12-15

## Context

[§28.3](../spec/28-observability.md) names `ostrel_connections` a gauge by `listener` and `node`. A gauge that misses one way a connection ends drifts upward for the life of the node. A port already refuses a connection past `max_connections` before reading a byte, and a connection can end by a clean close, an error, a handler that panics, the cut of a drain, the bound on the first request, or a TLS handshake that fails.

## Decision

A port's `Transport` may carry an `OpenCount`. The accept loop takes a guard from it for each connection that was given a place and stores it on the tracked connection, so the guard drops with the socket whatever ended it, and before the connection stops counting as open for the drain: whoever sees the last connection gone sees the gauge at zero.

- **A connection that never finished its TLS handshake is counted**, from its accept until it ends: it holds a place and a file descriptor, which is what the gauge is for. A connection refused for want of a place is never counted, not even for an instant.
- The label `listener` is the name of the data Listener in the config; the control port's is `control`. A data Listener that a config names `control` shares the series, which sums two ports of one node and is no wrong count. The ops port has no series: it is unauthenticated and bound by streams, and a scraper's own connection would be the number.
- The series of every port exists at zero from the start of the node, so a dashboard reads zero and not absence.

## Consequences

A connection that ends in a way no test names still counts out, because the guard is a field of the connection. The gauge counts connections, not Sessions or streams.
