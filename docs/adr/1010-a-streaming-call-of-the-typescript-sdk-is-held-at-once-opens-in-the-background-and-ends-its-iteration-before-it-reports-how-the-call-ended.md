# 1010. A streaming call of the TypeScript SDK is held at once, opens in the background, and ends its iteration before it reports how the call ended

- Status: Accepted
- Date: 2026-12-19

## Context

The generated stubs call `requestStream`, `streamRequest` and `channel` and return the stream at once, not a promise (`sdk.ServerStream<…>`, `sdk.ClientStream<…>`, `sdk.BidiStream<…>`), while the Rust SDK awaits the opening of the call and answers its failure as a `Failure`. A stream therefore exists before Ostrel accepted the call, so `callId` cannot be a property, and a call that fails before acceptance must reach the caller through the stream. The Rust SDK also fixes what a streaming call does: it is sent once, never submitted again and never attached to again; a consumer grants the Responder credit by taking an item and no sooner; a send waits for credit; dropping a stream closes the call stream and writes no cancel or detach frame.

## Decision

- A streaming call opens at once in the background, in one sending. `callId()` is a promise of the id Ostrel accepted, or of nothing where the call was never accepted; `result()` says why. This replaces the `callId` property the first draft of the stream types carried.
- The iteration of a stream (`ServerStream`, `BidiStream`) yields every item the Responder sent, in order, and then ends: an end that is a failure is never a throw in the middle of the items. `result()` reads the rest of the items, drops them (taking them grants the Responder its credit, so the call can go on), and answers `Result<void, E>`; a stream-request answers `Result<Res, E>`. Where `throwOnError` is `true` the end of the iteration, and `result()`, throw `OstrelCallError` instead of answering the failure, the same rule a unary call follows.
- A stream whose gateway breaks ends interrupted (`STREAM_INTERRUPTED`, execution unknown), once, and is not recovered. A consumer that stops early (`break`, or `return()` of the iterator) closes the call stream with `RST_STREAM(CANCEL)` and writes no cancel or detach frame, which is what dropping a stream does in Rust; the node reads it as the caller leaving and the Responder sees the call cancelled. The stream then answers `STREAM_INTERRUPTED` with the cause "abandoned". `cancel(reason)` is the `Cancel` rpc by call id, and the call then ends with what the node decided.
- `send` waits for credit (items and bytes), refuses an item larger than the window of bytes, numbers items from one (from two after a first item carried in the header, which costs the grant of one item and its bytes), and settles once the connection took the bytes, which is where the flow control of the connection reaches the sender. `close` half-closes `up` one past the last item, needs no credit, and waits for the sends before it. A send or a close after the call ended, or after the sender was closed, fails with a `StreamSendError` whose `kind` is `ended` or `closed`, with the messages of the Rust `SendError`.
- A Rust sender dropped before it was closed cancels the call with the reason `the sender was dropped before it was closed`. JavaScript has no drop, so the stream-request and the channel have `abandonSender()`, which writes that cancel frame; it writes nothing where the sender was closed or the call ended. The conformance command `drop_sender` calls it, and a caller that never closes a sender, never abandons it and never cancels the call leaves the call to its deadline. A stream's `cancel()` answers the snapshot the node gives of the call, as Rust's does, and nothing where the call was never accepted.

## Consequences

The stub signatures stay as generated. A conformance harness that read `stream.callId` as a property reads `await stream.callId()`. Reading the stream while a consumer is slow is bounded by the window, since credit is granted only for the items taken.

## Alternatives considered

Throwing at the end of the iteration for every failed call was rejected because it hides the items that preceded the failure behind an exception for the callers that do not throw; the stubs' fixed return types leave no room for a `Result` in the iteration.
