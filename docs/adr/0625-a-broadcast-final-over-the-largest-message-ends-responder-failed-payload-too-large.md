# 0625. A Broadcast Final over the largest message ends RESPONDER_FAILED/PAYLOAD_TOO_LARGE

- Status: Accepted. Amends [0333](0333-the-largest-message-of-a-grpc-listener-is-a-floor-above-the-caps-and-not-a-guarantee-that-a-payload-at-a-cap-is-carried.md)
- Date: 2026-12-17

## Context

A Broadcast `Final` carries one payload per branch, each bounded by `caps.max_response_bytes` and together by nothing, in one frame bounded by the listener's `max_message_bytes`: two branches at the cap could never be answered, and the transport failed the stream with no word of how the call ended.

## Decision

A `Final` that would pass the listener's `max_message_bytes` is not sent whole: the call ends `RESPONDER_FAILED` with the detail code `PAYLOAD_TOO_LARGE`, executed as it was, each branch keeping its outcome and telling no payload. A `Final` that fits, down to the byte, and one without branches are sent as before. Chunking is not built.

## Consequences

**Not built here**: the floor of the config check is not raised to count the envelope, and the SDK's decoding limit is the SDK package's. The envelope of a frame holds op ids and type names, which no cap bounds, so a floor would not make a payload at a cap a guarantee; a cap on them is a contract rule, taken in [0629](0629-the-names-of-an-op-are-bounded-at-contract-time-so-the-floor-of-a-listener-s-message-can-count-them.md) (`OP_NAMES_TOO_LONG`). `DEFERRED.md` keeps the row.

## Amendment (2026-12-17)

The guard covers every message that carries the branches of a Broadcast with the call's outcome: the status that `GetCall` and `Cancel` answer is rewritten as the final frame is, and a rewrite that still passes the largest message tells the call's own outcome alone, with no branches. A status of a call that goes on is told without its branches when it does not fit.

The HTTP edge needs no such guard (checked on 2026-12-17): `max_message_bytes` is ignored on an `http` listener and `http.max_body_bytes` bounds the body a caller sends, never the one the node writes, so the status a `GET /v1/calls/{id}` answers for a wide Broadcast is written whole as JSON and no transport fails it.
