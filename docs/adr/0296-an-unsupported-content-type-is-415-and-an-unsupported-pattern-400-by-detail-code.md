# 0296. An unsupported content type is 415 and an unsupported exchange pattern is 400, told apart by detail code; an `Accept` that cannot be met is 406

- Status: Accepted
- Date: 2026-12-13

## Context

[§24.7](../spec/24-edge-http.md) maps `REJECTED/UNSUPPORTED` to 415 or 400 by a reason the edge cannot read from an outcome: the outcome carries a reject reason and a detail code, not why. `Rejection::ListenerUnsupported` has no detail code today, and the HTTP edge has no code for an unsupported content type.

## Decision

1. `ostrel_proto::detail_code` gains `CONTENT_TYPE_UNSUPPORTED`, `PATTERN_UNSUPPORTED` and `ACCEPT_UNSUPPORTED`. `Rejection::ListenerUnsupported` carries `PATTERN_UNSUPPORTED`, on both edges.
2. **The exception first.** `REJECTED/UNSUPPORTED` with `ACCEPT_UNSUPPORTED` is **406**: an `Accept` the edge cannot meet, and a `REQUEST_STREAM` op called without `Accept: text/event-stream`, since its result can only be streamed. It is a row of its own in the table.
3. Of the other detail codes under `REJECTED/UNSUPPORTED`, `CONTENT_TYPE_UNSUPPORTED` is **415**, and any other, `PATTERN_UNSUPPORTED` included, is **400**.
4. A missing `Content-Type` means JSON. `application/json; charset=utf-8` is accepted; any other charset is 415.
5. **Authentication precedes the content-type check**, so a caller with no token is told 401, not 415.

## Consequences

A gRPC caller refused for an exchange pattern now reads `PATTERN_UNSUPPORTED` in the outcome's `detail_code`; no other field changes. [§12](../spec/12-outcomes.md) lists the codes.
