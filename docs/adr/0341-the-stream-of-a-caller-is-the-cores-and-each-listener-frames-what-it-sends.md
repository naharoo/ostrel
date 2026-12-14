# 0341. The stream of a caller is the core's, and each listener frames what it sends

- Status: Accepted
- Date: 2026-12-14

## Context

`CallerStream` and `StreamForward` wrote the channels of a streaming call for the gRPC edge: the items and credits a caller sends, and what the Responder wrote and granted, forwarded as `InvokeServerFrame`s. The HTTP edge needs the same channels, the same credit forwarding and the same reads, framed as events. The conversation loop already lives in the core ([0329](0329-an-event-stream-carries-json-whatever-the-request-was-and-is-framed-from-the-conversation-of-the-core.md)); copying the channels would drift as a copied loop would.

## Decision

- `StreamForward`, `CallerStream`, `Takes` and `StreamFrame` move to `ostrel-core`. A `StreamSink` carries what is forwarded to the caller, an item and credits, each answered with whether the caller can still be reached; the gRPC edge fills it with its frames, the HTTP edge with `item` events.
- The move changes no behaviour: the gRPC suite passes with no test edited beyond its imports and the construction of the sink.

## Consequences

- A rule of the channels of a stream has one home.
- The HTTP edge takes no frame from its caller, so the sink's `credits` is never called for it.
