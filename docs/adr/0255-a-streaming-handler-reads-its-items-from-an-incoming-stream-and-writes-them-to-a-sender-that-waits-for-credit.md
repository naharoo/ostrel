# 0255. A streaming handler reads its items from an `Incoming` stream and writes them to a `Sender` that waits for credit

- Status: Accepted
- Date: 2026-12-12

## Context

[§30.7](../spec/30-sdks-codegen.md) shows one streaming handler, the request-stream `watch(&self, ctx, req, out: Sender<OrderEvent>)`, whose `out.send(ev).await?` "awaits credits". It says nothing of how a stream-request or a channel handler reads its caller's items, which is what the milestone leaves to this package. The wire gives the Responder `SessionItem` (caller items, numbered from 1, item 1 being `Invocation.payload` where the header carried it, [ADR 0245](0245-a-streaming-call-is-admitted-with-its-channels-open-and-its-invocation-is-told-from-them.md) decision 5), `SessionHalfClose` for the end of `up`, `SessionCredits` for grants of `down`, and `StreamEnd` for an end Ostrel decided ([§23.2](../spec/23-edge-grpc.md)); the Responder grants `up` as it consumes (`SessionCredits` it sends).

## Decision

1. **The handler's signature follows the pattern.** For an op `Name` with request type `In` and response type `Out`:
   - request-stream: `async fn name(&self, ctx: Ctx, request: In, out: Sender<Out>) -> Result<(), HandlerError<NameError>>` (the spec's `watch`);
   - stream-request: `async fn name(&self, ctx: Ctx, items: Incoming<In>) -> Result<Out, HandlerError<NameError>>`;
   - channel: `async fn name(&self, ctx: Ctx, items: Incoming<In>, out: Sender<Out>) -> Result<(), HandlerError<NameError>>`.
   The returned value is the call's `Result`: `Ok(())` of a request-stream or a channel is `OK` with an empty payload, the `Out` of a stream-request is its single response, an error is as for any handler.
2. **`Incoming<T>` is the caller's items, in order, as a stream the handler pulls.** It is `Stream<Item = Result<T, IncomingError>>` with an inherent `async fn next(&mut self)` that does the same, so no stream utility is needed. The first element is item 1 (the header payload, where there is one) and every element after it comes from a `SessionItem` in `seq` order. The stream ends with `None` when the caller half-closed and every item before the half-close was yielded: **the end of `up` is the end of the stream, and the half-close has no other signal**. `IncomingError` is an item that does not decode (`Undecodable`, with the decoder's message); it is yielded once in place of that item, and `?` makes it an undeclared error, `RESPONDER_FAILED`. After the call is stopped (`StreamEnd`, a cancel, the deadline, `GONE`, a Session that dropped) the stream yields `Err(IncomingError::Stopped(Cancelled))` once and then ends, so a handler that only reads is stopped by its next pull.
3. **`Incoming` grants `up` as the handler pulls.** Pulling an item hands it to the handler and sends `SessionCredits{items: 1, bytes: len}` for it, as the caller's stream does for `down` ([ADR 0253](0253-a-streaming-call-of-the-rust-caller-is-a-stream-of-items-and-a-sender-whose-send-awaits-credit-and-it-is-never-recovered.md) decision 3): the Responder holds at most the window of items. Item 1 carried by the header is part of the initial grant and is granted back when it is pulled like any other. A grant that cannot be written at once is added to the next.
4. **`Sender<T>::send(&self, item: T)` awaits credit and numbers the item.** It writes `SessionItem{ref, seq, payload}` once the credit the node told the Responder (`Invocation.initial_credits`, `initial_credit_bytes`, then each `SessionCredits`, saturating) covers one item and its bytes; items are numbered from 1 and are written in the order `send` is called, whichever task calls it, by one writer per attempt. It returns `SendError::Stopped(Cancelled)` once the call was stopped; the size of an item is the node's to judge ([§16.6](../spec/16-streaming.md)). An item larger than the whole window waits for credit that is never granted until the call is stopped: the deadline or the idle timeout ends it, as for any stream that stalls. `SendError` is a `std::error::Error`, so `out.send(ev).await?` becomes an undeclared handler error, which the node, which has stopped the attempt, ignores.
5. **A handler that returns sends the call's `Result` after its items.** The runtime writes the `Result` only once every `send` of the attempt has written its item, which the one writer per attempt orders; the node parks a `Result` behind the stream frames of its attempt ([ADR 0247](0247-the-stream-frames-of-a-session-are-steps-keyed-by-the-attempt-with-slots-of-their-own.md)). A stream-request or a channel handler that returns before it read `up` to its end leaves the rest of `up` unread: the call ends with its `Result`, and the runtime drops what the Session still holds for the attempt.
6. **A channel's `down` is half-closed by the handler returning.** There is no explicit half-close of `Sender` in the handler API: the end of `down` is the `Final` frame ([ADR 0249](0249-what-a-node-forwards-of-a-stream-is-one-pass-over-its-channels-and-a-caller-is-told-the-end-of-down-by-the-final-frame.md) decision 6), which is the handler's return; the runtime sends no `SessionHalfClose` for `down`.
7. **Types are the runtime's, exported from `ostrel_sdk`**: `Incoming`, `IncomingError`, `Sender`, `SendError`. The generated trait names them; a handler never builds one.

## Consequences

- A stream-request handler reads as `while let Some(item) = items.next().await { let item = item?; … }`, and a channel handler can read and write from one task or two.
- The half-close of `up` has no signal other than the end of the stream, so a handler cannot tell "the caller closed" from "the call was stopped" except by the error the stream yields in the second case.
- `Sender` is a `Clone`-less handle borrowed by the handler for the call: a handler that wants to write from two tasks borrows it (`&Sender`), which `send(&self)` allows.

## Alternatives considered

- *An item callback registered on `Ctx`.* It splits the handler across functions and gives the runtime no backpressure from the handler to the caller.
- *An explicit `Sender::finish()` for `down`.* The caller learns the end only from `Final`, and `Final` is the handler's return, so a second signal could only disagree with it.
