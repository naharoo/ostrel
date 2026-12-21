# 1008. An open call stream is judged by the status of its head only, and a status in its trailers is read after its messages

- Status: Accepted
- Date: 2026-12-19

## Context

The head of a response, an `Accepted` frame and a failing status may reach the caller in one network write (a network, a proxy, a TLS record or a loaded gateway can do it). An open path that raised the status before reading the message discards the `Accepted` frame: a call the gateway accepted is then reported as never accepted and is never attached again, which changes `executed`. The Python port found the fault through the conformance harness.

## Decision

`#opened` judges a stream by the head only: a trailers-only refusal (a failing status in the head), no head, or a head that is not HTTP 200 is a refusal; a status that comes in the trailers is not looked at until the messages before it were read, and a stream that ends so is followed by an attach. The proof is a test that forces the worst case: `CoalescingRelay` (`testing/coalescing-relay.ts`) sits in front of the scripted peer and, once armed, holds the peer's whole HTTP/2 frames and hands the client all of them as one socket write when a HEADERS frame ends a stream. The test asserts that at least three frames were released in one write, that the call is the handle of the accepted call, and that it is attached to again. A measurement that the head, message and status arrive in separate reads on loopback proves nothing and was not used.

Mutation: resolving the head only after a later turn (so a status in the same read is seen as a refusal) fails that one test and no other; a mutation that stops the head resolving at all fails 53, so it proves nothing and was discarded.

## Consequences

The fence stays whatever the network does. The relay is available to every open path of the runtime, and the stream and Session paths prove themselves against it.
