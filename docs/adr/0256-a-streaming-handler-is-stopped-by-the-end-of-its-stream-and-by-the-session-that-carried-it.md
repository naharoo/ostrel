# 0256. A streaming handler is stopped by the end of its stream and by the Session that carried it

- Status: Accepted
- Date: 2026-12-12

## Context

[§30.7](../spec/30-sdks-codegen.md) says `ctx.cancelled()` fires on `CancelInvocation`, `StreamEnd`, the deadline or `GONE`. [§16.7](../spec/16-streaming.md) says a Responder that reconnects after a Session drop does not resume streams: its SDK aborts their handlers' I/O, and the handler sees a cancelled context. A node ends a stream by `CancelInvocation` followed by `StreamEnd` ([ADR 0251](0251-a-stream-that-ends-is-ended-by-the-backend-and-both-sides-are-told-by-the-paths-a-stop-already-takes.md)). [§30.4](../spec/30-sdks-codegen.md) says a Session that reconnects keeps running in-flight unary handlers and aborts streaming handlers.

## Decision

1. **`StreamEnd` stops the attempt's handler with the reason the node gave.** `StreamEnd{ref, outcome}` is read as a stop: `ctx.cancelled()` completes with `Cancelled::StreamEnded { code, detail_code }` (a new variant naming the outcome code and detail code the node sent; an outcome the SDK cannot read, or none, is read as `STREAM_INTERRUPTED` with no detail code). A `StreamEnd` counts as the node asking for the stop, so a cancellation a handler returned after only the runtime's deadline had stopped it, and which was held, is then acknowledged, unless a cancel, the deadline or `GONE` stopped it first (the first reason is kept, as for any stop). The `Incoming` stream and every `Sender::send` of the attempt end with that reason. A `StreamEnd` for an attempt the Session does not hold is ignored.
2. **A Session that drops stops every streaming handler of it, and no unary one.** When the connection of a Session ends and the responder reconnects (`resume`), each attempt of a streaming op is stopped with `Cancelled::SessionLost`, its `Sender` and `Incoming` fail with it, and the attempt is not offered to `Resume.in_flight`: the node interrupts the stream (`STREAM_INTERRUPTED`) and the Result of such an attempt is never sent. Unary handlers keep running as before. "Streaming" is read from the invocation's `exchange_pattern`, never from the op's name.
3. **The runtime sends no frame for a stopped stream after it was stopped.** A `Sender::send` that finds the attempt stopped returns its error without writing; frames already written stay written. `Incoming` drops the items it still holds.
4. **The reconnect stops the handlers before the new Session opens**, so no item of the old attempt reaches the new connection: the attempt's frames are written through a handle bound to the connection that carried the invocation.
5. **Every wait of the stream types is on the clock seam or on a condition.** `Sender::send` waits on the credit count changing, `Incoming::next` on an item, a half-close or a stop; none reads a clock, so no new `waits` entry is needed. A stream conversation adds no timer to the SDK.

## Consequences

- `Cancelled` gains two variants (`StreamEnded`, `SessionLost`); the type is `#[non_exhaustive]`.
- A streaming responder that loses its Session loses every stream on it, as [§16.7](../spec/16-streaming.md) says; there is no resume of one.
