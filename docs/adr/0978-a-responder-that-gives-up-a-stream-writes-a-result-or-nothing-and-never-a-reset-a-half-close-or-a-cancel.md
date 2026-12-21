# 0978. A responder that gives up a stream writes a result or nothing, and never a reset, a half-close or a cancel

- Status: Accepted
- Date: 2026-12-20

## Context

[0971](0971-the-java-sdk-ends-a-stream-it-gives-up-with-one-reset-and-writes-a-frame-for-a-dropped-sender-a-half-close-and-a-detach-leaving-the-stream-open.md) records what a caller writes when it gives up a call: a reset, a `Cancel` frame, a `HalfClose` frame or a `Detach` frame, observed on a real gRPC node. A responder gives up a stream in more ways, and all its streams are attempts carried by one Session stream, so a reset or a half-close of that stream would end every attempt of the responder. The frames a responder may write are `Result`, `SessionItem`, `SessionCredits`, `Heartbeat`, `GrantInvocations` and the registration frames; the protocol has no frame by which a responder cancels or half-closes one attempt.

## Decision

Nothing here changes what the SDK does; it is what the SDK does. The stream is the attempt's two channels, `up` (the caller's items) and `down` (the handler's items).

| The responder gives up | Writes | The attempt afterwards |
|---|---|---|
| the handler stops reading (`Incoming.close`) | nothing; the credit for the items it took is granted back as one `SessionCredits` frame, none for the items it left | open: the handler goes on and its result is written when it returns; items the caller sends later are dropped unread and their credit is never granted back |
| the handler returns before the caller half-closed | the `SessionItem` and `SessionCredits` frames it owed, then the `Result` | over: the result ends `down`, which is why the responder has no half-close frame; the caller's items after it meet a node that already ended the call |
| the handler returns having read the caller's half-close | the frames it owed, then the `Result` | over |
| a send is refused (over the item size, over the item count, stopped) | nothing for that item; the handler is told with a `SendException` | open |
| the node ends the stream (`StreamEnd`) | nothing at once; the handler is stopped with the code and detail code the node gave | the handler's result, which is a cancel acknowledgement when it stops with the cancelled error, is written after its owed frames |
| the node holds the attempt no more (a `HeartbeatAck` of `GONE`, or a Welcome that lists it) | nothing, now or later | forgotten: the handler is stopped as gone, its result and its owed items are never written, its credit is free at once |
| the Session that carries the stream is lost | nothing: no frame can be written | forgotten: the handler is stopped as the Session lost, its channels are closed, its attempt is never resumed or listed, and its result is never written |
| the drain timeout of its registration passes | the frames the handler already owed, then a `Result` that is a failure with the detail `the responder stopped before the handler finished` and the detail code `DRAIN_TIMEOUT` | over: the handler's thread is interrupted and what it returns is ignored |

A result is held back while the attempt still owes the node items or credit, so the node reads them in the order the handler produced them. Each item is written once, numbered from 1, and no item or credit is written twice, as on the caller side ([0969](0969-a-streaming-call-of-the-java-sdk-is-sent-once-read-by-a-thread-of-its-own-and-never-writes-an-item-twice.md)); a stream of the responder is never resumed, so what a lost Session took with it is not sent again on the next.

None of these is a reset of the Session stream or a transport half-close of it, except the Session ending itself after a drain, which half-closes the stream once the deregistrations are written ([0973](0973-the-java-responder-is-one-actor-thread-per-responder-that-owns-its-state-and-is-told-everything-by-events.md)).

## Consequences

A caller cannot tell from a frame the responder wrote that the responder gave up a stream; it learns it from the call ending (a result, or the node ending the call) or from its keepalives stopping. A node must end a call whose responder was lost; the responder cannot.

What would change this: a frame of the protocol by which a responder cancels or half-closes one attempt.
