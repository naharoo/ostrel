# 0034. Caller disconnect cancels streaming calls

- Status: Accepted. Amends L67 in [0008](0008-cancellation.md) for streams only
- Date: 2026-12-03

## Context

L67 says detaching or dropping the connection only stops waiting; the call keeps running. That enables re-attach for unary calls. Streams, however, cannot be re-attached (L63, L77), so a detached stream has no reader, and keeping the Responder producing until `idle_timeout` wastes capacity.

## Decision

For streaming calls (REQUEST_STREAM, STREAM_REQUEST, CHANNEL), a Caller closing its `Invoke` stream, sending `Detach`, or disconnecting (including an HTTP SSE client disconnect) is treated as an immediate cancel with reason `CALLER_DETACHED`. The Responder is cancelled and resources are freed at once.

Unary detach semantics are unchanged.

## Consequences

- Responder capacity, credits and Backend stream keys are released as soon as a streaming Caller goes away.
- A transient Caller network failure ends the stream; the application must start a new call.
- Edges must detect disconnects promptly and turn them into cancels.
