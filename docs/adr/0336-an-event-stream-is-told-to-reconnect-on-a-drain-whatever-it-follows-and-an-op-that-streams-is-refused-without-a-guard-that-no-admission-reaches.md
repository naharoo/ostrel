# 0336. An event stream is told to reconnect on a drain whatever it follows, and an op that streams is refused without a guard that no admission reaches

- Status: Accepted. Amended by [0350](0350-the-servability-check-of-the-admission-is-the-one-home-of-which-exchange-patterns-an-http-listener-carries.md), [0346](0346-a-draining-node-ends-an-sse-request-stream-with-an-interrupted-final-and-an-event-stream-with-reconnect.md) and [0353](0353-the-reconnect-event-of-a-drain-carries-the-call-id.md)
- Date: 2026-12-14

## Context

Two accepted decisions state what the code does not.

- [0331](0331-an-event-stream-keeps-alive-on-its-own-announced-wait-and-reports-a-dropped-body-without-deciding-what-it-means.md) and the deferred row say a drain does not yet tell an event stream to `reconnect`. It does: the node hands the edge its drain signal, the loop of the core ends a party that is not streaming with `end_moved` when the drain starts, and the event link writes `reconnect`. This holds for `/events`, for a Broadcast over SSE and for an invoke over SSE of a unicast request-response op. Decision 10 of the milestone names only the first two.
- [0332](0332-an-invoke-over-an-event-stream-is-served-for-a-request-response-op-and-an-op-that-streams-is-refused-and-cancelled.md) cancels the call of a refused stream "unless the caller only joined one". Admission joins a call only through a Dedup Record, and a key is claimed only for an op with an idempotency key source; `IDEMPOTENCY_REQUIRES_UNARY` is an error, so an op that streams never has one. The exception is a branch no input reaches, and a guard that nothing proves documents a threat as handled.

## Decision

- **`reconnect` is sent to any event stream that follows a call which survives the node**, whether the stream was opened on `/events` or by an invoke: the client holds the call id from `accepted` and resumes at `/v1/calls/{id}/events`. The drain signal that reaches the edge is the real node drain, and a node-level scenario pins it. A request-stream over SSE, which cannot be resumed, is stage 3's: it ends with `STREAM_INTERRUPTED` as decision 10 says.
- The edge cancels the call of an op that streams, refused as an event stream, without asking whether the caller joined it: the call is the caller's own. 0332 stands except for "unless the caller only joined one".

## Consequences

- The deferred row no longer says a drain sends no `reconnect`; what remains deferred is telling a dropped body from a drain, for the cancel of a request-stream whose caller left.
- Stage 3 builds on `reconnect` for every followed call rather than deciding it again.
- If a streaming op ever takes a key, the cancel must ask again whether the caller joined; the contract rule that forbids it is the guard.
