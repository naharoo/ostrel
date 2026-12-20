# 0971. The Java SDK ends a stream it gives up with one reset, and writes a frame for a dropped sender, a half-close and a detach, leaving the stream open

- Status: Accepted
- Date: 2026-12-20

## Context

A call's stream can be given up in four ways: the reader stops, the sender is dropped unclosed, the caller half-closes, a request-response caller detaches. What each does on the wire decides what a node can tell from it: a node that reads a reset knows the caller is gone, while a node that reads one more frame on an open stream knows only what the frame says. The Rust SDK is the reference for the frames; this records what the Java SDK writes, observed on a real gRPC node by `AbandonedStreamFramesTest`, which reads each message, a half-close and a reset as the node's server sees them.

## Decision

Nothing here changes what the SDK does; it is what the SDK does.

| The SDK | Writes | The stream afterwards |
|---|---|---|
| A reader stops (`close` of a streaming call) | `RST_STREAM(CANCEL)`, no `DATA` | reset: the node's rpc ends cancelled |
| A sender is dropped before it was closed (`abandon`, which `close` of a client stream calls) | one `DATA` frame holding `Cancel` with the reason `the sender was dropped before it was closed` | **open**: no `END_STREAM`, no reset |
| The sender is half-closed (`halfClose`) | one `DATA` frame holding `HalfClose` numbered one past the last item | **open**: the half-close is a frame of the protocol, not `END_STREAM` of the HTTP/2 stream |
| A request-response caller detaches | one `DATA` frame holding `Detach` | **open** until the node closes it or the grace of five seconds passes, when the SDK resets it |

None of these is a bare `RST_STREAM(CANCEL)` except the first, none is `DATA` with `END_STREAM` followed by a reset, and none is a transport half-close: the SDK ends a stream only with a reset and never half-closes it at the transport. The node answers every frame it is sent by the protocol and ends the call itself; a call whose node never ends it is ended by the silence bound of its stream ([0970](0970-every-wait-of-a-streaming-call-for-something-a-node-may-never-send-ends-with-the-silence-of-its-stream-and-says-what-did-not-arrive.md)).

The test observes the frames with a gRPC server (`FakeNode`) reading messages, the end of the client's side and a cancellation, because the raw HTTP/2 peer of the test suite (`RawPeer`) did not deliver the client's `DATA` frames to a handler added after the headers.

## Consequences

A dropped sender is reported to the node by the `Cancel` frame alone; a frame that cannot be written because the call ended or the stream was reset is dropped without an error. A node cannot tell a caller that dropped its sender from one that cancelled except by the reason.
