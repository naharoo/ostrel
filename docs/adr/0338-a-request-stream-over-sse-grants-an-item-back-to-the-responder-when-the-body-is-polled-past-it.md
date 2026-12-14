# 0338. A request-stream over SSE grants an item back to the Responder when the body is polled past it

- Status: Accepted. Amends [0332](0332-an-invoke-over-an-event-stream-is-served-for-a-request-response-op-and-an-op-that-streams-is-refused-and-cancelled.md). Amended by [0343](0343-a-grant-of-credits-the-backend-failed-is-made-again-at-the-next-pass-over-the-channels.md)
- Date: 2026-12-14

## Context

A `REQUEST_STREAM` op answered as an event stream sends its caller the items the Responder writes. §24.5 says the node grants credits to the Responder "only as the HTTP response body drains", bounded by the window. The caller of a gRPC stream grants credits itself with `Credits` frames; an HTTP client has no such frame, so the edge grants them. The admission already grants the `down` channel its window as the call is opened (the HTTP edge states no initial credits, so the policy's `window_items` and `window_bytes` apply). What the edge decides is when the credit of each item comes back.

Hyper asks the body for its next frame when the connection can take it, not when the client has read; the write buffer, the HTTP/2 window and the socket buffers sit between. The edge can therefore bound what the Responder has written minus what the connection asked past, not what the client has read.

## Decision

- Each item is one `item` event whose `id` is the item's `seq` and whose data is the item told as JSON in the revision the call ran under (§24.6, [0329](0329-an-event-stream-carries-json-whatever-the-request-was-and-is-framed-from-the-conversation-of-the-core.md)). The end marker is not an event; the `final` event that follows tells the outcome alone, without a `result`, because what the call produced was sent as its items.
- The event is written with one item and the item's payload bytes as its credit. The body gives the credit back when the connection asks it for the chunk after that event, and the conversation then grants it to the Responder (`grant_credits` on the `down` channel). Nothing else grants: the Responder is never granted more than the window plus what the connection has moved past.
- The invariant, and what is asserted of it, is **items appended minus items the body was polled past is at most the window**. An exact count of items in flight is not defined and not asserted.
- The body holds one chunk, so a write waits for the connection to take the chunk before it; a slow reader slows the conversation, and the Responder blocks on credit.

## Consequences

- Backend memory for a request-stream over SSE is bounded by the window, whatever the speed of the client.
- The credit of an item is lost if the body is dropped between the chunk and the next poll; the call is then cancelled or drained anyway.
- A grant is made by the conversation between its other work, so a pass that forwards a batch grants after the batch.
