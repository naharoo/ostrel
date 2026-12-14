# 0347. A request that follows another on a kept-alive connection when the node drains reaches no handler

- Status: Accepted
- Date: 2026-12-14

## Context

Decision 13 of milestone M5 had a new request on a kept-alive HTTP/1.1 connection during a drain refused `503` with `Retry-After`. The shared `serving()` serves every connection through hyper's `GracefulShutdown`, which on HTTP/1.1 stops keep-alive after the response in flight and closes an idle connection.

## Decision

No refusal is built, because nothing can reach it. A test holds the window open: a second request is already on the wire while the first is answered after the stop was asked; the answer carries `Connection: close`, it is the only answer, and the second request reaches no handler. A second test shows an idle kept-alive connection closed as the stop is asked. A client that retries meets a node that no longer accepts, which is the `503`'s purpose. On HTTP/2 the connection is told GOAWAY and its open streams finish; a stream a client opens in the instant before it reads the GOAWAY is admitted and served, which is work the drain waits for, not work the node takes on after it.

## Consequences

- No `503`/`Retry-After` is emitted by the HTTP edge for a drain; decision 13 is closed by the transport. If hyper's behaviour ever changed, the two tests fail.
- The refusal of new work on the gRPC edge is unchanged.
