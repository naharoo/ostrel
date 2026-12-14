# 0346. A draining node ends an SSE request-stream with an interrupted final, and an event stream with reconnect

- Status: Accepted. Amends [0336](0336-an-event-stream-is-told-to-reconnect-on-a-drain-whatever-it-follows-and-an-op-that-streams-is-refused-without-a-guard-that-no-admission-reaches.md)
- Date: 2026-12-14

## Context

[§6.5](../spec/06-deployment-runtime.md) step 3 told every SSE stream to reconnect, and [§24.5](../spec/24-edge-http.md) told a request-stream a `final` with `STREAM_INTERRUPTED`. A request-stream cannot be resumed, so a `reconnect` for it would start a second call. `interrupt_streams_after` already ends every streaming call whose caller node is this one, whichever listener admitted it, with `STREAM_INTERRUPTED` once `node.stream_drain_grace` has passed on the node's clock, and the conversation of the core ignores the drain signal of a streaming call.

## Decision

`reconnect` ends an SSE stream that follows a request-response call or a Broadcast, and nothing else. An SSE request-stream ends through the interruption of its call: after `node.stream_drain_grace` the stored outcome is `STREAM_INTERRUPTED`, the conversation reads it, and the body ends with the `final` event that outcome tells, after the items flushed during the grace. The spec step 3 says so. The conversation never reads a drain as the departure of a streaming caller (ADR 0342).

## Consequences

- Built by the core and framed by the HTTP edge's event link; no new code path was needed beyond the proofs: the edge test that holds the drain open between the items and the end, and the end-to-end test of an HTTP request-stream through a drain on the manual clock.
- Every SSE stream ends through the application's own signal or the interruption; `GracefulShutdown` of the transport ends no body, so a stream that watched neither would run the drain to its timeout (a test pins that the port waits for the body and ends without a cut once the application ends it).
