# 0633. A Responder's SDK refuses an item over the limits of its stream and tells the types of its call

- Status: Accepted
- Date: 2026-12-17

## Context

A Responder got `Invocation.stream` and the type names and used neither: an item over `max_item_bytes` was sent and ended the call `RESPONDER_FAILED` at the node.

## Decision

`SendError` gains `ItemTooLarge { size, limit }` and `TooManyItems { limit }`. A send is refused before it waits for credit or is written, a refused item costs no credit and is not counted, and the handler may send a smaller one. `Ctx` exposes `request_type()` and `response_type()`, empty where the node could not read them. A node that told no limits imposes none.

## Consequences

The typed sender of a handler gets the new errors through `SendError`, which is `#[non_exhaustive]`.
