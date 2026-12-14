# 0332. An invoke over an event stream is served for a request-response op, and an op that streams is refused and cancelled

- Status: Accepted. Amended by [0350](0350-the-servability-check-of-the-admission-is-the-one-home-of-which-exchange-patterns-an-http-listener-carries.md), [0336](0336-an-event-stream-is-told-to-reconnect-on-a-drain-whatever-it-follows-and-an-op-that-streams-is-refused-without-a-guard-that-no-admission-reaches.md) and [0338](0338-a-request-stream-over-sse-grants-an-item-back-to-the-responder-when-the-body-is-polled-past-it.md)
- Date: 2026-12-14

## Context

M5a answered `Accept: text/event-stream` on the invoke route with 406. Request-stream over SSE is stage 2, so only part of it can now be made true.

## Decision

A request-response op, unicast or Broadcast, answers `200 text/event-stream` with `Ostrel-Call-Id` and `Deprecation` from the admission, then `accepted`, `progress`, `branch` and `final`, told in the revision the call was admitted under. An op that streams its result is still `406 ACCEPT_UNSUPPORTED`; because the admission already created the call, the edge cancels it (unruled, reason `ACCEPT_UNSUPPORTED`) unless the caller only joined one.

## Consequences

- Stage 2 replaces the refusal with the stream. Until then no call runs for a caller that was told it cannot be answered.
