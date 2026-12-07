# 0135. A Drain is answered by a Drained frame on a Session that lists drain_ack

- Status: Accepted
- Date: 2026-12-07

## Context

A responder that drains sends `Drain` and then closes. An invocation the node claimed for the Session while it read the `Drain` reaches a responder that has already closed, and ends `RESPONDER_LOST` through its lease ([§18.1](../spec/18-responders.md)). The spec names no answer to `Drain` and no capability for one.

## Decision

`SessionServerFrame` gains `Drained drained = 14`, an empty message. A node answers every `Drain` with exactly one `Drained`, after the last invocation it sent on that Session, and sends no invocation on it afterwards. A responder that waits for `Drained` before it closes loses no claimed attempt.

A responder written before this frame cannot read it, so `Drained` is sent only to a Session whose `Hello.capabilities` lists the new capability `drain_ack`, added to [§30.9](../spec/30-sdks-codegen.md). The SDK as it stands treats a `Drained` it did not ask for as a frame a responder of unary ops never receives.

## Consequences

The wire carries only the frame and its meaning; the ordering guarantee, the one-answer rule and the capability gate are the node's to build, and the responder's wait for the frame is the SDK's.
